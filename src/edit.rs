//! Pure editing logic for the settings dialog (no Windows calls): change primary display,
//! resolution, refresh rate and rotation, list the modes, validate before saving.

use crate::hotkeys;
use crate::profile::{Config, DisplayMode, NAME_MAX_CHARS, Profile, ProfileDisplay};

/// DISPLAYCONFIG_SCALING_PREFERRED: Windows picks the scaling that suits the new resolution.
const SCALING_PREFERRED: u32 = 128;
/// DISPLAYCONFIG_SCANLINE_ORDERING_PROGRESSIVE
const SCAN_PROGRESSIVE: u32 = 1;
/// Rates closer together than this count as the same. 59.94 and 60 Hz stay separate.
const SAME_RATE_HZ: f64 = 0.03;

/// Rotations in the order of DISPLAYCONFIG_ROTATION (1 = none), named as in Windows.
pub const ROTATIONS: [&str; 4] = ["Landscape", "Portrait", "Landscape (flipped)", "Portrait (flipped)"];

/// A mode a display can show. Width and height are without rotation.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ModeOption {
    pub width: u32,
    pub height: u32,
    pub refresh_num: u32,
    pub refresh_den: u32,
}

impl ModeOption {
    /// From the whole Hz of EnumDisplaySettings, where 23, 29, 59 and 119 stand for the
    /// fractional TV rates (59 = 60000/1001 = 59.94 Hz).
    pub fn from_whole_hz(width: u32, height: u32, hz: u32) -> Self {
        let (refresh_num, refresh_den) = match hz {
            23 | 29 | 59 | 119 => ((hz + 1) * 1000, 1001),
            _ => (hz, 1),
        };
        ModeOption { width, height, refresh_num, refresh_den }
    }

    /// The mode saved in the profile, without rotation.
    pub fn of(m: &DisplayMode) -> Self {
        let (width, height) = turned(m.width, m.height, m.rotation);
        ModeOption { width, height, refresh_num: m.refresh_num, refresh_den: m.refresh_den }
    }

    pub fn hz(&self) -> f64 {
        if self.refresh_den == 0 { 0.0 } else { self.refresh_num as f64 / self.refresh_den as f64 }
    }

    pub fn resolution(&self) -> (u32, u32) {
        (self.width, self.height)
    }

    fn same_rate(&self, other: &Self) -> bool {
        (self.hz() - other.hz()).abs() < SAME_RATE_HZ
    }

    pub fn resolution_label(&self) -> String {
        format!("{} × {}", self.width, self.height)
    }

    pub fn rate_label(&self) -> String {
        if self.hz() == 0.0 {
            return "automatic".into();
        }
        let text = format!("{:.2}", self.hz());
        format!("{} Hz", text.trim_end_matches('0').trim_end_matches('.'))
    }
}

/// In portrait (90° or 270°), width and height are swapped on the desktop.
fn turned(width: u32, height: u32, rotation: u32) -> (u32, u32) {
    if matches!(rotation, 2 | 4) { (height, width) } else { (width, height) }
}

/// List of resolutions, largest first; `current` is always included.
pub fn resolutions(modes: &[ModeOption], current: &ModeOption) -> Vec<ModeOption> {
    let mut out = vec![*current];
    for m in modes {
        if !out.iter().any(|o| o.resolution() == m.resolution()) {
            out.push(*m);
        }
    }
    out.sort_unstable_by_key(|m| std::cmp::Reverse((m.width as u64 * m.height as u64, m.width)));
    out
}

/// List of refresh rates for the resolution of `current`, highest first; the rate of
/// `current` is always included, with its exact value.
pub fn rates(modes: &[ModeOption], current: &ModeOption) -> Vec<ModeOption> {
    let mut out = vec![*current];
    for m in modes.iter().filter(|m| m.resolution() == current.resolution()) {
        if !out.iter().any(|o| o.same_rate(m)) {
            out.push(*m);
        }
    }
    out.sort_unstable_by(|a, b| b.hz().total_cmp(&a.hz()));
    out
}

