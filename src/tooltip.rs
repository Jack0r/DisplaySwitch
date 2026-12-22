//! Eigener Tooltip für das Tray-Symbol. Der eingebaute fasst nur 127 Zeichen, zu wenig für die
//! Bildschirme des aktiven Profils und alle Tastenkürzel.

use crate::profile::{Config, Profile};
use crate::{commands, ui};
use std::cell::Cell;
use std::ptr::{null, null_mut};
use windows_sys::Win32::Foundation::*;
use windows_sys::Win32::Graphics::Gdi::*;
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::UI::Controls::*;
use windows_sys::Win32::UI::HiDpi::{GetDpiForWindow, SystemParametersInfoForDpi};
use windows_sys::Win32::UI::WindowsAndMessaging::*;

/// So viele weitere Profile werden aufgezählt, damit der Tooltip auf den Bildschirm passt.
const MAX_OTHERS: usize = 12;
/// Breiteste Zeile bei 96 dpi; längere werden umbrochen.
const MAX_WIDTH: i32 = 480;

/// Text zum aktiven Profil (mit Bildschirmen) und zu den weiteren Profilen, je mit Tastenkürzel.
pub fn text(cfg: &Config, active: Option<usize>) -> String {
    if cfg.profiles.is_empty() {
        return "Noch keine Profile. Rechtsklick → „Als Profil speichern…“".into();
    }
    let mut lines = Vec::new();
    match active.and_then(|i| cfg.profiles.get(i)) {
        Some(p) => {
            lines.push(format!("Aktiv: {}", with_hotkey(p)));
            lines.extend(p.displays.iter().map(|d| format!("• {}", commands::monitor_label(d))));
        }
        None => lines.push("Kein gespeichertes Profil aktiv".into()),
    }
    let others: Vec<&Profile> = cfg.profiles.iter().enumerate().filter(|(i, _)| Some(*i) != active).map(|(_, p)| p).collect();
    if !others.is_empty() {
        lines.push(String::new());
        lines.push(if active.is_some() { "Weitere Profile:" } else { "Profile:" }.into());
        lines.extend(others.iter().take(MAX_OTHERS).map(|p| format!("• {}", with_hotkey(p))));
        if others.len() > MAX_OTHERS {
            lines.push(format!("… und {} weitere", others.len() - MAX_OTHERS));
        }
    }
    lines.join("\r\n")
}

fn with_hotkey(p: &Profile) -> String {
    match p.hotkey.as_deref().map(str::trim).filter(|h| !h.is_empty()) {
        Some(h) => format!("{} ({h})", p.name),
        None => format!("{} (kein Tastenkürzel)", p.name),
    }
}

/// Obere linke Ecke: mittig über `icon`, sonst darunter, immer innerhalb von `work`.
fn position(icon: &RECT, size: (i32, i32), work: &RECT, gap: i32) -> (i32, i32) {
    let (w, h) = size;
    let x = (icon.left + icon.right - w) / 2;
    let above = icon.top - gap - h;
    let y = if above >= work.top { above } else { icon.bottom + gap };
    (x.min(work.right - w).max(work.left), y.min(work.bottom - h).max(work.top))
}

thread_local! {
    /// Offenes Tooltip-Fenster und seine Schrift. Beides gibt es nur, solange es sichtbar ist.
    static OPEN: Cell<Option<(HWND, HFONT)>> = const { Cell::new(None) };
}

/// Zeigt den Tooltip am Symbol, ohne bekannte Lage am Mauszeiger.
#[allow(clippy::not_unsafe_ptr_arg_deref)] // `owner` geht nur an Windows
pub fn show(owner: HWND, text: &str, icon: Option<RECT>) {
    hide();
    unsafe {
        let icon = icon.unwrap_or_else(|| {
            let mut pt = POINT { x: 0, y: 0 };
            GetCursorPos(&mut pt);
            RECT { left: pt.x, top: pt.y, right: pt.x, bottom: pt.y }
        });
        let icc = INITCOMMONCONTROLSEX { dwSize: size_of::<INITCOMMONCONTROLSEX>() as u32, dwICC: ICC_BAR_CLASSES };
        InitCommonControlsEx(&icc);
        // Gleich am Symbol anlegen, damit Windows die Skalierung des richtigen Bildschirms nennt.
        let tip = CreateWindowExW(
            WS_EX_TOPMOST | WS_EX_NOACTIVATE,
            TOOLTIPS_CLASSW,
            null(),
            WS_POPUP | TTS_NOPREFIX | TTS_ALWAYSTIP,
            icon.left,
            icon.top,
            0,
            0,
            owner,
            null_mut(),
            GetModuleHandleW(null()),
            null(),
        );
        if tip.is_null() {
            return;
        }
        let dpi = match GetDpiForWindow(tip) {
            0 => 96,
            d => d,
        };
        let px = |v: i32| v * dpi as i32 / 96;
        let mut metrics: NONCLIENTMETRICSW = std::mem::zeroed();
        metrics.cbSize = size_of::<NONCLIENTMETRICSW>() as u32;
        SystemParametersInfoForDpi(SPI_GETNONCLIENTMETRICS, metrics.cbSize, (&mut metrics as *mut NONCLIENTMETRICSW).cast(), 0, dpi);
        let font = CreateFontIndirectW(&metrics.lfStatusFont);
        OPEN.set(Some((tip, font)));
        SendMessageW(tip, WM_SETFONT, font as usize, 0);
        SendMessageW(tip, TTM_SETMAXTIPWIDTH, 0, px(MAX_WIDTH) as isize);

        let mut text = ui::wide(text);
        let mut tool: TTTOOLINFOW = std::mem::zeroed();
        tool.cbSize = size_of::<TTTOOLINFOW>() as u32;
        tool.uFlags = TTF_TRACK | TTF_ABSOLUTE;
        tool.hwnd = owner;
        tool.lpszText = text.as_mut_ptr();
        let tool_ptr = &tool as *const TTTOOLINFOW as isize;
        SendMessageW(tip, TTM_ADDTOOLW, 0, tool_ptr);

        // Erst anzeigen, dann verschieben: die Größe steht erst mit dem Text im Fenster fest.
        // Gezeichnet wird es ohnehin erst danach.
        let track = |x: i32, y: i32| {
            // Beide Koordinaten in einem Wert; Bildschirme links vom Hauptbildschirm sind negativ.
            SendMessageW(tip, TTM_TRACKPOSITION, 0, ((y as u16 as u32) << 16 | x as u16 as u32) as isize);
        };
        track(icon.left, icon.top);
        SendMessageW(tip, TTM_TRACKACTIVATE, 1, tool_ptr);
        let mut rect = icon;
        GetWindowRect(tip, &mut rect);
        let mut monitor: MONITORINFO = std::mem::zeroed();
        monitor.cbSize = size_of::<MONITORINFO>() as u32;
        GetMonitorInfoW(MonitorFromRect(&icon, MONITOR_DEFAULTTONEAREST), &mut monitor);
        let (x, y) = position(&icon, (rect.right - rect.left, rect.bottom - rect.top), &monitor.rcWork, px(8));
        track(x, y);
    }
}

