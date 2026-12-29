//! Build metadata only. No IPC, hostname, usernames or network state.
use serde::Serialize;

#[derive(Serialize)]
pub struct Info {
    pub name: &'static str,
    pub version: &'static str,
    pub os: &'static str,
    pub arch: &'static str,
    pub deb_arch: &'static str,
}

pub fn info() -> Info {
    let arch = std::env::consts::ARCH;
    Info {
        name: "SplitTun",
        version: env!("CARGO_PKG_VERSION"),
        os: std::env::consts::OS,
        arch,
        deb_arch: match arch {
            "x86_64" => "amd64",
            "aarch64" => "arm64",
            "riscv64" => "riscv64",
            _ => "unknown",
        },
    }
}

pub fn description() -> String {
    let i = info();
    #[cfg(feature = "desktop")]
    let interfaces = tr!("CLI · TUI · Web · трей", "CLI · TUI · Web · tray");
    #[cfg(not(feature = "desktop"))]
    let interfaces = "CLI · TUI · Web";
    tfmt!(
        "SplitTun {}\nLinux · {} · DEB {}\n\nМаршрутизация приложений,\nсетей и доменов по правилам.\n\n{interfaces}\nsystemd · cgroup v2 · nftables\nDNS: системный\nApache-2.0\n\nСправка: splittun --help",
        "SplitTun {}\nLinux · {} · DEB {}\n\nRoute applications, networks\nand domains by policy.\n\n{interfaces}\nsystemd · cgroup v2 · nftables\nDNS: system resolver\nApache-2.0\n\nHelp: splittun --help",
        i.version,
        i.arch,
        i.deb_arch
    )
}

#[cfg(test)]
mod tests {
    #[test]
    fn metadata_matches_the_running_client() {
        let meta = super::info();
        assert_eq!(meta.version, env!("CARGO_PKG_VERSION"));
        assert!(super::description().contains(meta.arch));
        assert!(super::description().contains(meta.version));
        assert_eq!(
            serde_json::to_value(meta)
                .unwrap()
                .as_object()
                .unwrap()
                .len(),
            5
        );
    }
}
