//! Draft-only targets. Never execute a path provided by Web or restart a service.
use crate::{model::*, service, user_command};
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use std::{fs, os::unix::fs::PermissionsExt, path::Path};

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Scope {
    File,
    System,
    User,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Unit {
    pub name: String,
    pub group: String,
}

fn permitted(name: &str) -> bool {
    name.ends_with(".service")
        && name.len() <= 255
        && name
            .as_bytes()
            .first()
            .is_some_and(u8::is_ascii_alphanumeric)
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"_.@-".contains(&b))
        && ![
            "splittun",
            "systemd-",
            "user@",
            "dbus",
            "ssh.",
            "ssh@",
            "sshd",
            "networkmanager",
            "networking.",
            "wpa_supplicant",
            "resolved.",
            "polkit.",
            "ufw.",
            "nftables.",
            "firewalld.",
            "tailscaled.",
            "zerotier-one.",
            "openvpn",
            "wg-quick@",
            "awg-quick@",
            "amnezia",
            "docker.",
            "containerd.",
            "podman.",
        ]
        .iter()
        .any(|s| name.to_ascii_lowercase().starts_with(s))
}

fn parse_units(text: &str, user: bool, uid: u32) -> Vec<Unit> {
    let prefix = format!("/user.slice/user-{uid}.slice/user@{uid}.service/");
    text.split("\n\n")
        .filter_map(|block| {
            let get = |k: &str| block.lines().find_map(|line| line.strip_prefix(k));
            let name = get("Id=")?;
            let group = get("ControlGroup=")?;
            (get("ActiveState=") == Some("active")
                && get("SubState=") == Some("running")
                && permitted(name)
                && cgroup(group)
                && group.rsplit('/').next() == Some(name)
                && if user {
                    group.starts_with(&prefix)
                } else {
                    group.starts_with("/system.slice/")
                })
            .then(|| Unit {
                name: name.to_owned(),
                group: group.to_owned(),
            })
        })
        .collect()
}
pub fn units(scope: Scope, demo: bool) -> Result<Vec<Unit>> {
    ensure!(scope != Scope::File, "Expected service scope");
    let uid = unsafe { libc::geteuid() };
    let user = scope == Scope::User;
    if demo {
        let base = if user {
            format!("/user.slice/user-{uid}.slice/user@{uid}.service/app.slice")
        } else {
            "/system.slice".to_owned()
        };
        let name = if user {
            "demo-sync.service"
        } else {
            "demo-agent.service"
        };
        return Ok(vec![Unit {
            name: name.into(),
            group: format!("{base}/{name}"),
        }]);
    }
    ensure!(
        Path::new("/sys/fs/cgroup/cgroup.controllers").exists(),
        "cgroup v2"
    );
    let mut cmd = user_command("/usr/bin/systemctl");
    if user {
        cmd.arg("--user");
    }
    let out = cmd
        .args([
            "show",
            "--no-pager",
            "--property=Id,ActiveState,SubState,ControlGroup",
            "--",
            "*.service",
        ])
        .env("LC_ALL", "C")
        .output()?;
    ensure!(
        out.status.success(),
        tr!("Недоступен список systemd", "Cannot list systemd services")
    );
    let mut list = parse_units(&String::from_utf8(out.stdout)?, user, uid);
    list.retain(|u| {
        Path::new("/sys/fs/cgroup")
            .join(&u.group[1..])
            .join("cgroup.procs")
            .is_file()
    });
    list.sort_by(|a, b| a.name.cmp(&b.name));
    list.dedup();
    Ok(list)
}

