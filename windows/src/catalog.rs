//! Discover desktop applications without reading window captions or command lines.
use crate::{native::check_exe, web::App};
use anyhow::{Result, ensure};
use std::{
    collections::BTreeMap,
    ptr::{null, null_mut},
};
use windows_sys::Win32::{
    Foundation::{CloseHandle, HWND, LPARAM},
    System::{Registry::*, Threading::*},
    UI::{
        Controls::Dialogs::*,
        Shell::{IsUserAnAdmin, ShellExecuteW},
        WindowsAndMessaging::*,
    },
};

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain([0]).collect()
}
type Entries = BTreeMap<String, App>;
fn remember(map: &mut Entries, path: &str, running: bool) {
    let path = path.trim().trim_matches('"');
    if map.len() >= 512 || !crate::policy::local_exe(path) {
        return;
    }
    let key = path.to_lowercase();
    if let Some(old) = map.get_mut(&key) {
        old.running |= running;
        return;
    }
    if check_exe(path).is_ok() {
        map.insert(
            key,
            App {
                path: path.to_owned(),
                running,
            },
        );
    }
}
unsafe extern "system" fn window(hwnd: HWND, ctx: LPARAM) -> i32 {
    // EnumWindows invokes this callback synchronously with our stack-owned map.
    unsafe {
        if IsWindowVisible(hwnd) == 0 || !GetWindow(hwnd, GW_OWNER).is_null() {
            return 1;
        }
        let mut pid = 0;
        GetWindowThreadProcessId(hwnd, &mut pid);
        if pid == 0 || pid == std::process::id() {
            return 1;
        }
        let h = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if h.is_null() {
            return 1;
        }
        let mut buf = [0u16; 1025];
        let mut n = buf.len() as u32;
        let ok = QueryFullProcessImageNameW(h, 0, buf.as_mut_ptr(), &mut n);
        CloseHandle(h);
        if ok != 0
            && let Ok(s) = String::from_utf16(&buf[..n as usize])
        {
            remember(&mut *(ctx as *mut Entries), &s, true);
        }
    }
    1
}
fn registered(map: &mut Entries, hive: HKEY, view: u32) {
    let base = wide(r"Software\Microsoft\Windows\CurrentVersion\App Paths");
    let mut k = null_mut();
    unsafe {
        if RegOpenKeyExW(hive, base.as_ptr(), 0, KEY_READ | view, &mut k) != 0 {
            return;
        }
        for i in 0..1024 {
            let mut name = [0u16; 257];
            let mut n = 256;
            if RegEnumKeyExW(
                k,
                i,
                name.as_mut_ptr(),
                &mut n,
                null(),
                null_mut(),
                null_mut(),
                null_mut(),
            ) != 0
            {
                break;
            }
            let mut buf = [0u16; 1026];
            let mut bytes = size_of_val(&buf) as u32;
            if RegGetValueW(
                k,
                name.as_ptr(),
                null(),
                RRF_RT_REG_SZ | RRF_RT_REG_EXPAND_SZ,
                null_mut(),
                buf.as_mut_ptr().cast(),
                &mut bytes,
            ) == 0
            {
                let end = buf.iter().position(|x| *x == 0).unwrap_or(buf.len());
                if let Ok(s) = String::from_utf16(&buf[..end]) {
                    remember(map, &s, false);
                }
            }
        }
        RegCloseKey(k);
    }
}
pub fn apps() -> Vec<App> {
    let mut result = Entries::new();
    unsafe {
        EnumWindows(Some(window), (&mut result as *mut Entries) as LPARAM);
    }
    for root in [HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE] {
        for view in [KEY_WOW64_64KEY, KEY_WOW64_32KEY] {
            registered(&mut result, root, view);
        }
    }
    result.into_values().collect()
}
pub fn pick() -> Result<Option<String>> {
    let filter = wide("Windows (*.exe)\0*.exe\0");
    let mut buf = [0u16; 4096];
    let mut dialog = OPENFILENAMEW {
        lStructSize: size_of::<OPENFILENAMEW>() as u32,
        lpstrFilter: filter.as_ptr(),
        nFilterIndex: 1,
        lpstrFile: buf.as_mut_ptr(),
        nMaxFile: buf.len() as u32,
        Flags: OFN_NOCHANGEDIR
            | OFN_FILEMUSTEXIST
            | OFN_PATHMUSTEXIST
            | OFN_EXPLORER
            | OFN_DONTADDTORECENT,
        ..Default::default()
    };
    if unsafe { GetOpenFileNameW(&mut dialog) } == 0 {
        let err = unsafe { CommDlgExtendedError() };
        ensure!(err == 0, "GetOpenFileNameW: {err}");
        return Ok(None);
    }
    let end = buf.iter().position(|c| *c == 0).unwrap_or(buf.len());
    let path = String::from_utf16(&buf[..end])?;
    check_exe(&path)?;
    Ok(Some(path))
}
pub fn elevated() -> bool {
    unsafe { IsUserAnAdmin() != 0 }
}
pub fn browse(url: &str) {
    // Only a URL constructed from the listener's numeric loopback address
    // and a newly generated hexadecimal fragment reaches the Windows shell.
    unsafe {
        ShellExecuteW(
            null_mut(),
            wide("open").as_ptr(),
            wide(url).as_ptr(),
            null(),
            null(),
            SW_SHOWNORMAL,
        );
    }
}