pub fn hide() {
    if let Some((tip, font)) = OPEN.take() {
        unsafe {
            DestroyWindow(tip);
            DeleteObject(font);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::profile::{DisplayMode, MonitorId, ProfileDisplay};

    fn profile(name: &str, hotkey: Option<&str>) -> Profile {
        let display = ProfileDisplay {
            monitor: MonitorId { name: format!("{name}-Schirm"), output_technology: 5, ..Default::default() },
            mode: DisplayMode { width: 3840, height: 2160, refresh_num: 120, refresh_den: 1, ..Default::default() },
            ..Default::default()
        };
        Profile { name: name.into(), hotkey: hotkey.map(String::from), displays: vec![display] }
    }

    fn config(profiles: Vec<Profile>) -> Config {
        Config { confirm_revert_seconds: 0, profiles }
    }

    #[test]
    fn aktives_profil_mit_details_und_weitere_mit_kuerzel() {
        let cfg = config(vec![profile("Monitor", Some("Ctrl+F1")), profile("TV", Some("Ctrl+F2")), profile("Beide", Some(" "))]);
        let details = commands::monitor_label(&cfg.profiles[1].displays[0]);
        assert_eq!(
            text(&cfg, Some(1)),
            format!(
                "Aktiv: TV (Ctrl+F2)\r\n• {details}\r\n\r\nWeitere Profile:\r\n• Monitor (Ctrl+F1)\r\n• Beide (kein Tastenkürzel)"
            )
        );
        // Ohne aktives Profil stehen alle in der Liste.
        assert_eq!(
            text(&cfg, None),
            "Kein gespeichertes Profil aktiv\r\n\r\nProfile:\r\n• Monitor (Ctrl+F1)\r\n• TV (Ctrl+F2)\r\n• Beide (kein Tastenkürzel)"
        );
    }

    #[test]
    fn einziges_oder_kein_profil() {
        assert!(!text(&config(vec![profile("TV", None)]), Some(0)).contains("Weitere"));
        assert!(text(&Config::default(), None).starts_with("Noch keine Profile"));
    }

    #[test]
    fn lange_liste_wird_gekuerzt() {
        let many = |n: usize| config((0..n).map(|i| profile(&format!("P{i}"), None)).collect());
        assert!(text(&many(MAX_OTHERS + 3), Some(0)).ends_with("… und 2 weitere"));
        assert!(!text(&many(MAX_OTHERS + 1), Some(0)).contains("… und"));
    }

    #[test]
    fn position_bleibt_auf_dem_bildschirm() {
        let work = RECT { left: 0, top: 0, right: 1920, bottom: 1040 };
        // Taskleiste unten, Symbol nahe am rechten Rand.
        let icon = RECT { left: 1880, top: 1048, right: 1904, bottom: 1072 };
        assert_eq!(position(&icon, (300, 100), &work, 8), (1620, 940));
        // Taskleiste oben: darunter.
        let work = RECT { left: 0, top: 40, right: 1920, bottom: 1080 };
        let icon = RECT { left: 1000, top: 8, right: 1024, bottom: 32 };
        assert_eq!(position(&icon, (300, 100), &work, 8), (862, 40));
        // Bildschirm links vom Hauptbildschirm.
        let work = RECT { left: -1920, top: 0, right: 0, bottom: 1040 };
        let icon = RECT { left: -1918, top: 1048, right: -1894, bottom: 1072 };
        assert_eq!(position(&icon, (300, 100), &work, 8), (-1920, 940));
    }
}
