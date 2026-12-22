//! Tray app: invisible window, notification area icon, menu, hotkeys.
//!
//! State lives in a thread_local; borrows are never held across calls that process messages
//! themselves (menu, message boxes, input window), because the window procedure can be called
//! again during those.

use crate::commands;
use crate::profile::{self, Config};
use crate::settings::{self, Closed};
use crate::update::{self, Update};
use crate::{apply, hotkeys, tooltip, ui};
use std::cell::{Cell, RefCell};
use std::path::PathBuf;
use std::ptr::{null, null_mut};
use std::sync::Mutex;
use std::time::{Duration, SystemTime};
use windows_sys::Win32::Foundation::*;
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::System::Threading::CreateMutexW;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{RegisterHotKey, UnregisterHotKey};
use windows_sys::Win32::UI::Shell::*;
use windows_sys::Win32::UI::WindowsAndMessaging::*;

const WM_TRAY: u32 = WM_APP + 1;
/// A background thread has put something into `UPDATE_EVENTS`.
const WM_UPDATE: u32 = WM_APP + 2;
/// From ShellAPI.h (NIN_SELECT | NINF_KEY); windows-sys does not have it.
const NIN_KEYSELECT: u32 = WM_USER + 1;
const TIMER_CONFIG: usize = 1;
const CONFIG_POLL_MS: u32 = 2000;
const TIMER_UPDATE: usize = 2;
/// First check shortly after the start (with autostart the network may not be ready yet), then
/// once a day; after a failure a little sooner.
const UPDATE_FIRST_MS: u32 = 30_000;
const UPDATE_DAILY_MS: u32 = 24 * 60 * 60 * 1000;
const UPDATE_RETRY_MS: u32 = 60 * 60 * 1000;

const CMD_SAVE: usize = 1;
const CMD_EDIT: usize = 2;
const CMD_EXIT: usize = 3;
const CMD_UPDATE: usize = 4;
/// Menu IDs of the profiles: base + index.
const CMD_PROFILE_BASE: usize = 100;
/// ID for the trial registration of a new hotkey (profiles use 1, 2, 3 …).
const HOTKEY_TEST_ID: i32 = 0xBFFF;

struct State {
    hwnd: HWND,
    config_path: PathBuf,
    icon: HICON,
    taskbar_created: u32,
    /// Registered hotkeys: ID → profile name. Pressing one applies by name, so that a file
    /// reordered in the meantime does not trigger the wrong profile.
    registered_hotkeys: Vec<(i32, String)>,
    last_hotkey_problems: String,
    /// Last reported error of the configuration file (each message only once).
    last_config_error: String,
    config_mtime: Option<SystemTime>,
    /// Time of the last keyboard selection of the icon (see `NIN_KEYSELECT`).
    last_key_select: Option<u32>,
    /// A check or download is running in the background.
    update_running: bool,
    /// Newer version found by the last check.
    update: Option<Update>,
    /// Version already announced with a balloon (each only once).
    announced_version: String,
    /// The last balloon announced an update, so a click on it starts the installation.
    balloon_offers_update: bool,
}

enum UpdateEvent {
    Checked { manual: bool, result: Result<Option<Update>, String> },
    Installed(Result<(), String>),
}

/// Results of the background threads, picked up by the window procedure.
static UPDATE_EVENTS: Mutex<Vec<UpdateEvent>> = Mutex::new(Vec::new());

thread_local! {
    static STATE: RefCell<Option<State>> = const { RefCell::new(None) };
    /// Prevents a hotkey from triggering a second switch while one is running or a dialog
    /// is open.
    static BUSY: Cell<bool> = const { Cell::new(false) };
}

fn with_state<R>(f: impl FnOnce(&mut State) -> R) -> R {
    STATE.with(|s| f(s.borrow_mut().as_mut().expect("tray state missing")))
}

fn config_path() -> PathBuf {
    with_state(|s| s.config_path.clone())
}

fn mtime(path: &PathBuf) -> Option<SystemTime> {
    std::fs::metadata(path).and_then(|m| m.modified()).ok()
}

