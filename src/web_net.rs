//! Network access is explicit. Never fall back to a wildcard or to cleartext.
use crate::{model::Interface, web};
use anyhow::{Context, Result, bail, ensure};
use hyper_util::{rt::TokioIo, service::TowerToHyperService};
use socket2::{Domain, Socket, Type};
use std::{
    collections::BTreeSet,
    fs::OpenOptions,
    io::{self, IsTerminal, Read, Write},
    net::{IpAddr, SocketAddr},
    os::unix::fs::{MetadataExt, OpenOptionsExt},
    path::{Path, PathBuf},
    sync::Arc,
    time::Duration,
};
use tokio::{net::TcpListener, sync::Semaphore, task::JoinSet, time::timeout};
use tokio_rustls::{
    TlsAcceptor,
    rustls::{
        ServerConfig,
        pki_types::{CertificateDer, PrivateKeyDer, pem::PemObject},
    },
};

#[derive(clap::Args)]
pub struct Options {
    #[arg(long, default_value_t = 9177)]
    pub port: u16,
    #[arg(long, conflicts_with_all=["choose","interface","tls_cert","tls_key","key_file","ipv6"],help=tr!("Показать интерфейсы и выйти","List interfaces and exit"))]
    list_interfaces: bool,
    #[arg(short='i',long,value_delimiter=',',value_name="IFACE",help=tr!("HTTPS только на этих интерфейсах (повторяемый параметр)","Serve HTTPS only on these interfaces (repeatable)"))]
    interface: Vec<String>,
    #[arg(long,conflicts_with="interface",help=tr!("Выбрать интерфейсы по номерам","Pick interfaces by number"))]
    choose: bool,
    #[arg(long,help=tr!("Включить IPv6, кроме link-local","Include IPv6 except link-local"))]
    ipv6: bool,
    #[arg(long,help=tr!("Ключ доступа HTTPS: прочитать или создать файл 0600","HTTPS access key: read or create a mode 0600 file"))]
    key_file: Option<PathBuf>,
    #[arg(long,requires="tls_key",help=tr!("Цепочка сертификатов PEM для выбранных IP","PEM certificate chain covering the selected IPs"))]
    tls_cert: Option<PathBuf>,
    #[arg(long,requires="tls_cert",help=tr!("Файл закрытого ключа TLS (PEM)","TLS private key file (PEM)"))]
    tls_key: Option<PathBuf>,
}

impl Options {
    pub fn network(&self) -> bool {
        self.list_interfaces
            || self.choose
            || !self.interface.is_empty()
            || self.ipv6
            || self.tls_cert.is_some()
            || self.key_file.is_some()
    }
}

fn choices(interfaces: &[Interface], v6: bool) -> Vec<(String, Vec<IpAddr>)> {
    let mut rows = vec![("lo".to_string(), vec![IpAddr::from([127, 0, 0, 1])])];
    if v6 {
        rows[0].1.push(IpAddr::V6(std::net::Ipv6Addr::LOCALHOST));
    }
    for i in interfaces
        .iter()
        .filter(|i| i.up && crate::model::ifname(&i.name))
    {
        let ips: BTreeSet<IpAddr> = i
            .ipv4
            .iter()
            .chain(&i.ipv6)
            .filter_map(|s| s.split('/').next()?.parse::<IpAddr>().ok())
            .filter(|ip| {
                !ip.is_unspecified()
                    && !ip.is_loopback()
                    && !ip.is_multicast()
                    && match ip {
                        IpAddr::V4(a) => !a.is_broadcast(),
                        IpAddr::V6(a) => {
                            v6 && !a.is_unicast_link_local() && a.to_ipv4_mapped().is_none()
                        }
                    }
            })
            .collect();
        if !ips.is_empty() {
            rows.push((i.name.clone(), ips.into_iter().collect()));
        }
    }
    rows
}

fn select(rows: &[(String, Vec<IpAddr>)], names: &[String]) -> Result<Vec<(String, IpAddr)>> {
    let mut seen = BTreeSet::new();
    let mut endpoints = Vec::new();
    for name in names {
        let (_, ips) = rows.iter().find(|(n, _)| n == name).with_context(|| {
            tfmt!(
                "Нет доступного адреса на {name}. См. --list-interfaces",
                "No eligible address on {name}. See --list-interfaces"
            )
        })?;
        for &ip in ips {
            if seen.insert((name, ip)) {
                endpoints.push((name.clone(), ip));
            }
        }
    }
    ensure!(
        !endpoints.is_empty(),
        tr!(
            "Укажите --interface или --choose",
            "Specify --interface or --choose"
        )
    );
    Ok(endpoints)
}

