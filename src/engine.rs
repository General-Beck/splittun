use crate::{
    model::{
        Config, Direct, Exit, ExitReason, Fallback, Gateway, Group, Interface, Kind, Origin, ifname,
    },
    tunnel,
};
use anyhow::{Context, Result, bail, ensure};
use ipnet::IpNet;
use serde_json::Value;
use std::{
    collections::{BTreeMap, BTreeSet},
    fmt::Write as _,
    fs,
    io::{Read as _, Write as _},
    net::{IpAddr, Ipv4Addr, SocketAddr, TcpStream},
    os::unix::fs::MetadataExt,
    process::{Command, Stdio},
    time::Duration,
};

pub mod failback;
const IP: &str = "/usr/bin/ip";
const NFT: &str = "/usr/sbin/nft";
const TABLE: &str = "splittun_managed";
const PROTO: &str = "242";
const MASK: u32 = 0xffff0000;
const WIDTH: usize = 64;
// UINT32_MAX is the IPv6 null-route sentinel skipped by iproute2 flush.
const FALLBACK_METRIC: u32 = u32::MAX - 1;

#[cfg(test)]
pub(crate) type TestCommand = fn(&str, &[&str]) -> Result<String>;
#[cfg(test)]
thread_local! {
    pub(crate) static TEST_COMMAND: std::cell::Cell<TestCommand> =
        const { std::cell::Cell::new(|_, _| panic!("no test kernel configured")) };
}

fn run(bin: &str, args: &[&str], input: Option<&str>) -> Result<String> {
    // Unit tests never execute system networking commands, even on a failed fixture.
    #[cfg(test)]
    if matches!(bin, IP | NFT) {
        return TEST_COMMAND.get()(bin, args);
    }
    let mut cmd = Command::new(bin);
    cmd.args(args).env("LC_ALL", "C");
    if let Some(input) = input {
        let mut child = cmd
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .with_context(|| bin.to_owned())?;
        let mut stdin = child
            .stdin
            .take()
            .with_context(|| Diagnostic::new(|| tr!("stdin команды", "command stdin")))?;
        let input = input.to_owned();
        let (output, written) = std::thread::scope(|s| {
            let writer = s.spawn(move || stdin.write_all(input.as_bytes()));
            let output = child.wait_with_output();
            (output, writer.join())
        });
        let output = output?;
        if output.status.success() {
            written.map_err(|_| {
                anyhow::anyhow!(Diagnostic::new(|| tr!(
                    "Поток stdin завершился с ошибкой",
                    "The stdin writer thread failed"
                )))
            })??;
            return Ok(String::from_utf8_lossy(&output.stdout).into_owned());
        }
        bail!(
            "{bin} {}: {}",
            args.join(" "),
            String::from_utf8_lossy(&output.stderr).trim()
        );
    }
    let output = cmd.output().with_context(|| bin.to_owned())?;
    ensure!(
        output.status.success(),
        "{bin} {}: {}",
        args.join(" "),
        String::from_utf8_lossy(&output.stderr).trim()
    );
    Ok(String::from_utf8_lossy(&output.stdout).into_owned())
}

fn ip(args: &[&str]) -> Result<String> {
    run(IP, args, None)
}
fn ip_json(args: &[&str]) -> Result<Vec<Value>> {
    let mut all = vec!["-j", "-N"];
    all.extend(args);
    Ok(serde_json::from_str(&ip(&all)?)?)
}

fn field<'a>(v: &'a Value, key: &str) -> &'a str {
    v[key].as_str().unwrap_or("")
}
fn num(v: &Value) -> Option<u32> {
    v.as_u64().and_then(|n| n.try_into().ok()).or_else(|| {
        v.as_str().and_then(|s| {
            if let Some(s) = s.strip_prefix("0x") {
                u32::from_str_radix(s, 16).ok()
            } else {
                s.parse().ok()
            }
        })
    })
}
fn table(v: &Value) -> u32 {
    match v.as_str().unwrap_or("") {
        "" if v.is_null() => 254,
        "main" => 254,
        "local" => 255,
        "default" => 253,
        _ => num(v).unwrap_or(0),
    }
}
fn has(v: &Value, flag: &str) -> bool {
    v["flags"]
        .as_array()
        .is_some_and(|a| a.iter().any(|x| x == flag))
}

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
struct Route {
    family: &'static str,
    destination: String,
    gateway: Option<IpAddr>,
    source: Option<IpAddr>,
    metric: u32,
}

// OpenVPN redirect-gateway def1 may use two half-routes instead of default.
fn full_route(routes: &[Route], family: &str) -> bool {
    let has = |dst: &str| {
        routes
            .iter()
            .any(|r| r.family == family && r.destination == dst)
    };
    has("default")
        || if family == "-4" {
            has("0.0.0.0/1") && has("128.0.0.0/1")
        } else {
            has("::/1") && has("8000::/1")
        }
}

