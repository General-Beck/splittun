#[macro_use]
mod i18n;
mod about;
mod desktop;
mod engine;
mod health;
#[cfg(feature = "desktop")]
mod icons;
#[cfg(feature = "desktop")]
mod login;
mod model;
mod monitor;
mod service;
mod targets;
#[cfg(feature = "desktop")]
mod tray;
mod tui;
mod tunnel;
mod web;
mod web_net;

use anyhow::{Context, Result, bail, ensure};
use clap::{Parser, Subcommand};
use model::*;
use std::{
    os::unix::process::CommandExt,
    path::{Path, PathBuf},
    process::Command,
};

#[derive(Parser)]
#[command(version, about = tr!("SplitTun: раздельная маршрутизация Linux", "SplitTun: split tunneling for Linux"))]
struct Cli {
    #[arg(long, global = true, value_parser = ["en", "ru"], help = tr!("Язык сообщений", "Interface language"))]
    lang: Option<String>,
    #[arg(long, global = true, env = "SPLITTUN_SOCKET", default_value = SOCKET)]
    socket: PathBuf,
    #[command(subcommand)]
    command: CliCommand,
}

#[derive(Subcommand)]
enum CliCommand {
    #[command(about=tr!("Задать имя подключения в черновике (без имени удалить метку)","Name a connection in the draft (omit name to clear)"))]
    ConnectionName {
        interface: String,
        name: Option<String>,
    },
    #[command(about=tr!("Состояние подключений и выбранные выходы групп","Connection status and effective group exits"))]
    Connections,
    #[command(about=tr!("Наблюдения службы за действующими группами", "Show daemon observations for active groups"))]
    Health {
        #[arg(long, help=tr!("Вывести отчёт в JSON", "Print the report as JSON"))]
        json: bool,
    },
    #[command(about=tr!("История состояний групп, отдельно от смен выхода","Group health changes, separate from exit history"))]
    HealthEvents {
        #[arg(long, default_value_t = 20, value_parser=clap::value_parser!(u8).range(1..=20),help=tr!("Число записей (1–20)","Number of entries (1–20)"))]
        limit: u8,
        #[arg(long,help=tr!("Только указанная группа","Only this group"))]
        group: Option<String>,
        #[arg(long,help=tr!("Раньше указанного номера","Before this sequence number"))]
        before: Option<u64>,
        #[arg(long,help=tr!("Вывести массив JSON","Print a JSON array"))]
        json: bool,
    },
    #[command(about=tr!("Включить или приостановить наблюдение за действующей группой","Resume or pause monitoring for an active group"))]
    GroupMonitor {
        #[arg(help=tr!("Имя группы с действующим назначением","Name of a group with an active assignment"))]
        group: String,
        #[arg(value_parser=["on","off"],help=tr!("on: возобновить, off: приостановить. Требуется --monitor-routes","on: resume, off: pause. Requires --monitor-routes"))]
        action: String,
    },
    #[command(about=tr!("Смены выхода с запуска службы, сначала новые","Exit changes since daemon start, newest first"))]
    Events {
        #[arg(long, default_value_t = 20, value_parser = clap::value_parser!(u8).range(1..=20), help=tr!("Число записей (1–20)", "Number of entries (1–20)"))]
        limit: u8,
        #[arg(long, help=tr!("Только указанная группа", "Only this group"))]
        group: Option<String>,
        #[arg(long, help=tr!("Раньше указанного номера", "Before this sequence number"))]
        before: Option<u64>,
        #[arg(long, help=tr!("Вывести массив JSON", "Print a JSON array"))]
        json: bool,
    },
    #[command(about=tr!("Проверить маршрут приложения к IP без отправки пакетов","Look up an app route to an IP without sending traffic"))]
    Route {
        app: String,
        address: std::net::IpAddr,
    },
    #[command(about = tr!("О программе и архитектуре сборки (без обращения к службе)", "Show build information without contacting the daemon"))]
    About {
        #[arg(help = tr!("Вывести метаданные сборки в JSON", "Print build metadata as JSON"))]
        #[arg(long)]
        json: bool,
    },
    #[command(about = tr!("Разобрать журнал HEALTH из stdin без сетевых запросов", "Replay a HEALTH log from stdin without network requests"))]
    HealthReplay {
        #[arg(long, help = tr!("Вывести отчёт в JSON", "Print the report as JSON"))]
        json: bool,
    },
    #[command(about = tr!("Показать интерфейсы, черновик и действующие правила", "Show interfaces, draft and active rules"))]
    Status,
    #[command(about = tr!("Показать правила черновика в JSON", "Print the draft as JSON"))]
    Config,
    #[command(about = tr!("Сохранить черновик из JSON (без изменений сети)", "Save a JSON draft without changing network policy"))]
    Import {
        file: PathBuf,
        #[arg(long)]
        revision: Option<u64>,
    },
    #[command(about = tr!("Показать план маршрутизации, не изменяя сеть", "Preview the proposed policy without applying it"))]
    Preview,
    #[command(about = tr!("Применить сохранённый черновик", "Apply the saved draft"))]
    Apply {
        #[arg(long)]
        revision: Option<u64>,
    },
    #[command(about = tr!("Отключить маршрутизацию SplitTun, сохранив черновик", "Remove the active policy and keep the draft"))]
    Disable,
    #[command(about = tr!("Обновить DNS и маршруты действующей политики", "Refresh DNS and the active routes"))]
    Refresh,
    #[command(about = tr!("Терминальный интерфейс", "Open the terminal interface"))]
    Tui,
    #[command(about = tr!("Web UI: локально или по HTTPS на выбранных интерфейсах", "Web UI: local or HTTPS on selected interfaces"))]
    Web(web_net::Options),
    #[cfg(feature = "desktop")]
    #[command(about = tr!("Приложение в трее: запуск программ по группам и Web UI", "Start the tray, application launcher and Web UI"))]
    Tray {
        #[arg(help = tr!("Не открывать окно при запуске", "Do not open a browser on startup"))]
        #[arg(long)]
        background: bool,
        #[arg(help = tr!("Запуск из XDG Autostart, а не из меню программ", "Start from an XDG login entry"))]
        #[arg(long, hide = true)]
        login: bool,
    },
    #[cfg(feature = "desktop")]
    #[command(about = tr!("Включить или выключить запуск приложения в трее при входе в систему", "Enable or disable the tray at login"))]
    Autostart {
        #[arg(value_parser = ["on", "off"])]
        state: String,
    },
    #[cfg(feature = "desktop")]
    #[command(about = tr!("Список приложений при входе или включение/выключение по ID ярлыков", "List or select applications to start at login"))]
    AppAutostart {
        #[arg(value_parser = ["list", "on", "off"], default_value = "list")]
        action: String,
        ids: Vec<String>,
    },
    #[command(about = tr!("Показать группы приложений", "List application groups"))]
    Groups,
    #[command(about = tr!("Создать или изменить группу в черновике", "Create or update a group in the draft"))]
    GroupSave {
        name: String,
        interface: String,
        #[arg(long,conflicts_with="on_loss",help=tr!("Резервный интерфейс при потере маршрута","Backup interface on route loss"))]
        backup: Option<String>,
        #[arg(long,value_parser=["block","system"],help=tr!("При потере выхода: блокировать или разрешить системную сеть","On loss: block or explicitly allow system routing"))]
        on_loss: Option<String>,
        #[arg(help = tr!("Прямая сеть по интерфейсу (можно повторять)", "Additional direct network or interface (repeatable)"))]
        #[arg(long = "allow", value_name = tr!("ИНТЕРФЕЙС", "INTERFACE"))]
        allow: Vec<Direct>,
    },
    #[command(about = tr!("Удалить группу из черновика; назначения приложений сохраняются", "Remove a group, keeping its assignments"))]
    GroupDelete { name: String },
    #[command(about = tr!("Список сетей с состоянием и доступными маршрутами", "List networks, connectivity and available routes"))]
    Networks,
    #[command(about = tr!("Активный сетевой профиль приложения и подключённые сети", "Show the active profile and direct networks of an application"))]
    Profile { id: String },
    #[command(about = tr!("Добавить приложения в группу в черновике", "Add applications to a draft group"))]
    GroupAdd {
        name: String,
        #[arg(help = tr!("Сразу применить и запустить (если в черновике нет других изменений)", "Apply and launch now, only if no unrelated edits are pending"))]
        #[arg(long)]
        run: bool,
        #[arg(required = true)]
        ids: Vec<String>,
    },
    #[command(about = tr!("Запустить все приложения группы", "Start all applications in a group"))]
    GroupRun { name: String },
    #[command(about = tr!("Список приложений из меню рабочего стола и их назначения", "List desktop applications and their assignments"))]
    Apps,
    #[command(about = tr!("Назначить интерфейс нескольким приложениям в черновике", "Assign a network interface to multiple applications in the draft"))]
    AppAssign {
        interface: String,
        #[arg(help = tr!("Прямая сеть по интерфейсу (можно повторять)", "Additional direct network or interface (repeatable)"))]
        #[arg(long = "allow", value_name = tr!("ИНТЕРФЕЙС", "INTERFACE"))]
        allow: Vec<Direct>,
        #[arg(required = true)]
        ids: Vec<String>,
    },
    #[command(about = tr!("Запустить приложение из списка; если оно открыто без SplitTun, дождаться закрытия", "Launch an app, waiting for any existing unmanaged instance to close"))]
    AppRun { id: String },
    #[command(about=tr!("Запустить файл через его активное правило", "Launch a file through its active path rule"))]
    RunPath {
        path: String,
        #[arg(last = true)]
        args: Vec<String>,
    },
    #[command(about = tr!("Показать возможные шлюзы интерфейса, например ZeroTier", "List possible gateways for an interface such as ZeroTier"))]
    Gateways { interface: String },
    #[command(about = tr!("Выбрать в черновике шлюз IPv4 для интерфейса (none — системные маршруты)", "Set the IPv4 gateway in the draft (none restores system routes)"))]
    Gateway { interface: String, address: String },
    #[command(about = tr!("Подготовить cgroup приложения; выводит путь для App-правила", "Prepare an application cgroup and print its rule path"))]
    Prepare { name: String },
    #[command(about = tr!("Запустить программу только после проверки активного App-правила", "Run a command only after checking its active application rule"))]
    Run {
        name: String,
        #[arg(required = true, last = true)]
        argv: Vec<String>,
    },
    #[command(about = tr!("Остановить пустую служебную cgroup приложения", "Stop an empty application cgroup"))]
    Release { name: String },
    #[command(about = tr!("Непривилегированный демон для тестирования без изменений сети", "Run an unprivileged demo daemon without changing the network"))]
    Demo {
        #[arg(long)]
        state: PathBuf,
    },
    #[command(hide = true)]
    CheckDisabled {
        #[arg(long)]
        state: Option<PathBuf>,
    },
    #[command(hide = true)]
    Lookup { domain: String },
    #[command(hide = true)]
    Daemon {
        #[arg(long, default_value = "/var/lib/splittun/state.json")]
        state: PathBuf,
        #[arg(long, help=tr!("Наблюдать за локальными маршрутами групп без сетевых проб", "Observe local group routes without sending probes"))]
        monitor_routes: bool,
        #[arg(long,value_parser=clap::value_parser!(u64).range(0..=3600),help=tr!("Минимум на резерве, с (0–3600). Фиксирует оба таймера", "Minimum on backup, seconds (0–3600). Locks both timers"))]
        failback_delay: Option<u64>,
        #[arg(long,value_parser=clap::value_parser!(u64).range(0..=3600),help=tr!("Стабильность основного маршрута, с (0–3600). Фиксирует оба таймера", "Continuous primary availability, seconds (0–3600). Locks both timers"))]
        primary_stable: Option<u64>,
        #[cfg(feature = "health-lab")]
        #[arg(long, conflicts_with="monitor_routes", help=tr!("Проверки только в изолированной VM", "Isolated guest checks only"))]
        monitor_lab: bool,
    },
}

