use crate::{
    https_route::{Policy, Session},
    native,
    policy::{Adapter, Plan, Service},
};
use anyhow::{Context, Result, ensure};
use std::{
    io::{self, IsTerminal},
    ptr::{null, null_mut},
};
use windows_sys::Win32::{
    Foundation::{CloseHandle, ERROR_INSUFFICIENT_BUFFER},
    NetworkManagement::IpHelper::*,
    Networking::WinSock::AF_INET,
    System::{Services::*, Threading::*},
};

fn image(pid: u32) -> Option<String> {
    let mut buf = [0u16; 1025];
    let mut len = buf.len() as u32;
    unsafe {
        let h = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if h.is_null() {
            return None;
        }
        let ok = QueryFullProcessImageNameW(h, 0, buf.as_mut_ptr(), &mut len);
        CloseHandle(h);
        if ok == 0 {
            return None;
        }
    }
    String::from_utf16(&buf[..len as usize]).ok()
}

fn service_rows() -> Result<Vec<(String, u32)>> {
    // SCM returns pointers into this buffer. Copy service names before dropping it.
    let mut data = vec![0usize; 262144 / size_of::<usize>()];
    let mut result = Vec::new();
    unsafe {
        let scm = OpenSCManagerW(null(), null(), SC_MANAGER_ENUMERATE_SERVICE);
        ensure!(!scm.is_null(), "SCM unavailable");
        let (mut needed, mut count) = (0, 0);
        let ok = EnumServicesStatusExW(
            scm,
            SC_ENUM_PROCESS_INFO,
            SERVICE_WIN32_OWN_PROCESS,
            SERVICE_ACTIVE,
            data.as_mut_ptr().cast(),
            262144,
            &mut needed,
            &mut count,
            null_mut(),
            null(),
        );
        CloseServiceHandle(scm);
        ensure!(ok != 0, "SCM enumeration unavailable");
        let rows = std::slice::from_raw_parts(
            data.as_ptr().cast::<ENUM_SERVICE_STATUS_PROCESSW>(),
            count as usize,
        );
        for r in rows {
            let s = &r.ServiceStatusProcess;
            if s.dwCurrentState != SERVICE_RUNNING
                || s.dwProcessId == 0
                || r.lpServiceName.is_null()
            {
                continue;
            }
            let mut n = 0;
            while n < 256 && *r.lpServiceName.add(n) != 0 {
                n += 1
            }
            if n == 256 || n == 0 {
                continue;
            }
            if let Ok(name) = String::from_utf16(std::slice::from_raw_parts(r.lpServiceName, n)) {
                result.push((name, s.dwProcessId));
            }
        }
    }
    let mut counts = std::collections::HashMap::new();
    for (_, pid) in &result {
        *counts.entry(*pid).or_insert(0) += 1;
    }
    result.retain(|(_, pid)| counts[pid] == 1);
    Ok(result)
}
fn dedicated(path: &str) -> bool {
    !matches!(
        path.rsplit('\\')
            .next()
            .unwrap_or("")
            .to_ascii_lowercase()
            .as_str(),
        "svchost.exe" | "services.exe" | "rundll32.exe" | "dllhost.exe" | "lsass.exe" | "system"
    )
}
pub fn services() -> Result<Vec<Service>> {
    let mut result = Vec::new();
    for (name, pid) in service_rows()? {
        if let Some(path) = image(pid)
            && dedicated(&path)
            && native::check_exe(&path).is_ok()
        {
            result.push(Service { name, path });
        }
    }
    result.sort_by_key(|s| s.name.to_lowercase());
    Ok(result)
}
fn owner(client: u16, server: u16) -> Option<u32> {
    let mut n = 0;
    unsafe {
        let query = |p, n| GetExtendedTcpTable(p, n, 0, AF_INET as u32, TCP_TABLE_OWNER_PID_ALL, 0);
        if query(null_mut(), &mut n) != ERROR_INSUFFICIENT_BUFFER || !(4..=16_777_216).contains(&n)
        {
            return None;
        }
        let mut buf = vec![0u32; (n as usize).div_ceil(4)];
        if query(buf.as_mut_ptr().cast(), &mut n) != 0 {
            return None;
        }
        let size = buf[0] as usize;
        if 4 + size * size_of::<MIB_TCPROW_OWNER_PID>() > buf.len() * 4 {
            return None;
        }
        let rows =
            std::slice::from_raw_parts(buf.as_ptr().add(1).cast::<MIB_TCPROW_OWNER_PID>(), size);
        rows.iter()
            .find(|r| {
                r.dwState == MIB_TCP_STATE_ESTAB as u32
                    && r.dwLocalAddr.to_ne_bytes() == [127, 0, 0, 1]
                    && r.dwRemoteAddr == r.dwLocalAddr
                    && u16::from_be(r.dwLocalPort as u16) == client
                    && u16::from_be(r.dwRemotePort as u16) == server
            })
            .map(|r| r.dwOwningPid)
    }
}
struct Win {
    plan: Plan,
    adapter: Adapter,
}
impl Policy for Win {
    fn interface(&self) -> Option<u32> {
        native::adapters()
            .ok()?
            .iter()
            .any(|a| a == &self.adapter && a.up)
            .then_some(self.adapter.index)
    }
    fn owns(&self, client: u16, server: u16) -> bool {
        let Some(pid) = owner(client, server) else {
            return false;
        };
        let Some(path) = image(pid) else { return false };
        if !dedicated(&path) {
            return false;
        }
        if self.plan.apps.iter().any(|a| a.eq_ignore_ascii_case(&path)) {
            return true;
        }
        if self.plan.services.is_empty() {
            return false;
        }
        service_rows().is_ok_and(|rows| {
            rows.into_iter().any(|(name, id)| {
                id == pid
                    && self
                        .plan
                        .services
                        .iter()
                        .any(|s| s.name == name && s.path == path)
            })
        })
    }
}
pub fn start(plan: Plan) -> Result<()> {
    let port = plan.https_port.context("Select HTTPS in Web first")?;
    ensure!(
        !crate::catalog::elevated() && io::stdin().is_terminal() && io::stdout().is_terminal(),
        "Use a regular interactive console"
    );
    ensure!(
        plan.apps.iter().all(|p| dedicated(p)),
        "Shared system executable"
    );
    let adapter = native::preflight(&plan)?;
    crate::summary(&plan);
    println!(
        "{} #{} · {}",
        adapter.name,
        adapter.index,
        tr!(
            "Только HTTPS CONNECT на внешний IPv4:443. DNS системный. Введите START для запуска или Enter для отмены.",
            "Only HTTPS CONNECT to external IPv4:443. System DNS. Type START to start or Enter to cancel."
        )
    );
    let mut answer = String::new();
    io::stdin().read_line(&mut answer)?;
    if answer.trim() != "START" {
        return Ok(());
    }
    ensure!(adapter == native::preflight(&plan)?, "Adapter changed");
    let handle = Session::open(Win { plan, adapter }, port)?;
    println!(
        "{} http://127.0.0.1:{}\n{}",
        tr!(
            "Прокси HTTPS в настройках выбранного клиента:",
            "Set this HTTPS proxy in the selected client:"
        ),
        handle.port,
        tr!(
            "Enter: остановить. Не устанавливайте прокси для всей системы.",
            "Enter stops routing. Do not set a system-wide proxy."
        )
    );
    io::stdin().read_line(&mut String::new())?;
    drop(handle);
    Ok(())
}
#[cfg(test)]
mod tests {
    #[test]
    fn rejects_shared_process() {
        assert!(!super::dedicated(r"C:\Windows\System32\SVCHOST.EXE"));
        assert!(super::dedicated(r"C:\Tools\Agent.exe"));
    }
}
