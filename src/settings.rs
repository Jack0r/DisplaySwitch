//! “Settings” dialog: profiles and general settings in one window.
//!
//! It edits a copy and writes only on “Save”. The state lives in a thread_local; borrows are never
//! held across calls to controls, because those can call the window procedure
//! again.

use crate::apply::{self, Screen};
use crate::edit::{self, ModeOption};
use crate::profile::{self, Config, NAME_MAX_CHARS, Profile, ProfileDisplay};
use crate::{ccd, hotkeys, ui, update};
use std::cell::{Cell, RefCell};
use std::path::{Path, PathBuf};
use std::ptr::{null, null_mut};
use windows_sys::Win32::Foundation::*;
use windows_sys::Win32::Graphics::Gdi::*;
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::UI::Controls::{
    BST_CHECKED, HKM_GETHOTKEY, HKM_SETHOTKEY, ICC_HOTKEY_CLASS, ICC_LINK_CLASS, INITCOMMONCONTROLSEX,
    InitCommonControlsEx, NM_CLICK, NM_RETURN, NMHDR, NMLINK,
};
use windows_sys::Win32::UI::HiDpi::{AdjustWindowRectExForDpi, GetDpiForWindow, SystemParametersInfoForDpi};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{EnableWindow, GetFocus, SetFocus};
use windows_sys::Win32::UI::WindowsAndMessaging::*;

/// How the dialog was closed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Closed {
    Cancelled,
    Saved,
    /// The user wants to open the JSON file instead.
    OpenJson,
}

const ID_LIST: i32 = 100;
const ID_UP: i32 = 101;
const ID_DOWN: i32 = 102;
const ID_DELETE: i32 = 103;
const ID_NAME: i32 = 110;
const ID_HOTKEY: i32 = 111;
const ID_HOTKEY_CLEAR: i32 = 112;
const ID_HOTKEY_INFO: i32 = 113;
const ID_PRIMARY: i32 = 120;
const ID_SCREEN: i32 = 121;
const ID_RESOLUTION: i32 = 122;
const ID_RATE: i32 = 123;
const ID_ROTATION: i32 = 124;
const ID_SCREEN_INFO: i32 = 125;
const ID_CONFIRM: i32 = 130;
const ID_SECONDS: i32 = 131;
const ID_AUTOSTART: i32 = 132;
const ID_UPDATES: i32 = 133;
const ID_JSON: i32 = 140;
const ID_ABOUT: i32 = 141;

/// Controls that only make sense with a selected profile.
const PROFILE_CONTROLS: [i32; 5] = [ID_DELETE, ID_NAME, ID_HOTKEY, ID_HOTKEY_CLEAR, ID_SCREEN];

/// Suggested value when the prompt is switched on in the dialog.
const DEFAULT_CONFIRM_SECONDS: u32 = 15;
const MAX_CONFIRM_SECONDS: u32 = 999;

// From WinUser.h; windows-sys lacks them or has them in other modules.
const EM_LIMITTEXT: u32 = 0x00C5;
const SS_NOPREFIX: u32 = 0x80;
const SS_ETCHEDHORZ: u32 = 0x10;

const PROJECT_URL: &str = "https://github.com/Jack0r/DisplaySwitch";

/// Version and license, with links in the markup of the SysLink control.
fn about_text() -> String {
    format!(
        "{} {} – Copyright © 2026 Robin Hielscher\n\
         Free software under the <a href=\"{PROJECT_URL}/blob/master/LICENSE\">GNU GPL 3.0</a>, without any warranty – \
         <a href=\"{PROJECT_URL}/blob/master/THIRD-PARTY-LICENSES.txt\">Third-party licenses</a> – \
         <a href=\"{PROJECT_URL}\">Source code</a>",
        ui::APP_TITLE,
        update::CURRENT_VERSION
    )
}

struct Entry {
    profile: Profile,
    /// Displays as saved, to restore the exact timing when the old mode is chosen again.
    saved: Vec<ProfileDisplay>,
}

struct Dialog {
    hwnd: HWND,
    path: PathBuf,
    /// State of the file when opened, to notice changes made elsewhere.
    loaded: Config,
    entries: Vec<Entry>,
    screens: Vec<Screen>,
    autostart: bool,
    /// Selected profile and the display within it.
    current: usize,
    screen: usize,
    /// Entries of the two drop-down lists, in list order.
    resolutions: Vec<ModeOption>,
    rates: Vec<ModeOption>,
    hotkey_free: fn(&str) -> bool,
    closed: Closed,
}

