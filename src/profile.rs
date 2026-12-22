//! Data model of the profiles and the configuration file `displayswitch.json` next to the exe.

use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

pub const CONFIG_FILE_NAME: &str = "displayswitch.json";
/// Longer names do not fit sensibly into the tray menu (also the limit of the input field).
pub const NAME_MAX_CHARS: usize = 100;

/// How a display is recognized. Deliberately without the adapter LUID: it changes on every
/// restart and is determined again when applying.
#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq, Eq)]
pub struct MonitorId {
    pub name: String,
    pub device_path: String,
    pub edid_manufacturer: u16,
    pub edid_product: u16,
    pub connector_instance: u32,
    pub output_technology: u32,
}

/// Content of a target mode (DISPLAYCONFIG_VIDEO_SIGNAL_INFO), so that resolution and
/// refresh rate are restored exactly.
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
    /// Desktop position; the display at (0,0) is the primary display.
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
    /// For information and troubleshooting only; matching uses the display.
    #[serde(default)]
    pub adapter_path: String,
    pub mode: DisplayMode,
}

#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq, Eq)]
pub struct Profile {
    pub name: String,
    /// e.g. "Ctrl+Alt+Shift+1"; empty or missing = no hotkey.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hotkey: Option<String>,
    pub displays: Vec<ProfileDisplay>,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(default)]
pub struct Config {
    /// Ask “Keep?” after switching and revert after this many seconds without an
    /// answer. 0 = off (default).
    pub confirm_revert_seconds: u32,
    /// Look for a new version on GitHub once a day. Nothing is installed without asking.
    pub check_for_updates: bool,
    pub profiles: Vec<Profile>,
}

impl Default for Config {
    fn default() -> Self {
        Config { confirm_revert_seconds: 0, check_for_updates: true, profiles: Vec::new() }
    }
}

impl Config {
    pub fn find(&self, name: &str) -> Option<&Profile> {
        self.profiles.iter().find(|p| p.name.eq_ignore_ascii_case(name.trim()))
    }

    /// Adds the profile or replaces one with the same name. An existing hotkey is kept;
    /// a new profile gets the next free default hotkey.
    /// Returns the index of the profile and whether an existing one was replaced.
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

/// Configuration file next to the exe (portable, no registry).
pub fn default_config_path() -> PathBuf {
    std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(Path::to_path_buf))
        .unwrap_or_else(|| PathBuf::from("."))
        .join(CONFIG_FILE_NAME)
}

/// If the file is missing, the configuration is empty. If it is broken, that is an error –
/// it is then never overwritten, so that manual entries are not lost.
pub fn load(path: &Path) -> Result<Config, String> {
    match std::fs::read_to_string(path) {
        Ok(text) => {
            let text = text.trim_start_matches('\u{feff}');
            if text.trim().is_empty() {
                return Ok(Config::default());
            }
            serde_json::from_str(text)
                .map_err(|e| format!("{} is invalid: {e}", path.display()))
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Config::default()),
        Err(e) => Err(format!("{} cannot be read: {e}", path.display())),
    }
}

/// Writes to a temporary file first and then renames it, so that a crash while writing
/// does not leave half a file behind.
pub fn save(path: &Path, config: &Config) -> Result<(), String> {
    let text = serde_json::to_string_pretty(config).map_err(|e| e.to_string())?;
    let tmp = path.with_extension("json.tmp");
    std::fs::write(&tmp, text)
        .and_then(|_| std::fs::rename(&tmp, path))
        .map_err(|e| format!("{} cannot be written: {e}", path.display()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn profile(name: &str) -> Profile {
        Profile { name: name.into(), hotkey: None, displays: vec![] }
    }

    #[test]
    fn json_round_trip() {
        let mut cfg = Config { confirm_revert_seconds: 15, check_for_updates: false, profiles: vec![] };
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
    fn empty_or_missing_file_gives_an_empty_configuration() {
        let dir = std::env::temp_dir().join(format!("ds-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("missing.json");
        assert_eq!(load(&path).unwrap(), Config::default());
        std::fs::write(&path, "\u{feff}  ").unwrap();
        assert_eq!(load(&path).unwrap(), Config::default());
        // Counter-check: broken JSON is an error, not a silently empty configuration.
        std::fs::write(&path, "{ broken").unwrap();
        assert!(load(&path).is_err());
        // Files from before 0.4.0 do not have `check_for_updates` yet: it is on.
        std::fs::write(&path, r#"{ "confirm_revert_seconds": 5 }"#).unwrap();
        assert_eq!(load(&path).unwrap(), Config { confirm_revert_seconds: 5, ..Default::default() });
        // Save and load again.
        let cfg = Config { profiles: vec![profile("A")], ..Default::default() };
        save(&path, &cfg).unwrap();
        assert_eq!(load(&path).unwrap(), cfg);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn upsert_assigns_free_hotkeys_and_keeps_existing_ones() {
        let mut cfg = Config::default();
        assert_eq!(cfg.upsert(profile("Monitor")), (0, false));
        assert_eq!(cfg.upsert(profile(" TV ")), (1, false));
        assert_eq!(cfg.profiles[1].name, "TV");
        assert_eq!(cfg.profiles[0].hotkey.as_deref(), Some("Ctrl+Alt+Shift+1"));
        assert_eq!(cfg.profiles[1].hotkey.as_deref(), Some("Ctrl+Alt+Shift+2"));

        // A hotkey changed by the user is kept when saving again,
        // and the name keeps its original spelling.
        cfg.profiles[1].hotkey = Some("Ctrl+Alt+F9".into());
        let mut new = profile("tv");
        new.displays.push(ProfileDisplay::default());
        assert_eq!(cfg.upsert(new), (1, true));
        assert_eq!(cfg.profiles.len(), 2);
        assert_eq!(cfg.profiles[1].name, "TV");
        assert_eq!(cfg.profiles[1].hotkey.as_deref(), Some("Ctrl+Alt+F9"));
        assert_eq!(cfg.profiles[1].displays.len(), 1);

        // The same hotkey in a different notation counts as taken (counter-check for normalize).
        cfg.profiles[0].hotkey = Some("ctrl + alt + shift + 1".into());
        cfg.upsert(profile("Four"));
        assert_eq!(cfg.profiles[2].hotkey.as_deref(), Some("Ctrl+Alt+Shift+2"));
        cfg.profiles.pop();
        cfg.profiles[0].hotkey = Some("Ctrl+Alt+Shift+1".into());

        // The free hotkey 2 is assigned again.
        cfg.upsert(profile("Both"));
        assert_eq!(cfg.profiles[2].hotkey.as_deref(), Some("Ctrl+Alt+Shift+2"));
        assert_eq!(cfg.find(" both ").map(|p| p.name.as_str()), Some("Both"));
    }
}