fn app_names(name: &str) -> Result<(String, String)> {
    ensure!(
        !name.is_empty()
            && name.len() <= 32
            && name
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_'),
        tr!(
            "Имя приложения: 1–32 символа a–z, 0–9 или _",
            "App name: 1 to 32 characters using a-z, 0-9 or _"
        )
    );
    ensure!(
        unsafe { libc::geteuid() } != 0,
        tr!(
            "Используйте обычного пользователя и его systemd --user",
            "Run as a regular user with a systemd user session"
        )
    );
    Ok((
        format!("splittun-{name}.slice"),
        format!("splittun-anchor-{name}.service"),
    ))
}

fn user_command(file: &str) -> Command {
    let mut cmd = Command::new(file);
    let runtime = format!("/run/user/{}", unsafe { libc::geteuid() });
    let bus = format!("{runtime}/bus");
    // runuser may reset these variables even while the graphical session exists.
    if Path::new(&bus).exists() {
        if std::env::var_os("XDG_RUNTIME_DIR").is_none_or(|s| s.is_empty()) {
            cmd.env("XDG_RUNTIME_DIR", &runtime);
        }
        if std::env::var_os("DBUS_SESSION_BUS_ADDRESS").is_none_or(|s| s.is_empty()) {
            cmd.env("DBUS_SESSION_BUS_ADDRESS", format!("unix:path={bus}"));
        }
    }
    cmd
}

