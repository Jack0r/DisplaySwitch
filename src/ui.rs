//! Small Win32 UI helpers: messages, “Keep?” prompt, name input, autostart.

use crate::apply;
use crate::ccd::RawConfig;
use std::cell::RefCell;
use std::ptr::{null, null_mut};
use windows_sys::Win32::Foundation::*;
use windows_sys::Win32::Graphics::Gdi::*;
use windows_sys::Win32::System::LibraryLoader::{GetModuleHandleW, GetProcAddress};
use windows_sys::Win32::System::Registry::*;
use windows_sys::Win32::UI::HiDpi::{GetDpiForSystem, SystemParametersInfoForDpi};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{EnableWindow, SetFocus};
use windows_sys::Win32::UI::Shell::ShellExecuteW;
use windows_sys::Win32::UI::WindowsAndMessaging::*;

pub const APP_TITLE: &str = "DisplaySwitch";

pub fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

/// Copies text into a fixed UTF-16 field (e.g. for tooltip and balloon), truncated
/// and always null-terminated.
pub fn copy_wide(dst: &mut [u16], s: &str) {
    let mut n = 0;
    for c in s.encode_utf16() {
        if n + 1 >= dst.len() {
            break;
        }
        dst[n] = c;
        n += 1;
    }
    dst[n] = 0;
}

pub fn message_box(text: &str, error: bool) {
    let icon = if error { MB_ICONERROR } else { MB_ICONINFORMATION };
    unsafe {
        MessageBoxW(null_mut(), wide(text).as_ptr(), wide(APP_TITLE).as_ptr(), MB_OK | icon | MB_SETFOREGROUND | MB_TOPMOST);
    }
}

/// Opens a null-terminated address in the default browser.
pub(crate) fn open_url(owner: HWND, url: &[u16]) {
    debug_assert!(url.contains(&0));
    unsafe { ShellExecuteW(owner, wide("open").as_ptr(), url.as_ptr(), null(), null(), SW_SHOWNORMAL) };
}

type MessageBoxTimeoutFn = unsafe extern "system" fn(HWND, *const u16, *const u16, u32, u16, u32) -> i32;

/// Asks “Keep?” with a time limit. No answer (black screen, nobody there) = no.
/// MessageBoxTimeoutW has been in user32 since Windows XP but is not in the import library, so it
/// is loaded dynamically; if it is missing, there is no prompt and the change stays.
fn confirm_keep(seconds: u32) -> bool {
    unsafe {
        let user32 = GetModuleHandleW(wide("user32.dll").as_ptr());
        let Some(f) = GetProcAddress(user32, c"MessageBoxTimeoutW".as_ptr().cast()) else { return true };
        let f: MessageBoxTimeoutFn = std::mem::transmute(f);
        let text = format!("Keep the new display settings?\n\nWithout an answer they will be reverted in {seconds} seconds.");
        let rc = f(
            null_mut(),
            wide(&text).as_ptr(),
            wide(APP_TITLE).as_ptr(),
            MB_YESNO | MB_ICONQUESTION | MB_SETFOREGROUND | MB_TOPMOST,
            0,
            seconds.saturating_mul(1000),
        );
        rc == IDYES
    }
}

/// If configured, asks after switching and reverts otherwise.
/// Returns a message if it reverted.
pub fn confirm_or_revert(previous: Option<&RawConfig>, seconds: u32) -> Option<Result<String, String>> {
    let previous = previous?;
    if seconds == 0 || confirm_keep(seconds) {
        return None;
    }
    Some(apply::revert(previous).map(|_| "Reverted to the previous settings.".to_string()))
}

// ---------------------------------------------------------------------------------------------
// Input window for names (small modal window without resources)

/// Yes/no prompt; “No” is preselected so that an accidental Enter does not destroy anything.
/// `owner` is (as with the input window) only passed on to Windows, never dereferenced here.
#[allow(clippy::not_unsafe_ptr_arg_deref)]
pub fn confirm(owner: HWND, text: &str) -> bool {
    yes_no(owner, text, MB_ICONWARNING | MB_DEFBUTTON2)
}

/// Yes/no question about something harmless; “Yes” is preselected.
#[allow(clippy::not_unsafe_ptr_arg_deref)]
pub fn question(owner: HWND, text: &str) -> bool {
    yes_no(owner, text, MB_ICONQUESTION)
}