/// Index the rule and route dumps already needed by Snapshot. Keep families
/// separate: neither a second IPv4 entry nor the other bank can cover IPv6.
#[derive(Default)]
struct Policy {
    selectors: BTreeSet<(&'static str, usize)>,
    counts: BTreeMap<(&'static str, u32), usize>,
}

impl Policy {
    fn observe(&mut self, family: &'static str, rules: &[Value], routes: &[Value]) {
        for slot in rules.iter().filter_map(Kernel::owned_slot) {
            self.selectors.insert((family, slot));
        }
        for route in routes {
            let tab = table(&route["table"]);
            if (table_id(0)..table_id(2 * WIDTH)).contains(&tab)
                && num(&route["protocol"]) == PROTO.parse().ok()
            {
                *self.counts.entry((family, tab)).or_default() += 1;
            }
        }
    }

    fn intact(&self, plan: &Plan, bank: usize) -> bool {
        plan.routes.values().enumerate().all(|(i, routes)| {
            let slot = bank * WIDTH + i;
            ["-4", "-6"].into_iter().all(|family| {
                let expected = 1 + routes.iter().filter(|r| r.family == family).count();
                self.selectors.contains(&(family, slot))
                    && self
                        .counts
                        .get(&(family, table_id(slot)))
                        .copied()
                        .unwrap_or(0)
                        >= expected
            })
        })
    }
}

type XfrmPolicies = BTreeMap<String, BTreeSet<(u32, IpAddr)>>;

// iproute2 may emit text even with -j for this subcommand. Accept a single
// concrete ESP tunnel template per outbound policy, never an unbound/XFRM
// wildcard. Read policies only, not SA keys.
fn xfrm_policies(text: &str, ids: &BTreeMap<String, u32>) -> XfrmPolicies {
    let mut result = XfrmPolicies::new();
    for record in text.split("\nsrc ") {
        let words: Vec<_> = record.split_whitespace().collect();
        let after = |key: &str| words.windows(2).find(|p| p[0] == key).map(|p| p[1]);
        if after("dir") != Some("out")
            || after("mode") != Some("tunnel")
            || !matches!(after("proto"), Some("esp" | "50"))
            || words.iter().filter(|w| **w == "tmpl").count() != 1
        {
            continue;
        }
        let Some(id) = after("if_id")
            .and_then(|s| num(&Value::from(s)))
            .filter(|v| *v != 0)
        else {
            continue;
        };
        let Some(req) = after("reqid")
            .and_then(|s| num(&Value::from(s)))
            .filter(|v| *v != 0)
        else {
            continue;
        };
        let Some(peer) = words
            .iter()
            .skip_while(|s| **s != "tmpl")
            .skip_while(|s| **s != "dst")
            .nth(1)
            .and_then(|s| s.parse::<IpAddr>().ok())
            .filter(|a| !a.is_unspecified() && !a.is_multicast())
        else {
            continue;
        };
        for (name, _) in ids.iter().filter(|(_, v)| **v == id) {
            result.entry(name.clone()).or_default().insert((req, peer));
        }
    }
    result
}

pub struct Snapshot {
    xfrm: XfrmPolicies,
    policy: Policy,
    pub interfaces: Vec<Interface>,
    routes: BTreeMap<String, Vec<Route>>,
    pub early_policy: bool,
    /// UDP port of each in-kernel tunnel; None when the kernel did not reveal it.
    ports: BTreeMap<String, Option<u16>>,
}

impl Snapshot {
    pub fn read() -> Result<Self> {
        let mut interfaces = Vec::new();
        let mut ids = BTreeMap::new();
        for i in ip_json(&["-details", "address", "show"])? {
            let name = field(&i, "ifname");
            if !ifname(name) {
                continue;
            }
            let mut iface = Interface {
                name: name.into(),
                kind: i["linkinfo"]["info_kind"]
                    .as_str()
                    .unwrap_or_else(|| match field(&i, "link_type") {
                        // `ip -N` prints the numeric ARPHRD_ETHER.
                        "ether" | "[1]" | "1" => "ethernet",
                        "ppp" | "[512]" | "512" => "ppp",
                        other => other,
                    })
                    .into(),
                up: has(&i, "UP") && !has(&i, "NO-CARRIER") && field(&i, "operstate") != "DOWN",
                ipv4: vec![],
                ipv6: vec![],
                default4: false,
                default6: false,
            };
            for a in i["addr_info"].as_array().into_iter().flatten() {
                if let (Ok(addr), Some(prefix)) =
                    (field(a, "local").parse::<IpAddr>(), num(&a["prefixlen"]))
                {
                    if addr.is_ipv4() {
                        &mut iface.ipv4
                    } else {
                        &mut iface.ipv6
                    }
                    .push(format!("{addr}/{prefix}"));
                }
            }
            if iface.kind == "xfrm"
                && let Some(id) = num(&i["linkinfo"]["info_data"]["if_id"])
            {
                ids.insert(iface.name.clone(), id);
            }
            interfaces.push(iface);
        }
        interfaces.sort_by(|a, b| a.name.cmp(&b.name));
        let mut best = BTreeMap::new();
        let mut early_policy = false;
        let mut policy = Policy::default();
        for family in ["-4", "-6"] {
            let rules = ip_json(&[family, "rule", "show"])?;
            let routes = ip_json(&[family, "route", "show", "table", "all"])?;
            policy.observe(family, &rules, &routes);
            early_policy |= rules
                .iter()
                .any(|r| num(&r["priority"]).is_some_and(|p| p > 0 && p < 8000));
            for r in routes {
                let tab = table(&r["table"]);
                if tab == 255
                    || (42100..42228).contains(&tab)
                    || has(&r, "linkdown")
                    || !matches!(field(&r, "type"), "" | "unicast" | "1")
                    || !r["multipath"].is_null()
                    || !r["encap"].is_null()
                    || !r["from"].is_null()
                    || !r["src"].is_null()
                    || !r["nhid"].is_null()
                    || !r["via"].is_null()
                    || !r["tos"].is_null()
                {
                    continue;
                }
                let dev = field(&r, "dev");
                if !interfaces.iter().any(|i| i.name == dev && i.up) {
                    continue;
                }
                let dst = field(&r, "dst");
                let destination = if dst == "default" {
                    dst.to_owned()
                } else if let Ok(net) = dst.parse::<IpNet>() {
                    net.trunc().to_string()
                } else if let Ok(ip) = dst.parse::<IpAddr>() {
                    ip.to_string()
                } else {
                    continue;
                };
                let gateway = field(&r, "gateway").parse().ok();
                let source = field(&r, "prefsrc").parse().ok();
                let metric = num(&r["metric"]).unwrap_or(0);
                let route = Route {
                    family,
                    destination: destination.clone(),
                    gateway,
                    source,
                    metric,
                };
                let score = (tab != 254, metric, tab, gateway, source);
                let entry = best
                    .entry((dev.to_owned(), family, destination))
                    .or_insert_with(|| (score, route.clone()));
                if score < entry.0 {
                    *entry = (score, route);
                }
            }
        }
        let mut routes: BTreeMap<String, Vec<Route>> = BTreeMap::new();
        for ((dev, _, _), (_, r)) in best {
            routes.entry(dev).or_default().push(r);
        }
        for i in &mut interfaces {
            let entries = routes.get(&i.name).map(Vec::as_slice).unwrap_or_default();
            i.default4 = full_route(entries, "-4");
            i.default6 = full_route(entries, "-6");
        }
        let ports = interfaces
            .iter()
            .filter(|i| tunnel::is_kernel_tunnel(&i.kind))
            .map(|i| (i.name.clone(), tunnel::listen_port(&i.kind, &i.name).ok()))
            .collect();
        let xfrm = if ids.is_empty() {
            BTreeMap::new()
        } else {
            xfrm_policies(
                &ip(&["xfrm", "policy", "list", "dir", "out"]).unwrap_or_default(),
                &ids,
            )
        };
        Ok(Self {
            xfrm,
            policy,
            interfaces,
            routes,
            early_policy,
            ports,
        })
    }
}

impl Snapshot {
    // A route is a local observation, not a remote reachability guarantee.
    fn usable(&self, c: &Config, dev: &str, full: bool) -> Result<(), ExitReason> {
        let Some(iface) = self.interfaces.iter().find(|i| i.name == dev && i.up) else {
            return Err(ExitReason::LinkDown);
        };
        let v4 = c
            .gateways
            .get(dev)
            .map_or(iface.default4, |ip| iface.on_link(*ip).is_some());
        if v4 || iface.default6 || (!full && self.routes.get(dev).is_some_and(|r| !r.is_empty())) {
            Ok(())
        } else if c.gateways.contains_key(dev) {
            Err(ExitReason::GatewayOfflink)
        } else {
            Err(ExitReason::RouteMissing)
        }
    }
    fn decision(&self, c: &Config, g: &Group) -> (Exit, ExitReason) {
        let Err(reason) = self.usable(c, &g.interface, g.fallback != Fallback::Block) else {
            return (Exit::Primary(g.interface.clone()), ExitReason::PrimaryReady);
        };
        match &g.fallback {
            Fallback::Backup(dev) if self.usable(c, dev, true).is_ok() => {
                (Exit::Backup(dev.clone()), reason)
            }
            Fallback::Backup(_) => (Exit::Blocked, ExitReason::BackupUnavailable),
            Fallback::System => (Exit::System, reason),
            Fallback::Block => (Exit::Blocked, reason),
        }
    }
    fn exit(&self, c: &Config, g: &Group) -> Exit {
        self.decision(c, g).0
    }
    fn guarded(&self, c: &Config, g: &Group, hold: bool) -> (Exit, ExitReason) {
        let decision = self.decision(c, g);
        if hold
            && matches!(decision.0, Exit::Primary(_))
            && let Fallback::Backup(dev) = &g.fallback
            && self.usable(c, dev, true).is_ok()
        {
            return (Exit::Backup(dev.clone()), ExitReason::FailbackPending);
        }
        decision
    }
    /// Attached subnets and private networks behind a router, without tunnel exclusions.
    pub fn networks(&self) -> Vec<Direct> {
        let mut out = Vec::new();
        for (dev, routes) in &self.routes {
            for r in routes {
                let Ok(network) = r.destination.parse::<IpNet>() else {
                    continue;
                };
                let local = match network {
                    IpNet::V4(n) => {
                        n.network().is_private()
                            && n.broadcast().is_private()
                            && n.prefix_len() >= 8
                    }
                    IpNet::V6(n) => {
                        n.prefix_len() >= 7 && n.addr().segments()[0] & 0xfe00 == 0xfc00
                    }
                };
                let link_local =
                    matches!(network, IpNet::V6(n) if n.addr().segments()[0] & 0xffc0 == 0xfe80);
                let host = network.prefix_len() == network.max_prefix_len();
                let attached = r.gateway.is_none()
                    && self
                        .interfaces
                        .iter()
                        .filter(|i| &i.name == dev)
                        .flat_map(|i| i.ipv4.iter().chain(&i.ipv6))
                        .any(|a| a.parse::<IpNet>().is_ok_and(|n| n.trunc() == network));
                if !host && !link_local && network.prefix_len() > 0 && (local || attached) {
                    out.push(Direct {
                        network: Some(network),
                        interface: dev.clone(),
                    });
                }
            }
        }
        out.sort();
        out.dedup();
        out
    }
}

const ZT_HOME: &str = "/var/lib/zerotier-one";
/// Copied by ExecStartPre because the service itself may not read ZeroTier's files.
const ZT_TOKEN: &str = "/run/splittun/zerotier.token";

/// IPv4 default gateways that the ZeroTier controller publishes for this interface.
/// ZeroTier exposes them even when the host does not install the default route.
fn zerotier_gateways(dev: &str) -> Result<Vec<Ipv4Addr>> {
    let token = fs::read_to_string(ZT_TOKEN)?;
    let token = token.trim();
    ensure!(
        !token.is_empty() && token.bytes().all(|b| b.is_ascii_alphanumeric()),
        tr!("Неверный ключ ZeroTier", "Invalid ZeroTier key")
    );
    let port = fs::read_to_string(format!("{ZT_HOME}/zerotier-one.port"))
        .ok()
        .and_then(|s| s.trim().parse().ok())
        .unwrap_or(9993);
    let limit = Duration::from_secs(1);
    let mut stream =
        TcpStream::connect_timeout(&SocketAddr::from((Ipv4Addr::LOCALHOST, port)), limit)?;
    stream.set_read_timeout(Some(limit))?;
    stream.set_write_timeout(Some(limit))?;
    write!(
        stream,
        "GET /network HTTP/1.0\r\nHost: 127.0.0.1\r\nX-ZT1-Auth: {token}\r\nConnection: close\r\n\r\n"
    )?;
    let mut reply = Vec::new();
    stream.take(1024 * 1024).read_to_end(&mut reply)?;
    let reply = String::from_utf8(reply)?;
    let (head, body) = reply.split_once("\r\n\r\n").context(tr!(
        "Неполный ответ ZeroTier",
        "Incomplete ZeroTier response"
    ))?;
    ensure!(
        head.split_whitespace().nth(1) == Some("200"),
        tr!("ZeroTier отклонил запрос", "ZeroTier rejected the request")
    );
    parse_zerotier(body, dev)
}

fn parse_zerotier(body: &str, dev: &str) -> Result<Vec<Ipv4Addr>> {
    let networks: Vec<Value> = serde_json::from_str(body)?;
    Ok(networks
        .iter()
        .filter(|n| field(n, "portDeviceName") == dev)
        .flat_map(|n| n["routes"].as_array().into_iter().flatten())
        .filter(|r| field(r, "target") == "0.0.0.0/0")
        .filter_map(|r| field(r, "via").parse().ok())
        .collect())
}

/// Gateways the user can choose for `dev`, the most likely ones first.
pub fn gateways(snap: &Snapshot, dev: &str) -> Result<Vec<Gateway>> {
    ensure!(
        ifname(dev),
        tfmt!(
            "Недопустимый интерфейс: {dev:?}",
            "Invalid interface: {dev:?}"
        )
    );
    let iface = snap
        .interfaces
        .iter()
        .find(|i| i.name == dev)
        .with_context(|| tfmt!("Интерфейс {dev} не обнаружен", "Interface {dev} not found"))?;
    let mut found = BTreeMap::new();
    for n in ip_json(&["-4", "neigh", "show", "dev", dev])? {
        let states: Vec<_> = n["state"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .collect();
        if let Ok(address) = field(&n, "dst").parse::<Ipv4Addr>()
            && !field(&n, "lladdr").is_empty()
            && !states.iter().any(|s| matches!(*s, "FAILED" | "INCOMPLETE"))
        {
            let online = states
                .iter()
                .any(|s| matches!(*s, "REACHABLE" | "DELAY" | "PROBE"));
            found.insert(address, (Origin::Neighbor, online));
        }
    }
    let routed = snap
        .routes
        .get(dev)
        .into_iter()
        .flatten()
        .filter_map(|r| match r.gateway {
            Some(IpAddr::V4(v4)) => Some((v4, Origin::Route)),
            _ => None,
        });
    let managed = zerotier_gateways(dev).unwrap_or_default();
    let managed = managed.into_iter().map(|a| (a, Origin::Zerotier));
    for (address, origin) in routed.chain(managed) {
        found.entry(address).or_insert((origin, false)).0 = origin;
    }
    let mut out: Vec<_> = found
        .into_iter()
        .filter(|(address, _)| iface.on_link(*address).is_some())
        .map(|(address, (origin, online))| Gateway {
            address,
            origin,
            online,
        })
        .collect();
    out.sort_by_key(|g| (g.origin, !g.online, g.address));
    out.truncate(256);
    Ok(out)
}

pub type DnsCache = BTreeMap<String, BTreeSet<IpAddr>>;
pub type NetworkCache = BTreeMap<String, BTreeSet<IpNet>>;

/// The saved profile follows an interface, never its default route. Remember
/// its last prefixes across link loss and reboot, solely to prevent fallback.
fn follow_networks(
    config: &Config,
    snap: &Snapshot,
    previous: &mut NetworkCache,
) -> Result<NetworkCache> {
    let wanted: BTreeSet<_> = config
        .rules
        .iter()
        .filter(|r| r.enabled)
        .flat_map(|r| &r.direct)
        .filter(|d| d.network.is_none())
        .map(|d| d.interface.as_str())
        .collect();
    let mut now = NetworkCache::new();
    for d in snap.networks() {
        if wanted.contains(d.interface.as_str())
            && let Some(net) = d.network
        {
            now.entry(d.interface).or_default().insert(net);
        }
    }
    previous.retain(|name, _| wanted.contains(name.as_str()));
    for (dev, nets) in &now {
        ensure!(
            nets.len() <= 128,
            Diagnostic::new(|| tfmt!(
                "{dev}: слишком много локальных подсетей для автоматического выбора",
                "{dev}: too many local subnets for automatic selection"
            ))
        );
        previous.insert(dev.clone(), nets.clone());
    }
    Ok(now)
}

fn resolve(domain: &str) -> Result<BTreeSet<IpAddr>> {
    // Keep libc name resolution out of the service thread so a stalled NSS
    // provider can be terminated. One lookup returns both address families.
    let exe = std::env::current_exe()?;
    let exe = exe.to_str().context(tr!(
        "Нет пути к исполняемому файлу",
        "Executable path unavailable"
    ))?;
    let result = run(
        "/usr/bin/timeout",
        &["--kill-after=1s", "3s", exe, "lookup", domain],
        None,
    )?;
    let ips: BTreeSet<IpAddr> = serde_json::from_str(&result)?;
    ensure!(
        !ips.is_empty() && ips.len() <= 256,
        tfmt!(
            "DNS не вернул подходящих адресов для {domain}",
            "DNS returned no suitable addresses for {domain}"
        )
    );
    Ok(ips)
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum Matcher {
    Network(IpNet),
    Domain(BTreeSet<IpAddr>),
    Cgroup(String, u64),
    System(String, u64),
    Stop(String, u64),
    /// One destination network of an application, matched before its general rule.
    CgroupNetwork(String, IpNet),
    CgroupBlocked(String, IpNet),
}

/// A plan or a background failure can outlive the request that produced it.
/// Keep both renderings, never a client locale or a deferred network operation.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Diagnostic {
    ru: String,
    en: String,
}

impl Diagnostic {
    pub fn new<T: Into<String>>(render: impl Fn() -> T) -> Self {
        Self {
            ru: crate::i18n::with_language(false, &render).into(),
            en: crate::i18n::with_language(true, render).into(),
        }
    }
}

impl std::fmt::Display for Diagnostic {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(if crate::i18n::english() {
            &self.en
        } else {
            &self.ru
        })
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Plan {
    xfrm: XfrmPolicies,
    pub reasons: BTreeMap<String, ExitReason>,
    pub exits: BTreeMap<String, Exit>,
    paths: Vec<(Matcher, String)>,
    routes: BTreeMap<String, Vec<Route>>,
    /// Source ports of encrypted tunnel packets, which always follow the system routes.
    ports: BTreeSet<u16>,
    /// Tunnels whose encrypted packets cannot be told apart from application traffic.
    unknown: Vec<String>,
    pub warnings: Vec<Diagnostic>,
}

fn cgroup_inode(path: &str) -> Option<u64> {
    let dir = format!("/sys/fs/cgroup{path}");
    let metadata = fs::metadata(dir).ok()?;
    metadata.is_dir().then(|| metadata.ino())
}

fn cgroup_match(path: &str) -> String {
    let path = &path[1..];
    let level = path.split('/').count();
    format!("socket cgroupv2 level {level} \"{path}\"")
}

fn daddr(net: &IpNet) -> String {
    let family = if net.addr().is_ipv4() { "ip" } else { "ip6" };
    format!("{family} daddr {net}")
}

fn add_interface(out: &mut Plan, config: &Config, snap: &Snapshot, dev: &String) {
    if out.routes.contains_key(dev) {
        return;
    }
    let mut current = snap.routes.get(dev).cloned().unwrap_or_default();
    let iface = snap.interfaces.iter().find(|i| &i.name == dev);
    if iface.is_some_and(|i| i.kind == "xfrm") {
        if let Some(policies) = snap.xfrm.get(dev) {
            out.xfrm.insert(dev.clone(), policies.clone());
        } else {
            out.warnings.push(Diagnostic::new(||tfmt!(
                "{dev}: не подтверждена исходящая политика ESP с if_id, reqid и адресом узла. Проверка выхода остаётся включённой.",
                "{dev}: no confirmed outbound ESP policy with if_id, reqid and peer. Egress guard remains active."
            )));
        }
    }
    if let Some(gateway) = config.gateways.get(dev) {
        // The chosen gateway replaces any system default, even while unreachable.
        current.retain(|r| r.family != "-4" || r.destination != "default");
        if let Some(iface) = iface.filter(|i| i.up) {
            match iface.on_link(*gateway) {
                Some(source) => current.push(Route {
                    family: "-4",
                    destination: "default".into(),
                    gateway: Some((*gateway).into()),
                    source: Some(source.into()),
                    metric: 0,
                }),
                None => out.warnings.push(Diagnostic::new(|| tfmt!(
                    "{dev}: шлюз {gateway} вне подсети интерфейса или принадлежит самому интерфейсу; выход через него закрыт.",
                    "{dev}: gateway {gateway} is outside the interface subnet or belongs to the interface itself. Traffic through it is blocked."
                ))),
            }
        }
    }
    match iface {
        None => out.warnings.push(Diagnostic::new(|| {
            tfmt!(
                "{dev}: интерфейс отсутствует; совпавший трафик заблокирован.",
                "{dev}: interface not found. Matching traffic is blocked."
            )
        })),
        Some(i) if !i.up => out.warnings.push(Diagnostic::new(|| {
            tfmt!(
                "{dev}: интерфейс не поднят; совпавший трафик заблокирован.",
                "{dev}: interface is down. Matching traffic is blocked."
            )
        })),
        Some(_) if current.is_empty() => out.warnings.push(Diagnostic::new(|| {
            tfmt!(
                "{dev}: нет поддерживаемых маршрутов; совпавший трафик заблокирован.",
                "{dev}: no supported routes. Matching traffic is blocked."
            )
        })),
        _ => {}
    }
    out.routes.insert(dev.clone(), current);
}

fn covers(routes: &[Route], net: &IpNet) -> bool {
    let family = if net.addr().is_ipv4() { "-4" } else { "-6" };
    routes.iter().filter(|r| r.family == family).any(|r| {
        r.destination == "default"
            || r.destination
                .parse::<IpNet>()
                .is_ok_and(|x| x.contains(net))
            || r.destination
                .parse::<IpAddr>()
                .is_ok_and(|x| IpNet::from(x) == *net)
    })
}

pub fn plan(
    config: &Config,
    snap: &Snapshot,
    cache: &mut DnsCache,
    previous: &mut NetworkCache,
    require_new_dns: bool,
    holds: &BTreeSet<String>,
) -> Result<Plan> {
    let mut out = Plan {
        xfrm: Default::default(),
        exits: BTreeMap::new(),
        reasons: BTreeMap::new(),
        paths: vec![],
        routes: BTreeMap::new(),
        ports: snap
            .ports
            .values()
            .flatten()
            .copied()
            .filter(|p| *p != 0)
            .collect(),
        unknown: vec![],
        warnings: vec![],
    };
    if snap.early_policy {
        out.warnings.push(Diagnostic::new(|| tr!(
            "Обнаружены ip rules с приоритетом 1–7999: они могут опередить SplitTun; трафик не будет выпущен через чужой интерфейс, пока его метка сохранена.",
            "IP rules with priorities 1–7999 may run before SplitTun. Traffic cannot leave through the wrong interface as long as its mark is preserved."
        )));
    }
    let domains: BTreeSet<_> = config
        .rules
        .iter()
        .filter(|r| r.enabled && r.kind == Kind::Domain)
        .map(|r| r.value.clone())
        .collect();
    let mut resolved = BTreeMap::new();
    for batch in domains.into_iter().collect::<Vec<_>>().chunks(8) {
        std::thread::scope(|s| {
            let jobs: Vec<_> = batch
                .iter()
                .map(|name| (name, s.spawn(|| resolve(name))))
                .collect();
            for (name, job) in jobs {
                resolved.insert(name.clone(), job.join().ok().and_then(Result::ok));
            }
        });
    }
    for (name, ips) in resolved {
        if let Some(ips) = ips {
            cache.insert(name, ips);
        } else if cache.contains_key(&name) {
            out.warnings.push(Diagnostic::new(|| {
                tfmt!(
                    "{name}: DNS не ответил; сохранены последние полученные IP.",
                    "{name}: DNS did not respond. Keeping the last known IP addresses."
                )
            }));
        } else if require_new_dns {
            bail!(Diagnostic::new(|| tfmt!(
                "{name}: нет IP в DNS и в кеше. Действующие правила не заменены.",
                "{name}: no IP addresses in DNS or cache. Existing rules were not replaced."
            )));
        } else {
            out.warnings.push(Diagnostic::new(|| {
                tfmt!(
                    "{name}: пока нет IP; доменное правило не установлено.",
                    "{name}: no IP addresses yet. The domain rule was not installed."
                )
            }));
        }
    }
    let now = follow_networks(config, snap, previous)?;
    for g in &config.groups {
        if !config
            .rules
            .iter()
            .any(|r| r.enabled && r.group.as_ref() == Some(&g.name))
        {
            continue;
        }
        let (exit, reason) = snap.guarded(config, g, holds.contains(&g.name));
        out.reasons.insert(g.name.clone(), reason);
        if reason == ExitReason::FailbackPending {
            out.warnings.push(Diagnostic::new(||tfmt!(
                "Группа {}: основной маршрут восстановлен. До окончания стабилизации остаётся {}.",
                "Group {}: primary route restored. Keeping {} until failback conditions are met.",
                g.name,exit.label()
            )));
        } else if !matches!(exit, Exit::Primary(_)) {
            out.warnings.push(Diagnostic::new(|| {
                tfmt!(
                    "Группа {}: основной выход {} недоступен. Решение: {}.",
                    "Group {}: primary exit {} unavailable. Decision: {}.",
                    g.name,
                    g.interface,
                    exit.label()
                )
            }));
        }
        out.exits.insert(g.name.clone(), exit);
    }
    let mut missing = BTreeSet::new();
    for r in config.rules.iter().filter(|r| r.enabled) {
        let decision = r
            .group
            .as_ref()
            .and_then(|name| out.exits.get(name))
            .cloned();
        let dev = match &decision {
            Some(Exit::Backup(dev)) => dev,
            _ => &r.interface,
        };
        let mut expanded = BTreeMap::<IpNet, (&String, bool)>::new();
        for d in &r.direct {
            add_interface(&mut out, config, snap, &d.interface);
            let up = snap
                .interfaces
                .iter()
                .any(|i| i.name == d.interface && i.up);
            if let Some(net) = d.network {
                if up && !covers(&out.routes[&d.interface], &net) {
                    out.warnings.push(Diagnostic::new(|| {
                        tfmt!(
                            "{}: у {} нет маршрута в сеть {}; доступ к ней закрыт.",
                            "{}: {} has no route to network {}. Access is blocked.",
                            r.name,
                            d.interface,
                            net
                        )
                    }));
                }
                expanded.insert(net, (&d.interface, false));
            } else {
                let offline = !now.contains_key(&d.interface);
                if offline && missing.insert(&d.interface) {
                    out.warnings.push(Diagnostic::new(|| tfmt!(
                        "{}: ждём локальную сеть. Доступ к ранее известным подсетям заблокирован.",
                        "{}: waiting for a local network. Access to previously known subnets is blocked.",
                        d.interface
                    )));
                }
                for &net in previous.get(&d.interface).into_iter().flatten() {
                    let (old, block) = expanded.entry(net).or_insert((&d.interface, offline));
                    if *old != &d.interface {
                        *block = true;
                        out.warnings.push(Diagnostic::new(|| tfmt!(
                            "{}: {} и {} используют одну подсеть {}. Доступ к ней закрыт до выбора одного интерфейса.",
                            "{}: {} and {} share subnet {}. Access is blocked until you select one interface.",
                            r.name, old, d.interface, net
                        )));
                    }
                }
            }
        }
        if !matches!(decision, Some(Exit::System | Exit::Blocked)) {
            add_interface(&mut out, config, snap, dev);
        }
        let m = match r.kind {
            Kind::Network => Matcher::Network(r.value.parse()?),
            Kind::Domain => match cache.get(&r.value) {
                Some(ips) => Matcher::Domain(ips.clone()),
                None => continue,
            },
            Kind::App => match cgroup_inode(&r.value) {
                Some(inode) => {
                    let mut direct: Vec<_> = expanded.into_iter().collect();
                    // The most specific network wins when the chosen ones overlap.
                    direct.sort_by_key(|(net, _)| std::cmp::Reverse(net.prefix_len()));
                    for (net, (iface, blocked)) in direct {
                        let m = if blocked {
                            Matcher::CgroupBlocked(r.value.clone(), net)
                        } else {
                            Matcher::CgroupNetwork(r.value.clone(), net)
                        };
                        out.paths.push((m, iface.clone()));
                    }
                    match decision {
                        Some(Exit::System) => Matcher::System(r.value.clone(), inode),
                        Some(Exit::Blocked) => Matcher::Stop(r.value.clone(), inode),
                        _ => Matcher::Cgroup(r.value.clone(), inode),
                    }
                }
                None => {
                    out.warnings.push(Diagnostic::new(|| tfmt!(
                        "{}: cgroup {} отсутствует; правило ожидает запуска.",
                        "{}: cgroup {} not found. The rule is waiting for the application to start.",
                        r.name, r.value
                    )));
                    continue;
                }
            },
        };
        out.paths.push((m, dev.clone()));
    }
    for (dev, port) in &snap.ports {
        if port.is_none() && out.routes.contains_key(dev) {
            out.unknown.push(dev.clone());
            out.warnings.push(Diagnostic::new(|| tfmt!(
                "{dev}: не удалось узнать UDP-порт туннеля; применить правила через него нельзя.",
                "{dev}: could not determine the tunnel UDP port. Rules cannot be applied to this tunnel."
            )));
        }
    }
    Ok(out)
}

impl Plan {
    pub fn needs_update(&self, c: &Config, snap: &Snapshot, holds: &BTreeSet<String>) -> bool {
        c.groups.iter().any(|g| {
            let Some(current) = self.exits.get(&g.name) else {
                return false;
            };
            let (target, reason) = snap.guarded(c, g, holds.contains(&g.name));
            *current != target
                || (self.reasons.get(&g.name) == Some(&ExitReason::FailbackPending))
                    != (reason == ExitReason::FailbackPending)
        })
    }
    pub fn exit_changed(&self, c: &Config, snap: &Snapshot) -> bool {
        c.groups.iter().any(|g| {
            self.exits.get(&g.name).is_some_and(|e| {
                // Health checks validate the installed path, not a hypothetical
                // immediate switch back to a recovering primary.
                let held = self.reasons.get(&g.name) == Some(&ExitReason::FailbackPending);
                *e != if held {
                    snap.guarded(c, g, true).0
                } else {
                    snap.exit(c, g)
                }
            })
        })
    }
    pub fn same_rules(&self, other: &Self) -> bool {
        self.paths == other.paths
            && self.routes == other.routes
            && self.ports == other.ports
            && self.xfrm == other.xfrm
    }
    pub fn ready(&self, path: &str) -> bool {
        self.paths.iter().any(|(m, _)| matches!(m, Matcher::Cgroup(p, i)|Matcher::System(p,i)|Matcher::Stop(p,i) if p == path && Some(*i) == cgroup_inode(path)))
    }
    pub fn trace(&self, path: &str, addr: IpAddr, demo: bool) -> Result<Value> {
        let mut mode = "system";
        let mut target = None;
        for (matcher, dev) in &self.paths {
            mode = match matcher {
                Matcher::Network(net) if net.contains(&addr) => "network",
                Matcher::Domain(ips) if ips.contains(&addr) => "domain",
                Matcher::CgroupNetwork(p, net) if p == path && net.contains(&addr) => "direct",
                Matcher::CgroupBlocked(p, net) if p == path && net.contains(&addr) => "blocked",
                Matcher::Stop(p, _) if p == path => "blocked",
                Matcher::System(p, _) if p == path => "system",
                Matcher::Cgroup(p, _) if p == path => "application",
                _ => continue,
            };
            if !matches!(mode, "system" | "blocked") {
                target = Some(dev);
            }
            break;
        }
        let mut report =
            serde_json::json!({"destination":addr,"decision":mode,"interface":target,"demo":demo});
        if demo || mode == "blocked" {
            return Ok(report);
        }
        let bank = Kernel::bank()?.context(tr!("Нет активной политики", "No active policy"))?;
        let address = addr.to_string();
        let mut args = vec![
            if addr.is_ipv4() { "-4" } else { "-6" },
            "route",
            "get",
            &address,
        ];
        let mark_text;
        if let Some(dev) = target {
            let slot = bank * WIDTH
                + self
                    .routes
                    .keys()
                    .position(|d| d == dev)
                    .context("Missing route table")?;
            mark_text = mark(slot).to_string();
            args.extend(["mark", &mark_text]);
            report["table"] = table_id(slot).into();
        }
        match ip_json(&args) {
            Ok(rows) if !rows.is_empty() => {
                let kernel = &rows[0];
                report["kernel_interface"] = kernel["dev"].clone();
                report["gateway"] = kernel["gateway"].clone();
                report["source"] = kernel["prefsrc"].clone();
                report["egress_guard"] =
                    if target.is_some_and(|d| kernel["dev"].as_str() != Some(d.as_str())) {
                        "mismatch"
                    } else {
                        "ok"
                    }
                    .into();
            }
            _ => report["lookup"] = "unavailable".into(),
        }
        Ok(report)
    }
    pub fn preview(&self) -> String {
        let mut out = String::new();
        for (name, exit) in &self.exits {
            let _ = writeln!(out, "# {name}: {}", exit.label());
        }
        for (dev, routes) in &self.routes {
            let _ = writeln!(out, "# {dev}");
            for r in routes {
                let via = r.gateway.map(|g| format!(" via {g}")).unwrap_or_default();
                let _ = writeln!(
                    out,
                    "#   {} {}{} dev {} metric {}",
                    r.family, r.destination, via, dev, r.metric
                );
            }
            let _ = writeln!(
                out,
                "{}",
                tr!(
                    "#   IPv4 + IPv6: резервный unreachable default",
                    "#   IPv4 + IPv6: fallback unreachable default"
                )
            );
        }
        out + &self.nft(0, false)
    }
    fn nft(&self, bank: usize, replace: bool) -> String {
        let mut out = String::new();
        if replace {
            let _ = writeln!(out, "delete table inet {TABLE}");
        }
        let _ = writeln!(out, "table inet {TABLE} {{\n chain bank_{bank} {{ }}");
        out.push_str(" chain classify {\n  type route hook output priority -140; policy accept;\n  oifname \"lo\" return\n  fib daddr type { local, broadcast, multicast } return\n  ip6 daddr fe80::/10 return\n");
        // Packets of the tunnels themselves (IPIP, 6in4, GRE, IPsec, WireGuard) keep the
        // application's socket. Matching them again would loop them through the tunnel.
        out.push_str("  meta l4proto { 4, 41, 47, 50, 51 } return\n");
        if !self.ports.is_empty() {
            let ports: Vec<_> = self.ports.iter().map(ToString::to_string).collect();
            let _ = writeln!(out, "  udp sport {{ {} }} return", ports.join(", "));
        }
        let slots: BTreeMap<_, _> = self
            .routes
            .keys()
            .enumerate()
            .map(|(i, dev)| (dev, bank * WIDTH + i))
            .collect();
        for (m, dev) in &self.paths {
            let mut statements = Vec::new();
            match m {
                Matcher::System(path, _) | Matcher::Stop(path, _) => {
                    let verdict = if matches!(m, Matcher::System(..)) {
                        "return"
                    } else {
                        "drop"
                    };
                    let _ = writeln!(
                        out,
                        "  ct direction original {} counter {verdict}",
                        cgroup_match(path)
                    );
                    continue;
                }
                Matcher::Network(net) => statements.push(daddr(net)),
                Matcher::CgroupNetwork(path, net) => {
                    statements.push(format!("{} {}", cgroup_match(path), daddr(net)));
                }
                Matcher::CgroupBlocked(path, net) => {
                    let _ = writeln!(
                        out,
                        "  ct direction original {} {} counter drop",
                        cgroup_match(path),
                        daddr(net)
                    );
                }
                Matcher::Domain(ips) => {
                    for v4 in [true, false] {
                        let vals = ips
                            .iter()
                            .filter(|x| x.is_ipv4() == v4)
                            .map(ToString::to_string)
                            .collect::<Vec<_>>();
                        if !vals.is_empty() {
                            statements.push(format!(
                                "{} daddr {{ {} }}",
                                if v4 { "ip" } else { "ip6" },
                                vals.join(", ")
                            ));
                        }
                    }
                }
                Matcher::Cgroup(path, _) => statements.push(cgroup_match(path)),
            }
            for stmt in statements {
                let mark = mark(slots[dev]);
                let _ = writeln!(
                    out,
                    "  ct direction original {stmt} counter meta mark set (meta mark & {:#x}) | {mark:#x} return",
                    !MASK
                );
            }
        }
        out.push_str(
            " }\n chain guard {\n  type filter hook postrouting priority -10; policy accept;\n",
        );
        for (dev, s) in &slots {
            // XFRM reinjects the inner packet on its physical carrier before
            // encapsulation. Require a matching pending transform, not just ESP.
            for (reqid, peer) in self.xfrm.get(*dev).into_iter().flatten() {
                let family = if peer.is_ipv4() { "ip" } else { "ip6" };
                let _ = writeln!(
                    out,
                    "  meta mark & {MASK:#x} == {:#x} ipsec out reqid {reqid} ipsec out {family} daddr {peer} counter meta mark set meta mark & {:#x} return",
                    mark(*s),
                    !MASK
                );
            }
            let _ = writeln!(
                out,
                "  meta mark & {MASK:#x} == {:#x} oifname != \"{dev}\" counter drop",
                mark(*s)
            );
        }
        out.push_str(
            " }\n chain egress_nat {\n  type nat hook postrouting priority 95; policy accept;\n",
        );
        for (dev, s) in slots {
            let _ = writeln!(
                out,
                "  meta mark & {MASK:#x} == {:#x} oifname \"{dev}\" masquerade",
                mark(s)
            );
        }
        out.push_str(" }\n}\n");
        out
    }
}

fn mark(slot: usize) -> u32 {
    0x5a000000 | ((slot as u32) << 16)
}
fn table_id(slot: usize) -> u32 {
    42100 + slot as u32
}
fn priority(slot: usize) -> u32 {
    8000 + slot as u32
}

pub struct Kernel;
impl Kernel {
    fn nft_json(args: &[&str]) -> Result<Vec<Value>> {
        let mut a = vec!["-j"];
        a.extend(args);
        let out: Value = serde_json::from_str(&run(NFT, &a, None)?)?;
        out["nftables"].as_array().cloned().with_context(|| {
            Diagnostic::new(|| tr!("Некорректный ответ nft", "Invalid nft response"))
        })
    }
    pub fn bank() -> Result<Option<usize>> {
        if !Self::nft_json(&["list", "tables"])?
            .iter()
            .any(|t| t["table"]["family"] == "inet" && t["table"]["name"] == TABLE)
        {
            return Ok(None);
        }
        let list = Self::nft_json(&["list", "table", "inet", TABLE])?;
        let names: BTreeSet<_> = list
            .iter()
            .filter_map(|x| x["chain"]["name"].as_str())
            .collect();
        for bank in 0..2 {
            let tag = format!("bank_{bank}");
            if names == BTreeSet::from([tag.as_str(), "classify", "guard", "egress_nat"]) {
                return Ok(Some(bank));
            }
        }
        bail!(Diagnostic::new(|| tfmt!(
            "Таблица {TABLE} существует, но не распознана как таблица SplitTun",
            "Table {TABLE} exists but is not recognized as a SplitTun table"
        )));
    }
    fn selector(slot: usize) -> [String; 8] {
        [
            "priority".into(),
            priority(slot).to_string(),
            "fwmark".into(),
            format!("{:#x}/{MASK:#x}", mark(slot)),
            "lookup".into(),
            table_id(slot).to_string(),
            "protocol".into(),
            PROTO.into(),
        ]
    }
    fn own_rule(rule: &Value, s: usize) -> bool {
        num(&rule["priority"]) == Some(priority(s))
            && num(&rule["fwmark"]) == Some(mark(s))
            && num(&rule["fwmask"]) == Some(MASK)
            && table(&rule["table"]) == table_id(s)
            && num(&rule["protocol"]) == PROTO.parse().ok()
            && matches!(field(rule, "src"), "" | "all")
            && matches!(field(rule, "dst"), "" | "all")
            && rule["iif"].is_null()
            && rule["oif"].is_null()
            && rule["not"].is_null()
    }
    fn owned_slot(rule: &Value) -> Option<usize> {
        let slot = num(&rule["priority"])?.checked_sub(priority(0))? as usize;
        (slot < 2 * WIDTH && Self::own_rule(rule, slot)).then_some(slot)
    }
    fn cleanup(bank: usize) -> Result<()> {
        let range = bank * WIDTH..(bank + 1) * WIDTH;
        for family in ["-4", "-6"] {
            for r in ip_json(&[family, "rule", "show"])? {
                if let Some(s) = Self::owned_slot(&r)
                    && range.contains(&s)
                {
                    let sel = Self::selector(s);
                    let mut a = vec![family, "rule", "del"];
                    a.extend(sel.iter().map(String::as_str));
                    ip(&a)?;
                }
            }
            let tables: BTreeSet<_> = ip_json(&[family, "route", "show", "table", "all"])?
                .iter()
                .filter(|r| num(&r["protocol"]) == PROTO.parse().ok())
                .map(|r| table(&r["table"]))
                .collect();
            for s in range.clone() {
                let tab = table_id(s);
                if tables.contains(&tab) {
                    ip(&[
                        family,
                        "route",
                        "flush",
                        "table",
                        &tab.to_string(),
                        "proto",
                        PROTO,
                    ])?;
                }
            }
        }
        Ok(())
    }
    /// Ready has no planning snapshot: check the kernel without DNS or tunnel probes.
    pub fn intact(plan: &Plan, snapshot: Option<&Snapshot>) -> Result<bool> {
        let Some(bank) = Self::bank()? else {
            return Ok(false);
        };
        if let Some(snap) = snapshot {
            return Ok(snap.policy.intact(plan, bank));
        }
        let mut policy = Policy::default();
        for family in ["-4", "-6"] {
            policy.observe(
                family,
                &ip_json(&[family, "rule", "show"])?,
                &ip_json(&[family, "route", "show", "table", "all"])?,
            );
        }
        Ok(policy.intact(plan, bank))
    }
    pub fn install(plan: &Plan) -> Result<Option<Diagnostic>> {
        ensure!(
            plan.unknown.is_empty(),
            Diagnostic::new(|| tfmt!(
                "{}: не удалось узнать UDP-порт туннеля. Действующие правила не заменены.",
                "{}: could not determine the tunnel UDP port. Existing rules were not replaced.",
                plan.unknown.join(", ")
            ))
        );
        let old = Self::bank()?;
        let bank = old.map_or(0, |b| 1 - b);
        let batch = plan.nft(bank, old.is_some());
        run(NFT, &["-c", "-f", "-"], Some(&batch)).with_context(|| {
            Diagnostic::new(|| {
                tr!(
                    "Проверка nft; действующие правила не заменены",
                    "nft validation failed; existing rules were not replaced"
                )
            })
        })?;
        Self::cleanup(bank)?;
        let stage = (|| -> Result<()> {
            for family in ["-4", "-6"] {
                let rules = ip_json(&[family, "rule", "show"])?;
                let used: BTreeSet<_> = ip_json(&[family, "route", "show", "table", "all"])?
                    .iter()
                    .map(|r| table(&r["table"]))
                    .collect();
                for (i, (dev, routes)) in plan.routes.iter().enumerate() {
                    let s = bank * WIDTH + i;
                    let tab = table_id(s);
                    ensure!(
                        !used.contains(&tab)
                            && !rules.iter().any(|r| {
                                num(&r["priority"]) == Some(priority(s))
                                    || table(&r["table"]) == tab
                            }),
                        Diagnostic::new(|| tfmt!(
                            "Конфликт: таблица {tab} или приоритет {} заняты ({family})",
                            "Conflict: table {tab} or priority {} is already in use ({family})",
                            priority(s)
                        ))
                    );
                    let tab = tab.to_string();
                    let fallback = FALLBACK_METRIC.to_string();
                    ip(&[
                        family,
                        "route",
                        "add",
                        "unreachable",
                        "default",
                        "table",
                        &tab,
                        "proto",
                        PROTO,
                        "metric",
                        &fallback,
                    ])?;
                    for r in routes.iter().filter(|r| r.family == family) {
                        let mut args = vec![family, "route", "add", &r.destination];
                        let gateway = r.gateway.map(|g| g.to_string());
                        let source = r.source.map(|s| s.to_string());
                        if let Some(g) = &gateway {
                            args.extend(["via", g]);
                        }
                        args.extend(["dev", dev]);
                        if let Some(src) = &source {
                            args.extend(["src", src]);
                        }
                        if gateway.is_some() {
                            args.push("onlink");
                        }
                        let metric = r.metric.min(FALLBACK_METRIC - 1).to_string();
                        args.extend(["table", &tab, "proto", PROTO, "metric", &metric]);
                        ip(&args)?;
                    }
                    let sel = Self::selector(s);
                    let mut args = vec![family, "rule", "add"];
                    args.extend(sel.iter().map(String::as_str));
                    ip(&args)?;
                }
            }
            run(NFT, &["-f", "-"], Some(&batch))?;
            Ok(())
        })();
        if let Err(e) = stage {
            let clean = Self::cleanup(bank);
            if let Err(c) = clean {
                bail!(Diagnostic::new(|| tfmt!(
                    "{e:#}; очистка не завершена: {c:#}",
                    "{e:#}; cleanup is incomplete: {c:#}"
                )));
            }
            return Err(e);
        }
        Ok(old.and_then(|b| Self::cleanup(b).err()).map(|e| {
            Diagnostic::new(|| {
                tfmt!(
                    "Новые правила установлены, очистка старых не завершена: {e:#}",
                    "New rules installed, but cleanup of the old rules is incomplete: {e:#}"
                )
            })
        }))
    }
    pub fn disable() -> Result<()> {
        if Self::bank()?.is_some() {
            run(NFT, &["delete", "table", "inet", TABLE], None)?;
        }
        Self::cleanup(0)?;
        Self::cleanup(1)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn ordered_rules_and_dual_stack_and_egress_guard() {
        let p = Plan {
            xfrm: Default::default(),
            exits: Default::default(),
            reasons: Default::default(),
            paths: vec![
                (
                    Matcher::Network("198.51.100.0/24".parse().unwrap()),
                    "eth0".into(),
                ),
                (
                    Matcher::Domain(
                        [
                            "198.51.100.2".parse().unwrap(),
                            "2001:db8::2".parse().unwrap(),
                        ]
                        .into(),
                    ),
                    "awg0".into(),
                ),
                (
                    Matcher::Cgroup("/app.slice/test.slice".into(), 42),
                    "eth0".into(),
                ),
            ],
            routes: [("eth0".into(), vec![]), ("awg0".into(), vec![])].into(),
            ports: [51820].into(),
            unknown: vec![],
            warnings: vec![],
        };
        let s = p.nft(1, true);
        assert!(s.starts_with("delete table"));
        assert!(s.find("198.51.100.0/24") < s.find("ip6 daddr { 2001:db8::2 }"));
        assert!(s.find("udp sport { 51820 } return") < s.find("198.51.100.0/24"));
        assert!(s.contains("0x5a400000"));
        assert!(s.contains("socket cgroupv2 level 2 \"app.slice/test.slice\""));
        assert!(s.contains("oifname != \"eth0\" counter drop"));
    }
    #[test]
    fn xfrm_only_uses_outbound_tunnel_policy_bound_to_device() {
        let ids = [("ipsec0".to_owned(), 42)].into();
        let valid = "src 0.0.0.0/0 dst 0.0.0.0/0\n dir out priority 0\n tmpl src 192.0.2.2 dst 192.0.2.3\n proto esp reqid 13 mode tunnel\n if_id 0x2a";
        let parsed = xfrm_policies(valid, &ids);
        assert_eq!(
            parsed["ipsec0"],
            [(13, "192.0.2.3".parse().unwrap())].into()
        );
        for bad in [
            valid.replace("dir out", "dir in"),
            valid.replace("0x2a", "0x2b"),
            valid.replace("13", "0"),
            valid.replace("tunnel", "transport"),
            valid.replace("192.0.2.3", "0.0.0.0"),
        ] {
            assert!(xfrm_policies(&bad, &ids).is_empty());
        }
    }
    #[test]
    fn routed_client_fixtures_and_failback() {
        for (kind, dev, style) in [
            ("tun", "tun0", "openvpn"),
            ("tun", "oc0", "openconnect"),
            ("tun", "xray0", "xray"),
            ("ppp", "ppp0", "sstp"),
            ("xfrm", "ipsec0", "ipsec"),
        ] {
            let config=serde_json::from_value::<Config>(serde_json::json!({
                "groups":[{"name":"Work","interface":dev,"fallback":{"backup":"wg1"}}],
                "rules":[{"name":"App","kind":"app","value":"/test.slice","interface":dev,"group":"Work"}]
            })).unwrap().normalized().unwrap();
            let route = |dst: &str| Route {
                family: "-4",
                destination: dst.to_owned(),
                gateway: None,
                source: None,
                metric: 5,
            };
            let routes = match style {
                "openvpn" => vec![route("0.0.0.0/1"), route("128.0.0.0/1")],
                "openconnect" | "ipsec" => vec![route("10.0.0.0/8")],
                _ => vec![route("default")],
            };
            let full = full_route(&routes, "-4");
            assert_eq!(full, !matches!(style, "openconnect" | "ipsec"));
            let iface = |name: &str, up: bool, v4: bool| Interface {
                name: name.into(),
                kind: kind.into(),
                up,
                ipv4: vec![],
                ipv6: vec![],
                default4: v4,
                default6: false,
            };
            let mut snap = Snapshot {
                xfrm: Default::default(),
                policy: Policy::default(),
                interfaces: vec![iface(dev, true, full), iface("wg1", true, true)],
                routes: [
                    (dev.to_owned(), routes),
                    ("wg1".into(), vec![route("default")]),
                ]
                .into(),
                ports: Default::default(),
                early_policy: false,
            };
            let g = &config.groups[0];
            let backup = Exit::Backup("wg1".into());
            assert_eq!(
                snap.decision(&config, g).1,
                if full {
                    ExitReason::PrimaryReady
                } else {
                    ExitReason::RouteMissing
                }
            );
            let mut offlink = config.clone();
            offlink
                .gateways
                .insert(dev.into(), "192.0.2.1".parse().unwrap());
            assert_eq!(
                snap.decision(&offlink, g),
                (backup.clone(), ExitReason::GatewayOfflink)
            );
            assert_eq!(
                snap.exit(&config, g),
                if full {
                    Exit::Primary(dev.to_owned())
                } else {
                    backup.clone()
                }
            );
            let mut legacy = g.clone();
            legacy.fallback = Fallback::Block;
            assert_eq!(snap.exit(&config, &legacy), Exit::Primary(dev.to_owned()));
            snap.interfaces[0].up = false;
            assert_eq!(snap.decision(&config, g).1, ExitReason::LinkDown);
            assert_eq!(snap.exit(&config, g), backup);
            snap.interfaces.remove(0);
            snap.interfaces[0].up = false;
            assert_eq!(snap.exit(&config, g), Exit::Blocked);
            let mut system = g.clone();
            system.fallback = Fallback::System;
            assert_eq!(snap.exit(&config, &system), Exit::System);
            snap.interfaces.push(iface(dev, true, true));
            assert_eq!(snap.exit(&config, g), Exit::Primary(dev.to_owned()));
        }
        let half = Route {
            family: "-4",
            destination: "0.0.0.0/1".into(),
            gateway: None,
            source: None,
            metric: 0,
        };
        assert!(!full_route(&[half], "-4"));
    }
    #[test]
    fn chosen_gateway_replaces_default_and_fails_closed() {
        let route = |family, destination: &str, gateway: Option<&str>| Route {
            family,
            destination: destination.into(),
            gateway: gateway.map(|g| g.parse().unwrap()),
            source: None,
            metric: 5,
        };
        let snap = Snapshot {
            xfrm: Default::default(),
            policy: Policy::default(),
            interfaces: vec![Interface {
                name: "zt0".into(),
                kind: "tun".into(),
                up: true,
                ipv4: vec!["10.1.0.3/24".into()],
                ipv6: vec![],
                default4: true,
                default6: true,
            }],
            routes: [(
                "zt0".into(),
                vec![
                    route("-4", "10.1.0.0/24", None),
                    route("-4", "default", Some("10.1.0.1")),
                    route("-6", "default", Some("fd00::1")),
                ],
            )]
            .into(),
            early_policy: false,
            ports: BTreeMap::new(),
        };
        let plan_with = |gateway: &str| {
            let config = serde_json::from_value(serde_json::json!({
                "rules": [{"name": "a", "kind": "network", "value": "192.0.2.0/24", "interface": "zt0"}],
                "gateways": {"zt0": gateway},
            }))
            .unwrap();
            plan(
                &config,
                &snap,
                &mut DnsCache::new(),
                &mut NetworkCache::new(),
                true,
                &BTreeSet::new(),
            )
            .unwrap()
        };
        let good = plan_with("10.1.0.245");
        let defaults: Vec<_> = good.routes["zt0"]
            .iter()
            .filter(|r| r.family == "-4" && r.destination == "default")
            .collect();
        assert_eq!(defaults.len(), 1);
        assert_eq!(defaults[0].gateway, Some("10.1.0.245".parse().unwrap()));
        assert_eq!(defaults[0].source, Some("10.1.0.3".parse().unwrap()));
        assert_eq!(good.routes["zt0"].len(), 3);
        assert!(!good.same_rules(&plan_with("10.1.0.244")));
        let bad = plan_with("10.2.0.1");
        assert!(
            !bad.routes["zt0"]
                .iter()
                .any(|r| r.family == "-4" && r.destination == "default")
        );
        assert!(
            bad.warnings[0]
                .to_string()
                .contains(tr!("вне подсети", "outside the interface subnet"))
        );
    }
    #[test]
    fn app_networks_precede_its_tunnel_rule() {
        let route = |destination: &str| Route {
            family: "-4",
            destination: destination.into(),
            gateway: None,
            source: Some("192.168.44.4".parse().unwrap()),
            metric: 0,
        };
        let iface = |name: &str| Interface {
            name: name.into(),
            kind: "ethernet".into(),
            up: true,
            ipv4: vec![],
            ipv6: vec![],
            default4: false,
            default6: false,
        };
        let mut public = route("91.108.4.0/22");
        public.source = None;
        let snap = Snapshot {
            xfrm: Default::default(),
            policy: Policy::default(),
            interfaces: vec![iface("awg0"), iface("eth0"), iface("zt0")],
            routes: [
                ("awg0".into(), vec![route("default"), public]),
                (
                    "eth0".into(),
                    vec![route("192.168.44.0/24"), route("192.168.44.9")],
                ),
                ("zt0".into(), vec![route("10.55.0.0/24")]),
            ]
            .into(),
            early_policy: false,
            ports: BTreeMap::new(),
        };
        let offered: Vec<_> = snap.networks().iter().map(ToString::to_string).collect();
        assert_eq!(offered, ["10.55.0.0/24@zt0", "192.168.44.0/24@eth0"]);
        // The root cgroup always exists, which makes the rule installable in a test.
        let config = Config {
            connections: Default::default(),
            rules: vec![crate::model::Rule {
                name: "app".into(),
                enabled: true,
                kind: Kind::App,
                value: "/".into(),
                interface: "awg0".into(),
                direct: [
                    "10.0.0.0/8@eth0",
                    "10.55.0.0/24@zt0",
                    "192.168.44.0/24@eth0",
                ]
                .iter()
                .map(|s| s.parse().unwrap())
                .collect(),
                group: None,
            }],
            gateways: BTreeMap::new(),
            groups: vec![],
        };
        let p = plan(
            &config,
            &snap,
            &mut DnsCache::new(),
            &mut NetworkCache::new(),
            true,
            &BTreeSet::new(),
        )
        .unwrap();
        let order: Vec<_> = p.paths.iter().map(|(_, dev)| dev.as_str()).collect();
        assert_eq!(order, ["zt0", "eth0", "eth0", "awg0"]);
        assert_eq!(p.warnings.len(), 1, "{:?}", p.warnings);
        assert!(p.warnings[0].to_string().contains("10.0.0.0/8"));
        let text = p.nft(0, false);
        assert!(text.contains("ip daddr 10.55.0.0/24 counter meta mark"));
    }
    #[test]
    fn automatic_profiles_track_changes_without_capturing_default_routes() {
        let route = |dst: &str| Route {
            family: "-4",
            destination: dst.into(),
            gateway: None,
            source: Some("10.2.0.4".parse().unwrap()),
            metric: 0,
        };
        let mut snap = Snapshot {
            xfrm: Default::default(),
            policy: Policy::default(),
            routes: [(
                "lan0".into(),
                vec![
                    route("default"),
                    route("0.0.0.0/1"),
                    route("10.2.0.0/24"),
                    route("198.51.100.5/32"),
                ],
            )]
            .into(),
            interfaces: vec![Interface {
                name: "lan0".into(),
                kind: "ethernet".into(),
                up: true,
                ipv4: vec!["10.2.0.4/24".into()],
                ipv6: vec![],
                default4: true,
                default6: false,
            }],
            early_policy: false,
            ports: BTreeMap::new(),
        };
        let config=serde_json::from_value::<Config>(serde_json::json!({
            "rules":[{"name":"test","kind":"app","value":"/test.slice","interface":"tun0","group":"Team"}],
            "groups":[{"name":"Team","interface":"tun0","direct":[{"interface":"lan0"},{"interface":"zt0"}]}]
        })).unwrap().normalized().unwrap();
        assert_eq!(config.rules[0].direct.len(), 2);
        let mut old = NetworkCache::new();
        let first = follow_networks(&config, &snap, &mut old).unwrap();
        assert_eq!(first["lan0"], ["10.2.0.0/24".parse().unwrap()].into());
        snap.routes.clear();
        assert!(
            follow_networks(&config, &snap, &mut old)
                .unwrap()
                .is_empty()
        );
        assert_eq!(old, first);
        snap.routes
            .insert("lan0".into(), vec![route("192.168.5.0/24")]);
        let now = follow_networks(&config, &snap, &mut old).unwrap();
        assert_eq!(now["lan0"], ["192.168.5.0/24".parse().unwrap()].into());
        assert_eq!(old, now);
        follow_networks(&Config::default(), &snap, &mut old).unwrap();
        assert!(old.is_empty());
    }
    #[test]
    fn reads_only_ipv4_default_of_the_same_zerotier_interface() {
        let body = r#"[{"portDeviceName":"zt1","routes":[{"target":"0.0.0.0/0","via":"10.9.0.1"}]},
            {"portDeviceName":"zt0","routes":[{"target":"10.1.0.0/24","via":null},
            {"target":"0.0.0.0/0","via":"10.1.0.245"},{"target":"::/0","via":"fc00::1"}]}]"#;
        assert_eq!(
            parse_zerotier(body, "zt0").unwrap(),
            ["10.1.0.245".parse::<Ipv4Addr>().unwrap()]
        );
    }
    #[test]
    fn intact_requires_an_owned_selector_in_each_family_and_slot() {
        use serde_json::json;
        let plan = Plan {
            xfrm: Default::default(),
            exits: Default::default(),
            reasons: Default::default(),
            paths: vec![],
            routes: [("eth0".into(), vec![]), ("vpn0".into(), vec![])].into(),
            ports: BTreeSet::new(),
            unknown: vec![],
            warnings: vec![],
        };
        let rules = [
            json!({"priority":8064,"src":"all","fwmark":"0x5a400000","fwmask":"0xffff0000","table":"42164","protocol":242}),
            json!({"priority":8065,"fwmark":mark(65),"fwmask":MASK,"table":42165,"protocol":"242"}),
        ];
        let routes = [
            json!({"table":42164,"protocol":242}),
            json!({"table":42165,"protocol":242}),
        ];
        for (good, other) in [("-4", "-6"), ("-6", "-4")] {
            let observed = |second: &[Value]| {
                let mut policy = Policy::default();
                policy.observe(good, &rules, &routes);
                policy.observe(other, second, &routes);
                policy
            };
            assert!(observed(&rules).intact(&plan, 1));
            assert!(!observed(&rules).intact(&plan, 0));
            assert!(!observed(&rules[..1]).intact(&plan, 1));
            for (key, value) in [
                ("priority", json!(8065)),
                ("fwmark", json!(mark(65))),
                ("fwmask", json!("0xffffffff")),
                ("table", json!(42165)),
                ("protocol", json!(241)),
                ("src", json!("192.0.2.1")),
                ("iif", json!("eth0")),
            ] {
                let mut changed = rules.clone();
                changed[0][key] = value;
                assert_eq!(Kernel::owned_slot(&changed[0]), None, "{key}");
                assert!(!observed(&changed).intact(&plan, 1), "{other} {key}");
            }
        }
    }
}