thread_local! {
    static DIALOG: RefCell<Option<Dialog>> = const { RefCell::new(None) };
    static OPEN: Cell<bool> = const { Cell::new(false) };
    /// While the code itself fills fields, their change notifications are not user input.
    static FILLING: Cell<bool> = const { Cell::new(false) };
}

fn with<R>(f: impl FnOnce(&mut Dialog) -> R) -> R {
    DIALOG.with(|d| f(d.borrow_mut().as_mut().expect("dialog state missing")))
}

fn with_profile<R>(f: impl FnOnce(&mut Profile) -> R) -> Option<R> {
    with(|d| d.entries.get_mut(d.current).map(|e| f(&mut e.profile)))
}

fn filling(f: impl FnOnce()) {
    let before = FILLING.replace(true);
    f();
    FILLING.set(before);
}

// ---------------------------------------------------------------------------------------------
// Talking to the controls

fn item(id: i32) -> HWND {
    let hwnd = with(|d| d.hwnd);
    unsafe { GetDlgItem(hwnd, id) }
}

fn send(id: i32, msg: u32, wparam: usize, lparam: isize) -> isize {
    unsafe { SendMessageW(item(id), msg, wparam, lparam) }
}

fn set_text(id: i32, text: &str) {
    unsafe { SetWindowTextW(item(id), ui::wide(text).as_ptr()) };
}

fn text(id: i32) -> String {
    let mut buf = [0u16; NAME_MAX_CHARS + 1];
    let n = unsafe { GetWindowTextW(item(id), buf.as_mut_ptr(), buf.len() as i32) };
    String::from_utf16_lossy(&buf[..n.max(0) as usize])
}

fn enable(id: i32, on: bool) {
    unsafe { EnableWindow(item(id), on as BOOL) };
}

fn is_checked(id: i32) -> bool {
    send(id, BM_GETCHECK, 0, 0) == BST_CHECKED as isize
}

fn set_checked(id: i32, on: bool) {
    send(id, BM_SETCHECK, on as usize, 0);
}

fn fill_combo(id: i32, labels: impl IntoIterator<Item = String>, selected: Option<usize>) {
    send(id, CB_RESETCONTENT, 0, 0);
    for label in labels {
        send(id, CB_ADDSTRING, 0, ui::wide(&label).as_ptr() as isize);
    }
    send(id, CB_SETCURSEL, selected.unwrap_or(usize::MAX), 0);
}

fn combo_selection(id: i32) -> Option<usize> {
    usize::try_from(send(id, CB_GETCURSEL, 0, 0)).ok()
}

fn alert(message: &str) {
    let hwnd = with(|d| d.hwnd);
    unsafe {
        MessageBoxW(hwnd, ui::wide(message).as_ptr(), ui::wide(ui::APP_TITLE).as_ptr(), MB_OK | MB_ICONWARNING);
    }
}

fn ask(question: &str) -> bool {
    ui::confirm(with(|d| d.hwnd), question)
}

// ---------------------------------------------------------------------------------------------
// Filling the display from the state

fn show_list() {
    let (names, current) = with(|d| (d.entries.iter().map(|e| e.profile.name.clone()).collect::<Vec<_>>(), d.current));
    filling(|| {
        send(ID_LIST, LB_RESETCONTENT, 0, 0);
        for n in &names {
            send(ID_LIST, LB_ADDSTRING, 0, ui::wide(n).as_ptr() as isize);
        }
        send(ID_LIST, LB_SETCURSEL, current, 0);
    });
    enable(ID_UP, current > 0 && !names.is_empty());
    enable(ID_DOWN, current + 1 < names.len());
}

