//! Befehle, die Kommandozeile und Tray gemeinsam nutzen. Alle Texte für den Nutzer entstehen hier.

use crate::apply::{self, Outcome};
use crate::ccd::{self, RawConfig};
use crate::profile::{self, Config, Profile, ProfileDisplay};
use std::path::Path;

pub const USAGE: &str = "\
DisplaySwitch – Bildschirm-Profile umschalten

  displayswitch-cli <Profil>        Profil anwenden (gleich: apply <Profil>)
  displayswitch-cli save <Name>     aktuelle Bildschirm-Konfiguration als Profil speichern
  displayswitch-cli list            gespeicherte Profile anzeigen
  displayswitch-cli info            erkannte Bildschirme anzeigen (zur Fehlersuche)

  displayswitch.exe                 Tray-Symbol starten
  displayswitch.exe <Profil>        Profil still anwenden (für Verknüpfungen)

Rückgabewert: 0 = erfolgreich, 1 = Fehler, 2 = falscher Aufruf.";

pub enum CmdError {
    Usage(String),
    Failed(String),
}

impl CmdError {
    pub fn exit_code(&self) -> i32 {
        match self {
            CmdError::Usage(_) => 2,
            CmdError::Failed(_) => 1,
        }
    }
    pub fn message(&self) -> &str {
        match self {
            CmdError::Usage(m) | CmdError::Failed(m) => m,
        }
    }
}

fn failed(e: String) -> CmdError {
    CmdError::Failed(e)
}

#[derive(Debug, PartialEq, Eq)]
pub enum Command {
    Help,
    Info,
    List,
    Save(String),
    Apply(String),
}

/// Wertet die Kommandozeile aus (ohne Programmnamen) – die einzige Stelle dafür, beide
/// Exe-Dateien nutzen sie. `Ok(None)` = keine Argumente.
/// Profile namens „info“, „list“ usw. sind nur über „apply <Name>“ erreichbar.
pub fn parse(args: &[String]) -> Result<Option<Command>, CmdError> {
    let Some(first) = args.first() else { return Ok(None) };
    let rest = args[1..].join(" ").trim().to_string();
    Ok(Some(match first.to_ascii_lowercase().as_str() {
        "help" | "hilfe" | "-h" | "--help" | "/?" => Command::Help,
        "info" => Command::Info,
        "list" => Command::List,
        "save" if rest.is_empty() => return Err(CmdError::Usage("Bitte einen Profilnamen angeben: save <Name>".into())),
        "save" => Command::Save(rest),
        "apply" if rest.is_empty() => return Err(CmdError::Usage("Bitte ein Profil angeben: apply <Profil>".into())),
        "apply" => Command::Apply(rest),
        _ => Command::Apply(args.join(" ").trim().to_string()),
    }))
}

/// Führt einen Befehl aus, der nur Text liefert (Apply liefert zusätzlich die vorherige
/// Konfiguration, siehe `apply_by_name`).
pub fn execute(cmd: &Command, config_path: &Path) -> Result<String, CmdError> {
    match cmd {
        Command::Help => Ok(USAGE.to_string()),
        Command::Info => info(config_path),
        Command::List => list(config_path),
        Command::Save(name) => save_current(config_path, name).map_err(failed),
        Command::Apply(name) => apply_by_name(config_path, name).map(|(text, _)| text),
    }
}

pub fn monitor_label(d: &ProfileDisplay) -> String {
    let name = if d.monitor.name.is_empty() { "Unbenannt" } else { &d.monitor.name };
    format!(
        "{name} ({}) – {}×{} @ {:.0} Hz{}",
        ccd::output_technology_name(d.monitor.output_technology),
        d.mode.width,
        d.mode.height,
        d.mode.refresh_hz(),
        if d.mode.is_primary() { ", Hauptbildschirm" } else { "" }
    )
}

