//! Profile ↔ current hardware: recognize displays, build a configuration and apply it.
//!
//! The matching logic (`assign`, `build`, `profile_matches`, the fallbacks) is pure and testable
//! without Windows; `capture`, `available_targets`, `apply` and `revert` talk to Windows.

use crate::ccd::{self, Luid, ModeInfo, PathInfo, PathSourceInfo, PathTargetInfo, RawConfig, Rational, SourceMode, VideoSignalInfo};
use crate::edit::ModeOption;
use crate::profile::{DisplayMode, MonitorId, Profile, ProfileDisplay, Signal};
use std::fmt;
use windows_sys::Win32::Graphics::Gdi::{DEVMODEW, EnumDisplaySettingsExW};

/// A display Windows could drive right now (connected and detected).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Target {
    pub monitor: MonitorId,
    pub adapter_id: Luid,
    pub adapter_path: String,
    pub target_id: u32,
    /// Sources (outputs of the graphics card) that can drive this target.
    /// Empty = unknown; the saved source is then used unchecked.
    pub sources: Vec<u32>,
}

#[derive(Debug, PartialEq, Eq)]
pub enum BuildError {
    EmptyProfile(String),
    Missing(String),
    Ambiguous(String),
    NoSource(String),
}

impl fmt::Display for BuildError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            BuildError::EmptyProfile(p) => write!(f, "Profile “{p}” contains no display."),
            BuildError::Missing(m) => {
                write!(f, "Display “{m}” not found – is it connected and switched on?")
            }
            BuildError::Ambiguous(m) => write!(
                f,
                "Display “{m}” is ambiguous (several identical devices). Please save the profile again."
            ),
            BuildError::NoSource(m) => {
                write!(f, "No free graphics card output left for display “{m}”.")
            }
        }
    }
}

fn display_name(m: &MonitorId) -> String {
    if m.name.is_empty() { "Unnamed display".into() } else { m.name.clone() }
}

fn has_edid(m: &MonitorId) -> bool {
    m.edid_manufacturer != 0 || m.edid_product != 0
}

fn same_edid(a: &MonitorId, b: &MonitorId) -> bool {
    has_edid(a) && a.edid_manufacturer == b.edid_manufacturer && a.edid_product == b.edid_product
}

/// Assigns a candidate to each wanted display (result: one index per entry).
/// Three passes over *all* entries, so that an early entry with a loose match does not take
/// away the display that would have been an exact match for a later one:
/// 1. same device path,
/// 2. same EDID + same connector, if unique,
/// 3. same EDID alone, if unique – with identical displays it is better to stop
///    than to guess.
pub fn assign(wants: &[&MonitorId], candidates: &[&MonitorId]) -> Result<Vec<usize>, BuildError> {
    let mut result: Vec<Option<usize>> = vec![None; wants.len()];
    let mut used = vec![false; candidates.len()];

    for (w, want) in wants.iter().enumerate() {
        if want.device_path.is_empty() {
            continue;
        }
        if let Some(c) = (0..candidates.len())
            .find(|&c| !used[c] && candidates[c].device_path.eq_ignore_ascii_case(&want.device_path))
        {
            result[w] = Some(c);
            used[c] = true;
        }
    }

    for strict in [true, false] {
        for (w, want) in wants.iter().enumerate() {
            if result[w].is_some() || !has_edid(want) {
                continue;
            }
            let hits: Vec<usize> = (0..candidates.len())
                .filter(|&c| {
                    let cand = candidates[c];
                    !used[c]
                        && same_edid(want, cand)
                        && (!strict
                            || (cand.connector_instance == want.connector_instance
                                && cand.output_technology == want.output_technology))
                })
                .collect();
            match hits.len() {
                1 => {
                    result[w] = Some(hits[0]);
                    used[hits[0]] = true;
                }
                0 => {}
                _ if !strict => return Err(BuildError::Ambiguous(display_name(want))),
                _ => {} // try again in the looser pass
            }
        }
    }

    result
        .iter()
        .zip(wants)
        .map(|(r, w)| r.ok_or_else(|| BuildError::Missing(display_name(w))))
        .collect()
}

fn to_video_signal(s: &Signal) -> VideoSignalInfo {
    VideoSignalInfo {
        pixel_rate: s.pixel_rate,
        h_sync_freq: Rational { num: s.h_sync_num, den: s.h_sync_den },
        v_sync_freq: Rational { num: s.v_sync_num, den: s.v_sync_den },
        active_cx: s.active_width,
        active_cy: s.active_height,
        total_cx: s.total_width,
        total_cy: s.total_height,
        video_standard: s.video_standard,
        scan_line_ordering: s.scan_line_ordering,
    }
}

