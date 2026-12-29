//! User preferences, separate from the daemon's shared routing configuration.
use crate::{
    desktop::{self, Item},
    model::{MAX_RULES, Status},
    service, tray,
};
use anyhow::{Context, Result, bail, ensure};
use serde::Serialize;
use std::{
    collections::BTreeSet,
    env,
    fs::{self, OpenOptions},
    io::Write,
    os::unix::fs::OpenOptionsExt,
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

pub fn config_dir() -> Result<PathBuf> {
    env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .or_else(|| env::var_os("HOME").map(|h| PathBuf::from(h).join(".config")))
        .context(tr!(
            "Не найден каталог настроек пользователя",
            "User configuration directory not found"
        ))
}

#[derive(Serialize)]
pub struct Settings {
    tray: bool,
    apps: BTreeSet<String>,
}

pub fn settings() -> Result<Settings> {
    Ok(Settings {
        tray: tray::autostart_enabled(),
        apps: selected()?,
    })
}

fn read(path: &Path) -> Result<BTreeSet<String>> {
    match fs::read(path) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(BTreeSet::new()),
        Err(e) => Err(e.into()),
        Ok(data) => {
            ensure!(
                data.len() < 128 * 1024,
                tr!(
                    "Слишком большой список автозапуска",
                    "The startup list is too large"
                )
            );
            serde_json::from_slice(&data).context(tr!(
                "Не удалось прочитать список автозапуска",
                "Could not read the startup list"
            ))
        }
    }
}

pub fn selected() -> Result<BTreeSet<String>> {
    read(&config_dir()?.join("splittun/startup.json"))
}

pub(crate) use crate::desktop::user_lock;

fn edit(dir: &Path, ids: &[String], enabled: bool) -> Result<()> {
    fs::create_dir_all(dir)?;
    let _lock = user_lock(&dir.join("startup.lock"))?;
    let path = dir.join("startup.json");
    let mut apps = read(&path)?;
    for id in ids {
        if enabled {
            apps.insert(id.clone());
        } else {
            apps.remove(id);
        }
    }
    ensure!(
        apps.len() <= MAX_RULES,
        tfmt!(
            "Не больше {MAX_RULES} приложений",
            "Select no more than {MAX_RULES} apps"
        )
    );
    let temp = dir.join("startup.json.tmp");
    if temp.try_exists()? {
        fs::remove_file(&temp)?;
    }
    let mut out = OpenOptions::new()
        .create_new(true)
        .write(true)
        .mode(0o600)
        .open(&temp)?;
    serde_json::to_writer_pretty(&mut out, &apps)?;
    writeln!(out)?;
    out.sync_all()?;
    fs::rename(temp, path)?;
    Ok(())
}

pub fn set(socket: &Path, ids: &[String], enabled: bool) -> Result<()> {
    ensure!(
        !ids.is_empty() && ids.len() <= MAX_RULES,
        tfmt!(
            "Укажите от 1 до {MAX_RULES} ярлыков",
            "Specify 1 to {MAX_RULES} desktop entries"
        )
    );
    let status = service::status(socket)?;
    ensure!(
        status.mode == "live",
        tr!(
            "Автозапуск недоступен в деморежиме",
            "Startup is unavailable in demo mode"
        )
    );
    if enabled {
        let items = desktop::list(&status);
        for id in ids {
            let app = items
                .iter()
                .find(|i| i.id == *id)
                .with_context(|| tfmt!("Не найден ярлык: {id}", "Desktop entry not found: {id}"))?;
            ensure!(
                app.unavailable.is_none() && app.draft_interface.is_some(),
                tfmt!(
                    "{}: сначала назначьте группу или интерфейс",
                    "{}: assign a group or interface first",
                    app.name
                )
            );
        }
    }
    edit(&config_dir()?.join("splittun"), ids, enabled)?;
    Ok(())
}