fn show_profile() {
    let profile = with_profile(|p| p.clone());
    for id in PROFILE_CONTROLS {
        enable(id, profile.is_some());
    }
    let p = profile.unwrap_or_default();
    filling(|| {
        set_text(ID_NAME, &p.name);
        let field = p.hotkey.as_deref().and_then(|h| hotkeys::parse(h).ok()).map_or(0, |(m, vk)| hotkeys::to_hotkey_field(m, vk));
        send(ID_HOTKEY, HKM_SETHOTKEY, field as usize, 0);
        let labels: Vec<String> = p.displays.iter().map(screen_label).collect();
        let primary = p.displays.iter().position(|d| d.mode.is_primary());
        fill_combo(ID_PRIMARY, labels.clone(), primary);
        fill_combo(ID_SCREEN, labels, (!p.displays.is_empty()).then(|| with(|d| d.screen)));
    });
    enable(ID_PRIMARY, p.displays.len() > 1);
    show_hotkey_info("");
    show_screen();
}

fn screen_label(d: &ProfileDisplay) -> String {
    let name = if d.monitor.name.is_empty() { "Unnamed" } else { &d.monitor.name };
    format!("{name} ({})", ccd::output_technology_name(d.monitor.output_technology))
}

fn show_hotkey_info(problem: &str) {
    let current = with_profile(|p| p.hotkey.clone().filter(|h| !h.trim().is_empty()));
    let info = match current {
        None => String::new(),
        Some(None) => "No hotkey assigned.".into(),
        Some(Some(h)) => format!("Hotkey: {h}"),
    };
    set_text(ID_HOTKEY_INFO, if problem.is_empty() { &info } else { problem });
}

/// Fills resolution, rate and rotation for the selected display.
fn show_screen() {
    struct View {
        resolutions: Vec<ModeOption>,
        rates: Vec<ModeOption>,
        mode: ModeOption,
        rotation: u32,
        info: &'static str,
        clone: bool,
    }
    let view = with(|d| {
        let p = &d.entries.get(d.current)?.profile;
        let display = p.displays.get(d.screen)?;
        let mode = ModeOption::of(&display.mode);
        let found = apply::match_screens(p, &d.screens)[d.screen];
        let clone = edit::is_clone(p, d.screen);
        let mut modes = found.map(|s| s.modes.clone()).unwrap_or_default();
        // The saved mode stays selectable even if another one is already selected.
        if let Some(saved) = d.entries[d.current].saved.get(d.screen) {
            modes.insert(0, ModeOption::of(&saved.mode));
        }
        let view = View {
            resolutions: edit::resolutions(&modes, &mode),
            rates: edit::rates(&modes, &mode),
            mode,
            rotation: display.mode.rotation,
            info: match found {
                _ if clone => "Mirrored display: the settings apply to both and can only be changed in Windows.",
                None => "This display is currently disconnected or switched off, so Windows does not report its resolutions.",
                Some(s) if !s.active => {
                    "This display is currently not active. For the full list, first switch to a profile that uses it."
                }
                Some(_) => "Changes take effect the next time you switch to this profile.",
            },
            clone,
        };
        d.resolutions = view.resolutions.clone();
        d.rates = view.rates.clone();
        Some(view)
    });
    for id in [ID_RESOLUTION, ID_RATE, ID_ROTATION] {
        enable(id, view.as_ref().is_some_and(|v| !v.clone));
    }
    filling(|| match &view {
        Some(v) => {
            let resolution = v.resolutions.iter().position(|m| m.resolution() == v.mode.resolution());
            fill_combo(ID_RESOLUTION, v.resolutions.iter().map(ModeOption::resolution_label), resolution);
            fill_combo(ID_RATE, v.rates.iter().map(ModeOption::rate_label), v.rates.iter().position(|m| *m == v.mode));
            fill_combo(ID_ROTATION, edit::ROTATIONS.map(String::from), (v.rotation as usize).checked_sub(1));
            set_text(ID_SCREEN_INFO, v.info);
        }
        None => {
            for id in [ID_RESOLUTION, ID_RATE, ID_ROTATION] {
                fill_combo(id, [], None);
            }
            let empty = with(|d| d.entries.is_empty());
            set_text(
                ID_SCREEN_INFO,
                if empty { "No profiles yet. Create one with “Save as profile…” in the tray menu." } else { "" },
            );
        }
    });
}

// ---------------------------------------------------------------------------------------------
// Input

fn select_profile(index: usize) {
    with(|d| {
        d.current = index.min(d.entries.len().saturating_sub(1));
        d.screen = 0;
    });
    show_list();
    show_profile();
}