fn from_video_signal(v: &VideoSignalInfo) -> Signal {
    Signal {
        pixel_rate: v.pixel_rate,
        h_sync_num: v.h_sync_freq.num,
        h_sync_den: v.h_sync_freq.den,
        v_sync_num: v.v_sync_freq.num,
        v_sync_den: v.v_sync_freq.den,
        active_width: v.active_cx,
        active_height: v.active_cy,
        total_width: v.total_cx,
        total_height: v.total_cy,
        video_standard: v.video_standard,
        scan_line_ordering: v.scan_line_ordering,
    }
}

/// Builds a configuration for SetDisplayConfig from a profile and the currently available displays.
/// The adapter LUID comes from the display found now and is used everywhere: in the source and
/// target of every path and in every mode. Displays that are not listed stay out of the
/// configuration and are therefore switched off.
pub fn build(profile: &Profile, targets: &[Target]) -> Result<RawConfig, BuildError> {
    if profile.displays.is_empty() {
        return Err(BuildError::EmptyProfile(profile.name.clone()));
    }
    let wants: Vec<&MonitorId> = profile.displays.iter().map(|d| &d.monitor).collect();
    let candidates: Vec<&MonitorId> = targets.iter().map(|t| &t.monitor).collect();
    let assigned = assign(&wants, &candidates)?;

    let mut out = RawConfig::default();
    // Saved source (old adapter, old source number, new adapter) → assigned source.
    // An intended clone stays a clone, but two entries that happened to have the same number on
    // different adapters are not merged by accident.
    let mut source_map: Vec<((&str, u32, Luid), u32)> = Vec::new();
    let mut taken: Vec<(Luid, u32)> = Vec::new();
    // With clones (two targets, one source) each source mode may appear only once.
    let mut source_modes: Vec<((Luid, u32), u32)> = Vec::new();

    for (d, &ti) in profile.displays.iter().zip(&assigned) {
        let t = &targets[ti];
        let luid = t.adapter_id;
        let m = &d.mode;
        let valid = |s: u32| t.sources.is_empty() || t.sources.contains(&s);

        let key = (d.adapter_path.as_str(), m.source_id, luid);
        let source = match source_map.iter().find(|(k, s)| *k == key && valid(*s)) {
            Some((_, s)) => *s,
            None => {
                let free = |s: u32| !taken.contains(&(luid, s));
                let pick = if valid(m.source_id) && free(m.source_id) {
                    m.source_id
                } else {
                    *t.sources
                        .iter()
                        .find(|&&s| free(s))
                        .ok_or_else(|| BuildError::NoSource(display_name(&d.monitor)))?
                };
                taken.push((luid, pick));
                source_map.push((key, pick));
                pick
            }
        };

        let source_idx = match source_modes.iter().find(|(k, _)| *k == (luid, source)) {
            Some((_, i)) => *i,
            None => {
                let i = out.modes.len() as u32;
                out.modes.push(ModeInfo::source(
                    source,
                    luid,
                    SourceMode { width: m.width, height: m.height, pixel_format: m.pixel_format, x: m.x, y: m.y },
                ));
                source_modes.push(((luid, source), i));
                i
            }
        };
        let target_idx = match &m.signal {
            Some(s) => {
                out.modes.push(ModeInfo::target(t.target_id, luid, to_video_signal(s)));
                out.modes.len() as u32 - 1
            }
            None => ccd::MODE_IDX_INVALID,
        };
        out.paths.push(PathInfo {
            source: PathSourceInfo { adapter_id: luid, id: source, mode_info_idx: source_idx, status_flags: 0 },
            target: PathTargetInfo {
                adapter_id: luid,
                id: t.target_id,
                mode_info_idx: target_idx,
                output_technology: t.monitor.output_technology,
                rotation: m.rotation,
                scaling: m.scaling,
                refresh_rate: Rational { num: m.refresh_num, den: m.refresh_den },
                scan_line_ordering: m.scan_line_ordering,
                target_available: 1,
                status_flags: 0,
            },
            flags: ccd::PATH_ACTIVE,
        });
    }
    Ok(out)
}