/// Mode for a newly chosen resolution: with the previous rate if possible, otherwise the highest.
pub fn mode_for_resolution(modes: &[ModeOption], resolution: (u32, u32), previous: &ModeOption) -> Option<ModeOption> {
    let fitting = || modes.iter().filter(|m| m.resolution() == resolution);
    fitting()
        .find(|m| m.same_rate(previous))
        .or_else(|| fitting().max_by(|a, b| a.hz().total_cmp(&b.hz())))
        .copied()
}

fn same_source(a: &ProfileDisplay, b: &ProfileDisplay) -> bool {
    a.adapter_path == b.adapter_path && a.mode.source_id == b.mode.source_id
}

/// Does the display show the same picture as another one in the profile? They then share a resolution.
pub fn is_clone(p: &Profile, index: usize) -> bool {
    p.displays.iter().enumerate().any(|(j, d)| j != index && same_source(d, &p.displays[index]))
}

/// Moves all displays so that `index` is at (0,0) and thus becomes the primary display.
/// The arrangement relative to each other stays the same.
pub fn set_primary(p: &mut Profile, index: usize) {
    let (x, y) = (p.displays[index].mode.x, p.displays[index].mode.y);
    for d in &mut p.displays {
        d.mode.x -= x;
        d.mode.y -= y;
    }
}

/// Sets resolution and refresh rate. The saved signal timing no longer fits and is dropped;
/// Windows determines it when switching. If `new` is the originally saved mode again, its exact
/// timing comes back as well.
pub fn set_mode(p: &mut Profile, index: usize, new: ModeOption, original: &DisplayMode) {
    let mut mode = p.displays[index].mode.clone();
    if ModeOption::of(&mode) == new {
        return;
    }
    if ModeOption::of(original) == new {
        mode.signal = original.signal;
        mode.scaling = original.scaling;
        mode.scan_line_ordering = original.scan_line_ordering;
    } else {
        mode.signal = None;
        mode.scan_line_ordering = SCAN_PROGRESSIVE;
        if ModeOption::of(&mode).resolution() != new.resolution() {
            mode.scaling = SCALING_PREFERRED;
        }
    }
    (mode.width, mode.height) = turned(new.width, new.height, mode.rotation);
    mode.refresh_num = new.refresh_num;
    mode.refresh_den = new.refresh_den;
    replace_mode(p, index, mode);
}

/// Sets the rotation (1–4, see `ROTATIONS`). The timing stays, it applies without rotation.
pub fn set_rotation(p: &mut Profile, index: usize, rotation: u32) {
    let mut mode = p.displays[index].mode.clone();
    let native = ModeOption::of(&mode);
    mode.rotation = rotation;
    (mode.width, mode.height) = turned(native.width, native.height, rotation);
    replace_mode(p, index, mode);
}

/// Takes over the mode and moves the neighbors so that neither gaps nor overlaps appear –
/// Windows rejects such arrangements or changes them as it sees fit.
fn replace_mode(p: &mut Profile, index: usize, mode: DisplayMode) {
    let old = std::mem::replace(&mut p.displays[index].mode, mode);
    let new = &p.displays[index].mode;
    let (dw, dh) = (new.width as i32 - old.width as i32, new.height as i32 - old.height as i32);
    if (dw, dh) == (0, 0) {
        return;
    }
    let primary = p.displays.iter().position(|d| d.mode.is_primary());
    for (j, d) in p.displays.iter_mut().enumerate() {
        if j == index {
            continue;
        }
        if d.mode.x >= old.x + old.width as i32 {
            d.mode.x += dw;
        }
        if d.mode.y >= old.y + old.height as i32 {
            d.mode.y += dh;
        }
    }
    if !is_contiguous(&p.displays) {
        line_up(&mut p.displays);
    }
    if let Some(i) = primary {
        set_primary(p, i);
    }
}

