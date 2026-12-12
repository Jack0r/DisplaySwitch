//! Datenmodell der Profile und die Konfigurationsdatei `displayswitch.json` neben der Exe.

use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

pub const CONFIG_FILE_NAME: &str = "displayswitch.json";
/// Längere Namen passen nicht sinnvoll ins Tray-Menü (auch Grenze des Eingabefelds).
pub const NAME_MAX_CHARS: usize = 100;

/// Woran ein Bildschirm wiedererkannt wird. Bewusst ohne Adapter-LUID: die ändert sich bei
/// jedem Neustart und wird beim Anwenden neu ermittelt.
#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq, Eq)]
pub struct MonitorId {
    pub name: String,
    pub device_path: String,
    pub edid_manufacturer: u16,
    pub edid_product: u16,
    pub connector_instance: u32,
    pub output_technology: u32,
}

/// Inhalt eines Ziel-Modus (DISPLAYCONFIG_VIDEO_SIGNAL_INFO), damit Auflösung und
/// Bildwiederholrate exakt wiederhergestellt werden.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Signal {
    pub pixel_rate: u64,
    pub h_sync_num: u32,
    pub h_sync_den: u32,
    pub v_sync_num: u32,
    pub v_sync_den: u32,
    pub active_width: u32,
    pub active_height: u32,
    pub total_width: u32,
    pub total_height: u32,
    pub video_standard: u32,
    pub scan_line_ordering: u32,
}

#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq, Eq)]
pub struct DisplayMode {
    pub source_id: u32,
    /// Desktop-Position; der Bildschirm bei (0,0) ist der Hauptbildschirm.
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub height: u32,
    pub pixel_format: u32,
    pub rotation: u32,
    pub scaling: u32,
    pub refresh_num: u32,
    pub refresh_den: u32,
    pub scan_line_ordering: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub signal: Option<Signal>,
}

impl DisplayMode {
    pub fn is_primary(&self) -> bool {
        self.x == 0 && self.y == 0
    }

    pub fn refresh_hz(&self) -> f64 {
        if self.refresh_den == 0 { 0.0 } else { self.refresh_num as f64 / self.refresh_den as f64 }
    }
}

#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq, Eq)]
pub struct ProfileDisplay {
    pub monitor: MonitorId,
    /// Nur zur Information und Fehlersuche; zugeordnet wird über den Bildschirm.
    #[serde(default)]
    pub adapter_path: String,
    pub mode: DisplayMode,
}

#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq, Eq)]
pub struct Profile {
    pub name: String,
    /// z. B. "Ctrl+Alt+Shift+1"; leer oder fehlend = kein Tastenkürzel.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hotkey: Option<String>,
    pub displays: Vec<ProfileDisplay>,
}

#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq, Eq)]
pub struct Config {
    /// Nach dem Umschalten „Behalten?“ fragen und ohne Antwort nach so vielen Sekunden
    /// zurückschalten. 0 = aus (Standard).
    #[serde(default)]
    pub confirm_revert_seconds: u32,
    #[serde(default)]
    pub profiles: Vec<Profile>,
}

impl Config {
    pub fn find(&self, name: &str) -> Option<&Profile> {
        self.profiles.iter().find(|p| p.name.eq_ignore_ascii_case(name.trim()))
    }

    fn index_of(&self, name: &str) -> Result<usize, String> {
        self.profiles
            .iter()
            .position(|p| p.name.eq_ignore_ascii_case(name.trim()))
            .ok_or_else(|| format!("Profil „{}“ gibt es nicht (mehr).", name.trim()))
    }

    /// Benennt ein Profil um und gibt den neuen Namen (ohne Leerzeichen am Rand) zurück.
    /// Nur die Groß-/Kleinschreibung des eigenen Namens zu ändern ist erlaubt.
    pub fn rename(&mut self, old: &str, new: &str) -> Result<String, String> {
        let i = self.index_of(old)?;
        let new = new.trim();
        if new.is_empty() {
            return Err("Der Name darf nicht leer sein.".into());
        }
        if new.chars().count() > NAME_MAX_CHARS {
            return Err(format!("Der Name ist zu lang (höchstens {NAME_MAX_CHARS} Zeichen)."));
        }
        if let Some(other) = self.profiles.iter().enumerate().find(|(j, p)| *j != i && p.name.eq_ignore_ascii_case(new)) {
            return Err(format!("Es gibt schon ein Profil „{}“.", other.1.name));
        }
        self.profiles[i].name = new.to_string();
        Ok(new.to_string())
    }