/// `after_update`: started by the previous version, which is just about to exit.
pub fn run(after_update: bool) -> i32 {
    unsafe {
        // Only one tray instance per user; the handle stays open until the process ends.
        if !become_only_instance(if after_update { 100 } else { 1 }) {
            ui::message_box("DisplaySwitch is already running – its icon is in the notification area of the taskbar.", false);
            return 0;
        }

        let hinst = GetModuleHandleW(null());
        let class = ui::wide("DisplaySwitchTray");
        let wc = WNDCLASSEXW {
            cbSize: size_of::<WNDCLASSEXW>() as u32,
            style: 0,
            lpfnWndProc: Some(wndproc),
            cbClsExtra: 0,
            cbWndExtra: 0,
            hInstance: hinst,
            hIcon: null_mut(),
            hCursor: null_mut(),
            hbrBackground: null_mut(),
            lpszMenuName: null(),
            lpszClassName: class.as_ptr(),
            hIconSm: null_mut(),
        };
        RegisterClassExW(&wc);
        // Normal (never visible) window instead of a message-only window: only this way do
        // broadcasts such as “TaskbarCreated” and WM_DISPLAYCHANGE arrive.
        let hwnd = CreateWindowExW(0, class.as_ptr(), class.as_ptr(), WS_OVERLAPPED, 0, 0, 0, 0, null_mut(), null_mut(), hinst, null());
        if hwnd.is_null() {
            ui::message_box("The tray window could not be created.", true);
            return 1;
        }

        let cx = GetSystemMetrics(SM_CXSMICON);
        let cy = GetSystemMetrics(SM_CYSMICON);
        let mut icon = LoadImageW(hinst, 1 as _, IMAGE_ICON, cx, cy, 0) as HICON;
        if icon.is_null() {
            icon = LoadIconW(null_mut(), IDI_APPLICATION);
        }
        let config_path = profile::default_config_path();
        STATE.with(|s| {
            *s.borrow_mut() = Some(State {
                hwnd,
                config_path: config_path.clone(),
                icon,
                taskbar_created: RegisterWindowMessageW(ui::wide("TaskbarCreated").as_ptr()),
                registered_hotkeys: Vec::new(),
                last_hotkey_problems: String::new(),
                last_config_error: String::new(),
                config_mtime: mtime(&config_path),
                last_key_select: None,
                update_running: false,
                update: None,
                announced_version: String::new(),
                balloon_offers_update: false,
            })
        });

        add_icon();
        reload_hotkeys();
        update_tooltip();
        SetTimer(hwnd, TIMER_CONFIG, CONFIG_POLL_MS, None);
        SetTimer(hwnd, TIMER_UPDATE, UPDATE_FIRST_MS, None);
        if after_update {
            notify(&format!("Updated to version {}.", update::CURRENT_VERSION), false);
        }

        let mut msg: MSG = std::mem::zeroed();
        while GetMessageW(&mut msg, null_mut(), 0, 0) > 0 {
            TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
        0
    }
}

/// Tries `attempts` times, 100 ms apart. The handle stays open until the process ends.
fn become_only_instance(attempts: u32) -> bool {
    let name = ui::wide("Local\\DisplaySwitch.Tray");
    for attempt in 0..attempts {
        if attempt > 0 {
            std::thread::sleep(Duration::from_millis(100));
        }
        unsafe {
            let mutex = CreateMutexW(null(), 0, name.as_ptr());
            if GetLastError() != ERROR_ALREADY_EXISTS {
                return true;
            }
            CloseHandle(mutex);
        }
    }
    false
}

unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    let taskbar_created = STATE.with(|s| s.borrow().as_ref().map(|s| s.taskbar_created));
    match msg {
        WM_TRAY => {
            // From NOTIFYICON_VERSION_4 on, the event is in the low word, with the icon ID above it.
            match lparam as u32 & 0xFFFF {
                NIN_POPUPOPEN => show_tooltip(),
                NIN_POPUPCLOSE => tooltip::hide(),
                NIN_BALLOONUSERCLICK if with_state(|s| s.balloon_offers_update) => guarded(offer_update),
                WM_LBUTTONUP => {
                    tooltip::hide();
                    guarded(switch_to_next);
                }
                NIN_KEYSELECT if !repeated_key_select() => {
                    tooltip::hide();
                    guarded(switch_to_next);
                }
                WM_CONTEXTMENU => {
                    tooltip::hide();
                    guarded(show_menu);
                }
                _ => {}
            }
            0
        }
        WM_HOTKEY => {
            let id = wparam as i32;
            guarded(|| hotkey_pressed(id));
            0
        }
        // Not while a dialog is open: with the settings dialog the hotkeys are unregistered on
        // purpose. The change is picked up at the next tick.
        WM_TIMER if wparam == TIMER_CONFIG && !BUSY.with(|b| b.get()) => {
            // In case NIN_POPUPCLOSE did not arrive: do not leave anything on the screen.
            if !cursor_on_icon() {
                tooltip::hide();
            }
            let path = config_path();
            let now = mtime(&path);
            if with_state(|s| std::mem::replace(&mut s.config_mtime, now)) != now {
                reload_hotkeys();
            }
            // In case a dialog was open when the event arrived.
            handle_update_events();
            0
        }
        WM_TIMER if wparam == TIMER_UPDATE => {
            unsafe { SetTimer(hwnd, TIMER_UPDATE, UPDATE_DAILY_MS, None) };
            // By now the previous version has certainly exited after an update.
            if !with_state(|s| s.update_running)
                && let Ok(exe) = std::env::current_exe()
            {
                update::remove_old_files(&exe);
            }
            if profile::load(&config_path()).is_ok_and(|c| c.check_for_updates) {
                check_for_updates(false);
            }
            0
        }
        WM_UPDATE => {
            handle_update_events();
            0
        }
        WM_DISPLAYCHANGE => {
            update_tooltip();
            unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
        }
        WM_DESTROY => {
            remove_icon();
            unsafe { PostQuitMessage(0) };
            0
        }
        m if Some(m) == taskbar_created && m != 0 => {
            // Explorer was restarted: add the icon again.
            tooltip::hide();
            add_icon();
            update_tooltip();
            0
        }
        _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    }
}

