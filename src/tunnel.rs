//! Reads the UDP port of in-kernel WireGuard and AmneziaWG interfaces over generic netlink.
//!
//! Linux keeps the application's socket attached to a packet after encryption, so an
//! application rule would match the encrypted packet too and route it into the tunnel again.
//! The source port identifies such packets: the kernel owns it, applications cannot bind it.
use anyhow::{Context, Result, bail, ensure};
use std::{
    io::{Read, Write},
    os::fd::{FromRawFd, OwnedFd},
};

const HEADER: usize = 16;
const GENERIC: usize = 4;
const CONTROL_FAMILY: u16 = 16;

pub fn is_kernel_tunnel(kind: &str) -> bool {
    matches!(kind, "wireguard" | "amneziawg")
}

fn attribute(out: &mut Vec<u8>, kind: u16, text: &str) {
    let len = 4 + text.len() + 1;
    out.extend((len as u16).to_ne_bytes());
    out.extend(kind.to_ne_bytes());
    out.extend(text.as_bytes());
    out.resize(out.len() + 1 + (len.next_multiple_of(4) - len), 0);
}

fn request(family: u16, command: u8, dump: bool, kind: u16, text: &str) -> Vec<u8> {
    let flags = libc::NLM_F_REQUEST | if dump { libc::NLM_F_DUMP } else { 0 };
    let mut body = vec![command, 1, 0, 0];
    attribute(&mut body, kind, text);
    let mut out = Vec::new();
    out.extend(((HEADER + body.len()) as u32).to_ne_bytes());
    out.extend(family.to_ne_bytes());
    out.extend((flags as u16).to_ne_bytes());
    out.extend([1, 0, 0, 0, 0, 0, 0, 0]);
    out.extend(body);
    out
}

fn u16_at(data: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_ne_bytes(data.get(at..at + 2)?.try_into().ok()?))
}

/// First value of a two-byte attribute in the messages of one datagram.
fn find_u16(mut data: &[u8], family: u16, wanted: u16) -> Result<Option<u16>> {
    while data.len() >= HEADER {
        let len = u32::from_ne_bytes(data[..4].try_into()?) as usize;
        ensure!(
            (HEADER..=data.len()).contains(&len),
            tr!("Неполный ответ ядра", "Incomplete kernel response")
        );
        let (message, kind) = (&data[HEADER..len], u16_at(data, 4).unwrap_or(0));
        if i32::from(kind) == libc::NLMSG_ERROR {
            let code = message
                .get(..4)
                .context(tr!("Неполный ответ ядра", "Incomplete kernel response"))?;
            bail!(std::io::Error::from_raw_os_error(-i32::from_ne_bytes(
                code.try_into()?
            )));
        }
        if i32::from(kind) == libc::NLMSG_DONE {
            return Ok(None);
        }
        let mut attrs = message.get(GENERIC..).unwrap_or(&[]);
        while kind == family && attrs.len() >= 4 {
            let size = usize::from(u16_at(attrs, 0).unwrap_or(0));
            ensure!(
                (4..=attrs.len()).contains(&size),
                tr!("Неполный атрибут ядра", "Incomplete kernel attribute")
            );
            if u16_at(attrs, 2).unwrap_or(0) & 0x3fff == wanted {
                return Ok(u16_at(&attrs[..size], 4));
            }
            attrs = &attrs[size.next_multiple_of(4).min(attrs.len())..];
        }
        data = &data[len.next_multiple_of(4).min(data.len())..];
    }
    Ok(None)
}

fn ask(message: &[u8], family: u16, wanted: u16) -> Result<u16> {
    let fd = unsafe {
        libc::socket(
            libc::AF_NETLINK,
            libc::SOCK_RAW | libc::SOCK_CLOEXEC,
            libc::NETLINK_GENERIC,
        )
    };
    ensure!(fd >= 0, std::io::Error::last_os_error());
    let limit = libc::timeval {
        tv_sec: 2,
        tv_usec: 0,
    };
    unsafe {
        libc::setsockopt(
            fd,
            libc::SOL_SOCKET,
            libc::SO_RCVTIMEO,
            (&raw const limit).cast(),
            size_of_val(&limit) as libc::socklen_t,
        );
    }
    let mut socket = std::fs::File::from(unsafe { OwnedFd::from_raw_fd(fd) });
    socket.write_all(message)?;
    let mut buffer = vec![0u8; 65536];
    let size = socket.read(&mut buffer)?;
    let found = find_u16(&buffer[..size], family, wanted);
    // The answer about a tunnel also contains its private key.
    buffer.fill(0);
    std::hint::black_box(&buffer);
    found?.context(tr!(
        "Ядро не сообщило нужное значение",
        "The kernel did not return the requested value"
    ))
}

/// Zero means that the tunnel has no UDP socket now, for example while it is down.
pub fn listen_port(kind: &str, interface: &str) -> Result<u16> {
    // CTRL_CMD_GETFAMILY by CTRL_ATTR_FAMILY_NAME, answer in CTRL_ATTR_FAMILY_ID.
    let family = ask(
        &request(CONTROL_FAMILY, 3, false, 2, kind),
        CONTROL_FAMILY,
        1,
    )?;
    // WG_CMD_GET_DEVICE by WGDEVICE_A_IFNAME, answer in WGDEVICE_A_LISTEN_PORT.
    ask(&request(family, 0, true, 2, interface), family, 6)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builds_aligned_request_and_reads_attribute() {
        let m = request(33, 0, true, 2, "awg0");
        assert_eq!(m.len(), 32);
        assert_eq!(u32::from_ne_bytes(m[..4].try_into().unwrap()), 32);
        assert_eq!(&m[20..29], b"\x09\0\x02\0awg0\0");
        let mut answer = m.clone();
        answer.extend([6, 0, 6, 0]);
        answer.extend(51820u16.to_ne_bytes());
        answer.extend([0, 0]);
        let len = answer.len() as u32;
        answer[..4].copy_from_slice(&len.to_ne_bytes());
        assert_eq!(find_u16(&answer, 33, 6).unwrap(), Some(51820));
        assert_eq!(find_u16(&answer, 34, 6).unwrap(), None);
        assert!(find_u16(&answer[..36], 33, 6).is_err());
    }
}
