use crate::policy::Plan;
use anyhow::{Result, ensure};
use std::net::Ipv4Addr;

pub const PEER: Ipv4Addr = Ipv4Addr::new(198, 51, 100, 10);
pub const PORT: u16 = 18762;
pub const CALLOUT: u128 = 0x05f603de_7ced_43a9_b360_724bf1186d2e;

pub fn context(ip: Ipv4Addr) -> Result<u64> {
    let [a, b, c, host] = ip.octets();
    ensure!(
        [a, b, c] == [198, 51, 100] && host != 0 && host != 255 && ip != PEER,
        "Lab source must be a host on TEST-NET-2, excluding the peer"
    );
    Ok((0x53540100u64 << 32) | u64::from(u32::from(ip)))
}
pub fn validate(p: &Plan) -> Result<()> {
    p.validate()?;
    ensure!(
        p.schema == 1
            && p.apps.len() == 1
            && p.services.is_empty()
            && p.networks.is_empty()
            && p.gateway.is_none()
            && p.https_port.is_none(),
        "Lab requires a single application, no service, route or proxy"
    );
    ensure!(
        p.apps[0]
            .rsplit('\\')
            .next()
            .is_some_and(|x| x.eq_ignore_ascii_case("splittun-lab-client.exe")),
        "Only splittun-lab-client.exe is supported"
    );
    Ok(())
}
#[cfg(test)]
mod tests {
    use super::*;
    fn fixture() -> Plan {
        serde_json::from_str(include_str!("../wfp/lab.json")).unwrap()
    }
    #[test]
    fn ipv4_tag_and_boundaries() {
        assert_eq!(
            context(Ipv4Addr::new(198, 51, 100, 2)).unwrap(),
            0x53540100c6336402
        );
        for host in 0..=255 {
            assert_eq!(
                context(Ipv4Addr::new(198, 51, 100, host)).is_ok(),
                !matches!(host, 0 | 10 | 255)
            );
        }
        for ip in ["127.0.0.1", "0.0.0.0", "192.168.1.1", "198.51.101.1"] {
            assert!(context(ip.parse().unwrap()).is_err());
        }
    }
    #[test]
    fn no_other_targets() {
        let mut p = fixture();
        validate(&p).unwrap();
        p.apps.push(r"C:\Demo.exe".into());
        assert!(validate(&p).is_err());
        p.apps.remove(0);
        assert!(validate(&p).is_err());
        p = fixture();
        p.schema = 2;
        p.https_port = Some(18761);
        assert!(validate(&p).is_err());
        p = fixture();
        p.apps[0] = r"C:\foo-splittun-lab-client.exe".into();
        assert!(validate(&p).is_err());
        p = fixture();
        p.networks.push("10.55.0.0/16".parse().unwrap());
        p.gateway = Some(Ipv4Addr::UNSPECIFIED);
        assert!(validate(&p).is_err());
    }
}