fn guarded(f: impl FnOnce()) {
    if BUSY.with(|b| b.replace(true)) {
        return;
    }
    f();
    BUSY.with(|b| b.set(false));
}

// ---------------------------------------------------------------------------------------------
// Icon, tooltip, balloons

fn base_nid() -> NOTIFYICONDATAW {
    let (hwnd, icon) = with_state(|s| (s.hwnd, s.icon));
    let mut nid: NOTIFYICONDATAW = unsafe { std::mem::zeroed() };
    nid.cbSize = size_of::<NOTIFYICONDATAW>() as u32;
    nid.hWnd = hwnd;
    nid.uID = 1;
    nid.hIcon = icon;
    nid
}

fn add_icon() {
    let mut nid = base_nid();
    nid.uFlags = NIF_MESSAGE | NIF_ICON | NIF_TIP;
    nid.uCallbackMessage = WM_TRAY;
    ui::copy_wide(&mut nid.szTip, ui::APP_TITLE);
    // Version 4 reports when the tooltip should appear (NIN_POPUPOPEN). Our own may then be
    // longer than the 127 characters of szTip; szTip stays for screen readers.
    nid.Anonymous.uVersion = NOTIFYICON_VERSION_4;
    unsafe {
        Shell_NotifyIconW(NIM_ADD, &nid);
        Shell_NotifyIconW(NIM_SETVERSION, &nid);
    }
}

fn remove_icon() {
    let nid = base_nid();
    unsafe { Shell_NotifyIconW(NIM_DELETE, &nid) };
}

