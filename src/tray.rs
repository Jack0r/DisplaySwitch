//! Tray-App: unsichtbares Fenster, Symbol im Infobereich, Menü, Tastenkürzel.
//!
//! Zustand liegt in einem thread_local; Ausleihen werden nie über Aufrufe gehalten, die selbst
//! Nachrichten verarbeiten (Menü, Meldungen, Eingabefenster), weil die Fensterprozedur dabei
//! erneut aufgerufen werden kann.

use crate::commands;
use crate::profile::{self, Config};
use crate::settings::{self, Closed};
use crate::{apply, hotkeys, tooltip, ui};
use std::cell::{Cell, RefCell};
use std::path::PathBuf;
use std::ptr::{null, null_mut};
use std::time::SystemTime;
use windows_sys::Win32::Foundation::*;
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::System::Threading::CreateMutexW;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{RegisterHotKey, UnregisterHotKey};
use windows_sys::Win32::UI::Shell::*;
use windows_sys::Win32::UI::WindowsAndMessaging::*;

const WM_TRAY: u32 = WM_APP + 1;
/// Aus ShellAPI.h (NIN_SELECT | NINF_KEY); windows-sys führt sie nicht.
const NIN_KEYSELECT: u32 = WM_USER + 1;
const TIMER_CONFIG: usize = 1;
const CONFIG_POLL_MS: u32 = 2000;

const CMD_SAVE: usize = 1;
const CMD_EDIT: usize = 2;
const CMD_EXIT: usize = 3;
/// Menü-IDs der Profile: Basis + Index.
const CMD_PROFILE_BASE: usize = 100;
/// ID für die Probe-Anmeldung eines neuen Kürzels (Profile nutzen 1, 2, 3 …).
const HOTKEY_TEST_ID: i32 = 0xBFFF;

struct State {
    hwnd: HWND,
    config_path: PathBuf,
    icon: HICON,
    taskbar_created: u32,
    /// Angemeldete Kürzel: ID → Profilname. Beim Drücken wird nach Namen angewendet, damit
    /// eine inzwischen umsortierte Datei nicht das falsche Profil auslöst.
    registered_hotkeys: Vec<(i32, String)>,
    last_hotkey_problems: String,
    /// Zuletzt gemeldeter Fehler der Konfigurationsdatei (jede Meldung nur einmal).
    last_config_error: String,
    config_mtime: Option<SystemTime>,
    /// Zeitpunkt der letzten Tastaturauswahl des Symbols (siehe `NIN_KEYSELECT`).
    last_key_select: Option<u32>,
}

thread_local! {
    static STATE: RefCell<Option<State>> = const { RefCell::new(None) };
    /// Verhindert, dass ein Tastenkürzel während einer laufenden Umschaltung oder eines
    /// offenen Dialogs eine zweite auslöst.
    static BUSY: Cell<bool> = const { Cell::new(false) };
}

fn with_state<R>(f: impl FnOnce(&mut State) -> R) -> R {
    STATE.with(|s| f(s.borrow_mut().as_mut().expect("Tray-Zustand fehlt")))
}

fn config_path() -> PathBuf {
    with_state(|s| s.config_path.clone())
}

fn mtime(path: &PathBuf) -> Option<SystemTime> {
    std::fs::metadata(path).and_then(|m| m.modified()).ok()
}

pub fn run() -> i32 {
    unsafe {
        // Nur eine Tray-Instanz je Benutzer; das Handle bleibt bis Prozessende offen.
        let _mutex = CreateMutexW(null(), 0, ui::wide("Local\\DisplaySwitch.Tray").as_ptr());
        if GetLastError() == ERROR_ALREADY_EXISTS {
            ui::message_box("DisplaySwitch läuft bereits – das Symbol ist im Infobereich der Taskleiste.", false);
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
        // Normales (nie sichtbares) Fenster statt Message-only-Fenster: nur so kommen
        // Rundsendungen wie „TaskbarCreated“ und WM_DISPLAYCHANGE an.
        let hwnd = CreateWindowExW(0, class.as_ptr(), class.as_ptr(), WS_OVERLAPPED, 0, 0, 0, 0, null_mut(), null_mut(), hinst, null());
        if hwnd.is_null() {
            ui::message_box("Tray-Fenster konnte nicht erstellt werden.", true);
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
            })
        });

        add_icon();
        reload_hotkeys();
        update_tooltip();
        SetTimer(hwnd, TIMER_CONFIG, CONFIG_POLL_MS, None);

        let mut msg: MSG = std::mem::zeroed();
        while GetMessageW(&mut msg, null_mut(), 0, 0) > 0 {
            TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
        0
    }
}

unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    let taskbar_created = STATE.with(|s| s.borrow().as_ref().map(|s| s.taskbar_created));
    match msg {
        WM_TRAY => {
            // Ab NOTIFYICON_VERSION_4 steht das Ereignis im Low-Word, darüber die Symbol-ID.
            match lparam as u32 & 0xFFFF {
                NIN_POPUPOPEN => show_tooltip(),
                NIN_POPUPCLOSE => tooltip::hide(),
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
        // Nicht während eines offenen Dialogs: beim Einstellungsdialog sind die Kürzel absichtlich
        // abgemeldet. Die Änderung wird beim nächsten Tick nachgeholt.
        WM_TIMER if wparam == TIMER_CONFIG && !BUSY.with(|b| b.get()) => {
            // Falls NIN_POPUPCLOSE ausblieb: nichts über dem Bildschirm stehen lassen.
            if !cursor_on_icon() {
                tooltip::hide();
            }
            let path = config_path();
            let now = mtime(&path);
            if with_state(|s| std::mem::replace(&mut s.config_mtime, now)) != now {
                reload_hotkeys();
            }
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
            // Explorer wurde neu gestartet: Symbol neu anlegen.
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
// Symbol, Tooltip, Sprechblasen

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
    // Version 4 meldet, wann der Tooltip erscheinen soll (NIN_POPUPOPEN). Der eigene darf dann
    // länger sein als die 127 Zeichen von szTip; szTip bleibt für Bildschirmleser.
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
    // Nicht über dem offenen Menü oder einem Dialog.
    if BUSY.with(|b| b.get()) {
        return;
    }
    let text = match profile::load(&config_path()) {
        Ok(cfg) => tooltip::text(&cfg, active_index(&cfg)),
        Err(_) => "Die Konfigurationsdatei ist fehlerhaft.".into(),
    };
    tooltip::show(with_state(|s| s.hwnd), &text, icon_rect());
}

/// Lage des Symbols auf dem Bildschirm; `None`, wenn Windows sie nicht nennt.
fn icon_rect() -> Option<RECT> {
    let mut id: NOTIFYICONIDENTIFIER = unsafe { std::mem::zeroed() };
    id.cbSize = size_of::<NOTIFYICONIDENTIFIER>() as u32;
    id.hWnd = with_state(|s| s.hwnd);
    id.uID = 1;
    let mut rect = RECT { left: 0, top: 0, right: 0, bottom: 0 };
    (unsafe { Shell_NotifyIconGetRect(&id, &mut rect) } == S_OK).then_some(rect)
}

/// Ohne bekannte Lage gilt der Zeiger als auf dem Symbol: dann entscheidet NIN_POPUPCLOSE.
fn cursor_on_icon() -> bool {
    let mut pt = POINT { x: 0, y: 0 };
    unsafe { GetCursorPos(&mut pt) };
    icon_rect().is_none_or(|r| (r.left..r.right).contains(&pt.x) && (r.top..r.bottom).contains(&pt.y))
}

/// Windows schickt NIN_KEYSELECT bei Enter doppelt; die zweite Meldung würde gleich noch ein
/// Profil weiterschalten. Verglichen wird, wann die Meldungen abgeschickt wurden.
fn repeated_key_select() -> bool {
    let now = unsafe { GetMessageTime() } as u32;
    with_state(|s| s.last_key_select.replace(now)).is_some_and(|last| now.wrapping_sub(last) < 300)
}

fn active_index(cfg: &Config) -> Option<usize> {
    let current = apply::current_displays().ok()?;
    cfg.profiles.iter().position(|p| apply::profile_matches(p, &current))
}

// ---------------------------------------------------------------------------------------------
// Aktionen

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
        notify("Noch keine Profile. Rechtsklick → „Als Profil speichern…“", false);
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

/// Meldet einen Fehler der Konfigurationsdatei, aber jeden nur einmal (der Timer lädt
/// laufend neu, während der Nutzer die Datei bearbeitet).
fn report_config_error(e: &str) {
    let is_new = with_state(|s| std::mem::replace(&mut s.last_config_error, e.to_string()) != e);
    if is_new {
        notify(&format!("{e}
Die bisherigen Tastenkürzel bleiben aktiv."), true);
    }
}

fn reload_hotkeys() {
    // Erst laden: Ist die Datei gerade fehlerhaft (Tippfehler beim Bearbeiten), bleiben die
    // bisherigen Kürzel angemeldet.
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
    let mut seen: Vec<(String, String)> = Vec::new(); // (normalisiertes Kürzel, Profil)
    for (i, p) in cfg.profiles.iter().enumerate() {
        let Some(hk) = p.hotkey.as_deref().filter(|h| !h.trim().is_empty()) else { continue };
        let norm = hotkeys::normalize(hk);
        if let Some((_, other)) = seen.iter().find(|(n, _)| *n == norm) {
            problems.push(format!("{hk} ist doppelt vergeben („{other}“ und „{}“).", p.name));
            continue;
        }
        seen.push((norm, p.name.clone()));
        let id = i as i32 + 1;
        match hotkeys::parse(hk) {
            Ok((mods, vk)) => {
                if unsafe { RegisterHotKey(hwnd, id, mods, vk) } != 0 {
                    registered.push((id, p.name.clone()));
                } else {
                    problems.push(format!("{hk} („{}“) ist schon von einem anderen Programm belegt.", p.name));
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
    // Nur bei neuen Problemen melden, nicht bei jedem erneuten Laden.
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
        .unwrap_or_else(|| "Profil".into());
    let Some(name) =
        ui::input_box(hwnd, "Profil speichern", "Name für die aktuelle Bildschirm-Konfiguration:", &suggestion, "Speichern")
    else {
        return;
    };
    match commands::save_current(&config_path(), &name) {
        Ok(text) => notify(&text, false),
        Err(e) => notify(&e, true),
    }
    config_written();
}

/// Nach jeder Änderung der Datei aus dem Tray: Kürzel und Tooltip neu laden.
fn config_written() {
    reload_hotkeys();
    // Bereits neu geladen: der Timer soll es nicht noch einmal tun.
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

/// Probe-Anmeldung: Ist die Kombination frei? Die eigenen Kürzel müssen dafür abgemeldet sein.
fn hotkey_free(text: &str) -> bool {
    let hwnd = with_state(|s| s.hwnd);
    let Ok((mods, vk)) = hotkeys::parse(text) else { return false };
    unsafe { RegisterHotKey(hwnd, HOTKEY_TEST_ID, mods, vk) != 0 && UnregisterHotKey(hwnd, HOTKEY_TEST_ID) != 0 }
}

fn edit_config() {
    let (hwnd, path) = with_state(|s| (s.hwnd, s.config_path.clone()));
    // Eine fehlerhafte Datei kann der Dialog nicht bearbeiten, also von Hand. Die bisherigen
    // Kürzel bleiben dabei angemeldet.
    if load_or_notify().is_none() {
        open_json();
        return;
    }
    // Eigene Kürzel abmelden, solange das Fenster offen ist: sonst fängt Windows sie ab, bevor
    // das Kürzelfeld sie sieht.
    unregister_all_hotkeys();
    let result = settings::run(hwnd, &path, hotkey_free);
    // Auch nach „Abbrechen“ neu laden: meldet die Kürzel wieder an.
    config_written();
    match result {
        Ok(Closed::Saved) => notify("Konfiguration gespeichert.", false),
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
            // Keine Anwendung für .json verknüpft: Editor nehmen.
            ShellExecuteW(hwnd, null(), ui::wide("notepad.exe").as_ptr(), file.as_ptr(), null(), SW_SHOWNORMAL);
        }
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
            AppendMenuW(menu, MF_STRING | MF_GRAYED, 0, ui::wide("(Konfigurationsdatei fehlerhaft)").as_ptr());
        } else if cfg.profiles.is_empty() {
            AppendMenuW(menu, MF_STRING | MF_GRAYED, 0, ui::wide("(noch keine Profile)").as_ptr());
        }
        AppendMenuW(menu, MF_SEPARATOR, 0, null());
        AppendMenuW(menu, MF_STRING, CMD_SAVE, ui::wide("Als Profil speichern…").as_ptr());
        AppendMenuW(menu, MF_STRING, CMD_EDIT, ui::wide("Einstellungen…").as_ptr());
        AppendMenuW(menu, MF_SEPARATOR, 0, null());
        AppendMenuW(menu, MF_STRING, CMD_EXIT, ui::wide("Beenden").as_ptr());

        let mut pt: POINT = std::mem::zeroed();
        GetCursorPos(&mut pt);
        // Ohne SetForegroundWindow schließt sich das Menü nicht beim Klick daneben.
        SetForegroundWindow(hwnd);
        let cmd = TrackPopupMenu(menu, TPM_RETURNCMD | TPM_RIGHTBUTTON | TPM_NONOTIFY, pt.x, pt.y, 0, hwnd, null()) as usize;
        PostMessageW(hwnd, WM_NULL, 0, 0);
        DestroyMenu(menu);

        match cmd {
            0 => {}
            CMD_SAVE => save_current(),
            CMD_EDIT => edit_config(),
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
