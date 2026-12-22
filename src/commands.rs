//! Commands shared by the command line and the tray. All texts for the user are created here.

use crate::apply::{self, Outcome};
use crate::ccd::{self, RawConfig};
use crate::profile::{self, Config, Profile, ProfileDisplay};
use std::path::Path;

pub const USAGE: &str = "\
DisplaySwitch – switch between display profiles

  displayswitch-cli <profile>       apply a profile (same as: apply <profile>)
  displayswitch-cli save <name>     save the current display configuration as a profile
  displayswitch-cli list            show the saved profiles
  displayswitch-cli info            show the detected displays (for troubleshooting)

  displayswitch.exe                 start the tray icon
  displayswitch.exe <profile>       apply a profile silently (for shortcuts)

Exit code: 0 = success, 1 = error, 2 = invalid usage or unknown profile.";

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

/// Evaluates the command line (without the program name) – the only place that does so, both
/// executables use it. `Ok(None)` = no arguments.
/// Profiles called “info”, “list” etc. can only be reached with “apply <name>”.
pub fn parse(args: &[String]) -> Result<Option<Command>, CmdError> {
    let Some(first) = args.first() else { return Ok(None) };
    let rest = args[1..].join(" ").trim().to_string();
    Ok(Some(match first.to_ascii_lowercase().as_str() {
        "help" | "hilfe" | "-h" | "--help" | "/?" => Command::Help,
        "info" => Command::Info,
        "list" => Command::List,
        "save" if rest.is_empty() => return Err(CmdError::Usage("Please specify a profile name: save <name>".into())),
        "save" => Command::Save(rest),
        "apply" if rest.is_empty() => return Err(CmdError::Usage("Please specify a profile: apply <profile>".into())),
        "apply" => Command::Apply(rest),
        _ => Command::Apply(args.join(" ").trim().to_string()),
    }))
}

/// Runs a command that only returns text (Apply also returns the previous
/// configuration, see `apply_by_name`).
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
    let name = if d.monitor.name.is_empty() { "Unnamed" } else { &d.monitor.name };
    format!(
        "{name} ({}) – {}×{} @ {:.0} Hz{}",
        ccd::output_technology_name(d.monitor.output_technology),
        d.mode.width,
        d.mode.height,
        d.mode.refresh_hz(),
        if d.mode.is_primary() { ", primary display" } else { "" }
    )
}

fn info(config_path: &Path) -> Result<String, CmdError> {
    let all = ccd::query(ccd::QDC_ALL_PATHS).map_err(failed)?;
    let active = apply::current_displays().map_err(failed)?;
    let targets = apply::available_targets(&all);
    let mut out = String::from("Connected displays:\n");
    if targets.is_empty() {
        out.push_str("  (none found)\n");
    }
    for t in &targets {
        let state = active
            .iter()
            .find(|a| a.monitor.device_path.eq_ignore_ascii_case(&t.monitor.device_path))
            .map(|a| format!("active, {}", monitor_label(a)))
            .unwrap_or_else(|| "off".into());
        out.push_str(&format!(
            "  • {} [{}]\n      Status:    {state}\n      EDID:      {:04X}/{:04X}, connector {}\n      Device:    {}\n      Adapter:   {}\n",
            if t.monitor.name.is_empty() { "Unnamed" } else { &t.monitor.name },
            ccd::output_technology_name(t.monitor.output_technology),
            t.monitor.edid_manufacturer,
            t.monitor.edid_product,
            t.monitor.connector_instance,
            t.monitor.device_path,
            t.adapter_path,
        ));
    }
    out.push_str(&format!("\nConfiguration file: {}", config_path.display()));
    Ok(out)
}

fn list(config_path: &Path) -> Result<String, CmdError> {
    let cfg = profile::load(config_path).map_err(failed)?;
    if cfg.profiles.is_empty() {
        return Ok(format!(
            "No profiles yet in {}.\nSet up your displays as you like and save them with “save <name>”.",
            config_path.display()
        ));
    }
    let current = apply::current_displays().unwrap_or_default();
    let mut out = String::new();
    for p in &cfg.profiles {
        let mark = if apply::profile_matches(p, &current) { "  (active)" } else { "" };
        let hotkey = p.hotkey.as_deref().map(|h| format!("  [{h}]")).unwrap_or_default();
        out.push_str(&format!("{}{hotkey}{mark}\n", p.name));
        for d in &p.displays {
            out.push_str(&format!("    {}\n", monitor_label(d)));
        }
    }
    Ok(out.trim_end().to_string())
}