/// Are all displays connected to each other (a corner is enough) without overlapping?
fn is_contiguous(displays: &[ProfileDisplay]) -> bool {
    // Mirrored displays cover the same area and count once.
    let mut areas: Vec<&ProfileDisplay> = Vec::new();
    for d in displays {
        if !areas.iter().any(|a| same_source(a, d)) {
            areas.push(d);
        }
    }
    // Shared length per axis: > 0 overlaps, 0 touches, < 0 apart.
    let shared = |a: &DisplayMode, b: &DisplayMode| {
        (
            (a.x + a.width as i32).min(b.x + b.width as i32) - a.x.max(b.x),
            (a.y + a.height as i32).min(b.y + b.height as i32) - a.y.max(b.y),
        )
    };
    let overlap = areas.iter().enumerate().any(|(i, a)| {
        areas[i + 1..].iter().any(|b| {
            let (x, y) = shared(&a.mode, &b.mode);
            x > 0 && y > 0
        })
    });
    if overlap {
        return false;
    }
    let mut reached = vec![false; areas.len()];
    let mut open = vec![0];
    while let Some(i) = open.pop() {
        if i >= areas.len() || std::mem::replace(&mut reached[i], true) {
            continue;
        }
        open.extend((0..areas.len()).filter(|&j| {
            let (x, y) = shared(&areas[i].mode, &areas[j].mode);
            !reached[j] && x >= 0 && y >= 0
        }));
    }
    reached.iter().all(|r| *r)
}

/// Last resort: all displays side by side from left to right, aligned at the top.
fn line_up(displays: &mut [ProfileDisplay]) {
    let mut order: Vec<usize> = (0..displays.len()).collect();
    order.sort_unstable_by_key(|&i| (displays[i].mode.x, displays[i].mode.y));
    let mut placed: Vec<usize> = Vec::new();
    let mut x = 0;
    for i in order {
        let twin = placed.iter().copied().find(|&j| same_source(&displays[i], &displays[j]));
        (displays[i].mode.x, displays[i].mode.y) = match twin {
            Some(j) => (displays[j].mode.x, 0),
            None => {
                let left = x;
                x += displays[i].mode.width as i32;
                (left, 0)
            }
        };
        placed.push(i);
    }
}