fn key(path: Option<&Path>) -> Result<String> {
    let Some(path) = path else {
        ensure!(
            io::stdout().is_terminal(),
            tr!(
                "Для запуска HTTPS без терминала нужен --key-file",
                "Use --key-file for unattended HTTPS"
            )
        );
        return web::random_key();
    };
    let mut opts = OpenOptions::new();
    opts.write(true).create_new(true).mode(0o600);
    match opts.open(path) {
        Ok(mut f) => {
            let value = web::random_key()?;
            writeln!(f, "{value}")?;
            f.sync_all()?;
            Ok(value)
        }
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {
            let f = OpenOptions::new()
                .read(true)
                .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
                .open(path)?;
            let meta = f.metadata()?;
            ensure!(
                meta.is_file()
                    && meta.uid() == unsafe { libc::geteuid() }
                    && meta.mode() & 0o077 == 0
                    && meta.len() <= 66,
                tr!(
                    "Нужен собственный файл ключа с правами 0600",
                    "Key file must be owned by you with mode 0600"
                )
            );
            let mut value = String::new();
            f.take(67).read_to_string(&mut value)?;
            let value = value.trim_end();
            ensure!(
                value.len() == 64 && value.bytes().all(|b| b.is_ascii_hexdigit()),
                tr!(
                    "Нужны 64 шестнадцатеричных символа",
                    "Expected 64 hexadecimal digits"
                )
            );
            Ok(value.into())
        }
        Err(e) => Err(e.into()),
    }
}

fn tls(options: &Options, ips: &[(String, IpAddr)]) -> Result<(TlsAcceptor, String)> {
    let (chain, private) = match (&options.tls_cert, &options.tls_key) {
        (Some(cert), Some(key)) => {
            let chain =
                CertificateDer::pem_file_iter(cert)?.collect::<std::result::Result<Vec<_>, _>>()?;
            (chain, PrivateKeyDer::from_pem_file(key)?)
        }
        (None, None) => {
            let pair = rcgen::generate_simple_self_signed(
                ips.iter().map(|(_, ip)| ip.to_string()).collect::<Vec<_>>(),
            )?;
            (
                vec![pair.cert.der().clone()],
                PrivateKeyDer::Pkcs8(pair.key_pair.serialize_der().into()),
            )
        }
        _ => bail!("--tls-cert + --tls-key"),
    };
    let cert = chain
        .first()
        .context(tr!("Нет сертификата TLS", "Missing TLS certificate"))?;
    let hash = ring::digest::digest(&ring::digest::SHA256, cert.as_ref());
    let fp = hash
        .as_ref()
        .iter()
        .map(|b| format!("{b:02X}"))
        .collect::<Vec<_>>()
        .join(":");
    // Keep one portable TLS provider for all three targets including RV64GC.
    // rustls 0.23.48 marks ring as classical-only. Use its standard TLS suites.
    #[allow(deprecated)]
    let provider = tokio_rustls::rustls::crypto::ring::default_provider();
    let config = ServerConfig::builder_with_provider(Arc::new(provider))
        .with_safe_default_protocol_versions()?
        .with_no_client_auth()
        .with_single_cert(chain, private)?;
    Ok((TlsAcceptor::from(Arc::new(config)), fp))
}

fn bind(dev: &str, addr: SocketAddr) -> Result<TcpListener> {
    let socket = Socket::new(Domain::for_address(addr), Type::STREAM, None)?;
    socket.set_reuse_address(true)?;
    if addr.is_ipv6() {
        socket.set_only_v6(true)?;
    }
    // A destination IP alone does not restrict the incoming device on Linux.
    socket.bind_device(Some(dev.as_bytes()))?;
    socket.bind(&addr.into())?;
    socket.listen(64)?;
    socket.set_nonblocking(true)?;
    Ok(TcpListener::from_std(socket.into())?)
}

