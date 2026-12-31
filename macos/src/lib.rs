#[path = "../../shared/https_route.rs"]
mod https_route;
use https_route::{Policy, Session};
use std::{
    ffi::{CStr, CString, c_char},
    process::Command,
    sync::Mutex,
};
static ACTIVE: Mutex<Option<Session>> = Mutex::new(None);
struct Mac {
    name: CString,
    index: u32,
    paths: Vec<String>,
}
unsafe extern "C" {
    fn proc_pidpath(pid: i32, path: *mut u8, size: u32) -> i32;
}
fn client_pid(text: &str, client: u16, server: u16) -> Option<i32> {
    let socket = format!("n127.0.0.1:{client}->127.0.0.1:{server}");
    let mut pid = None;
    for line in text.lines() {
        if let Some(s) = line.strip_prefix('p') {
            pid = s.parse().ok()
        }
        if line == socket {
            return pid;
        }
    }
    None
}
impl Policy for Mac {
    fn interface(&self) -> Option<u32> {
        let found = unsafe { libc::if_nametoindex(self.name.as_ptr()) };
        (self.index != 0 && self.index == found).then_some(found)
    }
    fn owns(&self, client: u16, server: u16) -> bool {
        let port = format!("TCP@127.0.0.1:{client}");
        let Ok(o) = Command::new("/usr/sbin/lsof")
            .args(["-nP", "-a", "-i", &port, "-sTCP:ESTABLISHED", "-Fpn"])
            .output()
        else {
            return false;
        };
        if !o.status.success() {
            return false;
        }
        let Some(pid) = client_pid(&String::from_utf8_lossy(&o.stdout), client, server) else {
            return false;
        };
        let mut buf = [0u8; 4096];
        if unsafe { proc_pidpath(pid, buf.as_mut_ptr(), 4096) } <= 0 {
            return false;
        }
        let Ok(path) = CStr::from_bytes_until_nul(&buf) else {
            return false;
        };
        self.paths.iter().any(|p| p.as_bytes() == path.to_bytes())
    }
}
/// # Safety
/// Swift passes two non-null NUL-terminated UTF-8 strings for this call.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn st_open(name: *const c_char, paths: *const c_char, port: u16) -> u16 {
    let name = unsafe { CStr::from_ptr(name) }.to_owned();
    let index = unsafe { libc::if_nametoindex(name.as_ptr()) };
    let Ok(list) = (unsafe { CStr::from_ptr(paths) }).to_str() else {
        return 0;
    };
    let paths: Vec<String> = list.lines().map(str::to_owned).collect();
    if paths.is_empty()
        || paths.len() > 16
        || index == 0
        || paths
            .iter()
            .any(|p| !p.starts_with('/') || !std::path::Path::new(p).is_file())
    {
        return 0;
    }
    let Ok(mut active) = ACTIVE.lock() else {
        return 0;
    };
    if active.is_some() {
        return 0;
    }
    let Ok(session) = Session::open(Mac { name, index, paths }, port) else {
        return 0;
    };
    let port = session.port;
    *active = Some(session);
    port
}
#[unsafe(no_mangle)]
pub extern "C" fn st_stop() {
    if let Ok(mut active) = ACTIVE.lock() {
        active.take();
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn socket_direction() {
        let s = "p111\nn127.0.0.1:9020->127.0.0.1:47000\np222\nn127.0.0.1:47000->127.0.0.1:9020\n";
        assert_eq!(client_pid(s, 47000, 9020), Some(222));
        assert_eq!(client_pid(s, 48000, 9020), None);
    }
}