fn move_profile(down: bool) {
    let moved = with(|d| {
        let target = if down { d.current + 1 } else { d.current.wrapping_sub(1) };
        if target >= d.entries.len() {
            return false;
        }
        d.entries.swap(d.current, target);
        d.current = target;
        true
    });
    if moved {
        show_list();
        // At the end of the list the button is now disabled and would otherwise lose the keyboard focus.
        unsafe { SetFocus(item(ID_LIST)) };
    }
}

fn delete_profile() {
    let Some(name) = with_profile(|p| p.name.clone()) else { return };
    if !ask(&format!("Delete profile “{name}”?\n\nThis only becomes final when you click “Save”.")) {
        return;
    }
    let index = with(|d| {
        d.entries.remove(d.current);
        d.current
    });
    select_profile(index);
    unsafe { SetFocus(item(ID_LIST)) };
}

fn name_edited() {
    let name = text(ID_NAME);
    with_profile(|p| p.name = name);
    show_list();
}

fn hotkey_edited() {
    let value = send(ID_HOTKEY, HKM_GETHOTKEY, 0, 0) as u32 & 0xFFFF;
    let hotkey = match hotkeys::from_hotkey_field(value) {
        None => None,
        Some((mods, vk)) => match hotkeys::format(mods, vk) {
            Some(text) => Some(text),
            None => {
                show_hotkey_info("This key cannot be used. Keeping the previous hotkey.");
                return;
            }
        },
    };
    let problem = hotkey.as_deref().and_then(|h| hotkeys::parse(h).err()).unwrap_or_default();
    with_profile(|p| p.hotkey = hotkey);
    show_hotkey_info(&problem);
}

fn clear_hotkey() {
    with_profile(|p| p.hotkey = None);
    filling(|| {
        send(ID_HOTKEY, HKM_SETHOTKEY, 0, 0);
    });
    show_hotkey_info("");
}

/// Changes the selected display of the profile: profile, index and the saved state.
fn change_screen(f: impl FnOnce(&mut Profile, usize, &ProfileDisplay)) {
    with(|d| {
        let screen = d.screen;
        if let Some(e) = d.entries.get_mut(d.current)
            && let Some(saved) = e.saved.get(screen)
        {
            f(&mut e.profile, screen, saved);
        }
    });
    show_screen();
}

fn resolution_chosen(index: usize) {
    let Some(new) = with(|d| {
        let wanted = d.resolutions.get(index)?.resolution();
        let e = d.entries.get(d.current)?;
        let previous = ModeOption::of(&e.profile.displays.get(d.screen)?.mode);
        if wanted == previous.resolution() {
            return None;
        }
        let mut modes = vec![ModeOption::of(&e.saved.get(d.screen)?.mode)];
        if let Some(s) = apply::match_screens(&e.profile, &d.screens)[d.screen] {
            modes.extend(&s.modes);
        }
        edit::mode_for_resolution(&modes, wanted, &previous)
    }) else {
        return;
    };
    change_screen(|p, i, saved| edit::set_mode(p, i, new, &saved.mode));
}

fn rate_chosen(index: usize) {
    if let Some(new) = with(|d| d.rates.get(index).copied()) {
        change_screen(|p, i, saved| edit::set_mode(p, i, new, &saved.mode));
    }
}

/// Reads the seconds field; `Err` with a message if it contains nothing usable.
fn confirm_seconds() -> Result<u32, String> {
    if !is_checked(ID_CONFIRM) {
        return Ok(0);
    }
    match text(ID_SECONDS).trim().parse() {
        Ok(n) if (1..=MAX_CONFIRM_SECONDS).contains(&n) => Ok(n),
        _ => Err(format!("Please enter 1 to {MAX_CONFIRM_SECONDS} seconds for the prompt.")),
    }
}