async fn serve(
    listener: TcpListener,
    acceptor: TlsAcceptor,
    app: axum::Router,
    limit: Arc<Semaphore>,
) -> Result<()> {
    loop {
        let permit = limit.clone().acquire_owned().await?;
        let (stream, _) = listener.accept().await?;
        let tls = acceptor.clone();
        let app = app.clone();
        tokio::spawn(async move {
            let _permit = permit;
            let Ok(Ok(stream)) = timeout(Duration::from_secs(8), tls.accept(stream)).await else {
                return;
            };
            let mut connection = hyper::server::conn::http1::Builder::new();
            connection.keep_alive(false).max_buf_size(32 * 1024);
            let _ = timeout(
                Duration::from_secs(90),
                connection.serve_connection(TokioIo::new(stream), TowerToHyperService::new(app)),
            )
            .await;
        });
    }
}

pub async fn run(socket: &Path, mut options: Options, interfaces: &[Interface]) -> Result<()> {
    let rows = choices(interfaces, options.ipv6 || options.list_interfaces);
    if options.list_interfaces || options.choose {
        for (idx, (name, ips)) in rows.iter().enumerate() {
            println!(
                "{:2}  {name:15} {}",
                idx + 1,
                ips.iter()
                    .map(ToString::to_string)
                    .collect::<Vec<_>>()
                    .join(", ")
            );
        }
        if options.list_interfaces {
            return Ok(());
        }
        eprint!(
            "{}",
            tr!(
                "Номера интерфейсов через запятую: ",
                "Interface numbers separated by commas: "
            )
        );
        io::stderr().flush()?;
        let mut input = String::new();
        io::stdin().read_line(&mut input)?;
        for word in input
            .split([',', ' ', '\n', '\t', '\r'])
            .filter(|s| !s.is_empty())
        {
            let i = word
                .parse::<usize>()?
                .checked_sub(1)
                .and_then(|i| rows.get(i))
                .context(tr!("Нет такого номера", "Invalid selection"))?;
            options.interface.push(i.0.clone());
        }
    }
    let endpoints = select(&rows, &options.interface)?;
    let (acceptor, fp) = tls(&options, &endpoints)?;
    let mut listeners = Vec::new();
    let mut port = options.port;
    for (dev, ip) in endpoints {
        let addr = SocketAddr::new(ip, port);
        let listener = bind(&dev, addr).with_context(|| format!("{dev}: {addr}"))?;
        port = listener.local_addr()?.port();
        listeners.push((dev, listener));
    }
    let access = key(options.key_file.as_deref())?;
    let limit = Arc::new(Semaphore::new(64));
    let mut tasks = JoinSet::new();
    println!("TLS SHA-256: {fp}");
    if options.tls_cert.is_none() {
        println!(
            "{}",
            tr!(
                "Временный сертификат. Сверьте отпечаток до ввода ключа.",
                "Temporary certificate. Verify the fingerprint before entering the key."
            )
        );
    }
    if options.key_file.is_none() {
        println!("{}: {access}", tr!("Ключ доступа", "Access key"));
    }
    for (dev, listener) in listeners {
        let (origin, app) = web::https_router(socket, listener.local_addr()?, &access);
        println!("SplitTun HTTPS [{dev}]: {origin}/");
        tasks.spawn(serve(listener, acceptor.clone(), app, limit.clone()));
    }
    // Failure of any listener tears down the entire selection.
    tasks.join_next().await.context("No HTTPS listeners")??
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_named_addresses_and_no_fallback() {
        let iface = Interface {
            name: "zt0".into(),
            kind: "test".into(),
            up: true,
            ipv4: vec!["192.0.2.8/24".into(), "0.0.0.0/0".into()],
            ipv6: vec!["fe80::1/64".into(), "2001:db8::1/64".into()],
            default4: false,
            default6: false,
        };
        let rows = choices(std::slice::from_ref(&iface), false);
        assert_eq!(
            select(&rows, &["zt0".into(), "zt0".into()]).unwrap().len(),
            1
        );
        assert!(select(&rows, &["zt0".into(), "*".into()]).is_err());
        assert!(select(&rows, &[]).is_err());
        assert_eq!(
            select(&choices(&[iface], true), &["zt0".into()])
                .unwrap()
                .len(),
            2
        );
    }
}