fn info(config_path: &Path) -> Result<String, CmdError> {
    let all = ccd::query(ccd::QDC_ALL_PATHS).map_err(failed)?;
    let active = apply::current_displays().map_err(failed)?;
    let targets = apply::available_targets(&all);
    let mut out = String::from("Angeschlossene Bildschirme:\n");
    if targets.is_empty() {
        out.push_str("  (keine gefunden)\n");
    }
    for t in &targets {
        let state = active
            .iter()
            .find(|a| a.monitor.device_path.eq_ignore_ascii_case(&t.monitor.device_path))
            .map(|a| format!("aktiv, {}", monitor_label(a)))
            .unwrap_or_else(|| "aus".into());
        out.push_str(&format!(
            "  • {} [{}]\n      Status:   {state}\n      EDID:     {:04X}/{:04X}, Anschluss {}\n      Gerät:    {}\n      Adapter:  {}\n",
            if t.monitor.name.is_empty() { "Unbenannt" } else { &t.monitor.name },
            ccd::output_technology_name(t.monitor.output_technology),
            t.monitor.edid_manufacturer,
            t.monitor.edid_product,
            t.monitor.connector_instance,
            t.monitor.device_path,
            t.adapter_path,
        ));
    }
    out.push_str(&format!("\nKonfigurationsdatei: {}", config_path.display()));
    Ok(out)
}

fn list(config_path: &Path) -> Result<String, CmdError> {
    let cfg = profile::load(config_path).map_err(failed)?;
    if cfg.profiles.is_empty() {
        return Ok(format!(
            "Noch keine Profile in {}.\nBildschirme wie gewünscht einstellen und mit „save <Name>“ speichern.",
            config_path.display()
        ));
    }
    let current = apply::current_displays().unwrap_or_default();
    let mut out = String::new();
    for p in &cfg.profiles {
        let mark = if apply::profile_matches(p, &current) { "  (aktiv)" } else { "" };
        let hotkey = p.hotkey.as_deref().map(|h| format!("  [{h}]")).unwrap_or_default();
        out.push_str(&format!("{}{hotkey}{mark}\n", p.name));
        for d in &p.displays {
            out.push_str(&format!("    {}\n", monitor_label(d)));
        }
    }
    Ok(out.trim_end().to_string())
}

/// Speichert die aktuelle Konfiguration unter `name`; liefert die Meldung für den Nutzer.
pub fn save_current(config_path: &Path, name: &str) -> Result<String, String> {
    let name = name.trim();
    if name.is_empty() {
        return Err("Der Profilname darf nicht leer sein.".into());
    }
    let mut cfg = profile::load(config_path)?;
    let displays = apply::current_displays()?;
    check_capturable(&displays)?;
    let (index, replaced) = cfg.upsert(Profile { name: name.to_string(), hotkey: None, displays });
    profile::save(config_path, &cfg)?;
    let p = &cfg.profiles[index];
    let mut out = format!(
        "Profil „{}“ {}{}:\n",
        p.name,
        if replaced { "aktualisiert" } else { "gespeichert" },
        p.hotkey.as_deref().map(|h| format!(" (Tastenkürzel {h})")).unwrap_or_default()
    );
    for d in &p.displays {
        out.push_str(&format!("    {}\n", monitor_label(d)));
    }
    Ok(out.trim_end().to_string())
}

/// Lehnt Aufnahmen ab, die sich später nicht wieder anwenden ließen: Bildschirm ohne jede
/// Kennung (Windows konnte ihn nicht benennen) oder ohne Auflösung (Modus fehlte).
pub fn check_capturable(displays: &[ProfileDisplay]) -> Result<(), String> {
    if displays.is_empty() {
        return Err("Windows meldet keinen aktiven Bildschirm.".into());
    }
    for d in displays {
        let m = &d.monitor;
        if m.device_path.is_empty() && m.edid_manufacturer == 0 && m.edid_product == 0 {
            return Err("Ein aktiver Bildschirm konnte nicht identifiziert werden – Profil nicht gespeichert.".into());
        }
        if d.mode.width == 0 || d.mode.height == 0 {
            return Err(format!(
                "Für „{}“ meldet Windows keine Auflösung – Profil nicht gespeichert. Bitte kurz warten und erneut versuchen.",
                m.name
            ));
        }
    }
    if displays.iter().filter(|d| d.mode.is_primary()).count() == 0 {
        return Err("Kein Hauptbildschirm erkannt – Profil nicht gespeichert.".into());
    }
    Ok(())
}