/// Validates and writes. `false` if the dialog should stay open.
fn save() -> bool {
    let seconds = match confirm_seconds() {
        Ok(s) => s,
        Err(e) => {
            alert(&e);
            unsafe { SetFocus(item(ID_SECONDS)) };
            return false;
        }
    };
    let check_for_updates = is_checked(ID_UPDATES);
    let config = with(|d| Config {
        confirm_revert_seconds: seconds,
        check_for_updates,
        profiles: d
            .entries
            .iter()
            .map(|e| Profile { name: e.profile.name.trim().to_string(), ..e.profile.clone() })
            .collect(),
    });
    if let Err((index, message)) = edit::validate(&config) {
        select_profile(index);
        alert(&message);
        return false;
    }
    let (path, loaded, hotkey_free) = with(|d| (d.path.clone(), d.loaded.clone(), d.hotkey_free));
    // Only test new hotkeys: an old one that is taken right now should not prevent saving.
    let known: Vec<String> = loaded.profiles.iter().filter_map(|p| p.hotkey.as_deref()).map(hotkeys::normalize).collect();
    for (i, p) in config.profiles.iter().enumerate() {
        let Some(hk) = p.hotkey.as_deref().filter(|h| !h.trim().is_empty()) else { continue };
        if !known.contains(&hotkeys::normalize(hk)) && !hotkey_free(hk) {
            select_profile(i);
            alert(&format!("{hk} is already used by another program."));
            return false;
        }
    }
    if config != loaded {
        match profile::load(&path) {
            Ok(now) if now == loaded => {}
            Ok(_) if ask("The configuration has been changed elsewhere in the meantime.\n\nOverwrite it with the settings entered here?") => {}
            Ok(_) => return false,
            Err(e) => {
                alert(&e);
                return false;
            }
        }
        if let Err(e) = profile::save(&path, &config) {
            alert(&e);
            return false;
        }
        // If autostart fails after this, the saved state is the new starting point.
        with(|d| d.loaded = config);
    }
    let autostart = is_checked(ID_AUTOSTART);
    if autostart != with(|d| d.autostart)
        && let Err(e) = ui::set_autostart(autostart)
    {
        alert(&e);
        return false;
    }
    true
}

/// Has anything been changed since the dialog was opened?
fn is_dirty() -> bool {
    let (autostart, updates, seconds) = (is_checked(ID_AUTOSTART), is_checked(ID_UPDATES), confirm_seconds());
    with(|d| {
        autostart != d.autostart
            || updates != d.loaded.check_for_updates
            || seconds != Ok(d.loaded.confirm_revert_seconds)
            || !d.entries.iter().map(|e| &e.profile).eq(d.loaded.profiles.iter())
    })
}

fn close(hwnd: HWND, how: Closed) {
    with(|d| d.closed = how);
    unsafe { DestroyWindow(hwnd) };
}

fn command(hwnd: HWND, id: i32, code: u32) {
    match (id, code) {
        (ID_LIST, LBN_SELCHANGE) => {
            if let Ok(i) = usize::try_from(send(ID_LIST, LB_GETCURSEL, 0, 0)) {
                select_profile(i);
            }
        }
        (ID_NAME, EN_CHANGE) => name_edited(),
        (ID_HOTKEY, EN_CHANGE) => hotkey_edited(),
        (ID_SCREEN, CBN_SELCHANGE) => {
            if let Some(i) = combo_selection(id) {
                with(|d| d.screen = i);
                show_screen();
            }
        }
        (ID_PRIMARY, CBN_SELCHANGE) => {
            if let Some(i) = combo_selection(id) {
                with_profile(|p| edit::set_primary(p, i));
            }
        }
        (ID_RESOLUTION, CBN_SELCHANGE) => {
            if let Some(i) = combo_selection(id) {
                resolution_chosen(i);
            }
        }
        (ID_RATE, CBN_SELCHANGE) => {
            if let Some(i) = combo_selection(id) {
                rate_chosen(i);
            }
        }
        (ID_ROTATION, CBN_SELCHANGE) => {
            if let Some(i) = combo_selection(id) {
                change_screen(|p, s, _| edit::set_rotation(p, s, i as u32 + 1));
            }
        }
        (ID_UP, BN_CLICKED) => move_profile(false),
        (ID_DOWN, BN_CLICKED) => move_profile(true),
        (ID_DELETE, BN_CLICKED) => delete_profile(),
        (ID_HOTKEY_CLEAR, BN_CLICKED) => clear_hotkey(),
        (ID_CONFIRM, BN_CLICKED) => enable(ID_SECONDS, is_checked(ID_CONFIRM)),
        (ID_JSON, BN_CLICKED) => {
            if !is_dirty() || ask("Discard the changes in this window and open the JSON file?") {
                close(hwnd, Closed::OpenJson);
            }
        }
        (IDOK, BN_CLICKED) => {
            if save() {
                close(hwnd, Closed::Saved);
            }
        }
        (IDCANCEL, BN_CLICKED) => close(hwnd, Closed::Cancelled),
        _ => {}
    }
}