fn show_cgroup(unit: &str) -> Result<Option<String>> {
    let output = user_command("/usr/bin/systemctl")
        .args([
            "--user",
            "show",
            "--property=ControlGroup",
            "--value",
            "--",
            unit,
        ])
        .output()?;
    if !output.status.success() && !output.stderr.is_empty() {
        bail!(
            "systemd --user: {}",
            String::from_utf8_lossy(&output.stderr)
        );
    }
    let path = String::from_utf8(output.stdout)?.trim().to_owned();
    Ok(cgroup(&path).then_some(path))
}

fn prepare(name: &str) -> Result<String> {
    let (slice, service) = app_names(name)?;
    if show_cgroup(&service)?.is_none() {
        let out = user_command("/usr/bin/systemd-run")
            .args([
                "--user",
                "--quiet",
                "--slice",
                &slice,
                "--unit",
                &service,
                "--property=Type=exec",
                "--",
                "/usr/bin/sleep",
                "infinity",
            ])
            .output()?;
        ensure!(
            out.status.success(),
            "{}",
            tfmt!(
                "Не удалось создать cgroup: {}",
                "Could not create cgroup: {}",
                String::from_utf8_lossy(&out.stderr)
            )
        );
    }
    let path = show_cgroup(&slice)?.context(tr!(
        "systemd не вернул путь cgroup",
        "systemd did not return the cgroup path"
    ))?;
    ensure!(
        Path::new("/sys/fs/cgroup")
            .join(path.trim_start_matches('/'))
            .is_dir(),
        tr!("cgroup не существует", "The cgroup does not exist")
    );
    Ok(path)
}

