//! Notification area icon. It only opens the console and Web windows: every
//! network session still runs and is confirmed in its own visible console.
use anyhow::{Result, ensure};
use std::cell::Cell;
use std::ptr::{null, null_mut};
use windows_sys::Win32::Foundation::{
    ERROR_ALREADY_EXISTS, GetLastError, HWND, LPARAM, LRESULT, POINT, WPARAM,
};
use windows_sys::Win32::System::Console::FreeConsole;
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::System::Threading::CreateMutexW;
use windows_sys::Win32::UI::Shell::*;
use windows_sys::Win32::UI::WindowsAndMessaging::*;

const ICON_MESSAGE: u32 = WM_APP + 1;
const WEB: usize = 1;
const CONSOLE: usize = 2;
const LANGUAGE: usize = 3;
const QUIT: usize = 4;

thread_local! {
    static ENGLISH: Cell<bool> = const { Cell::new(false) };
    static TASKBAR: Cell<u32> = const { Cell::new(0) };
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain([0]).collect()
}

/// 32x32 BGRA: a white fork on a blue square.
fn pixels() -> Vec<u8> {
    let mut out = Vec::with_capacity(32 * 32 * 4);
    for y in 0..32i32 {
        for x in 0..32i32 {
            let trunk = (14..18).contains(&x) && (15..28).contains(&y);
            let arm = (6..=15).contains(&y) && ((x - 16).abs() - (15 - y)).abs() <= 2;
            let corner = (x.min(31 - x) + y.min(31 - y)) < 4;
            out.extend_from_slice(match () {
                _ if corner => &[0, 0, 0, 0],
                _ if trunk || arm => &[255, 255, 255, 255],
                _ => &[214, 102, 36, 255],
            });
        }
    }
    out
}

unsafe fn data(hwnd: HWND) -> NOTIFYICONDATAW {
    let mut d: NOTIFYICONDATAW = unsafe { std::mem::zeroed() };
    d.cbSize = size_of::<NOTIFYICONDATAW>() as u32;
    d.hWnd = hwnd;
    d.uID = 1;
    d
}

unsafe fn add_icon(hwnd: HWND) -> bool {
    unsafe {
        let mut d = data(hwnd);
        d.uFlags = NIF_ICON | NIF_MESSAGE | NIF_TIP;
        d.uCallbackMessage = ICON_MESSAGE;
        let mask = [0u8; 32 * 4];
        d.hIcon = CreateIcon(
            GetModuleHandleW(null()),
            32,
            32,
            1,
            32,
            mask.as_ptr(),
            pixels().as_ptr(),
        );
        for (to, from) in d.szTip.iter_mut().zip(wide("SplitTun")) {
            *to = from;
        }
        Shell_NotifyIconW(NIM_ADD, &d) != 0
    }
}

/// Starts a fresh copy through the shell so it gets its own console and handles.
fn open(command: &str) {
    let Ok(exe) = std::env::current_exe() else {
        return;
    };
    let exe = wide(&exe.to_string_lossy());
    let language = if ENGLISH.get() { "en" } else { "ru" };
    let args = wide(&format!("--lang {language} {command}"));
    unsafe {
        ShellExecuteW(
            null_mut(),
            wide("open").as_ptr(),
            exe.as_ptr(),
            args.as_ptr(),
            null(),
            SW_SHOWNORMAL,
        );
    }
}

unsafe fn menu(hwnd: HWND) {
    crate::i18n::with_language(ENGLISH.get(), || unsafe {
        let menu = CreatePopupMenu();
        for (id, text) in [
            (WEB, tr!("Открыть Web-интерфейс", "Open Web interface")),
            (CONSOLE, tr!("Открыть консоль (TUI)", "Open console (TUI)")),
            (LANGUAGE, tr!("Switch to English", "Переключить на русский")),
            (
                QUIT,
                tr!(
                    "Убрать значок (сеансы продолжатся)",
                    "Remove icon (sessions keep running)"
                ),
            ),
        ] {
            AppendMenuW(menu, MF_STRING, id, wide(text).as_ptr());
        }
        let mut at = POINT { x: 0, y: 0 };
        GetCursorPos(&mut at);
        SetForegroundWindow(hwnd);
        let choice = TrackPopupMenu(
            menu,
            TPM_RIGHTBUTTON | TPM_RETURNCMD,
            at.x,
            at.y,
            0,
            hwnd,
            null(),
        ) as usize;
        DestroyMenu(menu);
        match choice {
            WEB => open("web"),
            CONSOLE => open("tui"),
            LANGUAGE => ENGLISH.set(!ENGLISH.get()),
            QUIT => {
                DestroyWindow(hwnd);
            }
            _ => {}
        }
    })
}

unsafe extern "system" fn window(hwnd: HWND, message: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    unsafe {
        match message {
            ICON_MESSAGE => {
                match l as u32 {
                    WM_LBUTTONDBLCLK => open("web"),
                    WM_RBUTTONUP | WM_LBUTTONUP => menu(hwnd),
                    _ => {}
                }
                0
            }
            WM_DESTROY => {
                Shell_NotifyIconW(NIM_DELETE, &data(hwnd));
                PostQuitMessage(0);
                0
            }
            // Explorer restarted: the icon has to be registered again.
            m if m != 0 && m == TASKBAR.get() => {
                add_icon(hwnd);
                0
            }
            _ => DefWindowProcW(hwnd, message, w, l),
        }
    }
}

pub fn run() -> Result<()> {
    ENGLISH.set(crate::i18n::english());
    unsafe {
        let mutex = CreateMutexW(null(), 0, wide("Local\\SplitTunTray").as_ptr());
        ensure!(!mutex.is_null(), "CreateMutexW");
        if GetLastError() == ERROR_ALREADY_EXISTS {
            return Ok(());
        }
        let class = wide("SplitTunTray");
        let mut wc: WNDCLASSW = std::mem::zeroed();
        wc.lpfnWndProc = Some(window);
        wc.hInstance = GetModuleHandleW(null());
        wc.lpszClassName = class.as_ptr();
        ensure!(RegisterClassW(&wc) != 0, "RegisterClassW");
        TASKBAR.set(RegisterWindowMessageW(wide("TaskbarCreated").as_ptr()));
        // A hidden top-level window: message-only windows miss TaskbarCreated.
        let hwnd = CreateWindowExW(
            0,
            class.as_ptr(),
            class.as_ptr(),
            0,
            0,
            0,
            0,
            0,
            null_mut(),
            null_mut(),
            wc.hInstance,
            null(),
        );
        ensure!(!hwnd.is_null(), "CreateWindowExW");
        ensure!(add_icon(hwnd), "Shell_NotifyIconW");
        FreeConsole();
        let mut message: MSG = std::mem::zeroed();
        while GetMessageW(&mut message, null_mut(), 0, 0) > 0 {
            DispatchMessageW(&message);
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    #[test]
    fn icon_is_32_square_bgra() {
        let p = super::pixels();
        assert_eq!(p.len(), 32 * 32 * 4);
        assert_eq!(p[3], 0, "rounded corner is transparent");
        assert_eq!(&p[(20 * 32 + 16) * 4..][..4], &[255, 255, 255, 255]);
    }
}