fn yes_no(owner: HWND, text: &str, style: MESSAGEBOX_STYLE) -> bool {
    let style = MB_YESNO | MB_SETFOREGROUND | MB_TOPMOST | style;
    unsafe { MessageBoxW(owner, wide(text).as_ptr(), wide(APP_TITLE).as_ptr(), style) == IDYES }
}

thread_local! {
    static INPUT: RefCell<InputState> = RefCell::new(InputState::default());
}

#[derive(Default)]
struct InputState {
    field: HWND,
    done: bool,
    result: Option<String>,
}

const ID_FIELD: i32 = 100;
const NAME_MAX_CHARS: usize = crate::profile::NAME_MAX_CHARS;

unsafe extern "system" fn input_proc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    unsafe {
        match msg {
            WM_COMMAND => {
                let id = (wparam & 0xFFFF) as i32;
                let field = INPUT.with(|s| s.borrow().field);
                let result = match id {
                    IDOK => {
                        let mut buf = [0u16; NAME_MAX_CHARS + 1];
                        let n = GetWindowTextW(field, buf.as_mut_ptr(), buf.len() as i32);
                        let text = String::from_utf16_lossy(&buf[..n.max(0) as usize]).trim().to_string();
                        Some((!text.is_empty()).then_some(text))
                    }
                    IDCANCEL => Some(None),
                    _ => None,
                };
                if let Some(result) = result {
                    INPUT.with(|s| s.borrow_mut().result = result);
                    DestroyWindow(hwnd);
                }
                0
            }
            WM_CLOSE => {
                DestroyWindow(hwnd);
                0
            }
            // Whichever way the window disappears, the loop ends – otherwise the tray would stay
            // “busy” forever.
            WM_DESTROY => {
                INPUT.with(|s| s.borrow_mut().done = true);
                0
            }
            _ => DefWindowProcW(hwnd, msg, wparam, lparam),
        }
    }
}

