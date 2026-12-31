//! Fixed echo fixture: no arbitrary target, shell, proxy or adapter settings.
use std::{
    io::{self, IsTerminal, Read, Write},
    net::{Ipv4Addr, TcpStream, UdpSocket},
    time::Duration,
};
fn main() -> io::Result<()> {
    if std::env::args().nth(1).as_deref() != Some("--isolated-lab") || !io::stdin().is_terminal() {
        println!("Offline by default. Isolated VM only. No packets sent.");
        return Ok(());
    }
    println!("VM only: TCP and UDP echo at 198.51.100.10:18762. Type ECHO LAB to confirm.");
    let mut answer = String::new();
    io::stdin().read_line(&mut answer)?;
    if answer.trim() != "ECHO LAB" {
        return Ok(());
    }
    let peer = (Ipv4Addr::new(198, 51, 100, 10), 18762).into();
    let wait = Duration::from_secs(3);
    let mut tcp = TcpStream::connect_timeout(&peer, wait)?;
    tcp.set_read_timeout(Some(wait))?;
    tcp.set_write_timeout(Some(wait))?;
    tcp.write_all(b"ST-TCP-1")?;
    let mut data = [0; 8];
    tcp.read_exact(&mut data)?;
    if &data != b"ST-TCP-1" {
        return Err(io::Error::other("TCP echo mismatch"));
    }
    let udp = UdpSocket::bind((Ipv4Addr::UNSPECIFIED, 0))?;
    udp.set_read_timeout(Some(wait))?;
    udp.set_write_timeout(Some(wait))?;
    udp.connect(peer)?;
    udp.send(b"ST-UDP-1")?;
    let mut datagram = [0; 32];
    let n = udp.recv(&mut datagram)?;
    if &datagram[..n] != b"ST-UDP-1" || tcp.local_addr()?.ip() != udp.local_addr()?.ip() {
        return Err(io::Error::other("Datagram or source mismatch"));
    }
    println!(
        "TCP {} UDP {}: echo matched. Verify source IP at peer.",
        tcp.local_addr()?,
        udp.local_addr()?
    );
    Ok(())
}