    /// Entfernt ein Profil und gibt es zurück.
    pub fn remove(&mut self, name: &str) -> Result<Profile, String> {
        let i = self.index_of(name)?;
        Ok(self.profiles.remove(i))
    }

    /// Setzt das Tastenkürzel eines Profils; `None` oder leer entfernt es. Abgelehnt werden
    /// ungültige und bereits von einem anderen Profil belegte Kürzel.
    pub fn set_hotkey(&mut self, name: &str, hotkey: Option<&str>) -> Result<(), String> {
        let i = self.index_of(name)?;
        let hotkey = hotkey.map(str::trim).filter(|h| !h.is_empty());
        if let Some(hk) = hotkey {
            crate::hotkeys::parse(hk)?;
            let norm = crate::hotkeys::normalize(hk);
            let taken = self.profiles.iter().enumerate().find(|(j, p)| {
                *j != i && p.hotkey.as_deref().is_some_and(|h| crate::hotkeys::normalize(h) == norm)
            });
            if let Some((_, other)) = taken {
                return Err(format!("{hk} gehört schon zu „{}“.", other.name));
            }
        }
        self.profiles[i].hotkey = hotkey.map(str::to_string);
        Ok(())
    }

    /// Legt das Profil an oder ersetzt ein gleichnamiges. Ein vorhandenes Tastenkürzel bleibt
    /// erhalten; ein neues Profil bekommt das nächste freie Standardkürzel.
    /// Gibt den Index des Profils zurück und ob ein bestehendes ersetzt wurde.
    pub fn upsert(&mut self, mut profile: Profile) -> (usize, bool) {
        profile.name = profile.name.trim().to_string();
        if let Some(i) = self.profiles.iter().position(|p| p.name.eq_ignore_ascii_case(&profile.name)) {
            let existing = &mut self.profiles[i];
            profile.name = existing.name.clone();
            profile.hotkey = existing.hotkey.clone();
            *existing = profile;
            return (i, true);
        }
        let used: Vec<String> = self
            .profiles
            .iter()
            .filter_map(|p| p.hotkey.as_deref())
            .map(crate::hotkeys::normalize)
            .collect();
        profile.hotkey = (1..=9)
            .map(crate::hotkeys::default_hotkey)
            .find(|h| !used.contains(&crate::hotkeys::normalize(h)));
        self.profiles.push(profile);
        (self.profiles.len() - 1, false)
    }
}

/// Konfigurationsdatei neben der Exe (portabel, keine Registry).
pub fn default_config_path() -> PathBuf {
    std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(Path::to_path_buf))
        .unwrap_or_else(|| PathBuf::from("."))
        .join(CONFIG_FILE_NAME)
}

/// Fehlt die Datei, gibt es eine leere Konfiguration. Ist sie kaputt, ist das ein Fehler –
/// sie wird dann nie überschrieben, damit von Hand Eingetragenes nicht verloren geht.
pub fn load(path: &Path) -> Result<Config, String> {
    match std::fs::read_to_string(path) {
        Ok(text) => {
            let text = text.trim_start_matches('\u{feff}');
            if text.trim().is_empty() {
                return Ok(Config::default());
            }
            serde_json::from_str(text)
                .map_err(|e| format!("{} ist fehlerhaft: {e}", path.display()))
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Config::default()),
        Err(e) => Err(format!("{} kann nicht gelesen werden: {e}", path.display())),
    }
}

/// Schreibt erst in eine temporäre Datei und benennt dann um, damit ein Absturz beim
/// Schreiben keine halbe Datei hinterlässt.
pub fn save(path: &Path, config: &Config) -> Result<(), String> {
    let text = serde_json::to_string_pretty(config).map_err(|e| e.to_string())?;
    let tmp = path.with_extension("json.tmp");
    std::fs::write(&tmp, text)
        .and_then(|_| std::fs::rename(&tmp, path))
        .map_err(|e| format!("{} kann nicht geschrieben werden: {e}", path.display()))
}