fn notify(text: &str, error: bool) {
    let mut nid = base_nid();
    nid.uFlags = NIF_INFO;
    ui::copy_wide(&mut nid.szInfo, text);
    ui::copy_wide(&mut nid.szInfoTitle, ui::APP_TITLE);
    nid.dwInfoFlags = if error { NIIF_ERROR } else { NIIF_INFO };
    with_state(|s| s.balloon_offers_update = false);
    unsafe { Shell_NotifyIconW(NIM_MODIFY, &nid) };
}

fn update_tooltip() {
    let cfg = profile::load(&config_path()).unwrap_or_default();
    let tip = match active_index(&cfg) {
        Some(i) => format!("{} – {}", ui::APP_TITLE, cfg.profiles[i].name),
        None => ui::APP_TITLE.to_string(),
    };
    let mut nid = base_nid();
    nid.uFlags = NIF_TIP;
    ui::copy_wide(&mut nid.szTip, &tip);
    unsafe { Shell_NotifyIconW(NIM_MODIFY, &nid) };
}

fn show_tooltip() {
    // Not on top of the open menu or a dialog.
    if BUSY.with(|b| b.get()) {
        return;
    }
    let text = match profile::load(&config_path()) {
        Ok(cfg) => tooltip::text(&cfg, active_index(&cfg)),
        Err(_) => "The configuration file is invalid.".into(),
    };
    tooltip::show(with_state(|s| s.hwnd), &text, icon_rect());
}

/// Position of the icon on the screen; `None` if Windows does not report it.
fn icon_rect() -> Option<RECT> {
    let mut id: NOTIFYICONIDENTIFIER = unsafe { std::mem::zeroed() };
    id.cbSize = size_of::<NOTIFYICONIDENTIFIER>() as u32;
    id.hWnd = with_state(|s| s.hwnd);
    id.uID = 1;
    let mut rect = RECT { left: 0, top: 0, right: 0, bottom: 0 };
    (unsafe { Shell_NotifyIconGetRect(&id, &mut rect) } == S_OK).then_some(rect)
}

/// If the position is unknown, the pointer counts as on the icon: NIN_POPUPCLOSE then decides.
fn cursor_on_icon() -> bool {
    let mut pt = POINT { x: 0, y: 0 };
    unsafe { GetCursorPos(&mut pt) };
    icon_rect().is_none_or(|r| (r.left..r.right).contains(&pt.x) && (r.top..r.bottom).contains(&pt.y))
}

/// Windows sends NIN_KEYSELECT twice on Enter; the second message would switch one profile
/// further. What is compared is when the messages were sent.
fn repeated_key_select() -> bool {
    let now = unsafe { GetMessageTime() } as u32;
    with_state(|s| s.last_key_select.replace(now)).is_some_and(|last| now.wrapping_sub(last) < 300)
}

fn active_index(cfg: &Config) -> Option<usize> {
    let current = apply::current_displays().ok()?;
    cfg.profiles.iter().position(|p| apply::profile_matches(p, &current))
}

// ---------------------------------------------------------------------------------------------
// Actions

fn load_or_notify() -> Option<Config> {
    match profile::load(&config_path()) {
        Ok(c) => Some(c),
        Err(e) => {
            notify(&e, true);
            None
        }
    }
}

fn apply_named(name: &str) {
    let Some(cfg) = load_or_notify() else { return };
    match commands::apply_profile(&cfg, name) {
        Ok((text, previous)) => {
            notify(&text, false);
            if let Some(result) = ui::confirm_or_revert(previous.as_ref(), cfg.confirm_revert_seconds) {
                match result {
                    Ok(t) => notify(&t, false),
                    Err(e) => notify(&e, true),
                }
            }
        }
        Err(e) => notify(e.message(), true),
    }
    update_tooltip();
}

fn switch_to_next() {
    let Some(cfg) = load_or_notify() else { return };
    if cfg.profiles.is_empty() {
        notify("No profiles yet. Right-click → “Save as profile…”", false);
        return;
    }
    let next = active_index(&cfg).map_or(0, |i| (i + 1) % cfg.profiles.len());
    apply_named(&cfg.profiles[next].name.clone());
}