fn print_rpc(socket: &Path, req: Request) -> Result<()> {
    match service::rpc(socket, req)? {
        Response::Status(s) => println!("{}", serde_json::to_string_pretty(&s)?),
        Response::Preview { text, warnings } => {
            for w in warnings {
                eprintln!("{}", tfmt!("Внимание: {w}", "Warning: {w}"));
            }
            print!("{text}");
        }
        _ => bail!(
            "{}",
            tr!(
                "Неверный ответ службы",
                "Unexpected response from the daemon"
            )
        ),
    }
    Ok(())
}

fn network_aliases(links: &[Interface], main: &mut String, extra: &mut [Direct]) -> Result<()> {
    for key in std::iter::once(main).chain(extra.iter_mut().map(|d| &mut d.interface)) {
        if links.iter().any(|i| i.name == *key) {
            continue;
        }
        let matches: Vec<_> = links
            .iter()
            .filter(|i| {
                network_name(&i.name)
                    .split(" · ")
                    .next()
                    .is_some_and(|label| label.eq_ignore_ascii_case(key))
            })
            .map(|i| i.name.as_str())
            .collect();
        match matches.as_slice() {
            [only] => *key = (*only).to_owned(),
            [] => (), // Configs may refer to a temporarily absent interface.
            _ => bail!(
                "{}",
                tfmt!(
                    "Несколько сетей {key}, уточните интерфейс: {}",
                    "Multiple networks match {key}; specify an interface: {}",
                    matches.join(", ")
                )
            ),
        }
    }
    Ok(())
}

fn edit_groups(socket: &Path, edit: impl FnOnce(&mut Config) -> Result<()>) -> Result<()> {
    let state = service::status(socket)?.state;
    let mut config = state.draft;
    edit(&mut config)?;
    let revision = state.revision;
    match service::rpc(socket, Request::Save { revision, config })? {
        Response::Status(_) => println!(
            "{}",
            tr!(
                "Черновик сохранён. Чтобы применить: splittun apply",
                "Draft saved. Apply with: splittun apply"
            )
        ),
        _ => bail!(
            "{}",
            tr!(
                "Неверный ответ службы",
                "Unexpected response from the daemon"
            )
        ),
    }
    Ok(())
}

