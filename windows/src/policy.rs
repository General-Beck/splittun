use anyhow::{Context, Result, ensure};
use ipnet::Ipv4Net;
use serde::{Deserialize, Serialize};
use std::{collections::HashSet, io::Read, net::Ipv4Addr, path::Path};

pub const TTL: u32 = 600;
pub const METRIC: u32 = 427;

#[derive(Debug, Serialize, Deserialize, Clone, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Service {
    pub name: String,
    pub path: String,
}

#[derive(Debug, Serialize, Deserialize, Clone, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Plan {
    pub schema: u32,
    pub adapter: String,
    pub apps: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub services: Vec<Service>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub https_port: Option<u16>,
    pub networks: Vec<Ipv4Net>,
    pub gateway: Option<Ipv4Addr>,
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct Adapter {
    pub index: u32,
    pub guid: String,
    pub name: String,
    pub up: bool,
    #[serde(skip)]
    pub luid: u64,
}

#[derive(Debug, Clone, Eq, PartialEq)]
pub struct Route {
    pub luid: u64,
    pub net: Ipv4Net,
    pub via: Ipv4Addr,
}

pub fn read_plan(file: &Path) -> Result<Plan> {
    let mut bytes = Vec::new();
    std::fs::File::open(file)?
        .take(65537)
        .read_to_end(&mut bytes)?;
    ensure!(bytes.len() <= 65536, "JSON > 64 KiB");
    let p: Plan = serde_json::from_slice(bytes.strip_prefix(&[239, 187, 191]).unwrap_or(&bytes))?;
    p.validate()?;
    Ok(p)
}

pub(crate) fn local_exe(s: &str) -> bool {
    fn reserved(part: &str) -> bool {
        let id = part
            .split('.')
            .next()
            .unwrap_or("")
            .trim_end()
            .to_ascii_uppercase();
        matches!(id.as_str(), "CON" | "PRN" | "AUX" | "NUL")
            || id
                .strip_prefix("COM")
                .or_else(|| id.strip_prefix("LPT"))
                .is_some_and(|n| {
                    matches!(
                        n,
                        "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9" | "¹" | "²" | "³"
                    )
                })
    }
    let b = s.as_bytes();
    b.len() > 7
        && b.len() <= 1024
        && b[0].is_ascii_alphabetic()
        && &b[1..3] == b":\\"
        && s.to_ascii_lowercase().ends_with(".exe")
        && !s[3..].contains([':', '/', '"', '*', '?', '<', '>', '|'])
        && !s
            .chars()
            .any(|c| c.is_control() || matches!(c,'\u{202a}'..='\u{202e}'|'\u{2066}'..='\u{2069}'))
        && s[3..]
            .split('\\')
            .all(|p| !p.is_empty() && !p.ends_with([' ', '.']) && !reserved(p))
}