/// Asks for a text. `None` if cancelled or left empty.
#[allow(clippy::not_unsafe_ptr_arg_deref)] // `owner` is only passed to Windows
pub fn input_box(owner: HWND, title: &str, prompt: &str, default: &str, ok_label: &str) -> Option<String> {
    unsafe {
        let hinst = GetModuleHandleW(null());
        let class = wide("DisplaySwitchInput");
        let wc = WNDCLASSEXW {
            cbSize: size_of::<WNDCLASSEXW>() as u32,
            style: 0,
            lpfnWndProc: Some(input_proc),
            cbClsExtra: 0,
            cbWndExtra: 0,
            hInstance: hinst,
            hIcon: LoadIconW(hinst, 1 as _),
            hCursor: LoadCursorW(null_mut(), IDC_ARROW),
            hbrBackground: (COLOR_BTNFACE + 1) as usize as HBRUSH,
            lpszMenuName: null(),
            lpszClassName: class.as_ptr(),
            hIconSm: null_mut(),
        };
        RegisterClassExW(&wc); // fails the second time (class exists) – harmless

        let dpi = GetDpiForSystem().max(96);
        let px = |v: i32| v * dpi as i32 / 96;
        let mut ncm: NONCLIENTMETRICSW = std::mem::zeroed();
        ncm.cbSize = size_of::<NONCLIENTMETRICSW>() as u32;
        SystemParametersInfoForDpi(SPI_GETNONCLIENTMETRICS, ncm.cbSize, (&mut ncm as *mut NONCLIENTMETRICSW).cast(), 0, dpi);
        let font = CreateFontIndirectW(&ncm.lfMessageFont);

        let (w, h) = (px(380), px(168));
        let x = (GetSystemMetrics(SM_CXSCREEN) - w) / 2;
        let y = (GetSystemMetrics(SM_CYSCREEN) - h) / 2;
        let title = wide(&format!("{title} – {APP_TITLE}"));
        let dlg = CreateWindowExW(
            WS_EX_DLGMODALFRAME | WS_EX_TOPMOST,
            class.as_ptr(),
            title.as_ptr(),
            WS_POPUP | WS_CAPTION | WS_SYSMENU,
            x,
            y,
            w,
            h,
            owner,
            null_mut(),
            hinst,
            null(),
        );
        if dlg.is_null() {
            DeleteObject(font);
            return None;
        }
        let mut rc: RECT = std::mem::zeroed();
        GetClientRect(dlg, &mut rc);
        let cw = rc.right - rc.left;
        let margin = px(12);

        let make = |class: &str, text: &str, style: u32, ex: u32, x: i32, y: i32, w: i32, h: i32, id: i32| {
            let c = CreateWindowExW(
                ex,
                wide(class).as_ptr(),
                wide(text).as_ptr(),
                WS_CHILD | WS_VISIBLE | style,
                x,
                y,
                w,
                h,
                dlg,
                id as usize as HMENU,
                hinst,
                null(),
            );
            SendMessageW(c, WM_SETFONT, font as usize, 1);
            c
        };
        make("STATIC", prompt, 0, 0, margin, margin, cw - 2 * margin, px(34), -1);
        const ES_AUTOHSCROLL: u32 = 0x80;
        const BS_DEFPUSHBUTTON: u32 = 0x1;
        const EM_SETSEL: u32 = 0x00B1;
        const EM_LIMITTEXT: u32 = 0x00C5;
        let (fy, fw, fh) = (px(52), cw - 2 * margin, px(24));
        let edit = make("EDIT", default, WS_TABSTOP | ES_AUTOHSCROLL, WS_EX_CLIENTEDGE, margin, fy, fw, fh, ID_FIELD);
        SendMessageW(edit, EM_LIMITTEXT, NAME_MAX_CHARS, 0);
        SendMessageW(edit, EM_SETSEL, 0, -1);
        let bw = px(88);
        let by = px(90);
        let gap = px(8);
        make("BUTTON", ok_label, WS_TABSTOP | BS_DEFPUSHBUTTON, 0, cw - margin - 2 * bw - gap, by, bw, px(26), IDOK);
        make("BUTTON", "Cancel", WS_TABSTOP, 0, cw - margin - bw, by, bw, px(26), IDCANCEL);

        INPUT.with(|s| *s.borrow_mut() = InputState { field: edit, done: false, result: None });
        if !owner.is_null() {
            EnableWindow(owner, 0);
        }
        ShowWindow(dlg, SW_SHOW);
        SetForegroundWindow(dlg);
        SetFocus(edit);

        let mut msg: MSG = std::mem::zeroed();
        while !INPUT.with(|s| s.borrow().done) && GetMessageW(&mut msg, null_mut(), 0, 0) > 0 {
            // Escape closes (IsDialogMessage turns it into IDCANCEL), Enter triggers the
            // default button.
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
        INPUT.with(|s| s.borrow_mut().result.take())
    }
}

// ---------------------------------------------------------------------------------------------
// Autostart (the only registry access, only if the user wants it)

const RUN_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
const RUN_VALUE: &str = "DisplaySwitch";

fn autostart_command() -> Option<String> {
    std::env::current_exe().ok().map(|p| format!("\"{}\"", p.display()))
}

pub fn autostart_enabled() -> bool {
    let Some(expected) = autostart_command() else { return false };
    let mut buf = [0u16; 1024];
    let mut size = (buf.len() * 2) as u32;
    let rc = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            wide(RUN_KEY).as_ptr(),
            wide(RUN_VALUE).as_ptr(),
            RRF_RT_REG_SZ,
            null_mut(),
            buf.as_mut_ptr().cast(),
            &mut size,
        )
    };
    if rc != ERROR_SUCCESS {
        return false;
    }
    let len = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    String::from_utf16_lossy(&buf[..len]).eq_ignore_ascii_case(&expected)
}

pub fn set_autostart(enable: bool) -> Result<(), String> {
    let rc = unsafe {
        if enable {
            let cmd = wide(&autostart_command().ok_or("program path unknown")?);
            RegSetKeyValueW(
                HKEY_CURRENT_USER,
                wide(RUN_KEY).as_ptr(),
                wide(RUN_VALUE).as_ptr(),
                REG_SZ,
                cmd.as_ptr().cast(),
                (cmd.len() * 2) as u32,
            )
        } else {
            RegDeleteKeyValueW(HKEY_CURRENT_USER, wide(RUN_KEY).as_ptr(), wide(RUN_VALUE).as_ptr())
        }
    };
    if rc == ERROR_SUCCESS || (!enable && rc == ERROR_FILE_NOT_FOUND) {
        Ok(())
    } else {
        Err(format!("Autostart could not be changed (error {rc})."))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn copy_wide_truncates_and_terminates() {
        let mut buf = [0xFFFFu16; 4];
        copy_wide(&mut buf, "Television");
        assert_eq!(buf, [b'T' as u16, b'e' as u16, b'l' as u16, 0]);
        // Counter-check: short text stays complete.
        let mut buf = [0xFFFFu16; 4];
        copy_wide(&mut buf, "TV");
        assert_eq!(&buf[..3], &[b'T' as u16, b'V' as u16, 0]);
    }
}