/// Validates everything that can be entered in the dialog. Error: affected profile and message.
pub fn validate(cfg: &Config) -> Result<(), (usize, String)> {
    let mut names: Vec<&str> = Vec::new();
    let mut keys: Vec<(String, &str)> = Vec::new();
    for (i, p) in cfg.profiles.iter().enumerate() {
        let name = p.name.trim();
        if name.is_empty() {
            return Err((i, "The profile name must not be empty.".into()));
        }
        if name.chars().count() > NAME_MAX_CHARS {
            return Err((i, format!("The name is too long (at most {NAME_MAX_CHARS} characters).")));
        }
        if names.iter().any(|n| n.eq_ignore_ascii_case(name)) {
            return Err((i, format!("The profile name “{name}” is used twice.")));
        }
        names.push(name);
        let Some(hk) = p.hotkey.as_deref().filter(|h| !h.trim().is_empty()) else { continue };
        hotkeys::parse(hk).map_err(|e| (i, format!("Hotkey of “{name}”: {e}.")))?;
        let norm = hotkeys::normalize(hk);
        if let Some((_, other)) = keys.iter().find(|(k, _)| *k == norm) {
            return Err((i, format!("{hk} is assigned twice (“{other}” and “{name}”).")));
        }
        keys.push((norm, name));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::profile::Signal;

    fn display(source_id: u32, x: i32, y: i32, width: u32, height: u32) -> ProfileDisplay {
        ProfileDisplay {
            mode: DisplayMode {
                source_id,
                x,
                y,
                width,
                height,
                rotation: 1,
                scaling: 1,
                refresh_num: 60,
                refresh_den: 1,
                signal: Some(Signal { pixel_rate: 1, ..Default::default() }),
                ..Default::default()
            },
            ..Default::default()
        }
    }

    fn profile(displays: Vec<ProfileDisplay>) -> Profile {
        Profile { name: "P".into(), hotkey: None, displays }
    }

    fn rects(p: &Profile) -> Vec<(i32, i32, u32, u32)> {
        p.displays.iter().map(|d| (d.mode.x, d.mode.y, d.mode.width, d.mode.height)).collect()
    }

    fn opt(width: u32, height: u32, hz: u32) -> ModeOption {
        ModeOption::from_whole_hz(width, height, hz)
    }

    #[test]
    fn primary_display_changes_without_changing_the_arrangement() {
        let mut p = profile(vec![display(0, 0, 0, 1920, 1080), display(1, 1920, -100, 3840, 2160)]);
        set_primary(&mut p, 1);
        assert_eq!(rects(&p), [(-1920, 100, 1920, 1080), (0, 0, 3840, 2160)]);
        assert!(!p.displays[0].mode.is_primary() && p.displays[1].mode.is_primary());
    }

    #[test]
    fn new_resolution_drops_timing_and_moves_neighbors() {
        let mut p = profile(vec![display(0, 0, 0, 3840, 2160), display(1, 3840, 0, 1920, 1080), display(2, -1280, 0, 1280, 1024)]);
        let original = p.displays[0].mode.clone();
        set_mode(&mut p, 0, opt(1920, 1080, 120), &original);
        assert_eq!(rects(&p), [(0, 0, 1920, 1080), (1920, 0, 1920, 1080), (-1280, 0, 1280, 1024)]);
        let m = &p.displays[0].mode;
        assert_eq!((m.signal, m.scaling, m.refresh_num, m.refresh_den), (None, SCALING_PREFERRED, 120, 1));
        assert!(p.displays[1].mode.signal.is_some(), "other displays keep their timing");
        // Back to the saved mode: everything as before, including the timing.
        set_mode(&mut p, 0, ModeOption::of(&original), &original);
        assert_eq!(p.displays[0].mode, original);
        assert_eq!(p.displays[1].mode.x, 3840);
    }

    #[test]
    fn changing_only_the_rate_keeps_scaling() {
        let mut p = profile(vec![display(0, 0, 0, 1920, 1080)]);
        let original = p.displays[0].mode.clone();
        set_mode(&mut p, 0, opt(1920, 1080, 120), &original);
        assert_eq!((p.displays[0].mode.scaling, p.displays[0].mode.signal), (1, None));
    }

    #[test]
    fn rotation_swaps_width_and_height_and_keeps_timing() {
        let mut p = profile(vec![display(0, 0, 0, 1920, 1080), display(1, 1920, 0, 1920, 1080)]);
        let before = p.clone();
        set_rotation(&mut p, 0, 2);
        assert_eq!(rects(&p), [(0, 0, 1080, 1920), (1080, 0, 1920, 1080)]);
        assert!(p.displays[0].mode.signal.is_some());
        assert_eq!(ModeOption::of(&p.displays[0].mode), opt(1920, 1080, 60));
        // Going from portrait to flipped portrait does not change the area.
        set_rotation(&mut p, 0, 4);
        assert_eq!(rects(&p)[0], (0, 0, 1080, 1920));
        // Resolution in portrait: the area stays upright.
        let original = p.displays[0].mode.clone();
        set_mode(&mut p, 0, opt(2560, 1440, 60), &original);
        assert_eq!(rects(&p), [(0, 0, 1440, 2560), (1440, 0, 1920, 1080)]);
        set_mode(&mut p, 0, opt(1920, 1080, 60), &original);
        set_rotation(&mut p, 0, 1);
        assert_eq!(p, before);
    }

    #[test]
    fn torn_arrangement_is_placed_side_by_side() {
        // The right neighbor only touches the lower part of the 4K display.
        let mut p = profile(vec![display(1, 3840, 1500, 1920, 1080), display(0, 0, 0, 3840, 2160)]);
        set_primary(&mut p, 0);
        let original = p.displays[1].mode.clone();
        set_mode(&mut p, 1, opt(1920, 1080, 60), &original);
        assert_eq!(rects(&p), [(0, 0, 1920, 1080), (-1920, 0, 1920, 1080)]);
        assert!(is_contiguous(&p.displays));
    }

    #[test]
    fn contiguity() {
        let a = display(0, 0, 0, 100, 100);
        assert!(is_contiguous(&[]));
        assert!(is_contiguous(&[a.clone(), display(1, 100, 100, 50, 50)]), "a corner is enough");
        assert!(!is_contiguous(&[a.clone(), display(1, 101, 0, 50, 50)]), "gap");
        assert!(!is_contiguous(&[a.clone(), display(1, 99, 0, 50, 50)]), "overlap");
        assert!(is_contiguous(&[a.clone(), a]), "mirrored is not an overlap");
    }

    #[test]
    fn mirrored_displays_are_recognized() {
        let p = profile(vec![display(0, 0, 0, 100, 100), display(0, 0, 0, 100, 100), display(1, 100, 0, 100, 100)]);
        assert_eq!([0, 1, 2].map(|i| is_clone(&p, i)), [true, true, false]);
    }

    #[test]
    fn mode_selection() {
        let modes = [opt(1920, 1080, 59), opt(1920, 1080, 60), opt(3840, 2160, 60), opt(1920, 1080, 120), opt(3840, 2160, 30)];
        let current = ModeOption { width: 1920, height: 1080, refresh_num: 59951, refresh_den: 1000 };
        let labels: Vec<_> = resolutions(&modes, &current).iter().map(ModeOption::resolution_label).collect();
        assert_eq!(labels, ["3840 × 2160", "1920 × 1080"]);
        // The saved rate replaces the nearly identical one from the list, 60 Hz stays separate.
        let labels: Vec<_> = rates(&modes, &current).iter().map(ModeOption::rate_label).collect();
        assert_eq!(labels, ["120 Hz", "60 Hz", "59.95 Hz"]);
        // New resolution: same rate if available, otherwise the highest.
        assert_eq!(mode_for_resolution(&modes, (3840, 2160), &opt(1920, 1080, 30)), Some(opt(3840, 2160, 30)));
        assert_eq!(mode_for_resolution(&modes, (3840, 2160), &opt(1920, 1080, 120)), Some(opt(3840, 2160, 60)));
        assert_eq!(mode_for_resolution(&modes, (800, 600), &current), None);
        assert_eq!(opt(1, 1, 59).rate_label(), "59.94 Hz");
        assert_eq!(ModeOption { refresh_den: 0, ..current }.rate_label(), "automatic");
    }

    #[test]
    fn validation_before_saving() {
        let named = |name: &str, hotkey: Option<&str>| Profile { name: name.into(), hotkey: hotkey.map(Into::into), displays: vec![] };
        let check = |profiles: Vec<Profile>| validate(&Config { confirm_revert_seconds: 0, profiles }).map_err(|(i, _)| i);
        assert_eq!(check(vec![named("A", Some("Ctrl+Alt+F9")), named("B", None), named("C", Some(" "))]), Ok(()));
        assert_eq!(check(vec![named("A", None), named("  ", None)]), Err(1));
        assert_eq!(check(vec![named("tv", None), named("TV ", None)]), Err(1));
        assert_eq!(check(vec![named(&"x".repeat(NAME_MAX_CHARS + 1), None)]), Err(0));
        assert_eq!(check(vec![named("A", Some("Q"))]), Err(0));
        assert_eq!(check(vec![named("A", Some("Ctrl+Alt+F9")), named("B", Some("strg+alt+f9"))]), Err(1));
    }
}