impl Plan {
    pub fn validate(&self) -> Result<()> {
        match (self.schema, self.https_port) {
            (1, None) => ensure!(self.services.is_empty(), "Services need HTTPS mode"),
            (2, Some(1024..=65535)) => ensure!(
                self.networks.is_empty() && self.gateway.is_none(),
                "Separate HTTPS and system routes"
            ),
            _ => anyhow::bail!("Invalid schema or HTTPS port"),
        }
        ensure!(self.services.len() <= 16, "max 16 services");
        let mut names = HashSet::new();
        for svc in &self.services {
            ensure!(
                local_exe(&svc.path)
                    && !svc.name.is_empty()
                    && svc.name.len() <= 256
                    && !svc.name.contains(['\\', '/'])
                    && !svc.name.chars().any(char::is_control)
                    && names.insert(svc.name.to_lowercase()),
                "Invalid service"
            );
        }
        ensure!(
            self.adapter.len() == 36
                && self
                    .adapter
                    .bytes()
                    .enumerate()
                    .all(|(n, v)| if [8, 13, 18, 23].contains(&n) {
                        v == b'-'
                    } else {
                        v.is_ascii_hexdigit()
                    }),
            "GUID"
        );
        ensure!(
            !self.apps.is_empty() || !self.networks.is_empty() || !self.services.is_empty(),
            tr!("Пустой профиль", "Empty profile")
        );
        ensure!(
            self.apps.len() <= 16 && self.networks.len() <= 16,
            "max 16 EXE, 16 CIDR"
        );
        let mut seen = HashSet::new();
        for a in &self.apps {
            ensure!(
                local_exe(a),
                tr!(
                    "Нужен полный локальный путь к EXE",
                    "Expected a local absolute EXE path"
                )
            );
            ensure!(seen.insert(a.to_lowercase()), "Duplicate EXE");
        }
        ensure!(
            self.networks.is_empty() == self.gateway.is_none(),
            tr!(
                "Укажите шлюз только для сетей",
                "Supply a gateway only for network routes"
            )
        );
        if let Some(g) = self.gateway {
            ensure!(
                g.is_unspecified()
                    || (!g.is_loopback()
                        && !g.is_link_local()
                        && (1..224).contains(&g.octets()[0])),
                "Invalid gateway"
            );
        }
        for (i, n) in self.networks.iter().enumerate() {
            ensure!(
                n.network() == n.addr() && n.prefix_len() >= 16 && n.addr().is_private(),
                tr!(
                    "Только выровненные частные сети IPv4 /16…/32",
                    "Only aligned private IPv4 networks /16 to /32"
                )
            );
            ensure!(
                !n.contains(&self.gateway.unwrap()),
                "Gateway inside destination: {n}"
            );
            ensure!(
                self.networks[..i]
                    .iter()
                    .all(|p| !p.contains(n) && !n.contains(p)),
                "Overlapping CIDR: {n}"
            );
        }
        Ok(())
    }

