//! Compiled only with health-lab. The disposable guest has no external NIC.
use super::{Job, Observation, Ordering, Snapshot};
use crate::model::{Config, Exit, Fallback, Kind};
use anyhow::{Result, ensure};
use socket2::{Domain, Socket, Type};
use std::{
    io::{ErrorKind, Read, Write},
    net::{Ipv4Addr, SocketAddrV4, TcpStream},
    path::Path,
    time::{Duration, Instant},
};

const APP: &str = "/app@demo.service";
const HOSTS: [Ipv4Addr; 2] = [
    Ipv4Addr::new(198, 51, 100, 12),
    Ipv4Addr::new(198, 51, 100, 13),
];
const LIMIT: usize = 4096;
const DEADLINE: Duration = Duration::from_secs(2);

fn isolated() -> bool {
    std::env::var("SPLITTUN_QEMU_TEST").as_deref() == Ok("1")
        && Path::new("/vm-splittun/isolated").is_file()
}

pub(super) fn validate(path: &Path) -> Result<()> {
    ensure!(
        path.as_os_str() == "/vm-splittun/state.json" && isolated(),
        tr!(
            "--monitor-lab разрешён только в изолированной гостевой VM",
            "--monitor-lab requires the isolated QEMU guest"
        )
    );
    Ok(())
}

fn device(config: &Config, exit: &Exit) -> Option<&'static str> {
    let ([group], [rule], Exit::Primary(primary)) = (&config.groups[..], &config.rules[..], exit)
    else {
        return None;
    };
    let dev = match primary.as_str() {
        "vpn0" => "vpn0",
        "awg0" => "awg0",
        _ => return None,
    };
    (group.name == format!("Lab-{dev}")
        && group.interface == dev
        && group.fallback == Fallback::Block
        && config.gateways.is_empty()
        && rule.enabled
        && rule.kind == Kind::App
        && rule.group.as_ref() == Some(&group.name)
        && rule.interface == dev
        && rule.value == APP)
        .then_some(dev)
}

fn matches_route(trace: &serde_json::Value, dev: &str) -> bool {
    trace["decision"] == "application"
        && trace["interface"] == dev
        && trace["kernel_interface"] == dev
        && trace["egress_guard"] == "ok"
        && trace["demo"] == false
        && trace.get("lookup").is_none()
}

pub(super) fn observe(job: &Job, snapshot: &Snapshot) -> Result<Observation> {
    use Observation::*;
    ensure!(isolated() && job.plan.exits.len() == 1 && job.plan.ready(APP));
    let Some((group, exit)) = job.plan.exits.first_key_value() else {
        return Ok(CheckError);
    };
    let Some(dev) = device(&job.config, exit) else {
        return Ok(CheckError);
    };
    ensure!(group == &job.config.groups[0].name);
    // Validate the entire pair before opening even the first socket.
    for addr in HOSTS {
        ensure!(
            !snapshot.interfaces.iter().flat_map(|i| &i.ipv4).any(|n| n
                .split('/')
                .next()
                .and_then(|s| s.parse().ok())
                == Some(addr))
        );
        let trace = job.plan.trace(APP, addr.into(), false)?;
        if trace["lookup"] == "unavailable" {
            return Ok(NoRoute);
        }
        ensure!(matches_route(&trace, dev));
    }
    let mut replies = 0;
    for addr in HOSTS {
        ensure!(job.plan.ready(APP) && !job.cancelled.load(Ordering::Acquire));
        if probe(dev, addr, job)? {
            replies += 1;
        }
    }
    Ok(match replies {
        0 => BothSilent,
        1 => OneSilent,
        _ => BothReplied,
    })
}

fn valid_response(data: &[u8]) -> bool {
    let Ok(text) = std::str::from_utf8(data) else {
        return false;
    };
    let Some((headers, body)) = text.split_once("\r\n\r\n") else {
        return false;
    };
    let mut status = headers
        .lines()
        .next()
        .unwrap_or_default()
        .split_ascii_whitespace();
    matches!(status.next(), Some("HTTP/1.0" | "HTTP/1.1"))
        && status.next() == Some("200")
        && matches!(body, "vpn\n" | "vpn")
}