/// Fallback 1: drop the target modes (signal timing), keep the source modes.
/// Resolution and arrangement – and with them the primary display – are preserved; Windows only
/// chooses the timing and refresh rate itself.
pub fn without_target_modes(cfg: &RawConfig) -> RawConfig {
    let mut new_index = vec![ccd::MODE_IDX_INVALID; cfg.modes.len()];
    let mut modes = Vec::new();
    for (i, m) in cfg.modes.iter().enumerate() {
        if m.info_type == ccd::MODE_SOURCE {
            new_index[i] = modes.len() as u32;
            modes.push(*m);
        }
    }
    let mut paths = cfg.paths.clone();
    for p in &mut paths {
        p.source.mode_info_idx =
            new_index.get(p.source.mode_info_idx as usize).copied().unwrap_or(ccd::MODE_IDX_INVALID);
        p.target.mode_info_idx = ccd::MODE_IDX_INVALID;
        p.target.refresh_rate = Rational::default();
    }
    RawConfig { paths, modes }
}

/// Fallback 2: no modes at all. Windows chooses resolution and arrangement itself; which display
/// becomes the primary one is then not guaranteed.
pub fn without_modes(cfg: &RawConfig) -> RawConfig {
    let mut paths = cfg.paths.clone();
    for p in &mut paths {
        p.source.mode_info_idx = ccd::MODE_IDX_INVALID;
        p.target.mode_info_idx = ccd::MODE_IDX_INVALID;
        p.target.refresh_rate = Rational::default();
    }
    RawConfig { paths, modes: Vec::new() }
}

/// Tolerance when comparing refresh rates: 59.94 and 60 Hz count as equal,
/// 60 and 120 Hz do not.
const REFRESH_TOLERANCE_HZ: f64 = 0.5;
/// Without saved timing (rate chosen in the dialog) the profile only knows whole Hz, as listed by
/// Windows: “143” can be 143.98 Hz.
const REFRESH_TOLERANCE_CHOSEN_HZ: f64 = 0.999;

/// Is the profile active right now? Same displays, positions, resolutions and Hz.
pub fn profile_matches(profile: &Profile, current: &[ProfileDisplay]) -> bool {
    if profile.displays.is_empty() || profile.displays.len() != current.len() {
        return false;
    }
    let wants: Vec<&MonitorId> = profile.displays.iter().map(|d| &d.monitor).collect();
    let candidates: Vec<&MonitorId> = current.iter().map(|c| &c.monitor).collect();
    let Ok(assigned) = assign(&wants, &candidates) else { return false };
    profile.displays.iter().zip(assigned).all(|(d, i)| {
        let (a, b) = (&d.mode, &current[i].mode);
        let tolerance = if a.signal.is_some() { REFRESH_TOLERANCE_HZ } else { REFRESH_TOLERANCE_CHOSEN_HZ };
        let same_hz =
            a.refresh_den == 0 || b.refresh_den == 0 || (a.refresh_hz() - b.refresh_hz()).abs() <= tolerance;
        (a.x, a.y, a.width, a.height, a.rotation) == (b.x, b.y, b.width, b.height, b.rotation) && same_hz
    })
}

// ---------------------------------------------------------------------------------------------
// Windows calls from here on.

fn monitor_id(name: ccd::TargetName) -> MonitorId {
    MonitorId {
        name: name.friendly_name,
        device_path: name.device_path,
        edid_manufacturer: name.edid_manufacturer,
        edid_product: name.edid_product,
        connector_instance: name.connector_instance,
        output_technology: name.output_technology,
    }
}

/// Reads the active displays and their settings (basis for “Save as profile”).
/// If Windows could not name a display or its mode is missing, the identifier or the resolution
/// stays empty; `commands::save_current` rejects such captures.
pub fn capture(active: &RawConfig) -> Vec<ProfileDisplay> {
    let mut out = Vec::new();
    for p in active.paths.iter().filter(|p| p.flags & ccd::PATH_ACTIVE != 0) {
        let name = ccd::target_name(p.target.adapter_id, p.target.id).unwrap_or_default();
        let source = active.modes.get(p.source.mode_info_idx as usize).and_then(ModeInfo::as_source);
        let signal = active.modes.get(p.target.mode_info_idx as usize).and_then(ModeInfo::as_target);
        let s = source.unwrap_or_default();
        out.push(ProfileDisplay {
            monitor: monitor_id(name),
            adapter_path: ccd::adapter_path(p.target.adapter_id).unwrap_or_default(),
            mode: DisplayMode {
                source_id: p.source.id,
                x: s.x,
                y: s.y,
                width: s.width,
                height: s.height,
                pixel_format: s.pixel_format,
                rotation: p.target.rotation,
                scaling: p.target.scaling,
                refresh_num: p.target.refresh_rate.num,
                refresh_den: p.target.refresh_rate.den,
                scan_line_ordering: p.target.scan_line_ordering,
                signal: signal.as_ref().map(from_video_signal),
            },
        });
    }
    // Primary display first, then left to right: stable order in the file.
    out.sort_by_key(|d| (!d.mode.is_primary(), d.mode.x, d.mode.y));
    out
}