unsafe extern "system" fn dialog_proc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    match msg {
        WM_COMMAND => {
            if !FILLING.get() {
                command(hwnd, (wparam & 0xFFFF) as i32, (wparam >> 16) as u32 & 0xFFFF);
            }
            0
        }
        WM_NOTIFY => {
            unsafe {
                let header = &*(lparam as *const NMHDR);
                if header.idFrom == ID_ABOUT as usize && matches!(header.code, NM_CLICK | NM_RETURN) {
                    ui::open_url(hwnd, &(*(lparam as *const NMLINK)).item.szUrl);
                }
            }
            0
        }
        // Alt+letter on a label: IsDialogMessage asks the window to set the focus.
        // Otherwise only the window procedure of real dialog templates would do that.
        WM_NEXTDLGCTL => {
            unsafe {
                let by_handle = lparam & 0xFFFF != 0;
                let next = if by_handle { wparam as HWND } else { GetNextDlgTabItem(hwnd, GetFocus(), (wparam != 0) as BOOL) };
                SetFocus(next);
            }
            0
        }
        WM_CLOSE => {
            close(hwnd, Closed::Cancelled);
            0
        }
        // Whichever way the window disappears, the loop in `run` ends.
        WM_DESTROY => {
            OPEN.set(false);
            0
        }
        _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    }
}

// ---------------------------------------------------------------------------------------------
// Building the window

const WIDTH: i32 = 640;
const HEIGHT: i32 = 516;