// Only the explicit transport timeout simulated by the guest counts as
// silence. Bind, route, I/O and HTTP errors invalidate the entire observation.
fn probe(dev: &str, addr: Ipv4Addr, job: &Job) -> Result<bool> {
    let socket = Socket::new(Domain::IPV4, Type::STREAM, None)?;
    socket.bind_device(Some(dev.as_bytes()))?;
    let target = SocketAddrV4::new(addr, 8088);
    let start = Instant::now();
    ensure!(!job.cancelled.load(Ordering::Acquire));
    if let Err(error) = socket.connect_timeout(&target.into(), DEADLINE) {
        if error.kind() == ErrorKind::TimedOut {
            return Ok(false);
        }
        return Err(error.into());
    }
    let mut stream: TcpStream = socket.into();
    let text = format!("GET / HTTP/1.0\r\nHost: {target}\r\nConnection: close\r\n\r\n");
    let mut request = text.as_bytes();
    while !request.is_empty() {
        ensure!(!job.cancelled.load(Ordering::Acquire));
        stream.set_write_timeout(Some(DEADLINE.saturating_sub(start.elapsed())))?;
        let sent = stream.write(request)?;
        ensure!(sent > 0);
        request = &request[sent..];
    }
    let mut response = [0u8; LIMIT + 1];
    let mut received = 0;
    loop {
        ensure!(!job.cancelled.load(Ordering::Acquire));
        stream.set_read_timeout(Some(DEADLINE.saturating_sub(start.elapsed())))?;
        let n = stream.read(&mut response[received..])?;
        if n == 0 {
            break;
        }
        received += n;
        ensure!(received <= LIMIT);
    }
    ensure!(valid_response(&response[..received]));
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn only_fixed_primary_assignment_is_eligible() {
        assert!(validate(Path::new("/tmp/state.json")).is_err());
        let mut c: Config = serde_json::from_value(json!({
            "groups":[{"name":"Lab-vpn0","interface":"vpn0"}],
            "rules":[{"name":"Test","kind":"app","value":APP,"interface":"vpn0","group":"Lab-vpn0"}]
        }))
        .unwrap();
        let primary = Exit::Primary("vpn0".into());
        assert_eq!(device(&c, &primary), Some("vpn0"));
        for exit in [
            Exit::Backup("vpn0".into()),
            Exit::Primary("wan0".into()),
            Exit::System,
            Exit::Blocked,
        ] {
            assert!(device(&c, &exit).is_none());
        }
        c.groups[0].fallback = Fallback::System;
        assert!(device(&c, &primary).is_none());
        c.groups[0].fallback = Fallback::Block;
        c.rules[0].value = "/other.service".into();
        assert!(device(&c, &primary).is_none());
        c.rules[0].value = APP.into();
        c.rules.push(c.rules[0].clone());
        assert!(device(&c, &primary).is_none());
    }

    #[test]
    fn reject_wrong_paths_and_http_results_without_sending_anything() {
        let trace = json!({"decision":"application","interface":"vpn0","kernel_interface":"vpn0","egress_guard":"ok","demo":false});
        assert!(matches_route(&trace, "vpn0"));
        for (field, value) in [
            ("decision", "system"),
            ("decision", "blocked"),
            ("decision", "direct"),
            ("decision", "network"),
            ("interface", "wan0"),
            ("kernel_interface", "wan0"),
            ("egress_guard", "mismatch"),
            ("lookup", "unavailable"),
        ] {
            let mut changed = trace.clone();
            changed[field] = value.into();
            assert!(!matches_route(&changed, "vpn0"));
        }
        assert!(valid_response(
            b"HTTP/1.0 200 OK\r\nContent-Length: 4\r\n\r\nvpn\n"
        ));
        for invalid in [
            "HTTP/1.0 200 OK\r\n\r\nlan\n",
            "HTTP/1.1 302 Found\r\n\r\nvpn\n",
            "HTTP/1.1 200 OK\r\n\r\nvpn extra",
            "vpn",
        ] {
            assert!(!valid_response(invalid.as_bytes()));
        }
    }
}