/// All displays Windows could drive right now (including those currently switched off),
/// with the sources that can drive each of them.
pub fn available_targets(all: &RawConfig) -> Vec<Target> {
    let mut out: Vec<Target> = Vec::new();
    for p in all.paths.iter().filter(|p| p.target.target_available != 0) {
        let (luid, id) = (p.target.adapter_id, p.target.id);
        if let Some(t) = out.iter_mut().find(|t| t.adapter_id == luid && t.target_id == id) {
            if !t.sources.contains(&p.source.id) {
                t.sources.push(p.source.id);
            }
            continue;
        }
        let Some(name) = ccd::target_name(luid, id) else { continue };
        out.push(Target {
            monitor: monitor_id(name),
            adapter_id: luid,
            adapter_path: ccd::adapter_path(luid).unwrap_or_default(),
            target_id: id,
            sources: vec![p.source.id],
        });
    }
    out
}

pub fn current_displays() -> Result<Vec<ProfileDisplay>, String> {
    Ok(capture(&ccd::query(ccd::QDC_ONLY_ACTIVE_PATHS)?))
}

/// A connected display and what can be configured on it (for the dialog).
#[derive(Clone, Debug)]
pub struct Screen {
    pub monitor: MonitorId,
    pub active: bool,
    /// For active displays all modes reported by the driver. For displays that are switched off,
    /// Windows only reports the preferred mode.
    pub modes: Vec<ModeOption>,
}

pub fn screens() -> Result<Vec<Screen>, String> {
    let all = ccd::query(ccd::QDC_ALL_PATHS)?;
    Ok(available_targets(&all)
        .into_iter()
        .map(|t| {
            let source = all.paths.iter().find(|p| {
                p.flags & ccd::PATH_ACTIVE != 0 && p.target.adapter_id == t.adapter_id && p.target.id == t.target_id
            });
            let mut modes =
                source.and_then(|p| ccd::source_gdi_name(t.adapter_id, p.source.id)).map(|n| driver_modes(&n)).unwrap_or_default();
            if modes.is_empty()
                && let Some((width, height, rate)) = ccd::preferred_mode(t.adapter_id, t.target_id)
            {
                // 0/0 tells Windows to choose the rate itself; other values containing 0 are not intended.
                let rate = if rate.num == 0 { Rational::default() } else { rate };
                modes.push(ModeOption { width, height, refresh_num: rate.num, refresh_den: rate.den });
            }
            Screen { monitor: t.monitor, active: source.is_some(), modes }
        })
        .collect())
}

/// Modes the driver offers for an active source, excluding rotated, interlaced and tiny ones.
fn driver_modes(gdi_name: &[u16; 32]) -> Vec<ModeOption> {
    const DM_INTERLACED: u32 = 0x2;
    let mut out: Vec<ModeOption> = Vec::new();
    for i in 0.. {
        let mut dm: DEVMODEW = unsafe { std::mem::zeroed() };
        dm.dmSize = size_of::<DEVMODEW>() as u16;
        if unsafe { EnumDisplaySettingsExW(gdi_name.as_ptr(), i, &mut dm, 0) } == 0 {
            break;
        }
        // SAFETY: For displays, the display fields are the valid ones in both unions.
        let (orientation, flags) = unsafe { (dm.Anonymous1.Anonymous2.dmDisplayOrientation, dm.Anonymous2.dmDisplayFlags) };
        // Modes are reported in the current rotation (0–3 clockwise, odd = portrait).
        let (w, h) = if orientation % 2 == 1 {
            (dm.dmPelsHeight, dm.dmPelsWidth)
        } else {
            (dm.dmPelsWidth, dm.dmPelsHeight)
        };
        if dm.dmBitsPerPel != 32 || flags & DM_INTERLACED != 0 || w < 800 || h < 600 || dm.dmDisplayFrequency <= 1 {
            continue;
        }
        let mode = ModeOption::from_whole_hz(w, h, dm.dmDisplayFrequency);
        if !out.contains(&mode) {
            out.push(mode);
        }
    }
    out
}

/// Finds the connected display for each display of the profile; `None` = not found right now.
pub fn match_screens<'a>(profile: &Profile, screens: &'a [Screen]) -> Vec<Option<&'a Screen>> {
    let wants: Vec<&MonitorId> = profile.displays.iter().map(|d| &d.monitor).collect();
    let candidates: Vec<&MonitorId> = screens.iter().map(|s| &s.monitor).collect();
    match assign(&wants, &candidates) {
        Ok(found) => found.into_iter().map(|i| Some(&screens[i])).collect(),
        // If one is missing, still match the others individually.
        Err(_) => wants.iter().map(|w| assign(&[w], &candidates).ok().map(|f| &screens[f[0]])).collect(),
    }
}

