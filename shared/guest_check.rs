//! Integration fixture for a disposable Linux guest with no network device.
mod https_route;
use https_route::{Policy, Session};
use std::{
    io::{BufRead, BufReader, Read, Write},
    net::{TcpListener, TcpStream},
    time::Duration,
};
struct Target(bool, u32);
impl Policy for Target {
    fn owns(&self, _: u16, _: u16) -> bool {
        self.0
    }
    fn interface(&self) -> Option<u32> {
        Some(self.1)
    }
}
fn request(port: u16, dest: &str, expect: &str) -> TcpStream {
    let mut s = TcpStream::connect(("127.0.0.1", port)).unwrap();
    s.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
    write!(s, "CONNECT {dest} HTTP/1.1\r\nHost: {dest}\r\n\r\n").unwrap();
    let mut line = String::new();
    let mut r = BufReader::new(&s);
    r.read_line(&mut line).unwrap();
    assert!(line.contains(expect), "{line:?}");
    if expect == "200" {
        line.clear();
        r.read_line(&mut line).unwrap();
        assert_eq!(line, "\r\n");
    }
    s
}
fn main() {
    assert_eq!(std::env::var("SPLITTUN_QEMU_TEST").as_deref(), Ok("1"));
    assert_eq!(std::fs::read_dir("/sys/class/net").unwrap().count(), 1);
    let server = TcpListener::bind("11.0.0.1:443").unwrap();
    let rejected = Session::open(Target(false, 1), 0).unwrap();
    request(rejected.port, "11.0.0.1:443", "403");
    let missing = Session::open(Target(true, 999999), 0).unwrap();
    request(missing.port, "11.0.0.1:443", "502");
    let allowed = Session::open(Target(true, 1), 0).unwrap();
    request(allowed.port, "127.0.0.1:443", "502");
    request(allowed.port, "11.0.0.1:80", "400");
    let mut client = request(allowed.port, "11.0.0.1:443", "200");
    let (mut remote, _) = server.accept().unwrap();
    remote
        .set_read_timeout(Some(Duration::from_secs(5)))
        .unwrap();
    let mut data = [0; 4];
    client.write_all(b"ping").unwrap();
    remote.read_exact(&mut data).unwrap();
    assert_eq!(&data, b"ping");
    remote.write_all(b"pong").unwrap();
    client.read_exact(&mut data).unwrap();
    assert_eq!(&data, b"pong");
    drop(allowed);
    assert_eq!(client.read(&mut data).unwrap(), 0);
    println!(
        "HTTPS_ROUTE_VM_OK: ownership gate, wrong interface, local address, wrong port, duplex, shutdown"
    );
}