fn hotkey_pressed(id: i32) {
    let name = with_state(|s| s.registered_hotkeys.iter().find(|(i, _)| *i == id).map(|(_, n)| n.clone()));
    if let Some(name) = name {
        apply_named(&name);
    }
}

/// Reports an error in the configuration file, but each only once (the timer keeps reloading
/// while the user edits the file).
fn report_config_error(e: &str) {
    let is_new = with_state(|s| std::mem::replace(&mut s.last_config_error, e.to_string()) != e);
    if is_new {
        notify(&format!("{e}
The previous hotkeys stay active."), true);
    }
}

fn reload_hotkeys() {
    // Load first: if the file is broken right now (typo while editing), the previous
    // hotkeys stay registered.
    let cfg = match profile::load(&config_path()) {
        Ok(c) => c,
        Err(e) => {
            report_config_error(&e);
            return;
        }
    };
    with_state(|s| s.last_config_error.clear());
    let hwnd = with_state(|s| s.hwnd);
    unregister_all_hotkeys();
    let mut problems = Vec::new();
    let mut registered: Vec<(i32, String)> = Vec::new();
    let mut seen: Vec<(String, String)> = Vec::new(); // (normalized hotkey, profile)
    for (i, p) in cfg.profiles.iter().enumerate() {
        let Some(hk) = p.hotkey.as_deref().filter(|h| !h.trim().is_empty()) else { continue };
        let norm = hotkeys::normalize(hk);
        if let Some((_, other)) = seen.iter().find(|(n, _)| *n == norm) {
            problems.push(format!("{hk} is assigned twice (“{other}” and “{}”).", p.name));
            continue;
        }
        seen.push((norm, p.name.clone()));
        let id = i as i32 + 1;
        match hotkeys::parse(hk) {
            Ok((mods, vk)) => {
                if unsafe { RegisterHotKey(hwnd, id, mods, vk) } != 0 {
                    registered.push((id, p.name.clone()));
                } else {
                    problems.push(format!("{hk} (“{}”) is already used by another program.", p.name));
                }
            }
            Err(e) => problems.push(e),
        }
    }
    let problems = problems.join("\n");
    let changed = with_state(|s| {
        s.registered_hotkeys = registered;
        std::mem::replace(&mut s.last_hotkey_problems, problems.clone()) != problems
    });
    // Report only new problems, not on every reload.
    if changed && !problems.is_empty() {
        notify(&problems, true);
    }
}

fn save_current() {
    let hwnd = with_state(|s| s.hwnd);
    let suggestion = apply::current_displays()
        .ok()
        .and_then(|d| d.into_iter().next())
        .map(|d| d.monitor.name)
        .filter(|n| !n.is_empty())
        .unwrap_or_else(|| "Profile".into());
    let Some(name) =
        ui::input_box(hwnd, "Save profile", "Name for the current display configuration:", &suggestion, "Save")
    else {
        return;
    };
    match commands::save_current(&config_path(), &name) {
        Ok(text) => notify(&text, false),
        Err(e) => notify(&e, true),
    }
    config_written();
}

/// After every change to the file from the tray: reload hotkeys and tooltip.
fn config_written() {
    reload_hotkeys();
    // Already reloaded: the timer should not do it again.
    let path = config_path();
    with_state(|s| s.config_mtime = mtime(&path));
    update_tooltip();
}

fn unregister_all_hotkeys() {
    let hwnd = with_state(|s| s.hwnd);
    for (id, _) in with_state(|s| std::mem::take(&mut s.registered_hotkeys)) {
        unsafe { UnregisterHotKey(hwnd, id) };
    }
}

/// Trial registration: is the combination free? Our own hotkeys must be unregistered for this.
fn hotkey_free(text: &str) -> bool {
    let hwnd = with_state(|s| s.hwnd);
    let Ok((mods, vk)) = hotkeys::parse(text) else { return false };
    unsafe { RegisterHotKey(hwnd, HOTKEY_TEST_ID, mods, vk) != 0 && UnregisterHotKey(hwnd, HOTKEY_TEST_ID) != 0 }
}

fn edit_config() {
    let (hwnd, path) = with_state(|s| (s.hwnd, s.config_path.clone()));
    // The dialog cannot edit a broken file, so it has to be done by hand. The previous
    // hotkeys stay registered meanwhile.
    if load_or_notify().is_none() {
        open_json();
        return;
    }
    // Unregister our own hotkeys while the window is open: otherwise Windows intercepts them
    // before the hotkey field sees them.
    unregister_all_hotkeys();
    let result = settings::run(hwnd, &path, hotkey_free);
    // Reload after “Cancel” too: this registers the hotkeys again.
    config_written();
    match result {
        Ok(Closed::Saved) => notify("Settings saved.", false),
        Ok(Closed::Cancelled) => {}
        Ok(Closed::OpenJson) => open_json(),
        Err(e) => notify(&e, true),
    }
}

fn open_json() {
    let path = config_path();
    if !path.exists()
        && let Err(e) = profile::save(&path, &Config::default()) {
            notify(&e, true);
            return;
        }
    let hwnd = with_state(|s| s.hwnd);
    let file = ui::wide(&path.display().to_string());
    unsafe {
        let rc = ShellExecuteW(hwnd, ui::wide("open").as_ptr(), file.as_ptr(), null(), null(), SW_SHOWNORMAL) as isize;
        if rc <= 32 {
            // No application associated with .json: use Notepad.
            ShellExecuteW(hwnd, null(), ui::wide("notepad.exe").as_ptr(), file.as_ptr(), null(), SW_SHOWNORMAL);
        }
    }
}

// ---------------------------------------------------------------------------------------------
// Updates

/// Runs `job` in a background thread; its result arrives in `handle_update_events`.
fn in_background(job: impl FnOnce() -> UpdateEvent + Send + 'static) {
    with_state(|s| s.update_running = true);
    let hwnd = with_state(|s| s.hwnd) as isize;
    std::thread::spawn(move || {
        let event = job();
        UPDATE_EVENTS.lock().unwrap().push(event);
        unsafe { PostMessageW(hwnd as HWND, WM_UPDATE, 0, 0) };
    });
}

fn check_for_updates(manual: bool) {
    if !with_state(|s| s.update_running) {
        in_background(move || UpdateEvent::Checked { manual, result: update::check() });
    }
}

/// Not while a dialog or menu is open; the timer then picks the events up later.
fn handle_update_events() {
    if BUSY.with(|b| b.get()) {
        return;
    }
    let events = std::mem::take(&mut *UPDATE_EVENTS.lock().unwrap());
    for event in events {
        with_state(|s| s.update_running = false);
        guarded(|| match event {
            UpdateEvent::Checked { manual, result } => update_checked(manual, result),
            UpdateEvent::Installed(result) => update_installed(result),
        });
    }
}

fn update_checked(manual: bool, result: Result<Option<Update>, String>) {
    match result {
        Ok(Some(update)) => {
            let version = update.version.clone();
            with_state(|s| s.update = Some(update));
            if manual {
                offer_update();
            } else if with_state(|s| std::mem::replace(&mut s.announced_version, version.clone()) != version) {
                notify(&format!("Version {version} is available. Click here to install it."), false);
                with_state(|s| s.balloon_offers_update = true);
            }
        }
        Ok(None) => {
            with_state(|s| s.update = None);
            if manual {
                notify(&format!("You have the latest version ({}).", update::CURRENT_VERSION), false);
            }
        }
        Err(e) if manual => notify(&format!("Looking for updates failed. {e}"), true),
        // Nobody asked, so do not bother anyone: try again later.
        Err(_) => {
            let hwnd = with_state(|s| s.hwnd);
            unsafe { SetTimer(hwnd, TIMER_UPDATE, UPDATE_RETRY_MS, None) };
        }
    }
}

/// Asks before anything is downloaded or replaced.
fn offer_update() {
    let (hwnd, running, update) = with_state(|s| (s.hwnd, s.update_running, s.update.clone()));
    let Some(update) = update.filter(|_| !running) else { return };
    let text = format!(
        "DisplaySwitch {} is available (installed: {}).\n\nDownload and install it now? The app then restarts; your profiles are kept.",
        update.version,
        update::CURRENT_VERSION
    );
    if !ui::question(hwnd, &text) {
        return;
    }
    in_background(move || {
        let exe = std::env::current_exe().map_err(|e| e.to_string());
        UpdateEvent::Installed(exe.and_then(|exe| update::install(&update, &exe)))
    });
}

fn update_installed(result: Result<(), String>) {
    let restarted = result.and_then(|_| {
        let exe = std::env::current_exe().map_err(|e| e.to_string())?;
        update::restart(&exe)
    });
    match restarted {
        Ok(()) => {
            let hwnd = with_state(|s| s.hwnd);
            unsafe { DestroyWindow(hwnd) };
        }
        Err(e) => notify(&format!("Update failed. {e}"), true),
    }
}

fn show_menu() {
    let hwnd = with_state(|s| s.hwnd);
    let (cfg, config_error) = match profile::load(&config_path()) {
        Ok(c) => (c, false),
        Err(e) => {
            report_config_error(&e);
            (Config::default(), true)
        }
    };
    let active = active_index(&cfg);
    unsafe {
        let menu = CreatePopupMenu();
        for (i, p) in cfg.profiles.iter().enumerate() {
            let label = match p.hotkey.as_deref().filter(|h| !h.trim().is_empty()) {
                Some(h) => format!("{}\t{h}", p.name.replace('&', "&&")),
                None => p.name.replace('&', "&&"),
            };
            let flags = MF_STRING | if active == Some(i) { MF_CHECKED } else { 0 };
            AppendMenuW(menu, flags, CMD_PROFILE_BASE + i, ui::wide(&label).as_ptr());
        }
        if config_error {
            AppendMenuW(menu, MF_STRING | MF_GRAYED, 0, ui::wide("(configuration file invalid)").as_ptr());
        } else if cfg.profiles.is_empty() {
            AppendMenuW(menu, MF_STRING | MF_GRAYED, 0, ui::wide("(no profiles yet)").as_ptr());
        }
        AppendMenuW(menu, MF_SEPARATOR, 0, null());
        AppendMenuW(menu, MF_STRING, CMD_SAVE, ui::wide("Save as profile…").as_ptr());
        AppendMenuW(menu, MF_STRING, CMD_EDIT, ui::wide("Settings…").as_ptr());
        let (running, version) = with_state(|s| (s.update_running, s.update.as_ref().map(|u| u.version.clone())));
        let label = match &version {
            Some(v) => format!("Update to {v}…"),
            None => "Check for updates".into(),
        };
        let flags = MF_STRING | if running { MF_GRAYED } else { 0 };
        AppendMenuW(menu, flags, CMD_UPDATE, ui::wide(&label).as_ptr());
        AppendMenuW(menu, MF_SEPARATOR, 0, null());
        AppendMenuW(menu, MF_STRING, CMD_EXIT, ui::wide("Exit").as_ptr());

        let mut pt: POINT = std::mem::zeroed();
        GetCursorPos(&mut pt);
        // Without SetForegroundWindow the menu does not close when clicking next to it.
        SetForegroundWindow(hwnd);
        let cmd = TrackPopupMenu(menu, TPM_RETURNCMD | TPM_RIGHTBUTTON | TPM_NONOTIFY, pt.x, pt.y, 0, hwnd, null()) as usize;
        PostMessageW(hwnd, WM_NULL, 0, 0);
        DestroyMenu(menu);

        match cmd {
            0 => {}
            CMD_SAVE => save_current(),
            CMD_EDIT => edit_config(),
            CMD_UPDATE if version.is_some() => offer_update(),
            CMD_UPDATE => check_for_updates(true),
            CMD_EXIT => {
                DestroyWindow(hwnd);
            }
            c => {
                if let Some(p) = c.checked_sub(CMD_PROFILE_BASE).and_then(|i| cfg.profiles.get(i)) {
                    apply_named(&p.name);
                }
            }
        }
    }
}