#[derive(Debug, PartialEq)]
enum Action {
    Start,
    Skip,
    Wait,
    Reject(&'static str),
}

fn decide(item: &Item, up: bool) -> Action {
    if item.running {
        return Action::Skip;
    }
    if item.outside {
        return Action::Reject(tr!(
            "уже открыто без SplitTun",
            "already open outside SplitTun"
        ));
    }
    if let Some(reason) = item.unavailable {
        return Action::Reject(reason);
    }
    if item.active_interface.is_none()
        || item.draft_interface != item.active_interface
        || item.draft_direct != item.active_direct
    {
        return Action::Reject(tr!("нет применённого назначения", "no applied assignment"));
    }
    if !up {
        return Action::Wait;
    }
    Action::Start
}

pub(crate) fn ready(state: &Status, item: &Item) -> bool {
    state.installed
        && state.interfaces.iter().any(|i| {
            i.up && Some(&i.name) == item.active_interface.as_ref()
                && (!i.ipv4.is_empty() || !i.ipv6.is_empty())
        })
}

/// Only the XDG entry invokes this. Never apply a draft, start outside SplitTun,
/// terminate an existing process or retry a launch that might have succeeded.
pub fn run(socket: &Path) -> Result<Option<String>> {
    let mut todo = selected()?;
    let deadline = Instant::now() + Duration::from_secs(120);
    let mut failures = Vec::new();
    let mut reason = String::new();
    while !todo.is_empty() && tray::autostart_enabled() {
        if Instant::now() >= deadline {
            failures.push(tfmt!(
                "Не дождались готовности: {}. {reason}",
                "Timed out waiting for: {}. {reason}",
                todo.into_iter().collect::<Vec<_>>().join(", ")
            ));
            break;
        }
        match service::status(socket) {
            Err(e) => reason = format!("{e:#}"),
            Ok(state) => {
                if state.mode != "live" || state.state.active.is_none() {
                    bail!(tr!(
                        "Автозапуск отменён: правила SplitTun выключены или включён деморежим",
                        "Startup canceled: SplitTun rules are off or demo mode is on"
                    ));
                }
                let apps = desktop::list(&state);
                let mut launches = Vec::new();
                reason = tr!(
                    "Проверьте интерфейс и службу SplitTun.",
                    "Check the interface and the SplitTun service."
                )
                .into();
                for id in todo.clone() {
                    let Some(app) = apps.iter().find(|a| a.id == id) else {
                        failures.push(tfmt!(
                            "{id}: ярлык не найден",
                            "{id}: desktop entry not found"
                        ));
                        todo.remove(&id);
                        continue;
                    };
                    if !app.autostart {
                        todo.remove(&id);
                        continue;
                    }
                    match decide(app, ready(&state, app)) {
                        Action::Wait => continue,
                        Action::Skip => (),
                        Action::Reject(why) => failures.push(format!("{}: {why}", app.name)),
                        Action::Start => launches.push(app),
                    }
                    todo.remove(&id);
                }
                if !launches.is_empty() {
                    let started = Instant::now();
                    let count = launches.len();
                    let errors = desktop::launch_at_login(socket, &state, &launches);
                    eprintln!(
                        "{}",
                        tfmt!(
                            "SplitTun: автозапуск с проверкой: {count} приложений, ошибок: {}, {:.2} с",
                            "SplitTun: startup including verification: {count} apps, {} errors, {:.2} s",
                            errors.len(),
                            started.elapsed().as_secs_f32()
                        )
                    );
                    failures.extend(errors);
                }
            }
        }
        if !todo.is_empty() {
            std::thread::sleep(Duration::from_secs(3));
        }
    }
    Ok((!failures.is_empty())
        .then(|| tfmt!("Автозапуск:\n{}", "Startup:\n{}", failures.join("\n"))))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn independent_choices_survive_restart_and_bad_config_is_preserved() {
        let dir = env::temp_dir().join(format!("splittun-login-{}", std::process::id()));
        fs::create_dir(&dir).unwrap();
        let p = dir.join("startup.json");
        let ids = ["a.desktop".into(), "b.desktop".into()];
        assert!(read(&p).unwrap().is_empty());
        edit(&dir, &ids, true).unwrap();
        edit(&dir, &ids[1..], false).unwrap();
        assert_eq!(read(&p).unwrap(), BTreeSet::from([ids[0].clone()]));
        fs::write(&p, b"broken").unwrap();
        assert!(edit(&dir, &ids, true).is_err());
        assert_eq!(fs::read(&p).unwrap(), b"broken");
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn startup_requires_an_applied_route_and_skips_existing_windows() {
        let mut a = Item {
            active_interface: Some("awg0".into()),
            draft_interface: Some("awg0".into()),
            ..Item::default()
        };
        assert_eq!(decide(&a, true), Action::Start);
        assert_eq!(decide(&a, false), Action::Wait);
        a.running = true;
        assert_eq!(decide(&a, true), Action::Skip);
        a.running = false;
        a.outside = true;
        assert!(matches!(decide(&a, true), Action::Reject(_)));
        a.outside = false;
        a.active_interface = None;
        assert!(matches!(decide(&a, true), Action::Reject(_)));
    }
}