    pub fn check(&self, adapters: &[Adapter], routes: &[Route]) -> Result<Adapter> {
        self.validate()?;
        let a = adapters
            .iter()
            .find(|a| self.adapter.eq_ignore_ascii_case(&a.guid))
            .context(tr!("Адаптер не найден", "Adapter not found"))?;
        ensure!(
            a.up && a.luid != 0,
            tr!("Адаптер не активен", "Adapter is down")
        );
        if let Some(g) = self.gateway {
            ensure!(
                g.is_unspecified()
                    || routes.iter().any(|r| r.luid == a.luid
                        && r.via.is_unspecified()
                        && r.net.prefix_len() > 0
                        && r.net.contains(&g)
                        && g != r.net.broadcast()
                        && g != r.net.network())
                        && !routes
                            .iter()
                            .any(|r| r.net.prefix_len() == 32 && r.net.addr() == g),
                tr!(
                    "Шлюз не подтверждён в подключённой сети",
                    "Gateway not confirmed on-link"
                )
            );
            for n in &self.networks {
                for r in routes {
                    ensure!(
                        !n.contains(&r.net)
                            && !(r.via.is_unspecified()
                                && r.net.prefix_len() > 0
                                && r.net.contains(n))
                            && !n.contains(&r.via),
                        "{}: {} / {}",
                        tr!(
                            "Конфликт с маршрутом или шлюзом",
                            "Route or gateway conflict"
                        ),
                        n,
                        r.net
                    );
                }
            }
        }
        Ok(a.clone())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn sample() -> Plan {
        serde_json::from_str(include_str!("../example.json")).unwrap()
    }
    fn adapter() -> Adapter {
        Adapter {
            index: 12,
            guid: sample().adapter,
            name: "Test".into(),
            luid: 555,
            up: true,
        }
    }
    fn route(n: &str) -> Route {
        Route {
            luid: 555,
            net: n.parse().unwrap(),
            via: Ipv4Addr::UNSPECIFIED,
        }
    }
    #[test]
    fn accepted() {
        let p = sample();
        assert!(p.check(&[adapter()], &[]).is_ok());
    }
    #[test]
    fn no_default_or_public() {
        for n in [
            "0.0.0.0/0",
            "10.0.0.0/8",
            "10.1.2.5/24",
            "8.8.8.8/32",
            "127.0.0.1/32",
            "169.254.0.1/32",
            "224.0.0.0/16",
        ] {
            let mut p = sample();
            p.networks = vec![n.parse().unwrap()];
            assert!(p.validate().is_err(), "{n}");
        }
    }
    #[test]
    fn invalid_executables() {
        for s in [
            r"\\host\bin\a.exe",
            r"C:\..\test.exe",
            r"C:\a.exe:stream.exe",
            "C:\\a\nb.exe",
            r"C:\a.*",
            r"cmd.exe",
            r"C:\a.dll",
            r"C:\NUL.exe",
            r"C:\com9\a.exe",
            r"D:\bin\PRN .exe",
        ] {
            let mut p = sample();
            p.apps = vec![s.into()];
            assert!(p.validate().is_err(), "{s}");
        }
    }
    #[test]
    fn direct_paths_json_roundtrip() {
        let mut p = sample();
        p.apps = vec![
            r"D:\Мои программы\Рабочий клиент.EXE".into(),
            r"C:\Program Files\Example\Other.exe".into(),
        ];
        p.validate().unwrap();
        let bytes = serde_json::to_vec_pretty(&p).unwrap();
        let mut imported: Plan = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(p, imported);
        imported.apps.push(p.apps[0].to_lowercase());
        assert!(imported.validate().is_err());
    }
    #[test]
    fn https_services_never_become_machine_routes() {
        let mut p = sample();
        p.schema = 2;
        p.https_port = Some(18761);
        p.apps.clear();
        p.services = vec![Service {
            name: "Example".into(),
            path: r"C:\Example\Service.exe".into(),
        }];
        assert!(p.validate().is_err());
        p.gateway = None;
        p.networks.clear();
        p.validate().unwrap();
        assert_eq!(
            p,
            serde_json::from_slice::<Plan>(&serde_json::to_vec(&p).unwrap()).unwrap()
        );
        p.https_port = Some(80);
        assert!(p.validate().is_err());
        p.schema = 1;
        p.https_port = None;
        assert!(p.validate().is_err());
    }
    #[test]
    fn guard_without_routes() {
        let mut p = sample();
        p.networks.clear();
        p.gateway = None;
        assert!(p.validate().is_ok());
        p.apps.clear();
        assert!(p.validate().is_err());
    }
    #[test]
    fn disconnected_or_replaced() {
        let mut a = adapter();
        a.up = false;
        assert!(sample().check(&[a.clone()], &[]).is_err());
        a.up = true;
        a.guid = "other".into();
        assert!(sample().check(&[a], &[]).is_err());
    }
    #[test]
    fn overlapping() {
        let mut p = sample();
        p.networks.push("10.77.1.0/24".parse().unwrap());
        assert!(p.validate().is_err());
    }
    #[test]
    fn conflicts() {
        for s in ["10.77.0.0/16", "10.77.1.1/32", "10.0.0.0/8"] {
            assert!(sample().check(&[adapter()], &[route(s)]).is_err());
        }
        let mut r = route("0.0.0.0/0");
        r.via = "10.77.0.1".parse().unwrap();
        assert!(sample().check(&[adapter()], &[r]).is_err());
    }
    #[test]
    fn on_link_gateway() {
        let mut p = sample();
        p.gateway = Some("192.168.99.1".parse().unwrap());
        let r = route("192.168.99.0/24");
        assert!(p.check(&[adapter()], &[]).is_err());
        assert!(p.check(&[adapter()], std::slice::from_ref(&r)).is_ok());
        assert!(
            p.check(&[adapter()], &[r, route("192.168.99.1/32")])
                .is_err()
        );
    }
    #[test]
    fn unknown_keys_rejected() {
        assert!(
            serde_json::from_str::<Plan>(&include_str!("../example.json").replacen(
                '{',
                r#"{"autostart":true,"#,
                1
            ))
            .is_err()
        );
    }
}