/// Creates all controls. Sizes in pixels at 96 dpi; the order is the tab order.
fn create_controls(dlg: HWND, font: HFONT, px: impl Fn(i32) -> i32) {
    const BUTTON: u32 = WS_TABSTOP;
    const DEFAULT_BUTTON: u32 = WS_TABSTOP | BS_DEFPUSHBUTTON as u32;
    const CHECK: u32 = WS_TABSTOP | BS_AUTOCHECKBOX as u32;
    const GROUP: u32 = BS_GROUPBOX as u32;
    const EDIT: u32 = WS_TABSTOP | ES_AUTOHSCROLL as u32;
    const COMBO: u32 = WS_TABSTOP | WS_VSCROLL | CBS_DROPDOWNLIST as u32;
    const LIST: u32 = WS_TABSTOP | WS_VSCROLL | LBS_NOTIFY as u32 | LBS_NOINTEGRALHEIGHT as u32;
    let hinst = unsafe { GetModuleHandleW(null()) };
    let make = |class: &str, text: &str, style: u32, x: i32, y: i32, w: i32, h: i32, id: i32| unsafe {
        let sunken = matches!(class, "EDIT" | "LISTBOX" | "msctls_hotkey32");
        let c = CreateWindowExW(
            if sunken { WS_EX_CLIENTEDGE } else { 0 },
            ui::wide(class).as_ptr(),
            ui::wide(text).as_ptr(),
            WS_CHILD | WS_VISIBLE | style,
            px(x),
            px(y),
            px(w),
            px(h),
            dlg,
            id as usize as HMENU,
            hinst,
            null(),
        );
        SendMessageW(c, WM_SETFONT, font as usize, 1);
        c
    };
    let label = |text: &str, y: i32| make("STATIC", text, 0, 212, y + 4, 118, 18, -1);

    make("STATIC", "&Profiles:", 0, 12, 12, 170, 18, -1);
    make("LISTBOX", "", LIST, 12, 32, 170, 236, ID_LIST);
    make("BUTTON", "Move &up", BUTTON, 12, 274, 82, 26, ID_UP);
    make("BUTTON", "Move d&own", BUTTON, 100, 274, 82, 26, ID_DOWN);
    make("BUTTON", "D&elete…", BUTTON, 12, 304, 170, 26, ID_DELETE);

    make("BUTTON", "Selected profile", GROUP, 196, 8, 432, 322, -1);
    label("&Name:", 32);
    let name = make("EDIT", "", EDIT, 334, 32, 280, 24, ID_NAME);
    label("&Hotkey:", 64);
    make("msctls_hotkey32", "", WS_TABSTOP, 334, 64, 186, 24, ID_HOTKEY);
    make("BUTTON", "&Clear", BUTTON, 526, 63, 88, 26, ID_HOTKEY_CLEAR);
    make("STATIC", "", SS_NOPREFIX, 334, 92, 280, 18, ID_HOTKEY_INFO);
    // The height of a combo box is that of the opened list.
    label("Pri&mary display:", 118);
    make("COMBOBOX", "", COMBO, 334, 118, 280, 200, ID_PRIMARY);
    make("STATIC", "", SS_ETCHEDHORZ, 212, 152, 402, 2, -1);
    label("&Display:", 164);
    make("COMBOBOX", "", COMBO, 334, 164, 280, 200, ID_SCREEN);
    label("&Resolution:", 194);
    make("COMBOBOX", "", COMBO, 334, 194, 280, 300, ID_RESOLUTION);
    label("Re&fresh rate:", 224);
    make("COMBOBOX", "", COMBO, 334, 224, 280, 300, ID_RATE);
    label("Or&ientation:", 254);
    make("COMBOBOX", "", COMBO, 334, 254, 280, 200, ID_ROTATION);
    make("STATIC", "", SS_NOPREFIX, 212, 286, 402, 36, ID_SCREEN_INFO);

    make("BUTTON", "General", GROUP, 12, 334, 616, 70, -1);
    make("BUTTON", "&Ask “Keep?” after switching and revert if there is no answer within", CHECK, 24, 352, 380, 22, ID_CONFIRM);
    let seconds = make("EDIT", "", EDIT | ES_NUMBER as u32, 408, 351, 44, 24, ID_SECONDS);
    make("STATIC", "seconds", 0, 458, 355, 90, 18, -1);
    make("BUTTON", "Start with &Windows", CHECK, 24, 376, 200, 22, ID_AUTOSTART);
    make("BUTTON", "Loo&k for updates every day", CHECK, 240, 376, 370, 22, ID_UPDATES);

    make("BUTTON", "About", GROUP, 12, 408, 616, 60, -1);
    make("SysLink", &about_text(), WS_TABSTOP, 24, 426, 592, 36, ID_ABOUT);

    make("BUTTON", "Open &JSON file", BUTTON, 12, 478, 140, 26, ID_JSON);
    make("BUTTON", "Save", DEFAULT_BUTTON, 440, 478, 90, 26, IDOK);
    make("BUTTON", "Cancel", BUTTON, 538, 478, 90, 26, IDCANCEL);
    unsafe {
        SendMessageW(name, EM_LIMITTEXT, NAME_MAX_CHARS, 0);
        SendMessageW(seconds, EM_LIMITTEXT, 3, 0);
    }
}

