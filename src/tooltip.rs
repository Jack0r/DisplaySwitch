//! Custom tooltip for the tray icon. The built-in one only holds 127 characters, too few for the
//! displays of the active profile and all hotkeys.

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

/// How many other profiles are listed, so that the tooltip fits on the screen.
const MAX_OTHERS: usize = 12;
/// Widest line at 96 dpi; longer ones are wrapped.
const MAX_WIDTH: i32 = 480;

/// Text for the active profile (with displays) and the other profiles, each with its hotkey.
pub fn text(cfg: &Config, active: Option<usize>) -> String {
    if cfg.profiles.is_empty() {
        return "No profiles yet. Right-click → “Save as profile…”".into();
    }
    let mut lines = Vec::new();
    match active.and_then(|i| cfg.profiles.get(i)) {
        Some(p) => {
            lines.push(format!("Active: {}", with_hotkey(p)));
            lines.extend(p.displays.iter().map(|d| format!("• {}", commands::monitor_label(d))));
        }
        None => lines.push("No saved profile active".into()),
    }
    let others: Vec<&Profile> = cfg.profiles.iter().enumerate().filter(|(i, _)| Some(*i) != active).map(|(_, p)| p).collect();
    if !others.is_empty() {
        lines.push(String::new());
        lines.push(if active.is_some() { "Other profiles:" } else { "Profiles:" }.into());
        lines.extend(others.iter().take(MAX_OTHERS).map(|p| format!("• {}", with_hotkey(p))));
        if others.len() > MAX_OTHERS {
            lines.push(format!("… and {} more", others.len() - MAX_OTHERS));
        }
    }
    lines.join("\r\n")
}

fn with_hotkey(p: &Profile) -> String {
    match p.hotkey.as_deref().map(str::trim).filter(|h| !h.is_empty()) {
        Some(h) => format!("{} ({h})", p.name),
        None => format!("{} (no hotkey)", p.name),
    }
}

/// Top left corner: centered above `icon`, otherwise below, always inside `work`.
fn position(icon: &RECT, size: (i32, i32), work: &RECT, gap: i32) -> (i32, i32) {
    let (w, h) = size;
    let x = (icon.left + icon.right - w) / 2;
    let above = icon.top - gap - h;
    let y = if above >= work.top { above } else { icon.bottom + gap };
    (x.min(work.right - w).max(work.left), y.min(work.bottom - h).max(work.top))
}

thread_local! {
    /// Open tooltip window and its font. Both exist only while it is visible.
    static OPEN: Cell<Option<(HWND, HFONT)>> = const { Cell::new(None) };
}

/// Shows the tooltip at the icon, or at the mouse pointer if the icon position is unknown.
#[allow(clippy::not_unsafe_ptr_arg_deref)] // `owner` is only passed to Windows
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
        // Create it at the icon right away so that Windows reports the scaling of the right display.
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

        // Show first, then move: the size is only known once the text is in the window.
        // It is not painted until afterwards anyway.
        let track = |x: i32, y: i32| {
            // Both coordinates in one value; displays left of the primary one are negative.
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
            monitor: MonitorId { name: format!("{name} screen"), output_technology: 5, ..Default::default() },
            mode: DisplayMode { width: 3840, height: 2160, refresh_num: 120, refresh_den: 1, ..Default::default() },
            ..Default::default()
        };
        Profile { name: name.into(), hotkey: hotkey.map(String::from), displays: vec![display] }
    }

    fn config(profiles: Vec<Profile>) -> Config {
        Config { confirm_revert_seconds: 0, profiles }
    }

    #[test]
    fn active_profile_with_details_and_others_with_hotkey() {
        let cfg = config(vec![profile("Monitor", Some("Ctrl+F1")), profile("TV", Some("Ctrl+F2")), profile("Both", Some(" "))]);
        let details = commands::monitor_label(&cfg.profiles[1].displays[0]);
        assert_eq!(
            text(&cfg, Some(1)),
            format!(
                "Active: TV (Ctrl+F2)\r\n• {details}\r\n\r\nOther profiles:\r\n• Monitor (Ctrl+F1)\r\n• Both (no hotkey)"
            )
        );
        // Without an active profile, all of them are in the list.
        assert_eq!(
            text(&cfg, None),
            "No saved profile active\r\n\r\nProfiles:\r\n• Monitor (Ctrl+F1)\r\n• TV (Ctrl+F2)\r\n• Both (no hotkey)"
        );
    }

    #[test]
    fn single_or_no_profile() {
        assert!(!text(&config(vec![profile("TV", None)]), Some(0)).contains("Other"));
        assert!(text(&Config::default(), None).starts_with("No profiles yet"));
    }

    #[test]
    fn long_list_is_shortened() {
        let many = |n: usize| config((0..n).map(|i| profile(&format!("P{i}"), None)).collect());
        assert!(text(&many(MAX_OTHERS + 3), Some(0)).ends_with("… and 2 more"));
        assert!(!text(&many(MAX_OTHERS + 1), Some(0)).contains("… and"));
    }

    #[test]
    fn position_stays_on_the_screen() {
        let work = RECT { left: 0, top: 0, right: 1920, bottom: 1040 };
        // Taskbar at the bottom, icon close to the right edge.
        let icon = RECT { left: 1880, top: 1048, right: 1904, bottom: 1072 };
        assert_eq!(position(&icon, (300, 100), &work, 8), (1620, 940));
        // Taskbar at the top: below it.
        let work = RECT { left: 0, top: 40, right: 1920, bottom: 1080 };
        let icon = RECT { left: 1000, top: 8, right: 1024, bottom: 32 };
        assert_eq!(position(&icon, (300, 100), &work, 8), (862, 40));
        // Display left of the primary one.
        let work = RECT { left: -1920, top: 0, right: 0, bottom: 1040 };
        let icon = RECT { left: -1918, top: 1048, right: -1894, bottom: 1072 };
        assert_eq!(position(&icon, (300, 100), &work, 8), (-1920, 940));
    }
}