#[derive(Debug, PartialEq, Eq)]
pub enum Outcome {
    AlreadyActive,
    Applied,
    /// The saved timing did not fit; Windows chose the refresh rate.
    AppliedWithWindowsTiming,
    /// The resolution did not fit either; Windows chose resolution and arrangement.
    AppliedWithWindowsModes,
}

const APPLY_FLAGS: u32 =
    ccd::SDC_APPLY | ccd::SDC_USE_SUPPLIED_DISPLAY_CONFIG | ccd::SDC_SAVE_TO_DATABASE | ccd::SDC_ALLOW_CHANGES;
const VALIDATE_FLAGS: u32 = ccd::SDC_VALIDATE | ccd::SDC_USE_SUPPLIED_DISPLAY_CONFIG | ccd::SDC_ALLOW_CHANGES;

/// Applies the profile. Also returns the previous configuration (for “revert”).
pub fn apply(profile: &Profile) -> Result<(Outcome, RawConfig), String> {
    let previous = ccd::query(ccd::QDC_ONLY_ACTIVE_PATHS)?;
    if profile_matches(profile, &capture(&previous)) {
        return Ok((Outcome::AlreadyActive, previous));
    }
    let all = ccd::query(ccd::QDC_ALL_PATHS)?;
    let full = build(profile, &available_targets(&all)).map_err(|e| e.to_string())?;

    // In stages: first exact, then without timing, finally without any modes.
    let stages = [
        (Outcome::Applied, full.clone()),
        (Outcome::AppliedWithWindowsTiming, without_target_modes(&full)),
        (Outcome::AppliedWithWindowsModes, without_modes(&full)),
    ];
    let mut last_error = 0;
    for (outcome, cfg) in stages {
        if ccd::set(&cfg.paths, &cfg.modes, VALIDATE_FLAGS) != 0 {
            continue;
        }
        match ccd::set(&cfg.paths, &cfg.modes, APPLY_FLAGS) {
            0 => return Ok((checked_outcome(profile, outcome), previous)),
            rc => last_error = rc,
        }
    }
    if last_error == 0 {
        // No stage passed validation: try the last one anyway to get a meaningful error
        // message from Windows.
        let cfg = without_modes(&full);
        match ccd::set(&cfg.paths, &cfg.modes, APPLY_FLAGS) {
            0 => return Ok((Outcome::AppliedWithWindowsModes, previous)),
            rc => last_error = rc,
        }
    }
    Err(format!("Windows rejected the profile “{}” ({}).", profile.name, ccd::describe_error(last_error)))
}

/// Modes chosen in the dialog have no saved timing. To Windows the rate is then only a wish that
/// it may silently change – so check what has actually been set.
fn checked_outcome(profile: &Profile, outcome: Outcome) -> Outcome {
    if outcome != Outcome::Applied || profile.displays.iter().all(|d| d.mode.signal.is_some()) {
        return outcome;
    }
    current_displays().map_or(Outcome::Applied, |current| outcome_for(profile, &current))
}

fn outcome_for(profile: &Profile, current: &[ProfileDisplay]) -> Outcome {
    if profile_matches(profile, current) {
        return Outcome::Applied;
    }
    let mut any_rate = profile.clone();
    for d in &mut any_rate.displays {
        d.mode.refresh_den = 0;
    }
    if profile_matches(&any_rate, current) { Outcome::AppliedWithWindowsTiming } else { Outcome::AppliedWithWindowsModes }
}