/// Wendet ein Profil an. Liefert die Meldung und die vorherige Konfiguration (für „Zurück“),
/// die bei „bereits aktiv“ fehlt.
pub fn apply_profile(cfg: &Config, name: &str) -> Result<(String, Option<RawConfig>), CmdError> {
    let Some(p) = cfg.find(name) else {
        let names: Vec<&str> = cfg.profiles.iter().map(|p| p.name.as_str()).collect();
        let known = if names.is_empty() { "keine – erst mit „save <Name>“ anlegen".to_string() } else { names.join(", ") };
        return Err(CmdError::Usage(format!("Profil „{name}“ gibt es nicht. Vorhanden: {known}")));
    };
    let (outcome, previous) = apply::apply(p).map_err(failed)?;
    Ok(match outcome {
        Outcome::AlreadyActive => (format!("„{}“ ist bereits aktiv.", p.name), None),
        Outcome::Applied => (format!("Umgeschaltet auf „{}“.", p.name), Some(previous)),
        Outcome::AppliedWithWindowsTiming => (
            format!(
                "Umgeschaltet auf „{}“. Die gespeicherte Bildwiederholrate passte nicht, Windows hat selbst gewählt – Profil ggf. neu speichern.",
                p.name
            ),
            Some(previous),
        ),
        Outcome::AppliedWithWindowsModes => (
            format!(
                "Umgeschaltet auf „{}“, aber die gespeicherte Auflösung passte nicht: Windows hat Auflösung und Anordnung gewählt, der Hauptbildschirm kann abweichen. Profil bitte neu speichern.",
                p.name
            ),
            Some(previous),
        ),
    })
}

pub fn apply_by_name(config_path: &Path, name: &str) -> Result<(String, Option<RawConfig>), CmdError> {
    let cfg = profile::load(config_path).map_err(failed)?;
    apply_profile(&cfg, name)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(s: &[&str]) -> Vec<String> {
        s.iter().map(|a| a.to_string()).collect()
    }

    #[test]
    fn befehle_werden_erkannt() {
        assert!(matches!(parse(&[]), Ok(None)));
        assert!(matches!(parse(&args(&["/?"])), Ok(Some(Command::Help))));
        assert!(matches!(parse(&args(&["INFO"])), Ok(Some(Command::Info))));
        assert_eq!(parse(&args(&["save", "Mein", "TV"])).ok().flatten(), Some(Command::Save("Mein TV".into())));
        assert_eq!(parse(&args(&["Apply", "TV"])).ok().flatten(), Some(Command::Apply("TV".into())));
        assert_eq!(parse(&args(&["Wohn", "zimmer"])).ok().flatten(), Some(Command::Apply("Wohn zimmer".into())));
        // Profil, das wie ein Befehl heißt, ist über apply erreichbar.
        assert_eq!(parse(&args(&["apply", "list"])).ok().flatten(), Some(Command::Apply("list".into())));
    }

    #[test]
    fn fehlende_namen_sind_aufruffehler() {
        for a in [&["save"][..], &["save", "  "], &["apply"]] {
            match parse(&args(a)) {
                Err(e) => assert_eq!(e.exit_code(), 2, "{a:?}"),
                Ok(_) => panic!("{a:?} müsste ein Aufruffehler sein"),
            }
        }
    }

    #[test]
    fn unbekanntes_profil_ist_aufruffehler_ohne_windows_aufruf() {
        let cfg = Config::default();
        match apply_profile(&cfg, "TV") {
            Err(e) => {
                assert_eq!(e.exit_code(), 2);
                assert!(e.message().contains("„TV“"));
            }
            Ok(_) => panic!("leere Konfiguration darf kein Profil finden"),
        }
    }

    #[test]
    fn unvollstaendige_aufnahme_wird_abgelehnt() {
        use crate::profile::{DisplayMode, MonitorId};
        let good = ProfileDisplay {
            monitor: MonitorId { name: "LG".into(), device_path: "pfad".into(), ..Default::default() },
            adapter_path: String::new(),
            mode: DisplayMode { width: 1920, height: 1080, ..Default::default() },
        };
        assert!(check_capturable(std::slice::from_ref(&good)).is_ok());
        assert!(check_capturable(&[]).is_err());
        let mut no_id = good.clone();
        no_id.monitor.device_path.clear();
        assert!(check_capturable(&[no_id]).is_err());
        let mut no_mode = good.clone();
        no_mode.mode.width = 0;
        assert!(check_capturable(&[no_mode]).is_err());
        let mut no_primary = good.clone();
        no_primary.mode.x = 100;
        assert!(check_capturable(&[no_primary]).is_err());
    }
}