/// Lädt die Datei, ändert sie mit `f` und speichert sie. Ist sie fehlerhaft oder schlägt `f`
/// fehl, wird nichts geschrieben.
pub fn update<T>(path: &Path, f: impl FnOnce(&mut Config) -> Result<T, String>) -> Result<T, String> {
    let mut config = load(path)?;
    let result = f(&mut config)?;
    save(path, &config)?;
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn profile(name: &str) -> Profile {
        Profile { name: name.into(), hotkey: None, displays: vec![] }
    }

    #[test]
    fn json_hin_und_zurueck() {
        let mut cfg = Config { confirm_revert_seconds: 15, profiles: vec![] };
        let mut p = profile("TV");
        p.displays.push(ProfileDisplay {
            monitor: MonitorId {
                name: "LG TV".into(),
                device_path: r"\\?\DISPLAY#GSM1234#5&abc&0&UID4352#{guid}".into(),
                edid_manufacturer: 0x6d1e,
                edid_product: 0x1234,
                connector_instance: 1,
                output_technology: 5,
            },
            adapter_path: r"\\?\PCI#VEN_10DE".into(),
            mode: DisplayMode {
                source_id: 1,
                width: 3840,
                height: 2160,
                refresh_num: 60000,
                refresh_den: 1001,
                signal: Some(Signal { pixel_rate: 594_000_000, ..Default::default() }),
                ..Default::default()
            },
        });
        cfg.upsert(p);
        let text = serde_json::to_string_pretty(&cfg).unwrap();
        let back: Config = serde_json::from_str(&text).unwrap();
        assert_eq!(back, cfg);
    }

    #[test]
    fn leere_oder_fehlende_datei_ergibt_leere_konfiguration() {
        let dir = std::env::temp_dir().join(format!("ds-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("fehlt.json");
        assert_eq!(load(&path).unwrap(), Config::default());
        std::fs::write(&path, "\u{feff}  ").unwrap();
        assert_eq!(load(&path).unwrap(), Config::default());
        // Gegenprobe: kaputtes JSON ist ein Fehler, keine stille leere Konfiguration.
        std::fs::write(&path, "{ kaputt").unwrap();
        assert!(load(&path).is_err());
        // Speichern und wieder laden.
        let cfg = Config { confirm_revert_seconds: 0, profiles: vec![profile("A")] };
        save(&path, &cfg).unwrap();
        assert_eq!(load(&path).unwrap(), cfg);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn update_schreibt_nur_bei_erfolg() {
        let dir = std::env::temp_dir().join(format!("ds-test-update-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("cfg.json");
        save(&path, &Config { confirm_revert_seconds: 0, profiles: vec![profile("A")] }).unwrap();
        assert_eq!(update(&path, |c| c.rename("a", "B")), Ok("B".to_string()));
        assert_eq!(load(&path).unwrap().profiles[0].name, "B");
        // Fehlgeschlagene Änderung lässt die Datei unverändert.
        assert!(update(&path, |c| c.remove("Fehlt")).is_err());
        assert_eq!(load(&path).unwrap().profiles.len(), 1);
        // Kaputte Datei wird nie überschrieben.
        std::fs::write(&path, "{ kaputt").unwrap();
        assert!(update(&path, |c| c.remove("B")).is_err());
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "{ kaputt");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn umbenennen() {
        let mut cfg = Config { confirm_revert_seconds: 0, profiles: vec![profile("Monitor"), profile("TV")] };
        assert_eq!(cfg.rename(" tv ", "  Fernseher "), Ok("Fernseher".to_string()));
        assert_eq!(cfg.profiles[1].name, "Fernseher");
        // Nur Groß-/Kleinschreibung ändern geht.
        assert_eq!(cfg.rename("monitor", "MONITOR"), Ok("MONITOR".to_string()));
        // Gegenproben: belegter Name, leer, zu lang, unbekanntes Profil.
        assert!(cfg.rename("Fernseher", "monitor").is_err());
        assert!(cfg.rename("Fernseher", "   ").is_err());
        assert!(cfg.rename("Fernseher", &"x".repeat(NAME_MAX_CHARS + 1)).is_err());
        assert!(cfg.rename("Gibtsnicht", "Neu").is_err());
        assert_eq!(cfg.profiles[1].name, "Fernseher");
    }

    #[test]
    fn loeschen() {
        let mut cfg = Config { confirm_revert_seconds: 0, profiles: vec![profile("A"), profile("B"), profile("C")] };
        assert_eq!(cfg.remove("b").map(|p| p.name), Ok("B".to_string()));
        assert_eq!(cfg.profiles.iter().map(|p| p.name.as_str()).collect::<Vec<_>>(), ["A", "C"]);
        assert!(cfg.remove("B").is_err());
        assert_eq!(cfg.profiles.len(), 2);
    }

    #[test]
    fn kuerzel_setzen_und_entfernen() {
        let mut cfg = Config::default();
        cfg.upsert(profile("A"));
        cfg.upsert(profile("B"));
        assert_eq!(cfg.set_hotkey("a", Some(" Ctrl+Alt+F9 ")), Ok(()));
        assert_eq!(cfg.profiles[0].hotkey.as_deref(), Some("Ctrl+Alt+F9"));
        // Belegt (andere Schreibweise), ungültig: abgelehnt, altes Kürzel bleibt.
        assert!(cfg.set_hotkey("B", Some("strg+alt+f9")).is_err());
        assert!(cfg.set_hotkey("B", Some("Q")).is_err());
        assert_eq!(cfg.profiles[1].hotkey.as_deref(), Some("Ctrl+Alt+Shift+2"));
        // Das eigene Kürzel erneut setzen ist kein Konflikt.
        assert_eq!(cfg.set_hotkey("A", Some("Ctrl+Alt+F9")), Ok(()));
        // Entfernen: None oder leer.
        assert_eq!(cfg.set_hotkey("A", None), Ok(()));
        assert_eq!(cfg.profiles[0].hotkey, None);
        assert_eq!(cfg.set_hotkey("B", Some("  ")), Ok(()));
        assert_eq!(cfg.profiles[1].hotkey, None);
        assert!(cfg.set_hotkey("C", None).is_err());
    }

    #[test]
    fn upsert_vergibt_freie_kuerzel_und_behaelt_vorhandene() {
        let mut cfg = Config::default();
        assert_eq!(cfg.upsert(profile("Monitor")), (0, false));
        assert_eq!(cfg.upsert(profile(" TV ")), (1, false));
        assert_eq!(cfg.profiles[1].name, "TV");
        assert_eq!(cfg.profiles[0].hotkey.as_deref(), Some("Ctrl+Alt+Shift+1"));
        assert_eq!(cfg.profiles[1].hotkey.as_deref(), Some("Ctrl+Alt+Shift+2"));

        // Vom Nutzer geändertes Kürzel bleibt beim erneuten Speichern erhalten,
        // der Name behält seine ursprüngliche Schreibweise.
        cfg.profiles[1].hotkey = Some("Ctrl+Alt+F9".into());
        let mut neu = profile("tv");
        neu.displays.push(ProfileDisplay::default());
        assert_eq!(cfg.upsert(neu), (1, true));
        assert_eq!(cfg.profiles.len(), 2);
        assert_eq!(cfg.profiles[1].name, "TV");
        assert_eq!(cfg.profiles[1].hotkey.as_deref(), Some("Ctrl+Alt+F9"));
        assert_eq!(cfg.profiles[1].displays.len(), 1);

        // Gleiches Kürzel in anderer Schreibweise gilt als belegt (Gegenprobe zu normalize).
        cfg.profiles[0].hotkey = Some("ctrl + alt + shift + 1".into());
        cfg.upsert(profile("Vier"));
        assert_eq!(cfg.profiles[2].hotkey.as_deref(), Some("Ctrl+Alt+Shift+2"));
        cfg.profiles.pop();
        cfg.profiles[0].hotkey = Some("Ctrl+Alt+Shift+1".into());

        // Das freie Kürzel 2 wird wieder vergeben.
        cfg.upsert(profile("Beide"));
        assert_eq!(cfg.profiles[2].hotkey.as_deref(), Some("Ctrl+Alt+Shift+2"));
        assert_eq!(cfg.find(" beide ").map(|p| p.name.as_str()), Some("Beide"));
    }
}