fn main() -> Result<()> {
    i18n::select_cli_language();
    let cli = Cli::parse();
    let socket = &cli.socket;
    let current_revision = |value: Option<u64>| -> Result<u64> {
        match value {
            Some(r) => Ok(r),
            None => Ok(service::status(socket)?.state.revision),
        }
    };
    let command = match cli.command {
        CliCommand::RunPath { path, args } => {
            let (exe, name) = targets::executable(&path)?;
            let state = service::status(socket)?;
            let group = targets::slice(&name);
            ensure!(
                state.mode == "live"
                    && state.state.active.is_some_and(|c| c
                        .rules
                        .iter()
                        .any(|r| r.enabled && r.kind == Kind::App && r.value == group)),
                tr!(
                    "Нет активного правила для этого пути",
                    "No active rule for this path"
                )
            );
            CliCommand::Run {
                name,
                argv: std::iter::once(exe).chain(args).collect(),
            }
        }
        c => c,
    };
    match command {
        CliCommand::RunPath { .. } => unreachable!(),
        CliCommand::ConnectionName { interface, name } => edit_groups(socket, |draft| {
            if let Some(name) = name {
                draft.connections.insert(interface, name);
            } else {
                draft.connections.remove(&interface);
            }
            Ok(())
        }),
        CliCommand::Connections => {
            let s = service::status(socket)?;
            println!(
                "{}",
                tr!(
                    "Интерфейсы · имена из черновика",
                    "Interfaces · draft labels"
                )
            );
            for i in &s.interfaces {
                println!(
                    "{} | {} | {} | IPv4 {} | IPv6 {}",
                    s.state.draft.label(&i.name),
                    i.kind,
                    if i.up { "UP" } else { "DOWN" },
                    if i.default4 { "default" } else { "-" },
                    if i.default6 { "default" } else { "-" }
                );
            }
            for dev in s
                .state
                .draft
                .connections
                .keys()
                .filter(|d| !s.interfaces.iter().any(|i| &i.name == *d))
            {
                println!(
                    "{} | {}",
                    s.state.draft.label(dev),
                    tr!("отсутствует", "absent")
                );
            }
            for line in service::diagnostics(socket, &s) {
                println!("{line}");
            }
            Ok(())
        }
        CliCommand::Health { json } => {
            let Response::Health(report) = service::rpc(socket, Request::Health)? else {
                bail!(tr!("Неверный ответ службы", "Unexpected service response"));
            };
            if json {
                println!("{}", serde_json::to_string_pretty(&report)?);
            } else {
                report.print();
            }
            Ok(())
        }
        CliCommand::GroupMonitor { group, action } => {
            let Response::Health(report) = service::rpc(socket, Request::Health)? else {
                bail!(tr!("Неверный ответ службы", "Unexpected service response"));
            };
            ensure!(
                report.mode == monitor::Mode::Routes,
                tr!("Нужен режим --monitor-routes", "Requires --monitor-routes")
            );
            let interface = report
                .groups
                .into_iter()
                .find(|r| r.group == group)
                .with_context(|| {
                    tfmt!(
                        "Нет активного назначения: {group}",
                        "No active assignment: {group}"
                    )
                })?
                .interface;
            let paused = action == "off";
            let Response::Health(_) = service::rpc(
                socket,
                Request::SetGroupMonitor {
                    group: group.clone(),
                    interface,
                    paused,
                },
            )?
            else {
                bail!(tr!("Неверный ответ службы", "Unexpected service response"));
            };
            println!(
                "{group}: {}",
                if paused {
                    tr!("мониторинг приостановлен", "monitoring paused")
                } else {
                    tr!("мониторинг включён", "monitoring enabled")
                }
            );
            Ok(())
        }
        CliCommand::HealthEvents {
            limit,
            group,
            before,
            json,
        } => {
            let Response::HealthEvents(events) = service::rpc(
                socket,
                Request::HealthEvents {
                    limit: limit.into(),
                    group,
                    before,
                },
            )?
            else {
                bail!(tr!("Неверный ответ службы", "Unexpected service response"));
            };
            if json {
                println!("{}", serde_json::to_string_pretty(&events)?);
            } else {
                println!(
                    "{}",
                    tr!(
                        "Состояния групп · UTC · с запуска службы",
                        "Group health · UTC · since daemon start"
                    )
                );
                if events.is_empty() {
                    println!("{}", tr!("Нет записей", "No entries"));
                }
                for e in events {
                    println!(
                        "#{} {} · {}: {} → {}",
                        e.sequence,
                        e.timestamp,
                        e.group,
                        e.previous.label(),
                        e.new.label()
                    );
                }
            }
            Ok(())
        }
        CliCommand::Events {
            limit,
            group,
            before,
            json,
        } => {
            let page = service::events(socket, limit.into(), group, before)?;
            if json {
                println!("{}", serde_json::to_string_pretty(&page)?);
            } else {
                println!(
                    "{}",
                    tr!(
                        "Смены выхода · UTC · журнал очищается при перезапуске службы",
                        "Exit changes · UTC · history resets on daemon restart"
                    )
                );
                if page.is_empty() {
                    println!("{}", tr!("Нет записей", "No entries"));
                }
                for event in page {
                    println!("{}", event.label());
                }
            }
            Ok(())
        }
        CliCommand::Route { app, address } => {
            let path = if app.starts_with('/') {
                app
            } else {
                desktop::path_for(&app)
            };
            match service::rpc(socket, Request::Route { path, address })? {
                Response::Route(v) => {
                    use std::io::IsTerminal;
                    if std::io::stderr().is_terminal() {
                        eprintln!("{}", route_summary(&v));
                    }
                    println!("{}", serde_json::to_string_pretty(&v)?);
                }
                _ => bail!(tr!("Неверный ответ службы", "Unexpected service response")),
            }
            Ok(())
        }
        CliCommand::About { json } => {
            if json {
                println!("{}", serde_json::to_string_pretty(&about::info())?);
            } else {
                println!("{}", about::description());
            }
            Ok(())
        }
        CliCommand::HealthReplay { json } => health::run(std::io::stdin().lock(), json),
        CliCommand::Status => print_rpc(socket, Request::Status),
        CliCommand::CheckDisabled { state } => service::check_disabled(socket, state.as_deref()),
        CliCommand::Config => {
            println!(
                "{}",
                serde_json::to_string_pretty(&service::status(socket)?.state.draft)?
            );
            Ok(())
        }
        CliCommand::Import { file, revision } => {
            use std::io::Read;
            let config = serde_json::from_reader(std::fs::File::open(file)?.take(MAX_REQUEST))?;
            print_rpc(
                socket,
                Request::Save {
                    revision: current_revision(revision)?,
                    config,
                },
            )
        }
        CliCommand::Preview => print_rpc(socket, Request::Preview),
        CliCommand::Apply { revision } => print_rpc(
            socket,
            Request::Apply {
                revision: current_revision(revision)?,
            },
        ),
        CliCommand::Disable => print_rpc(socket, Request::Disable),
        CliCommand::Refresh => print_rpc(socket, Request::Refresh),
        CliCommand::Tui => tui::run(socket),
        CliCommand::Web(options) => web::run(socket.clone(), options),
        #[cfg(feature = "desktop")]
        CliCommand::Tray { background, login } => {
            tray::run(socket.clone(), background || login, login)
        }
        #[cfg(feature = "desktop")]
        CliCommand::Autostart { state } => tray::set_autostart(state == "on"),
        #[cfg(feature = "desktop")]
        CliCommand::AppAutostart { action, ids } => {
            if action == "list" {
                ensure!(
                    ids.is_empty(),
                    tr!(
                        "Для list не нужны идентификаторы",
                        "The list action takes no application IDs"
                    )
                );
            } else {
                login::set(socket, &ids, action == "on")?;
            }
            println!("{}", serde_json::to_string_pretty(&login::settings()?)?);
            Ok(())
        }
        CliCommand::Groups => {
            let state = service::status(socket)?;
            let items = desktop::list(&state);
            for g in &state.state.draft.groups {
                println!(
                    "{} → {} · {}",
                    g.name,
                    state.state.draft.label(&g.interface),
                    g.fallback.label()
                );
                if let Some(exit) = state.exits.get(&g.name) {
                    println!("    {}: {}", tr!("активно", "active"), exit.label());
                }
                for d in &g.direct {
                    println!("{}", tfmt!("    напрямую: {}", "    direct: {}", d.label()));
                }
                for i in items
                    .iter()
                    .filter(|i| i.draft_group.as_ref() == Some(&g.name))
                {
                    println!("    {} ({})", i.name, i.id);
                }
            }
            Ok(())
        }
        CliCommand::GroupSave {
            name,
            mut interface,
            mut allow,
            backup,
            on_loss,
        } => edit_groups(socket, |draft| {
            interface = draft.by_label(&interface)?;
            let fallback = if let Some(dev) = backup {
                Fallback::Backup(draft.by_label(&dev)?)
            } else {
                match on_loss.as_deref() {
                    Some("system") => Fallback::System,
                    Some(_) => Fallback::Block,
                    None => draft
                        .groups
                        .iter()
                        .find(|g| g.name == name.trim())
                        .map(|g| g.fallback.clone())
                        .unwrap_or_default(),
                }
            };
            network_aliases(
                &service::status(socket)?.interfaces,
                &mut interface,
                &mut allow,
            )?;
            draft.put_group(Group {
                fallback,
                name: name.trim().to_owned(),
                interface,
                direct: allow,
                local_dns: vec![],
            });
            Ok(())
        }),
        CliCommand::GroupDelete { name } => edit_groups(socket, |draft| draft.remove_group(&name)),
        CliCommand::Networks => {
            let state = service::status(socket)?;
            for i in state.interfaces.iter().filter(|i| i.kind != "veth") {
                let count = state
                    .networks
                    .iter()
                    .filter(|d| d.interface == i.name)
                    .count();
                let internet =
                    if i.default4 || i.default6 || state.state.draft.gateways.contains_key(&i.name)
                    {
                        tr!(" · основной выход", " · default route")
                    } else {
                        ""
                    };
                println!(
                    "{}",
                    tfmt!(
                        "{} · {} · подсетей: {count}{internet}",
                        "{} · {} · subnets: {count}{internet}",
                        network_name(&i.name),
                        if i.up {
                            tr!("подключена", "up")
                        } else {
                            tr!("отключена", "down")
                        }
                    )
                );
            }
            Ok(())
        }
        CliCommand::Profile { id } => {
            let s = service::status(socket)?;
            let item = desktop::list(&s)
                .into_iter()
                .find(|i| i.id == id)
                .context(tr!("Ярлык не найден", "Desktop entry not found"))?;
            let dev = item
                .active_interface
                .context(tr!("Нет активного назначения", "No active assignment"))?;
            if let Some(exit) = item.active_group.as_ref().and_then(|n| s.exits.get(n)) {
                println!("{}: {}", tr!("Активный выход", "Active exit"), exit.label());
            }
            println!(
                "{} · {} · {}",
                item.name,
                item.active_group
                    .as_deref()
                    .unwrap_or(tr!("Свой профиль", "Custom profile")),
                if !s.installed {
                    tr!("правила не установлены", "rules not installed")
                } else if item.running {
                    tr!("работает в SplitTun", "running in SplitTun")
                } else if item.outside {
                    tr!("вне SplitTun", "outside SplitTun")
                } else {
                    tr!("не запущено", "not running")
                }
            );
            println!(
                "{}",
                tfmt!(
                    "Основной выход: {} · DNS: системный",
                    "Default route: {} · DNS: system resolver",
                    network_name(&dev)
                )
            );
            for d in item.active_direct {
                let up = s.interfaces.iter().any(|i| i.name == d.interface && i.up);
                let count = s
                    .networks
                    .iter()
                    .filter(|k| k.interface == d.interface)
                    .count();
                println!(
                    "{}",
                    tfmt!(
                        "Напрямую: {} · {}",
                        "Direct: {} · {}",
                        d.label(),
                        if !up {
                            tr!("отключена", "down").into()
                        } else if d.network.is_some() {
                            tr!("фиксированная сеть", "fixed network").into()
                        } else {
                            tfmt!("подсетей: {count}", "subnets: {count}")
                        }
                    )
                );
            }
            Ok(())
        }
        CliCommand::GroupAdd {
            name,
            run: true,
            ids,
        } => {
            for id in &ids {
                desktop::add_to_group(socket, id, &name)?;
                desktop::launch_waiting(socket, id)?;
            }
            Ok(())
        }
        CliCommand::GroupAdd { name, ids, .. } => {
            let revision = service::status(socket)?.state.revision;
            desktop::assign(socket, revision, &ids, Some(desktop::Target::Group(&name)))?;
            println!(
                "{}",
                tr!(
                    "Черновик сохранён. Чтобы применить: splittun apply",
                    "Draft saved. Apply with: splittun apply"
                )
            );
            Ok(())
        }
        CliCommand::GroupRun { name } => desktop::launch_group_cli(socket, &name),
        CliCommand::Apps => {
            println!(
                "{}",
                serde_json::to_string_pretty(&desktop::list(&service::status(socket)?))?
            );
            Ok(())
        }
        CliCommand::AppAssign {
            mut interface,
            mut allow,
            ids,
        } => {
            let state = service::status(socket)?;
            network_aliases(&state.interfaces, &mut interface, &mut allow)?;
            let revision = state.state.revision;
            println!(
                "{}",
                serde_json::to_string_pretty(&desktop::assign(
                    socket,
                    revision,
                    &ids,
                    Some(desktop::Target::Interface(&interface, &allow)),
                )?)?
            );
            Ok(())
        }
        CliCommand::AppRun { id } => desktop::launch_waiting(socket, &id),
        CliCommand::Gateways { interface } => {
            let chosen = service::status(socket)?.state.draft.gateways;
            for g in service::gateways(socket, &interface)? {
                let mark = if chosen.get(&interface) == Some(&g.address) {
                    "*"
                } else {
                    " "
                };
                println!("{mark} {}", g.label());
            }
            Ok(())
        }
        CliCommand::Gateway { interface, address } => {
            let gateway = match address.as_str() {
                "none" => None,
                text => Some(text.parse().context(tr!(
                    "Нужен адрес IPv4 или none",
                    "Expected an IPv4 address or none"
                ))?),
            };
            let state = service::status(socket)?;
            service::set_gateway(socket, &state, &interface, gateway)?;
            println!(
                "{}",
                tr!(
                    "Черновик сохранён. Чтобы применить: splittun apply",
                    "Draft saved. Apply with: splittun apply"
                )
            );
            Ok(())
        }
        CliCommand::Prepare { name } => {
            println!("{}", prepare(&name)?);
            Ok(())
        }
        CliCommand::Run { name, argv } => {
            let path = prepare(&name)?;
            let (slice, _) = app_names(&name)?;
            ensure!(
                matches!(
                    service::rpc(socket, Request::Ready { path })?,
                    Response::Ready
                ),
                tr!(
                    "Служба не подтвердила запуск",
                    "The daemon did not confirm readiness"
                )
            );
            let err = user_command("/usr/bin/systemd-run")
                .args(["--user", "--scope", "--quiet", "--slice", &slice, "--"])
                .args(argv)
                .exec();
            Err(err).context(tr!(
                "Не удалось запустить приложение",
                "Could not start the application"
            ))
        }
        CliCommand::Release { name } => {
            let (slice, service) = app_names(&name)?;
            if let Some(path) = show_cgroup(&slice)? {
                let dir = Path::new("/sys/fs/cgroup").join(path.trim_start_matches('/'));
                for entry in std::fs::read_dir(dir)? {
                    let entry = entry?;
                    ensure!(
                        !entry.file_type()?.is_dir() || entry.file_name() == service.as_str(),
                        tr!(
                            "Группа не пуста: сначала завершите приложения",
                            "The group is not empty: close its applications first"
                        )
                    );
                }
            }
            let r = user_command("/usr/bin/systemctl")
                .args(["--user", "stop", "--", &service])
                .status()?;
            ensure!(
                r.success(),
                tr!(
                    "Не удалось остановить anchor",
                    "Could not stop the anchor unit"
                )
            );
            Ok(())
        }
        CliCommand::Demo { state } => {
            service::daemon(socket, state, true, monitor::Mode::Off, Default::default())
        }
        CliCommand::Daemon {
            state,
            monitor_routes,
            failback_delay,
            primary_stable,
            #[cfg(feature = "health-lab")]
            monitor_lab,
        } => {
            let guard =
                (failback_delay.is_some() || primary_stable.is_some()).then_some(model::Timers {
                    failback_delay: failback_delay.unwrap_or_default(),
                    primary_stable: primary_stable.unwrap_or_default(),
                });
            #[cfg(feature = "health-lab")]
            if monitor_lab {
                return service::daemon(socket, state, false, monitor::Mode::Lab, guard);
            }
            let mode = if monitor_routes {
                monitor::Mode::Routes
            } else {
                monitor::Mode::Off
            };
            service::daemon(socket, state, false, mode, guard)
        }
        CliCommand::Lookup { domain } => {
            use std::{
                collections::BTreeSet,
                net::{IpAddr, ToSocketAddrs},
            };
            ensure!(
                model::domain(&domain),
                tr!("Неверное имя DNS", "Invalid DNS name")
            );
            let fqdn = format!("{domain}.");
            let ips: BTreeSet<_> = (fqdn.as_str(), 0)
                .to_socket_addrs()?
                .map(|addr| match addr.ip() {
                    IpAddr::V6(v6) => v6
                        .to_ipv4_mapped()
                        .map(IpAddr::V4)
                        .unwrap_or(IpAddr::V6(v6)),
                    ip => ip,
                })
                .collect();
            println!("{}", serde_json::to_string(&ips)?);
            Ok(())
        }
    }
}