/// Restores a configuration saved by `apply` (same session, LUIDs still valid).
pub fn revert(previous: &RawConfig) -> Result<(), String> {
    match ccd::set(&previous.paths, &previous.modes, APPLY_FLAGS) {
        0 => Ok(()),
        rc => Err(format!("Reverting failed ({}).", ccd::describe_error(rc))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn monitor(name: &str, path: &str, edid: (u16, u16), connector: u32) -> MonitorId {
        MonitorId {
            name: name.into(),
            device_path: path.into(),
            edid_manufacturer: edid.0,
            edid_product: edid.1,
            connector_instance: connector,
            output_technology: 5,
        }
    }

    fn target(m: MonitorId, luid: u32, id: u32, sources: &[u32]) -> Target {
        Target {
            monitor: m,
            adapter_id: Luid { low: luid, high: 0 },
            adapter_path: "PCI#GPU".into(),
            target_id: id,
            sources: sources.to_vec(),
        }
    }

    fn display(m: MonitorId, source_id: u32, x: i32) -> ProfileDisplay {
        ProfileDisplay {
            monitor: m,
            adapter_path: "PCI#GPU".into(),
            mode: DisplayMode {
                source_id,
                x,
                width: 1920,
                height: 1080,
                refresh_num: 60,
                refresh_den: 1,
                rotation: 1,
                scaling: 1,
                signal: Some(Signal { pixel_rate: 148_500_000, active_width: 1920, active_height: 1080, ..Default::default() }),
                ..Default::default()
            },
        }
    }

    fn profile(name: &str, displays: Vec<ProfileDisplay>) -> Profile {
        Profile { name: name.into(), hotkey: None, displays }
    }

    fn tv() -> MonitorId { monitor("LG TV", r"\\?\DISPLAY#GSM0001#UID1", (0x6d1e, 1), 1) }
    fn monitor_dell() -> MonitorId { monitor("DELL U2720Q", r"\\?\DISPLAY#DEL0002#UID2", (0xac10, 2), 2) }

    #[test]
    fn luid_is_replaced_in_paths_and_modes() {
        // The profile was saved with a different LUID; only the display matters, not the LUID.
        let p = profile("TV", vec![display(tv(), 1, 0)]);
        let targets = vec![target(monitor_dell(), 777, 10, &[0, 1]), target(tv(), 777, 20, &[0, 1])];
        let cfg = build(&p, &targets).unwrap();

        assert_eq!(cfg.paths.len(), 1, "the unneeded display is not included");
        let path = &cfg.paths[0];
        let luid = Luid { low: 777, high: 0 };
        assert_eq!(path.source.adapter_id, luid);
        assert_eq!(path.target.adapter_id, luid);
        assert_eq!(path.target.id, 20);
        assert_eq!(path.source.id, 1);
        assert_eq!(path.flags, ccd::PATH_ACTIVE);
        assert_eq!(cfg.modes.len(), 2);
        assert!(cfg.modes.iter().all(|m| m.adapter_id == luid));
        let src = cfg.modes[path.source.mode_info_idx as usize].as_source().unwrap();
        assert_eq!((src.x, src.y, src.width, src.height), (0, 0, 1920, 1080));
        let tgt = cfg.modes[path.target.mode_info_idx as usize];
        assert_eq!(tgt.id, 20);
        assert_eq!(tgt.as_target().unwrap().pixel_rate, 148_500_000);
    }

    #[test]
    fn missing_display_aborts() {
        let p = profile("TV", vec![display(tv(), 1, 0)]);
        let targets = vec![target(monitor_dell(), 1, 10, &[0, 1])];
        assert_eq!(build(&p, &targets).unwrap_err(), BuildError::Missing("LG TV".into()));
        // Positive control: it works with the TV switched on.
        assert!(build(&p, &[target(monitor_dell(), 1, 10, &[0, 1]), target(tv(), 1, 20, &[0, 1])]).is_ok());
    }

    #[test]
    fn different_connector_is_recognized_by_edid() {
        let mut moved = tv();
        moved.device_path = r"\\?\DISPLAY#GSM0001#UID9".into();
        moved.connector_instance = 3;
        assert_eq!(assign(&[&tv()], &[&monitor_dell(), &moved]), Ok(vec![1]));
        // Counter-check: a different EDID is not taken for the same display.
        moved.edid_product = 99;
        assert_eq!(assign(&[&tv()], &[&monitor_dell(), &moved]), Err(BuildError::Missing("LG TV".into())));
    }

    #[test]
    fn without_valid_edid_only_the_device_path_counts() {
        let mut no_edid = tv();
        no_edid.edid_manufacturer = 0;
        no_edid.edid_product = 0;
        let mut other_path = no_edid.clone();
        other_path.device_path = "other".into();
        assert_eq!(assign(&[&no_edid], &[&other_path]), Err(BuildError::Missing("LG TV".into())));
        assert_eq!(assign(&[&no_edid], &[&no_edid]), Ok(vec![0]));
    }

    #[test]
    fn identical_displays_without_path_are_ambiguous() {
        let mut a = tv();
        a.device_path = "other-a".into();
        a.connector_instance = 5;
        let mut b = tv();
        b.device_path = "other-b".into();
        b.connector_instance = 6;
        assert_eq!(assign(&[&tv()], &[&a, &b]), Err(BuildError::Ambiguous("LG TV".into())));
        // Counter-check: with a matching device path it is unique.
        let mut c = tv();
        c.connector_instance = 6;
        assert_eq!(assign(&[&tv()], &[&a, &c]), Ok(vec![1]));
    }

    #[test]
    fn assignment_is_not_greedy() {
        // Two identical displays X and Y. X was plugged in elsewhere (new path, new connector),
        // Y is still in its old place. X comes first in the profile – Y must still get its path
        // first, after which X is unique.
        let x = monitor("X", "path-x", (1, 1), 1);
        let y = monitor("Y", "path-y", (1, 1), 2);
        let mut x_now = x.clone();
        x_now.device_path = "path-x-new".into();
        x_now.connector_instance = 7;
        assert_eq!(assign(&[&x, &y], &[&y, &x_now]), Ok(vec![1, 0]));
    }

    #[test]
    fn assigned_displays_are_not_used_twice() {
        assert_eq!(assign(&[&tv(), &tv()], &[&tv()]), Err(BuildError::Missing("LG TV".into())));
        // Positive control
        assert_eq!(assign(&[&tv()], &[&tv()]), Ok(vec![0]));
    }

    #[test]
    fn clone_uses_a_single_source_mode() {
        let p = profile("Clone", vec![display(tv(), 0, 0), display(monitor_dell(), 0, 0)]);
        let targets = [target(monitor_dell(), 1, 10, &[0, 1]), target(tv(), 1, 20, &[0, 1])];
        let cfg = build(&p, &targets).unwrap();
        assert_eq!(cfg.paths.len(), 2);
        assert_eq!(cfg.paths[0].source.mode_info_idx, cfg.paths[1].source.mode_info_idx);
        assert_eq!(cfg.modes.len(), 3);
        // Counter-check: different sources result in separate source modes.
        let p = profile("Extended", vec![display(tv(), 0, 0), display(monitor_dell(), 1, 1920)]);
        let cfg = build(&p, &targets).unwrap();
        assert_ne!(cfg.paths[0].source.mode_info_idx, cfg.paths[1].source.mode_info_idx);
        assert_eq!(cfg.modes.len(), 4);
    }

    #[test]
    fn invalid_source_is_replaced() {
        // Saved with source 3, which the current adapter does not offer for this target.
        let p = profile("TV", vec![display(tv(), 3, 0)]);
        let cfg = build(&p, &[target(tv(), 1, 20, &[0, 1])]).unwrap();
        assert_eq!(cfg.paths[0].source.id, 0);
        assert_eq!(cfg.modes[cfg.paths[0].source.mode_info_idx as usize].id, 0);
        // Counter-check: a valid saved source is kept.
        let p = profile("TV", vec![display(tv(), 1, 0)]);
        assert_eq!(build(&p, &[target(tv(), 1, 20, &[0, 1])]).unwrap().paths[0].source.id, 1);
    }

    #[test]
    fn same_source_number_on_different_adapters_is_no_clone() {
        // Both used to have source 0, but on different graphics cards; now both are connected to
        // the same one: they need different sources.
        let mut a = display(tv(), 0, 0);
        a.adapter_path = "GPU-A".into();
        let mut b = display(monitor_dell(), 0, 1920);
        b.adapter_path = "GPU-B".into();
        let cfg = build(&profile("Both", vec![a, b]), &[target(tv(), 1, 20, &[0, 1]), target(monitor_dell(), 1, 10, &[0, 1])])
            .unwrap();
        assert_ne!(cfg.paths[0].source.id, cfg.paths[1].source.id);
        // If there is no free output left, there is a clear error message.
        let mut a = display(tv(), 0, 0);
        a.adapter_path = "GPU-A".into();
        let mut b = display(monitor_dell(), 0, 1920);
        b.adapter_path = "GPU-B".into();
        assert_eq!(
            build(&profile("Both", vec![a, b]), &[target(tv(), 1, 20, &[0]), target(monitor_dell(), 1, 10, &[0])]).unwrap_err(),
            BuildError::NoSource("DELL U2720Q".into())
        );
    }

    #[test]
    fn fallback_without_timing_keeps_resolution_and_position() {
        let p = profile("Both", vec![display(tv(), 0, 0), display(monitor_dell(), 1, 1920)]);
        let full = build(&p, &[target(tv(), 1, 20, &[0, 1]), target(monitor_dell(), 1, 10, &[0, 1])]).unwrap();
        let fb = without_target_modes(&full);
        assert_eq!(fb.modes.len(), 2);
        assert!(fb.modes.iter().all(|m| m.info_type == ccd::MODE_SOURCE));
        for (path, orig) in fb.paths.iter().zip(&full.paths) {
            assert_eq!(path.target.mode_info_idx, ccd::MODE_IDX_INVALID);
            // The renumbered index points to the same source mode as before.
            assert_eq!(
                fb.modes[path.source.mode_info_idx as usize].as_source(),
                full.modes[orig.source.mode_info_idx as usize].as_source()
            );
        }
        assert_eq!(fb.modes[fb.paths[1].source.mode_info_idx as usize].as_source().unwrap().x, 1920);
    }

    #[test]
    fn fallback_without_modes() {
        let p = profile("TV", vec![display(tv(), 1, 0)]);
        let fb = without_modes(&build(&p, &[target(tv(), 1, 20, &[0, 1])]).unwrap());
        assert!(fb.modes.is_empty());
        assert_eq!(fb.paths[0].source.mode_info_idx, ccd::MODE_IDX_INVALID);
        assert_eq!(fb.paths[0].target.mode_info_idx, ccd::MODE_IDX_INVALID);
        assert_eq!(fb.paths[0].target.id, 20);
    }

    #[test]
    fn empty_profile_is_an_error() {
        assert_eq!(build(&profile("Empty", vec![]), &[]).unwrap_err(), BuildError::EmptyProfile("Empty".into()));
    }

    #[test]
    fn active_profile_is_recognized() {
        let tv_only = profile("TV", vec![display(tv(), 1, 0)]);
        let mon_only = profile("Monitor", vec![display(monitor_dell(), 0, 0)]);
        let current = vec![display(tv(), 1, 0)];
        assert!(profile_matches(&tv_only, &current));
        assert!(!profile_matches(&mon_only, &current));
        // Same display but a different resolution: not active.
        let mut other_res = display(tv(), 1, 0);
        other_res.mode.width = 3840;
        assert!(!profile_matches(&tv_only, &[other_res]));
        // A second display is on as well: not active.
        assert!(!profile_matches(&tv_only, &[display(tv(), 1, 0), display(monitor_dell(), 0, 1920)]));
    }

    #[test]
    fn refresh_rate_matters_when_comparing() {
        let tv60 = profile("TV 60", vec![display(tv(), 1, 0)]);
        let mut at120 = display(tv(), 1, 0);
        at120.mode.refresh_num = 120;
        assert!(!profile_matches(&tv60, &[at120]), "60 and 120 Hz are different profiles");
        // Counter-check: 59.94 Hz counts as 60 Hz.
        let mut at5994 = display(tv(), 1, 0);
        at5994.mode.refresh_num = 60000;
        at5994.mode.refresh_den = 1001;
        assert!(profile_matches(&tv60, &[at5994]));
    }

    #[test]
    fn chosen_mode_without_timing() {
        let mut chosen = display(tv(), 1, 0);
        chosen.mode.signal = None;
        chosen.mode.refresh_num = 143;
        let p = profile("TV 144", vec![chosen]);
        // Without timing there is only the source mode; the wanted rate is in the path.
        let cfg = build(&p, &[target(tv(), 1, 20, &[0, 1])]).unwrap();
        assert_eq!(cfg.modes.len(), 1);
        assert_eq!(cfg.paths[0].target.mode_info_idx, ccd::MODE_IDX_INVALID);
        assert_eq!(cfg.paths[0].target.refresh_rate, Rational { num: 143, den: 1 });

        let mut now = display(tv(), 1, 0);
        now.mode.refresh_num = 143_981;
        now.mode.refresh_den = 1000;
        assert_eq!(outcome_for(&p, &[now.clone()]), Outcome::Applied);
        now.mode.refresh_num = 60_000;
        assert_eq!(outcome_for(&p, &[now.clone()]), Outcome::AppliedWithWindowsTiming);
        now.mode.width = 1280;
        assert_eq!(outcome_for(&p, &[now]), Outcome::AppliedWithWindowsModes);
    }

    #[test]
    fn match_displays_for_the_dialog() {
        let screen = |monitor| Screen { monitor, active: true, modes: vec![] };
        let p = profile("Both", vec![display(tv(), 0, 0), display(monitor_dell(), 1, 1920)]);
        let names = |screens: &[Screen]| -> Vec<Option<String>> {
            match_screens(&p, screens).into_iter().map(|s| s.map(|s| s.monitor.name.clone())).collect()
        };
        assert_eq!(names(&[screen(monitor_dell()), screen(tv())]), [Some("LG TV".into()), Some("DELL U2720Q".into())]);
        assert_eq!(names(&[screen(monitor_dell())]), [None, Some("DELL U2720Q".into())]);
    }
}
