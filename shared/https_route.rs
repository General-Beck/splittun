//! Opt-in, application-scoped HTTPS. No external listener, protocol sniffing,
//! HTTP forwarding, global proxy configuration or system-route fallback.
use socket2::{Domain, Protocol, Socket, Type};
use std::{
    io::{self, Read, Write},
    net::{Ipv4Addr, Shutdown, SocketAddr, TcpListener, TcpStream, ToSocketAddrs},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
    thread,
    time::{Duration, Instant},
};
const TIMEOUT: Duration = Duration::from_secs(8);
pub trait Policy: Send + Sync + 'static {
    fn owns(&self, client: u16, server: u16) -> bool;
    fn interface(&self) -> Option<u32>;
}

fn authority(line: &str) -> Option<&str> {
    let mut words = line.split(' ');
    if words.next()? != "CONNECT" {
        return None;
    }
    let host = words.next()?.strip_suffix(":443")?;
    if !matches!(words.next()?, "HTTP/1.0" | "HTTP/1.1")
        || words.next().is_some()
        || host.len() > 253
        || !host.contains('.')
        || !host.split('.').all(|s| {
            (1..=63).contains(&s.len())
                && !s.starts_with('-')
                && !s.ends_with('-')
                && s.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
        })
    {
        return None;
    }
    Some(host)
}
fn external(ip: Ipv4Addr) -> bool {
    let [a, b, c, _] = ip.octets();
    !(ip.is_loopback()
        || ip.is_private()
        || ip.is_link_local()
        || ip.is_documentation()
        || a == 0
        || a >= 224
        || (a == 100 && (64..128).contains(&b))
        || (a == 198 && (b == 18 || b == 19))
        || (a == 192 && b == 0 && c == 0))
}
fn connect(addr: SocketAddr, index: u32) -> io::Result<TcpStream> {
    if index == 0 {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    let s = Socket::new(Domain::IPV4, Type::STREAM, Some(Protocol::TCP))?;
    #[cfg(windows)]
    {
        use std::os::windows::io::AsRawSocket;
        use windows_sys::Win32::Networking::WinSock::*;
        let v = index.to_be_bytes();
        if unsafe {
            setsockopt(
                s.as_raw_socket() as usize,
                IPPROTO_IP,
                IP_UNICAST_IF,
                v.as_ptr(),
                4,
            )
        } != 0
        {
            return Err(io::Error::from_raw_os_error(unsafe { WSAGetLastError() }));
        }
    }
    #[cfg(target_os = "macos")]
    s.bind_device_by_index_v4(std::num::NonZeroU32::new(index))?;
    #[cfg(not(any(windows, target_os = "macos")))]
    s.bind_device_by_index_v4(std::num::NonZeroU32::new(index))?;
    s.connect_timeout(&addr.into(), TIMEOUT)?;
    Ok(s.into())
}
fn request(stream: &mut TcpStream) -> io::Result<String> {
    let mut data = Vec::new();
    let start = Instant::now();
    while data.len() < 8192 && start.elapsed() < TIMEOUT {
        let mut c = [0];
        stream.read_exact(&mut c)?;
        data.push(c[0]);
        if data.ends_with(b"\r\n\r\n") {
            let line = std::str::from_utf8(&data)
                .ok()
                .and_then(|s| s.split("\r\n").next())
                .and_then(authority);
            return line
                .map(str::to_owned)
                .ok_or_else(|| io::ErrorKind::InvalidInput.into());
        }
    }
    Err(io::ErrorKind::InvalidInput.into())
}
fn pump(mut src: TcpStream, mut dest: TcpStream) {
    let _ = io::copy(&mut src, &mut dest);
    let _ = dest.shutdown(Shutdown::Write);
}
struct Connections {
    live: AtomicBool,
    seen: AtomicUsize,
    pairs: Mutex<Vec<(usize, TcpStream, Option<TcpStream>)>>,
}
struct Ticket(Arc<Connections>, usize);
impl Drop for Ticket {
    fn drop(&mut self) {
        self.0.pairs.lock().unwrap().retain(|p| p.0 != self.1);
    }
}
fn forward(mut client: TcpStream, policy: &dyn Policy, ticket: Ticket) -> io::Result<()> {
    client.set_read_timeout(Some(TIMEOUT))?;
    client.set_write_timeout(Some(TIMEOUT))?;
    if !policy.owns(client.peer_addr()?.port(), client.local_addr()?.port()) {
        return client.write_all(b"HTTP/1.1 403 Forbidden\r\nConnection: close\r\n\r\n");
    }
    let Ok(name) = request(&mut client) else {
        return client.write_all(b"HTTP/1.1 400 Bad Request\r\nConnection: close\r\n\r\n");
    };
    let remote = (name.as_str(), 443)
        .to_socket_addrs()
        .ok()
        .into_iter()
        .flatten()
        .filter(|a| matches!(a.ip(),std::net::IpAddr::V4(v) if external(v)))
        .take(3)
        .find_map(|a| {
            if !ticket.0.live.load(Ordering::Acquire) {
                return None;
            }
            connect(a, policy.interface()?).ok()
        });
    let Some(remote) = remote else {
        return client.write_all(b"HTTP/1.1 502 Bad Gateway\r\nConnection: close\r\n\r\n");
    };
    {
        let mut connections = ticket.0.pairs.lock().unwrap();
        if !ticket.0.live.load(Ordering::Acquire) {
            return Ok(());
        }
        let Some(pair) = connections.iter_mut().find(|pair| pair.0 == ticket.1) else {
            return Ok(());
        };
        pair.2 = Some(remote.try_clone()?);
    }
    for s in [&client, &remote] {
        s.set_read_timeout(Some(Duration::from_secs(180)))?;
        s.set_write_timeout(Some(Duration::from_secs(30)))?;
    }
    client.write_all(b"HTTP/1.1 200 Connection Established\r\n\r\n")?;
    let back = remote.try_clone()?;
    let out = client.try_clone()?;
    let reply = thread::Builder::new().spawn(move || pump(back, out))?;
    pump(client, remote);
    let _ = reply.join();
    Ok(())
}

pub struct Session {
    shared: Arc<Connections>,
    worker: Option<thread::JoinHandle<()>>,
    pub port: u16,
}
impl Session {
    pub fn open(policy: impl Policy, port: u16) -> io::Result<Self> {
        if port != 0 && port < 1024 {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        let socket = TcpListener::bind((Ipv4Addr::LOCALHOST, port))?;
        let port = socket.local_addr()?.port();
        socket.set_nonblocking(true)?;
        let shared = Arc::new(Connections {
            live: AtomicBool::new(true),
            seen: AtomicUsize::new(0),
            pairs: Mutex::new(vec![]),
        });
        let state = shared.clone();
        let policy = Arc::new(policy);
        let worker = thread::Builder::new().spawn(move || {
            while state.live.load(Ordering::Acquire) {
                match socket.accept() {
                    Ok((stream, peer)) if peer.ip().is_loopback() => {
                        let mut connections = state.pairs.lock().unwrap();
                        if connections.len() >= 40 || !state.live.load(Ordering::Acquire) {
                            continue;
                        }
                        let Ok(copy) = stream.try_clone() else {
                            continue;
                        };
                        let id = state.seen.fetch_add(1, Ordering::Relaxed);
                        connections.push((id, copy, None));
                        drop(connections);
                        let ticket = Ticket(state.clone(), id);
                        let policy = policy.clone();
                        let _ = thread::Builder::new().spawn(move || {
                            let _ = forward(stream, &*policy, ticket);
                        });
                    }
                    _ => thread::sleep(Duration::from_millis(25)),
                }
            }
        })?;
        Ok(Self {
            shared,
            worker: Some(worker),
            port,
        })
    }
}
impl Drop for Session {
    fn drop(&mut self) {
        self.shared.live.store(false, Ordering::Release);
        if let Some(w) = self.worker.take() {
            let _ = w.join();
        }
        let mut pairs = self.shared.pairs.lock().unwrap();
        for (_, local, remote) in pairs.drain(..) {
            let _ = local.shutdown(Shutdown::Both);
            if let Some(r) = remote {
                let _ = r.shutdown(Shutdown::Both);
            }
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn https_only() {
        assert_eq!(
            authority("CONNECT example.org:443 HTTP/1.1"),
            Some("example.org")
        );
        for line in [
            "GET / HTTP/1.1",
            "CONNECT host:80 HTTP/1.0",
            "CONNECT a.b:8080 HTTP/1.1",
            "CONNECT a@b.com:443 HTTP/1.1",
            "CONNECT a..b:443 HTTP/1.1",
        ] {
            assert_eq!(authority(line), None)
        }
    }
    #[test]
    fn no_local_targets() {
        for addr in [
            "127.0.0.1",
            "192.168.1.1",
            "169.254.1.1",
            "10.1.0.1",
            "100.64.0.1",
            "224.0.0.1",
            "0.0.0.0",
            "172.18.1.1",
        ] {
            assert!(!external(addr.parse().unwrap()));
        }
    }
}
