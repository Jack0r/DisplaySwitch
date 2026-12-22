//! Reine Bearbeitungslogik für den Konfigurationsdialog (ohne Windows-Aufrufe): Hauptbildschirm,
//! Auflösung, Bildwiederholrate und Drehung ändern, Auswahl der Modi, Prüfung vor dem Speichern.

use crate::hotkeys;
use crate::profile::{Config, DisplayMode, NAME_MAX_CHARS, Profile, ProfileDisplay};

/// DISPLAYCONFIG_SCALING_PREFERRED: Windows wählt die Skalierung passend zur neuen Auflösung.
const SCALING_PREFERRED: u32 = 128;
/// DISPLAYCONFIG_SCANLINE_ORDERING_PROGRESSIVE
const SCAN_PROGRESSIVE: u32 = 1;
/// Raten, die näher beieinanderliegen, gelten als dieselbe. 59,94 und 60 Hz bleiben getrennt.
const SAME_RATE_HZ: f64 = 0.03;

/// Drehungen in der Reihenfolge von DISPLAYCONFIG_ROTATION (1 = keine), benannt wie in Windows.
pub const ROTATIONS: [&str; 4] = ["Querformat", "Hochformat", "Querformat (gedreht)", "Hochformat (gedreht)"];

/// Ein Modus, den ein Bildschirm anzeigen kann. Breite und Höhe gelten ohne Drehung.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ModeOption {
    pub width: u32,
    pub height: u32,
    pub refresh_num: u32,
    pub refresh_den: u32,
}

impl ModeOption {
    /// Aus den ganzzahligen Hz von EnumDisplaySettings. 23, 29, 59 und 119 stehen dort für die
    /// krummen Fernsehraten (59 = 60000/1001 = 59,94 Hz).
    pub fn from_whole_hz(width: u32, height: u32, hz: u32) -> Self {
        let (refresh_num, refresh_den) = match hz {
            23 | 29 | 59 | 119 => ((hz + 1) * 1000, 1001),
            _ => (hz, 1),
        };
        ModeOption { width, height, refresh_num, refresh_den }
    }

    /// Der im Profil gespeicherte Modus, ohne Drehung.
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
            return "automatisch".into();
        }
        let text = format!("{:.2}", self.hz());
        format!("{} Hz", text.trim_end_matches('0').trim_end_matches('.').replace('.', ","))
    }
}

/// Bei Hochformat (90° oder 270°) sind Breite und Höhe auf dem Desktop vertauscht.
fn turned(width: u32, height: u32, rotation: u32) -> (u32, u32) {
    if matches!(rotation, 2 | 4) { (height, width) } else { (width, height) }
}

/// Auswahl der Auflösungen, größte zuerst; `current` ist immer dabei.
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

/// Auswahl der Bildwiederholraten zur Auflösung von `current`, höchste zuerst; die von
/// `current` ist immer dabei, und zwar mit ihrem genauen Wert.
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

/// Modus für eine neu gewählte Auflösung: möglichst mit der bisherigen Rate, sonst mit der höchsten.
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

/// Zeigt der Bildschirm dasselbe Bild wie ein anderer im Profil? Dann teilen sich beide die Auflösung.
pub fn is_clone(p: &Profile, index: usize) -> bool {
    p.displays.iter().enumerate().any(|(j, d)| j != index && same_source(d, &p.displays[index]))
}

/// Verschiebt alle Bildschirme so, dass `index` bei (0,0) liegt und damit Hauptbildschirm ist.
/// Die Anordnung zueinander bleibt gleich.
pub fn set_primary(p: &mut Profile, index: usize) {
    let (x, y) = (p.displays[index].mode.x, p.displays[index].mode.y);
    for d in &mut p.displays {
        d.mode.x -= x;
        d.mode.y -= y;
    }
}

/// Setzt Auflösung und Bildwiederholrate. Das gespeicherte Signal-Timing passt dann nicht mehr
/// und entfällt, Windows bestimmt es beim Umschalten. Ist `new` wieder der ursprünglich
/// gespeicherte Modus, kommt auch dessen genaues Timing zurück.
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

/// Setzt die Drehung (1–4, siehe `ROTATIONS`). Das Timing bleibt, es gilt ohne Drehung.
pub fn set_rotation(p: &mut Profile, index: usize, rotation: u32) {
    let mut mode = p.displays[index].mode.clone();
    let native = ModeOption::of(&mode);
    mode.rotation = rotation;
    (mode.width, mode.height) = turned(native.width, native.height, rotation);
    replace_mode(p, index, mode);
}