/// Shows the dialog and returns only after it has been closed. `Err` if the file is broken or the
/// window could not be created.
///
/// The caller unregisters its own hotkeys first, otherwise they would not reach the hotkey field.
/// `hotkey_free` checks whether a combination is still available.
#[allow(clippy::not_unsafe_ptr_arg_deref)] // `owner` is only passed to Windows
pub fn run(owner: HWND, path: &Path, hotkey_free: fn(&str) -> bool) -> Result<Closed, String> {
    let loaded = profile::load(path)?;
    // Without a list of displays (e.g. remote session) everything else can still be edited.
    let screens = apply::screens().unwrap_or_default();
    unsafe {
        let hinst = GetModuleHandleW(null());
        let class = ui::wide("DisplaySwitchSettings");
        let mut wc: WNDCLASSEXW = std::mem::zeroed();
        wc.cbSize = size_of::<WNDCLASSEXW>() as u32;
        wc.lpfnWndProc = Some(dialog_proc);
        wc.hInstance = hinst;
        wc.hIcon = LoadIconW(hinst, 1 as _);
        wc.hCursor = LoadCursorW(null_mut(), IDC_ARROW);
        wc.hbrBackground = (COLOR_BTNFACE + 1) as usize as HBRUSH;
        wc.lpszClassName = class.as_ptr();
        RegisterClassExW(&wc); // fails the second time (class exists) – harmless
        let icc = INITCOMMONCONTROLSEX {
            dwSize: size_of::<INITCOMMONCONTROLSEX>() as u32,
            dwICC: ICC_HOTKEY_CLASS | ICC_LINK_CLASS,
        };
        InitCommonControlsEx(&icc);

        // First create it invisibly in the middle of the primary display so Windows reports its scaling.
        let style = WS_POPUP | WS_CAPTION | WS_SYSMENU;
        let ex = WS_EX_DLGMODALFRAME | WS_EX_APPWINDOW | WS_EX_CONTROLPARENT;
        let (sw, sh) = (GetSystemMetrics(SM_CXSCREEN), GetSystemMetrics(SM_CYSCREEN));
        let title = ui::wide(&format!("Settings – {}", ui::APP_TITLE));
        let dlg = CreateWindowExW(ex, class.as_ptr(), title.as_ptr(), style, sw / 2, sh / 2, 0, 0, owner, null_mut(), hinst, null());
        if dlg.is_null() {
            return Err("The settings window could not be created.".into());
        }
        let dpi = match GetDpiForWindow(dlg) {
            0 => 96,
            d => d,
        };
        let px = |v: i32| v * dpi as i32 / 96;
        let mut frame = RECT { left: 0, top: 0, right: px(WIDTH), bottom: px(HEIGHT) };
        AdjustWindowRectExForDpi(&mut frame, style, 0, ex, dpi);
        let (w, h) = (frame.right - frame.left, frame.bottom - frame.top);
        SetWindowPos(dlg, null_mut(), ((sw - w) / 2).max(0), ((sh - h) / 2).max(0), w, h, SWP_NOZORDER | SWP_NOACTIVATE);

        let mut metrics: NONCLIENTMETRICSW = std::mem::zeroed();
        metrics.cbSize = size_of::<NONCLIENTMETRICSW>() as u32;
        SystemParametersInfoForDpi(SPI_GETNONCLIENTMETRICS, metrics.cbSize, (&mut metrics as *mut NONCLIENTMETRICSW).cast(), 0, dpi);
        let font = CreateFontIndirectW(&metrics.lfMessageFont);

        let seconds = loaded.confirm_revert_seconds;
        let autostart = ui::autostart_enabled();
        DIALOG.set(Some(Dialog {
            hwnd: dlg,
            path: path.to_path_buf(),
            entries: loaded.profiles.iter().map(|p| Entry { profile: p.clone(), saved: p.displays.clone() }).collect(),
            loaded,
            screens,
            autostart,
            current: 0,
            screen: 0,
            resolutions: Vec::new(),
            rates: Vec::new(),
            hotkey_free,
            closed: Closed::Cancelled,
        }));
        OPEN.set(true);
        filling(|| {
            create_controls(dlg, font, px);
            set_checked(ID_CONFIRM, seconds > 0);
            set_text(ID_SECONDS, &if seconds > 0 { seconds } else { DEFAULT_CONFIRM_SECONDS }.to_string());
            set_checked(ID_AUTOSTART, autostart);
            set_checked(ID_UPDATES, with(|d| d.loaded.check_for_updates));
        });
        enable(ID_SECONDS, seconds > 0);
        select_profile(0);

        if !owner.is_null() {
            EnableWindow(owner, 0);
        }
        ShowWindow(dlg, SW_SHOW);
        SetForegroundWindow(dlg);
        SetFocus(GetDlgItem(dlg, ID_LIST));

        let mut msg: MSG = std::mem::zeroed();
        let hotkey_field = GetDlgItem(dlg, ID_HOTKEY);
        while OPEN.get() && GetMessageW(&mut msg, null_mut(), 0, 0) > 0 {
            // In the hotkey field e.g. Alt+E is input and must not trigger the “Delete” button.
            if msg.message == WM_SYSCHAR && msg.hwnd == hotkey_field {
                continue;
            }
            if IsDialogMessageW(dlg, &msg) == 0 {
                TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
        }
        if msg.message == WM_QUIT {
            // Pass the quit request on to the outer loop, do not leave the window behind.
            if IsWindow(dlg) != 0 {
                DestroyWindow(dlg);
            }
            PostQuitMessage(msg.wParam as i32);
        }
        if !owner.is_null() {
            EnableWindow(owner, 1);
        }
        DeleteObject(font);
        Ok(DIALOG.take().map_or(Closed::Cancelled, |d| d.closed))
    }
}
