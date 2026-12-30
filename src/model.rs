use anyhow::{Context, Result, bail, ensure};
use ipnet::{IpNet, Ipv4Net};
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, BTreeSet},
    net::Ipv4Addr,
};

pub const SOCKET: &str = "/run/splittun.sock";
pub const MAX_REQUEST: u64 = 256 * 1024;
pub const MAX_DIRECT: usize = 12;
pub const MAX_RULES: usize = 64;
pub const MAX_GROUPS: usize = 16;

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Config {
    pub rules: Vec<Rule>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub connections: BTreeMap<String, String>,
    /// IPv4 default gateway per interface, used only in SplitTun's own tables.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub gateways: BTreeMap<String, Ipv4Addr>,
    /// Named network targets shared by several applications.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub groups: Vec<Group>,
}

/// Its interface and networks replace those of every rule that refers to the group.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Group {
    pub name: String,
    pub interface: String,
    #[serde(default, skip_serializing_if = "Fallback::disabled")]
    pub fallback: Fallback,
    /// Read 0.7 files without forwarding any legacy browser overrides.
    #[serde(default, skip_serializing)]
    pub local_dns: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub direct: Vec<Direct>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Fallback {
    #[default]
    Block,
    Backup(String),
    System,
}

impl Fallback {
    fn disabled(&self) -> bool {
        matches!(self, Self::Block)
    }
    pub fn label(&self) -> String {
        match self {
            Self::Block => tr!("блокировать", "block").into(),
            Self::System => tr!("системные маршруты", "system routes").into(),
            Self::Backup(dev) => tfmt!("резерв: {dev}", "backup: {dev}"),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase", tag = "mode", content = "interface")]
pub enum Exit {
    Primary(String),
    Backup(String),
    System,
    Blocked,
}

impl Exit {
    pub fn label(&self) -> String {
        match self {
            Self::Primary(dev) => tfmt!("основной: {dev}", "primary: {dev}"),
            Self::Backup(dev) => tfmt!("резерв: {dev}", "backup: {dev}"),
            Self::System => tr!("системные маршруты", "system routes").into(),
            Self::Blocked => tr!("заблокировано", "blocked").into(),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ExitReason {
    PrimaryReady,
    LinkDown,
    RouteMissing,
    GatewayOfflink,
    BackupUnavailable,
    FailbackPending,
    PrimaryRestored,
    #[serde(other)]
    Unknown,
}

impl ExitReason {
    pub fn label(self) -> &'static str {
        match self {
            Self::FailbackPending => tr!(
                "ожидание устойчивого основного маршрута",
                "waiting for stable primary route"
            ),
            Self::PrimaryReady => tr!(
                "есть маршрут через основной интерфейс",
                "primary route available"
            ),
            Self::LinkDown => tr!(
                "основной интерфейс выключен или отсутствует",
                "primary link down or missing"
            ),
            Self::RouteMissing => tr!(
                "нет подходящего основного маршрута",
                "required primary route missing"
            ),
            Self::GatewayOfflink => tr!(
                "основной шлюз вне локальной сети",
                "primary gateway off-link"
            ),
            Self::BackupUnavailable => tr!(
                "нет маршрута через основной и резервный выходы",
                "no usable primary or backup route"
            ),
            Self::PrimaryRestored => tr!("основной маршрут восстановлен", "primary route restored"),
            Self::Unknown => tr!("причина неизвестна", "reason unknown"),
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ExitEvent {
    pub sequence: u64,
    pub timestamp: String,
    pub group: String,
    pub previous: Exit,
    pub new: Exit,
    pub reason: ExitReason,
}

impl ExitEvent {
    pub fn label(&self) -> String {
        format!(
            "#{} {} {}: {} → {} · {}",
            self.sequence,
            self.timestamp,
            self.group,
            self.previous.label(),
            self.new.label(),
            self.reason.label()
        )
    }
}

pub fn route_summary(route: &serde_json::Value) -> String {
    if route["decision"] == "blocked" || route["egress_guard"] == "mismatch" {
        tr!("Заблокировано политикой", "Blocked by policy").into()
    } else if route["demo"] == true {
        tr!(
            "Деморежим: поиск в ядре не выполнялся",
            "Demo: no kernel lookup performed"
        )
        .into()
    } else if let Some(dev) = route["kernel_interface"].as_str() {
        tfmt!(
            "Маршрут найден: {dev}. Связь с узлом не проверялась.",
            "Route found: {dev}. Remote reachability not tested."
        )
    } else {
        tr!("Ошибка поиска маршрута ядра", "Kernel route lookup failed").into()
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Rule {
    pub name: String,
    #[serde(default = "yes")]
    pub enabled: bool,
    pub kind: Kind,
    pub value: String,
    pub interface: String,
    /// Networks the application reaches through other interfaces, bypassing `interface`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub direct: Vec<Direct>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub group: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Direct {
    /// Absence means follow local prefixes on this interface, never its default.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub network: Option<IpNet>,
    pub interface: String,
}

impl std::fmt::Display for Direct {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        if let Some(net) = self.network {
            write!(f, "{net}@")?;
        }
        write!(f, "{}", self.interface)
    }
}

impl std::str::FromStr for Direct {
    type Err = anyhow::Error;
    fn from_str(s: &str) -> Result<Self> {
        let Some((network, interface)) = s.trim().split_once('@') else {
            let d = Self::auto(s.trim());
            d.check()?;
            return Ok(d);
        };
        let direct = Self {
            network: Some(
                network
                    .parse::<IpNet>()
                    .map_err(|_| {
                        anyhow::anyhow!(tfmt!(
                            "Нужна сеть в CIDR: {network}",
                            "Expected a network in CIDR notation: {network}"
                        ))
                    })?
                    .trunc(),
            ),
            interface: interface.to_owned(),
        };
        direct.check()?;
        Ok(direct)
    }
}

impl Direct {
    pub fn auto(dev: &str) -> Self {
        Self {
            interface: dev.to_owned(),
            network: None,
        }
    }
    pub fn label(&self) -> String {
        match self.network {
            Some(_) => self.to_string(),
            None => network_name(&self.interface),
        }
    }
    fn check(&self) -> Result<()> {
        ensure!(
            ifname(&self.interface),
            tfmt!(
                "Недопустимый интерфейс: {:?}",
                "Invalid interface: {:?}",
                self.interface
            )
        );
        if let Some(network) = self.network {
            ensure!(
                network.prefix_len() > 0,
                tfmt!(
                    "Сеть {network} охватывает весь интернет: назначьте приложению сам интерфейс",
                    "Network {network} covers the entire internet. Assign the interface itself to the application."
                )
            );
        }
        Ok(())
    }
}

pub fn network_name(dev: &str) -> String {
    let lower = dev.to_ascii_lowercase();
    let names = [
        ("amnezia", "Amnezia"),
        ("awg", "Amnezia"),
        ("zt", "ZeroTier"),
        ("podman", "Podman"),
        ("docker", "Docker"),
        ("virbr", "KVM"),
        ("wg", "WireGuard"),
        ("wl", "Wi-Fi"),
        ("en", "LAN"),
        ("eth", "LAN"),
        ("tun", "VPN"),
        ("tap", "TAP"),
        ("ppp", "PPP"),
        ("xfrm", "IPsec / XFRM"),
        ("vti", "IPsec / VTI"),
        ("tailscale", "Tailscale"),
    ];
    names
        .iter()
        .find(|(prefix, _)| lower.starts_with(prefix))
        .map_or_else(|| dev.to_owned(), |(_, title)| format!("{title} · {dev}"))
}

fn yes() -> bool {
    true
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, clap::ValueEnum)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    Network,
    Domain,
    App,
}

impl Kind {
    pub fn label(self) -> &'static str {
        match self {
            Self::Network => tr!("Сеть", "Network"),
            Self::Domain => tr!("Домен", "Domain"),
            Self::App => tr!("Приложение", "Application"),
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Interface {
    pub name: String,
    pub kind: String,
    pub up: bool,
    pub ipv4: Vec<String>,
    pub ipv6: Vec<String>,
    pub default4: bool,
    pub default6: bool,
}

impl Interface {
    /// Source address of the subnet in which `gateway` is directly reachable.
    pub fn on_link(&self, gateway: Ipv4Addr) -> Option<Ipv4Addr> {
        // An address assigned later may also be a host in an earlier prefix.
        let mut networks = self.ipv4.iter().filter_map(|s| s.parse::<Ipv4Net>().ok());
        if networks.clone().any(|net| net.addr() == gateway) {
            return None;
        }
        networks.find_map(|net| {
            (net.prefix_len() <= 30
                && net.contains(&gateway)
                && ![net.network(), net.broadcast()].contains(&gateway))
            .then(|| net.addr())
        })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Origin {
    /// Default route published by the ZeroTier network controller.
    Zerotier,
    /// Gateway of an existing system route on the interface.
    Route,
    Neighbor,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Gateway {
    pub address: Ipv4Addr,
    pub origin: Origin,
    pub online: bool,
}

impl Gateway {
    pub fn label(&self) -> String {
        let origin = match self.origin {
            Origin::Zerotier => tr!("шлюз сети ZeroTier, ", "ZeroTier network gateway, "),
            Origin::Route => tr!("шлюз системного маршрута, ", "system route gateway, "),
            Origin::Neighbor => "",
        };
        let state = if self.online {
            tr!("на связи", "online")
        } else {
            tr!("сейчас не подтверждён", "not currently confirmed")
        };
        format!("{} · {origin}{state}", self.address)
    }
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct StateFile {
    pub revision: u64,
    pub draft: Config,
    pub active: Option<Config>,
    /// Disable was requested, but removal from both kernel banks is unconfirmed.
    #[serde(default)]
    pub cleanup_pending: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Status {
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub failback: BTreeMap<String, crate::engine::failback::Wait>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub exit_reasons: BTreeMap<String, ExitReason>,
    /// Indices in active.rules, never draft rules. No cgroup paths are duplicated.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub waiting: Vec<usize>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub exits: BTreeMap<String, Exit>,
    #[serde(flatten)]
    pub state: StateFile,
    pub interfaces: Vec<Interface>,
    pub mode: String,
    pub installed: bool,
    pub warnings: Vec<String>,
    /// Local networks known from the system routes, offered as direct destinations.
    #[serde(default)]
    pub networks: Vec<Direct>,
}

#[derive(Clone, Copy, Default, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Timers {
    pub failback_delay: u64,
    pub primary_stable: u64,
}

impl Timers {
    pub fn valid(self) -> bool {
        self.failback_delay <= 3600 && self.primary_stable <= 3600
    }
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
pub struct FailbackSettings {
    pub timers: Timers,
    pub locked: bool,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
pub enum Request {
    FailbackSettings,
    SetFailback {
        expected: Timers,
        timers: Timers,
    },
    Health,
    HealthEvents {
        limit: usize,
        #[serde(default)]
        group: Option<String>,
        #[serde(default)]
        before: Option<u64>,
    },
    SetGroupMonitor {
        group: String,
        interface: String,
        paused: bool,
    },
    Events {
        limit: usize,
        #[serde(default)]
        group: Option<String>,
        #[serde(default)]
        before: Option<u64>,
    },
    Route {
        path: String,
        address: std::net::IpAddr,
    },
    Status,
    Preview,
    Save {
        revision: u64,
        config: Config,
    },
    Apply {
        revision: u64,
    },
    Disable,
    Refresh,
    Ready {
        path: String,
    },
    Gateways {
        interface: String,
    },
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(tag = "type", content = "data", rename_all = "snake_case")]
#[allow(clippy::large_enum_variant)]
pub enum Response {
    FailbackSettings(FailbackSettings),
    Health(crate::monitor::Report),
    HealthEvents(Vec<crate::monitor::Event>),
    Events(Vec<ExitEvent>),
    Route(serde_json::Value),
    Status(Status),
    Preview { text: String, warnings: Vec<String> },
    Ready,
    Gateways(Vec<Gateway>),
    Error(String),
}

pub fn atom(s: &str) -> bool {
    !s.is_empty()
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"_.-".contains(&b))
}

pub fn ifname(s: &str) -> bool {
    atom(s) && s.len() <= 15 && !matches!(s, "." | ".." | "lo")
}

pub fn cgroup(s: &str) -> bool {
    s.starts_with('/')
        && s.len() <= 512
        && s.split('/').skip(1).all(|p| {
            !p.is_empty()
                && !matches!(p, "." | "..")
                && p.bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"_.-@".contains(&b))
        })
        && s.split('/').count() <= 17
}

pub fn domain(s: &str) -> bool {
    s.len() <= 253
        && s.contains('.')
        && s.as_bytes().last().is_some_and(u8::is_ascii_alphanumeric)
        && s.split('.').all(|label| {
            !label.is_empty()
                && label.len() <= 63
                && !label.starts_with('-')
                && !label.ends_with('-')
                && label
                    .bytes()
                    .all(|c| c.is_ascii_alphanumeric() || c == b'-')
        })
        && s.rsplit('.')
            .next()
            .is_some_and(|x| x.bytes().any(|b| b.is_ascii_alphabetic()))
}

pub(crate) fn printable(s: &str, limit: usize) -> bool {
    !s.is_empty()
        && s.chars().count() <= limit
        && !s.chars().any(|c| {
            c.is_control() || matches!(c, '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
        })
}

fn normalize_direct(owner: &str, direct: &mut Vec<Direct>) -> Result<()> {
    ensure!(
        direct.len() <= MAX_DIRECT,
        tfmt!(
            "{owner}: не более {MAX_DIRECT} дополнительных сетей",
            "{owner}: at most {MAX_DIRECT} additional networks are allowed"
        )
    );
    for d in direct.iter_mut() {
        d.network = d.network.map(|net| net.trunc());
        d.check()?;
    }
    direct.sort();
    direct.dedup();
    for pair in direct.windows(2) {
        if let Some(net) = pair[0].network {
            ensure!(
                Some(net) != pair[1].network,
                tfmt!(
                    "{owner}: сеть {net} указана для двух интерфейсов",
                    "{owner}: network {net} is assigned to two interfaces"
                )
            );
        }
    }
    Ok(())
}

impl Config {
    pub fn label(&self, dev: &str) -> String {
        self.connections
            .get(dev)
            .map_or_else(|| network_name(dev), |label| format!("{label} · {dev}"))
    }
    pub fn by_label(&self, name: &str) -> Result<String> {
        if let Some(alias) = name.strip_prefix('@') {
            self.connections
                .iter()
                .find(|(_, label)| label.as_str() == alias)
                .map(|(dev, _)| dev.clone())
                .with_context(|| {
                    tfmt!(
                        "Подключение не найдено: {alias}",
                        "Connection not found: {alias}"
                    )
                })
        } else {
            Ok(name.to_owned())
        }
    }
    /// Replaces a group with the same name or adds a new one.
    pub fn put_group(&mut self, group: Group) {
        match self.groups.iter_mut().find(|g| g.name == group.name) {
            Some(old) => *old = group,
            None => self.groups.push(group),
        }
    }
    /// Applications of a removed group keep their interface and networks.
    pub fn remove_group(&mut self, name: &str) -> Result<()> {
        let before = self.groups.len();
        self.groups.retain(|g| g.name != name);
        ensure!(
            self.groups.len() < before,
            tfmt!("Группа не найдена: {name}", "Group not found: {name}")
        );
        for r in &mut self.rules {
            if r.group.as_deref() == Some(name) {
                r.group = None;
            }
        }
        Ok(())
    }
    /// True when both describe the same traffic; groups without applications do not matter.
    pub fn same_traffic(&self, other: &Self) -> bool {
        self.rules == other.rules
            && self.gateways == other.gateways
            && self
                .rules
                .iter()
                .filter_map(|r| r.group.as_ref())
                .all(|name| {
                    let find = |c: &Self| {
                        c.groups
                            .iter()
                            .find(|g| &g.name == name)
                            .map(|g| g.fallback.clone())
                    };
                    find(self) == find(other)
                })
    }
    fn sync_groups(&mut self) -> Result<()> {
        ensure!(
            self.groups.len() <= MAX_GROUPS,
            tfmt!(
                "Не более {MAX_GROUPS} групп",
                "At most {MAX_GROUPS} groups are allowed"
            )
        );
        let mut names = BTreeSet::new();
        for g in &mut self.groups {
            g.name = g.name.trim().to_owned();
            ensure!(
                printable(&g.name, 40),
                tr!(
                    "Имя группы должно содержать от 1 до 40 печатных символов",
                    "Group names must contain 1 to 40 printable characters"
                )
            );
            ensure!(
                names.insert(g.name.clone()),
                tfmt!("Повторяется группа: {}", "Duplicate group: {}", g.name)
            );
            ensure!(
                ifname(&g.interface),
                tfmt!(
                    "Недопустимый интерфейс: {:?}",
                    "Invalid interface: {:?}",
                    g.interface
                )
            );
            normalize_direct(&g.name, &mut g.direct)?;
            if let Fallback::Backup(dev) = &g.fallback {
                ensure!(
                    ifname(dev) && dev != &g.interface,
                    tr!(
                        "Резерв должен быть другим сетевым интерфейсом",
                        "Backup must be a different network interface"
                    )
                );
            }
            g.local_dns.clear();
            g.direct
                .retain(|d| d.interface != g.interface || d.network.is_some());
        }
        for r in &mut self.rules {
            let Some(name) = &r.group else { continue };
            ensure!(
                r.kind == Kind::App,
                tfmt!(
                    "{}: в группу входят только приложения",
                    "{}: only applications can belong to a group",
                    r.name
                )
            );
            let group = self
                .groups
                .iter()
                .find(|g| &g.name == name)
                .with_context(|| {
                    tfmt!(
                        "{}: нет группы {name}",
                        "{}: group {name} not found",
                        r.name
                    )
                })?;
            r.interface = group.interface.clone();
            r.direct = group.direct.clone();
        }
        Ok(())
    }
    pub fn normalized(mut self) -> Result<Self> {
        self.sync_groups()?;
        let mut labels = BTreeSet::new();
        ensure!(
            self.connections.len() <= MAX_RULES,
            tr!("Слишком много подключений", "Too many connections")
        );
        for (dev, label) in &mut self.connections {
            *label = label.trim().to_owned();
            ensure!(
                ifname(dev) && printable(label, 40) && labels.insert(label.to_lowercase()),
                tr!(
                    "Нужны допустимый интерфейс и уникальное имя длиной 1–40 символов",
                    "Use a valid interface and a unique name of 1–40 characters"
                )
            );
        }
        ensure!(
            self.rules.len() <= MAX_RULES,
            tfmt!(
                "Не более {MAX_RULES} правил",
                "At most {MAX_RULES} rules are allowed"
            )
        );
        let mut names = BTreeSet::new();
        let mut domains = BTreeSet::new();
        let mut interfaces = BTreeSet::new();
        for g in &self.groups {
            if let Fallback::Backup(dev) = &g.fallback {
                interfaces.insert(dev.clone());
            }
        }
        for r in &mut self.rules {
            ensure!(
                r.direct.is_empty() || r.kind == Kind::App,
                tfmt!(
                    "{}: дополнительные сети задаются только для приложений",
                    "{}: only applications can have additional networks",
                    r.name
                )
            );
            normalize_direct(&r.name, &mut r.direct)?;
            r.direct
                .retain(|d| d.interface != r.interface || d.network.is_some());
            interfaces.extend(r.direct.iter().map(|d| d.interface.clone()));
            interfaces.insert(r.interface.clone());
            r.name = r.name.trim().to_owned();
            r.value = r.value.trim().to_owned();
            ensure!(
                printable(&r.name, 60),
                tr!(
                    "Имя правила должно содержать от 1 до 60 печатных символов",
                    "Rule names must contain 1 to 60 printable characters"
                )
            );
            ensure!(
                names.insert(r.name.clone()),
                tfmt!("Повторяется имя: {}", "Duplicate name: {}", r.name)
            );
            ensure!(
                ifname(&r.interface),
                tfmt!(
                    "Недопустимый интерфейс: {:?}",
                    "Invalid interface: {:?}",
                    r.interface
                )
            );
            match r.kind {
                Kind::Network => {
                    let net = r.value.parse::<IpNet>().map_err(|_| {
                        anyhow::anyhow!(tfmt!(
                            "Нужна сеть IPv4/IPv6 в CIDR: {}",
                            "Expected an IPv4 or IPv6 network in CIDR notation: {}",
                            r.value
                        ))
                    })?;
                    r.value = net.trunc().to_string();
                }
                Kind::Domain => {
                    r.value = r
                        .value
                        .strip_suffix('.')
                        .unwrap_or(&r.value)
                        .to_ascii_lowercase();
                    ensure!(
                        domain(&r.value),
                        tfmt!(
                            "Нужен точный домен без URL и маски (IDN в punycode): {}",
                            "Expected an exact domain name without a URL or wildcard (use Punycode for IDNs): {}",
                            r.value
                        )
                    );
                    if r.enabled {
                        domains.insert(r.value.clone());
                    }
                }
                Kind::App => ensure!(
                    cgroup(&r.value),
                    tfmt!(
                        "Нужен абсолютный путь cgroup v2: {:?}",
                        "Expected an absolute cgroup v2 path: {:?}",
                        r.value
                    )
                ),
            }
        }
        ensure!(
            interfaces.len() <= MAX_RULES,
            tfmt!(
                "Не более {MAX_RULES} разных интерфейсов",
                "At most {MAX_RULES} distinct interfaces are allowed"
            )
        );
        ensure!(
            self.gateways.len() <= MAX_RULES,
            tfmt!(
                "Не более {MAX_RULES} шлюзов",
                "At most {MAX_RULES} gateways are allowed"
            )
        );
        for (dev, gateway) in &self.gateways {
            ensure!(
                ifname(dev),
                tfmt!(
                    "Недопустимый интерфейс: {dev:?}",
                    "Invalid interface: {dev:?}"
                )
            );
            ensure!(
                !gateway.is_unspecified()
                    && !gateway.is_loopback()
                    && !gateway.is_multicast()
                    && !gateway.is_broadcast(),
                tfmt!(
                    "{dev}: недопустимый адрес шлюза {gateway}",
                    "{dev}: invalid gateway address {gateway}"
                )
            );
        }
        if domains.len() > 32 {
            bail!(tr!(
                "Не более 32 включённых доменов",
                "At most 32 domains can be enabled"
            ));
        }
        Ok(self)
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn failover_is_opt_in_and_validated() {
        let raw = serde_json::json!({"groups":[{"name":"Work","interface":"vpn0"}],"rules":[{"kind":"app","interface":"vpn0","group":"Work","name":"App","value":"/app.slice"}]});
        let old = serde_json::from_value::<Config>(raw)
            .unwrap()
            .normalized()
            .unwrap();
        assert!(!serde_json::to_string(&old).unwrap().contains("fallback"));
        let mut cfg = old.clone();
        cfg.groups[0].fallback = Fallback::System;
        assert!(!cfg.same_traffic(&old));
        cfg.groups[0].fallback = Fallback::Backup("vpn0".into());
        assert!(cfg.clone().normalized().is_err());
        cfg.groups[0].fallback = Fallback::Backup("wg1".into());
        cfg.connections.insert("wg1".into(), "Office".into());
        assert_eq!(cfg.by_label("@Office").unwrap(), "wg1");
        assert!(cfg.by_label("@Missing").is_err());
        assert!(cfg.clone().normalized().is_ok());
        cfg.connections.insert("tun0".into(), "office".into());
        assert!(cfg.normalized().is_err());
    }
    use super::*;
    #[test]
    fn validates_untrusted_values() {
        assert!(ifname("awg0"));
        assert!(!ifname("tun0; flush"));
        assert!(!ifname("lo"));
        assert!(domain("xn--e1afmkfd.xn--p1ai"));
        for bad in [
            "https://a.org",
            "*.a.org",
            "a..org",
            "127.0.0.1",
            "a.org/path",
            "example.org\n",
        ] {
            assert!(!domain(bad));
        }
        assert!(cgroup(
            "/user.slice/user-1000.slice/user@1000.service/splittun.slice/splittun-foo.slice"
        ));
        assert!(!cgroup("/../foo"));
        assert!(!cgroup("/"));
    }
    #[test]
    fn canonicalizes() {
        let cfg = Config {
            connections: BTreeMap::new(),
            rules: vec![Rule {
                name: "a".into(),
                enabled: true,
                kind: Kind::Network,
                value: "192.0.2.3/24".into(),
                interface: "tun0".into(),
                direct: vec![],
                group: None,
            }],
            gateways: BTreeMap::new(),
            groups: vec![],
        };
        assert_eq!(cfg.normalized().unwrap().rules[0].value, "192.0.2.0/24");
    }
    #[test]
    fn group_defines_its_applications_and_can_be_removed() {
        let make = |group: &str, kind: &str, value: &str| {
            serde_json::from_value::<Config>(serde_json::json!({
                "rules": [{"name": "a", "kind": kind, "value": value, "interface": "old0", "group": group}],
                "groups": [{"name": " VPN + LAN ", "interface": "awg0",
                    "direct": [{"network": "192.168.44.9/24", "interface": "eth0"}]}],
            }))
            .unwrap()
            .normalized()
        };
        let mut good = make("VPN + LAN", "app", "/a.slice").unwrap();
        let mut dns = good.clone();
        dns.groups[0].local_dns = vec!["*.Lab.Example.".into()];
        let dns = dns.normalized().unwrap();
        assert!(dns.groups[0].local_dns.is_empty());
        assert!(!serde_json::to_string(&dns).unwrap().contains("local_dns"));
        assert!(good.same_traffic(&dns));
        assert_eq!(good.rules[0].interface, "awg0");
        assert_eq!(good.rules[0].direct[0].to_string(), "192.168.44.0/24@eth0");
        assert!(make("другая", "app", "/a.slice").is_err());
        assert!(make("VPN + LAN", "network", "192.0.2.0/24").is_err());
        good.put_group(Group {
            fallback: Fallback::Block,
            name: "VPN + LAN".into(),
            interface: "zt0".into(),
            local_dns: vec![],
            direct: vec![],
        });
        let mut changed = good.normalized().unwrap();
        assert_eq!(changed.groups.len(), 1);
        assert_eq!(changed.rules[0].interface, "zt0");
        assert!(changed.rules[0].direct.is_empty());
        changed.remove_group("VPN + LAN").unwrap();
        assert!(changed.remove_group("VPN + LAN").is_err());
        let last = changed.normalized().unwrap();
        assert_eq!(
            (last.rules[0].interface.as_str(), &last.rules[0].group),
            ("zt0", &None)
        );
    }
    #[test]
    fn direct_networks_are_canonical_and_only_for_apps() {
        let make = |kind: &str, value: &str, direct: &[&str]| {
            let direct: Vec<Direct> = direct.iter().map(|s| s.parse().unwrap()).collect();
            serde_json::from_value::<Config>(serde_json::json!({"rules": [{
                "name": "a", "kind": kind, "value": value, "interface": "awg0", "direct": direct
            }]}))
            .unwrap()
            .normalized()
        };
        let good = make(
            "app",
            "/a.slice",
            &["192.168.44.7/24@eth0", "192.168.44.0/24@eth0"],
        );
        assert_eq!(
            good.unwrap().rules[0].direct[0].to_string(),
            "192.168.44.0/24@eth0"
        );
        assert!(make("app", "/a.slice", &["10.0.0.0/8@eth0", "10.0.0.0/8@zt0"]).is_err());
        assert!(make("network", "192.0.2.0/24", &["10.0.0.0/8@eth0"]).is_err());
        for bad in [
            "0.0.0.0/0@eth0",
            "10.0.0.0/8",
            "10.0.0.0/8@lo",
            "x@eth0",
            "::/0@eth0",
        ] {
            assert!(bad.parse::<Direct>().is_err(), "{bad}");
        }
    }
    #[test]
    fn gateways_are_optional_validated_and_on_link() {
        let old: Config = serde_json::from_str(r#"{"rules":[]}"#).unwrap();
        assert_eq!(serde_json::to_string(&old).unwrap(), r#"{"rules":[]}"#);
        for bad in ["0.0.0.0", "127.0.0.1", "224.0.0.1", "255.255.255.255"] {
            let text = format!(r#"{{"rules":[],"gateways":{{"zt0":"{bad}"}}}}"#);
            let cfg: Config = serde_json::from_str(&text).unwrap();
            assert!(cfg.normalized().is_err(), "{bad}");
        }
        let mut iface = Interface {
            name: "zt0".into(),
            kind: "tun".into(),
            up: true,
            ipv4: vec!["10.55.0.3/24".into()],
            ipv6: vec![],
            default4: false,
            default6: false,
        };
        let ip = |s: &str| s.parse::<Ipv4Addr>().unwrap();
        assert_eq!(iface.on_link(ip("10.55.0.245")), Some(ip("10.55.0.3")));
        for bad in ["10.55.0.3", "10.55.0.0", "10.55.0.255", "10.55.1.1"] {
            assert_eq!(iface.on_link(ip(bad)), None, "{bad}");
        }
        for (first, second) in [("10.55.0.3", "10.55.0.4"), ("10.55.0.4", "10.55.0.3")] {
            iface.ipv4 = vec![
                format!("{first}/24"),
                format!("{second}/24"),
                "10.55.0.5/32".into(),
            ];
            for local in [first, second, "10.55.0.5"] {
                assert_eq!(iface.on_link(ip(local)), None, "{local}");
            }
            assert_eq!(iface.on_link(ip("10.55.0.245")), Some(ip(first)));
        }
        iface.ipv4 = vec!["10.90.0.40/32".into()];
        assert_eq!(iface.on_link(ip("10.90.0.1")), None);
    }
}