/// Übernimmt den Modus und rückt die Nachbarn nach, damit weder Lücken noch Überlappungen
/// entstehen – solche Anordnungen lehnt Windows ab oder ändert sie nach eigenem Ermessen.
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

/// Hängen alle Bildschirme aneinander (Ecke genügt), ohne sich zu überlappen?
fn is_contiguous(displays: &[ProfileDisplay]) -> bool {
    // Gespiegelte Bildschirme belegen dieselbe Fläche und zählen einmal.
    let mut areas: Vec<&ProfileDisplay> = Vec::new();
    for d in displays {
        if !areas.iter().any(|a| same_source(a, d)) {
            areas.push(d);
        }
    }
    // Gemeinsame Länge je Achse: > 0 überlappt, 0 berührt, < 0 getrennt.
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

/// Notlösung: alle Bildschirme von links nach rechts nebeneinander, oben bündig.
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

/// Prüft alles, was im Dialog eingegeben werden kann. Fehler: betroffenes Profil und Meldung.
pub fn validate(cfg: &Config) -> Result<(), (usize, String)> {
    let mut names: Vec<&str> = Vec::new();
    let mut keys: Vec<(String, &str)> = Vec::new();
    for (i, p) in cfg.profiles.iter().enumerate() {
        let name = p.name.trim();
        if name.is_empty() {
            return Err((i, "Der Profilname darf nicht leer sein.".into()));
        }
        if name.chars().count() > NAME_MAX_CHARS {
            return Err((i, format!("Der Name ist zu lang (höchstens {NAME_MAX_CHARS} Zeichen).")));
        }
        if names.iter().any(|n| n.eq_ignore_ascii_case(name)) {
            return Err((i, format!("Den Profilnamen „{name}“ gibt es doppelt.")));
        }
        names.push(name);
        let Some(hk) = p.hotkey.as_deref().filter(|h| !h.trim().is_empty()) else { continue };
        hotkeys::parse(hk).map_err(|e| (i, format!("Tastenkürzel von „{name}“: {e}.")))?;
        let norm = hotkeys::normalize(hk);
        if let Some((_, other)) = keys.iter().find(|(k, _)| *k == norm) {
            return Err((i, format!("{hk} ist doppelt vergeben („{other}“ und „{name}“).")));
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
    fn hauptbildschirm_wechselt_ohne_die_anordnung_zu_aendern() {
        let mut p = profile(vec![display(0, 0, 0, 1920, 1080), display(1, 1920, -100, 3840, 2160)]);
        set_primary(&mut p, 1);
        assert_eq!(rects(&p), [(-1920, 100, 1920, 1080), (0, 0, 3840, 2160)]);
        assert!(!p.displays[0].mode.is_primary() && p.displays[1].mode.is_primary());
    }

    #[test]
    fn neue_aufloesung_verwirft_timing_und_rueckt_nachbarn_nach() {
        let mut p = profile(vec![display(0, 0, 0, 3840, 2160), display(1, 3840, 0, 1920, 1080), display(2, -1280, 0, 1280, 1024)]);
        let original = p.displays[0].mode.clone();
        set_mode(&mut p, 0, opt(1920, 1080, 120), &original);
        assert_eq!(rects(&p), [(0, 0, 1920, 1080), (1920, 0, 1920, 1080), (-1280, 0, 1280, 1024)]);
        let m = &p.displays[0].mode;
        assert_eq!((m.signal, m.scaling, m.refresh_num, m.refresh_den), (None, SCALING_PREFERRED, 120, 1));
        assert!(p.displays[1].mode.signal.is_some(), "andere Bildschirme behalten ihr Timing");
        // Zurück zum gespeicherten Modus: alles wie vorher, auch das Timing.
        set_mode(&mut p, 0, ModeOption::of(&original), &original);
        assert_eq!(p.displays[0].mode, original);
        assert_eq!(p.displays[1].mode.x, 3840);
    }

    #[test]
    fn nur_andere_rate_behaelt_skalierung() {
        let mut p = profile(vec![display(0, 0, 0, 1920, 1080)]);
        let original = p.displays[0].mode.clone();
        set_mode(&mut p, 0, opt(1920, 1080, 120), &original);
        assert_eq!((p.displays[0].mode.scaling, p.displays[0].mode.signal), (1, None));
    }

    #[test]
    fn drehung_vertauscht_breite_und_hoehe_und_behaelt_timing() {
        let mut p = profile(vec![display(0, 0, 0, 1920, 1080), display(1, 1920, 0, 1920, 1080)]);
        let before = p.clone();
        set_rotation(&mut p, 0, 2);
        assert_eq!(rects(&p), [(0, 0, 1080, 1920), (1080, 0, 1920, 1080)]);
        assert!(p.displays[0].mode.signal.is_some());
        assert_eq!(ModeOption::of(&p.displays[0].mode), opt(1920, 1080, 60));
        // Von Hochformat zu gedrehtem Hochformat ändert sich die Fläche nicht.
        set_rotation(&mut p, 0, 4);
        assert_eq!(rects(&p)[0], (0, 0, 1080, 1920));
        // Auflösung im Hochformat: Fläche bleibt hochkant.
        let original = p.displays[0].mode.clone();
        set_mode(&mut p, 0, opt(2560, 1440, 60), &original);
        assert_eq!(rects(&p), [(0, 0, 1440, 2560), (1440, 0, 1920, 1080)]);
        set_mode(&mut p, 0, opt(1920, 1080, 60), &original);
        set_rotation(&mut p, 0, 1);
        assert_eq!(p, before);
    }

    #[test]
    fn zerrissene_anordnung_wird_nebeneinander_gelegt() {
        // Der rechte Nachbar hängt nur am unteren Teil des 4K-Bildschirms.
        let mut p = profile(vec![display(1, 3840, 1500, 1920, 1080), display(0, 0, 0, 3840, 2160)]);
        set_primary(&mut p, 0);
        let original = p.displays[1].mode.clone();
        set_mode(&mut p, 1, opt(1920, 1080, 60), &original);
        assert_eq!(rects(&p), [(0, 0, 1920, 1080), (-1920, 0, 1920, 1080)]);
        assert!(is_contiguous(&p.displays));
    }

    #[test]
    fn zusammenhang() {
        let a = display(0, 0, 0, 100, 100);
        assert!(is_contiguous(&[]));
        assert!(is_contiguous(&[a.clone(), display(1, 100, 100, 50, 50)]), "Ecke genügt");
        assert!(!is_contiguous(&[a.clone(), display(1, 101, 0, 50, 50)]), "Lücke");
        assert!(!is_contiguous(&[a.clone(), display(1, 99, 0, 50, 50)]), "Überlappung");
        assert!(is_contiguous(&[a.clone(), a]), "gespiegelt ist keine Überlappung");
    }

    #[test]
    fn gespiegelte_bildschirme_werden_erkannt() {
        let p = profile(vec![display(0, 0, 0, 100, 100), display(0, 0, 0, 100, 100), display(1, 100, 0, 100, 100)]);
        assert_eq!([0, 1, 2].map(|i| is_clone(&p, i)), [true, true, false]);
    }

    #[test]
    fn auswahl_der_modi() {
        let modes = [opt(1920, 1080, 59), opt(1920, 1080, 60), opt(3840, 2160, 60), opt(1920, 1080, 120), opt(3840, 2160, 30)];
        let current = ModeOption { width: 1920, height: 1080, refresh_num: 59951, refresh_den: 1000 };
        let labels: Vec<_> = resolutions(&modes, &current).iter().map(ModeOption::resolution_label).collect();
        assert_eq!(labels, ["3840 × 2160", "1920 × 1080"]);
        // Die gespeicherte Rate ersetzt die fast gleiche aus der Liste, 60 Hz bleibt eigenständig.
        let labels: Vec<_> = rates(&modes, &current).iter().map(ModeOption::rate_label).collect();
        assert_eq!(labels, ["120 Hz", "60 Hz", "59,95 Hz"]);
        // Neue Auflösung: gleiche Rate, wenn vorhanden, sonst die höchste.
        assert_eq!(mode_for_resolution(&modes, (3840, 2160), &opt(1920, 1080, 30)), Some(opt(3840, 2160, 30)));
        assert_eq!(mode_for_resolution(&modes, (3840, 2160), &opt(1920, 1080, 120)), Some(opt(3840, 2160, 60)));
        assert_eq!(mode_for_resolution(&modes, (800, 600), &current), None);
        assert_eq!(opt(1, 1, 59).rate_label(), "59,94 Hz");
        assert_eq!(ModeOption { refresh_den: 0, ..current }.rate_label(), "automatisch");
    }

    #[test]
    fn pruefung_vor_dem_speichern() {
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