/// Saves the current configuration as `name`; returns the message for the user.
pub fn save_current(config_path: &Path, name: &str) -> Result<String, String> {
    let name = name.trim();
    if name.is_empty() {
        return Err("The profile name must not be empty.".into());
    }
    let mut cfg = profile::load(config_path)?;
    let displays = apply::current_displays()?;
    check_capturable(&displays)?;
    let (index, replaced) = cfg.upsert(Profile { name: name.to_string(), hotkey: None, displays });
    profile::save(config_path, &cfg)?;
    let p = &cfg.profiles[index];
    let mut out = format!(
        "Profile “{}” {}{}:\n",
        p.name,
        if replaced { "updated" } else { "saved" },
        p.hotkey.as_deref().map(|h| format!(" (hotkey {h})")).unwrap_or_default()
    );
    for d in &p.displays {
        out.push_str(&format!("    {}\n", monitor_label(d)));
    }
    Ok(out.trim_end().to_string())
}

/// Rejects captures that could not be applied again later: a display without any identifier
/// (Windows could not name it) or without a resolution (its mode was missing).
pub fn check_capturable(displays: &[ProfileDisplay]) -> Result<(), String> {
    if displays.is_empty() {
        return Err("Windows reports no active display.".into());
    }
    for d in displays {
        let m = &d.monitor;
        if m.device_path.is_empty() && m.edid_manufacturer == 0 && m.edid_product == 0 {
            return Err("An active display could not be identified – profile not saved.".into());
        }
        if d.mode.width == 0 || d.mode.height == 0 {
            return Err(format!(
                "Windows reports no resolution for “{}” – profile not saved. Please wait a moment and try again.",
                m.name
            ));
        }
    }
    if displays.iter().filter(|d| d.mode.is_primary()).count() == 0 {
        return Err("No primary display detected – profile not saved.".into());
    }
    Ok(())
}

/// Applies a profile. Returns the message and the previous configuration (for “revert”),
/// which is missing for “already active”.
pub fn apply_profile(cfg: &Config, name: &str) -> Result<(String, Option<RawConfig>), CmdError> {
    let Some(p) = cfg.find(name) else {
        let names: Vec<&str> = cfg.profiles.iter().map(|p| p.name.as_str()).collect();
        let known = if names.is_empty() { "none – create one with “save <name>” first".to_string() } else { names.join(", ") };
        return Err(CmdError::Usage(format!("There is no profile “{name}”. Available: {known}")));
    };
    let (outcome, previous) = apply::apply(p).map_err(failed)?;
    Ok(match outcome {
        Outcome::AlreadyActive => (format!("“{}” is already active.", p.name), None),
        Outcome::Applied => (format!("Switched to “{}”.", p.name), Some(previous)),
        Outcome::AppliedWithWindowsTiming => (
            format!(
                "Switched to “{}”. The saved refresh rate did not fit, so Windows chose one – you may want to save the profile again.",
                p.name
            ),
            Some(previous),
        ),
        Outcome::AppliedWithWindowsModes => (
            format!(
                "Switched to “{}”, but the saved resolution did not fit: Windows chose resolution and arrangement, and the primary display may differ. Please save the profile again.",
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
    fn commands_are_recognized() {
        assert!(matches!(parse(&[]), Ok(None)));
        assert!(matches!(parse(&args(&["/?"])), Ok(Some(Command::Help))));
        assert!(matches!(parse(&args(&["INFO"])), Ok(Some(Command::Info))));
        assert_eq!(parse(&args(&["save", "My", "TV"])).ok().flatten(), Some(Command::Save("My TV".into())));
        assert_eq!(parse(&args(&["Apply", "TV"])).ok().flatten(), Some(Command::Apply("TV".into())));
        assert_eq!(parse(&args(&["Living", "room"])).ok().flatten(), Some(Command::Apply("Living room".into())));
        // A profile named like a command can be reached with apply.
        assert_eq!(parse(&args(&["apply", "list"])).ok().flatten(), Some(Command::Apply("list".into())));
    }

    #[test]
    fn missing_names_are_usage_errors() {
        for a in [&["save"][..], &["save", "  "], &["apply"]] {
            match parse(&args(a)) {
                Err(e) => assert_eq!(e.exit_code(), 2, "{a:?}"),
                Ok(_) => panic!("{a:?} should be a usage error"),
            }
        }
    }

    #[test]
    fn unknown_profile_is_a_usage_error_without_calling_windows() {
        let cfg = Config::default();
        match apply_profile(&cfg, "TV") {
            Err(e) => {
                assert_eq!(e.exit_code(), 2);
                assert!(e.message().contains("“TV”"));
            }
            Ok(_) => panic!("an empty configuration must not find a profile"),
        }
    }

    #[test]
    fn incomplete_capture_is_rejected() {
        use crate::profile::{DisplayMode, MonitorId};
        let good = ProfileDisplay {
            monitor: MonitorId { name: "LG".into(), device_path: "path".into(), ..Default::default() },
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