pub fn executable(path: &str) -> Result<(String, String)> {
    let error = tr!(
        "Нужен абсолютный путь к исполняемому файлу",
        "An absolute path to an executable is required"
    );
    ensure!(path.starts_with('/') && printable(path, 4095), error);
    let file = fs::canonicalize(path).context(error)?;
    let meta = file.metadata().context(error)?;
    let exe = file.to_str().context(error)?;
    ensure!(
        meta.is_file()
            && meta.permissions().mode() & 0o111 != 0
            && printable(exe, 4095)
            && !["/dev/", "/proc/", "/sys/"]
                .iter()
                .any(|s| exe.starts_with(s)),
        error
    );
    let digest = ring::digest::digest(&ring::digest::SHA256, exe.as_bytes());
    let key: String = digest.as_ref()[..12]
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    Ok((exe.to_owned(), format!("local_{key}")))
}
pub fn slice(label: &str) -> String {
    let uid = unsafe { libc::geteuid() };
    format!("/user.slice/user-{uid}.slice/user@{uid}.service/splittun.slice/splittun-{label}.slice")
}
fn append(mut draft: Config, name: String, value: String, interface: String) -> Result<Config> {
    ensure!(
        !draft
            .rules
            .iter()
            .any(|r| r.kind == Kind::App && r.value == value),
        tr!(
            "Уже в черновике. Измените существующее правило.",
            "Already in draft. Edit the existing rule."
        )
    );
    draft.rules.push(Rule {
        name,
        enabled: true,
        kind: Kind::App,
        value,
        interface,
        direct: vec![],
        group: None,
    });
    draft.normalized()
}
pub fn assign(
    socket: &Path,
    revision: u64,
    scope: Scope,
    input: &str,
    expected: Option<&str>,
    interface: String,
) -> Result<Status> {
    let state = service::status(socket)?;
    ensure!(
        revision == state.state.revision,
        tr!(
            "Черновик изменён, обновите список",
            "Draft changed, refresh the list"
        )
    );
    ensure!(
        interface != "lo" && state.interfaces.iter().any(|i| i.up && i.name == interface),
        tr!("Выберите активный интерфейс", "Choose an active interface")
    );
    let (name, group) = if scope == Scope::File {
        ensure!(expected.is_none(), "Unexpected service path");
        let (file, label) = executable(input)?;
        let short: String = file
            .rsplit('/')
            .next()
            .unwrap_or_default()
            .chars()
            .take(39)
            .collect();
        (format!("exe:{short}:{}", &label[6..18]), slice(&label))
    } else {
        let selected = units(scope, state.mode == "demo")?
            .into_iter()
            .find(|u| u.name == input && expected == Some(u.group.as_str()))
            .context(tr!(
                "Служба изменилась или остановлена. Обновите список.",
                "Service changed or stopped. Refresh the list."
            ))?;
        let prefix = if scope == Scope::System {
            "system"
        } else {
            "user"
        };
        (
            format!(
                "{prefix}:{}",
                selected.name.chars().take(52).collect::<String>()
            ),
            selected.group,
        )
    };
    let draft = append(state.state.draft, name, group, interface)?;
    service::save(socket, revision, draft)
}

#[cfg(test)]
mod tests {
    use super::*;
    fn record(name: &str, base: &str) -> String {
        format!("Id={name}\nActiveState=active\nSubState=running\nControlGroup={base}/{name}")
    }
    #[test]
    fn filter_units() {
        let sys = "/system.slice";
        let a = record("sync.service", sys);
        let b = record(
            "client.service",
            "/user.slice/user-42.slice/user@42.service/app.slice",
        );
        let both = format!("{a}\n\n{b}");
        assert_eq!(parse_units(&both, false, 42).len(), 1);
        assert_eq!(parse_units(&both, true, 42)[0].name, "client.service");
        assert!(parse_units(&both, true, 43).is_empty());
        for bad in [
            "../x.service",
            "ssh.service",
            "sshd@2.service",
            "systemd-resolved.service",
            "splittun.service",
            "wg-quick@vpn.service",
            "user@42.service",
        ] {
            assert!(parse_units(&record(bad, sys), false, 42).is_empty());
        }
        for bad in [
            a.replace("running", "exited"),
            a.replace("=active", "=inactive"),
            a.replace("/sync.service", "/ssh.service"),
            a.replace(sys, "/system.slice/.."),
        ] {
            assert!(parse_units(&bad, false, 42).is_empty());
        }
    }
    #[test]
    fn normalize_file() {
        let binary = std::env::current_exe().unwrap();
        let (path, label) = executable(binary.to_str().unwrap()).unwrap();
        assert_eq!(executable(&path).unwrap().1, label);
        assert!(label.starts_with("local_") && label.len() == 30);
        assert!(cgroup(&slice(&label)));
        for bad in [
            "sh",
            "/",
            "/bin/sh\n",
            "/dev/null",
            "/not-a-splittun-test-file",
        ] {
            assert!(executable(bad).is_err());
        }
    }
    #[test]
    fn no_replacement() {
        let v = "/system.slice/client.service";
        let plan = append(Config::default(), "A".into(), v.into(), "tun0".into()).unwrap();
        assert!(append(plan.clone(), "B".into(), v.into(), "tun1".into()).is_err());
        let next = append(
            plan.clone(),
            "B".into(),
            "/system.slice/other.service".into(),
            "tun1".into(),
        )
        .unwrap();
        assert_eq!(plan.rules[0], next.rules[0]);
    }
}
