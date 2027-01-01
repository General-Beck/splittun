#![cfg_attr(not(windows), allow(dead_code))]
#[macro_use]
#[path = "../../src/i18n.rs"]
mod i18n;
#[cfg(windows)]
mod catalog;
#[cfg(windows)]
mod console;
#[cfg(windows)]
#[path = "../../shared/https_route.rs"]
mod https_route;
#[cfg(windows)]
mod native;
mod policy;
#[cfg(windows)]
mod routing;
#[cfg(windows)]
mod tray;
mod web;
#[cfg(feature = "wfp-lab")]
mod wfp_lab;
use anyhow::{Result, bail, ensure};
use policy::*;
const VERSION: &str = env!("CARGO_PKG_VERSION");

fn summary(p: &Plan) {
    println!("\nSplitTun {VERSION}  |  {}", p.adapter);
    if let Some(port) = p.https_port {
        println!(
            "{}",
            tfmt!(
                "Маршрут HTTPS через http://127.0.0.1:{port}. Только клиенты с явной настройкой прокси. Без WFP и системных маршрутов.",
                "HTTPS via http://127.0.0.1:{port}. Opted-in clients only. No WFP or system routes."
            )
        );
        for path in &p.apps {
            println!("  EXE: {path}");
        }
        for svc in &p.services {
            println!("  {}: {}", svc.name, svc.path);
        }
        return;
    }
    if !p.apps.is_empty() {
        println!(
            "{}",
            tr!(
                "WFP: блокировать новые подключения EXE через другие интерфейсы (IPv4 и IPv6). Это НЕ перенаправление.",
                "WFP: block new EXE connections via other interfaces (IPv4 and IPv6). This is NOT redirection."
            )
        );
        for app in &p.apps {
            println!("  {app}");
        }
        println!(
            "{}",
            tr!(
                "Действует для всех пользователей до завершения сеанса. Закройте приложения до запуска и до снятия фильтра.",
                "Applies to every user until session ends. Close applications before starting and before removing the guard."
            )
        );
    }
    if let Some(g) = p.gateway {
        println!(
            "{}",
            tfmt!(
                "Маршруты IPv4 для ВСЕХ программ, до {TTL} с, метрика {METRIC}:",
                "IPv4 routes for ALL applications, up to {TTL}s, metric {METRIC}:"
            )
        );
        for n in &p.networks {
            println!("  {n} -> {g}");
        }
        println!(
            "{}",
            tr!(
                "После удаления маршрута снова действуют системные пути. Не выбирайте сети управления или VPN-сервера.",
                "System paths resume after removal. Exclude management networks and VPN servers."
            )
        );
    }
    println!(
        "{}",
        tr!(
            "Без изменения DNS, маршрута по умолчанию и автозапуска.",
            "DNS, default route and startup settings are not edited."
        )
    );
}

fn help() {
    println!("SplitTun {VERSION} | Windows 11 x64 | {}", i18n::language());
    println!("splittun-win.exe [--lang ru|en] <command>");
    for (name, hint) in [
        #[cfg(feature = "wfp-lab")]
        (
            "lab-check FILE",
            tr!(
                "Проверка тестового профиля без WFP",
                "Offline lab profile validation"
            ),
        ),
        #[cfg(feature = "wfp-lab")]
        (
            "lab-preview FILE",
            tr!(
                "Проверка адреса стенда без изменений",
                "Read-only lab adapter preflight"
            ),
        ),
        #[cfg(feature = "wfp-lab")]
        (
            "lab-bind FILE",
            tr!(
                "Только изолированная VM: временные фильтры",
                "Isolated VM only: temporary filters"
            ),
        ),
        (
            "diagnose FILE IPv4",
            tr!(
                "Проверить выбор маршрута без сетевых проб",
                "Read-only route comparison without probes"
            ),
        ),
        (
            "services",
            tr!("Службы с отдельным процессом", "Own-process services"),
        ),
        (
            "route FILE",
            tr!(
                "Сеанс маршрутизации HTTPS по профилю",
                "Opt-in HTTPS routing session"
            ),
        ),
        (
            "web",
            tr!(
                "Открыть локальный Web-редактор профиля",
                "Open local Web profile editor"
            ),
        ),
        (
            "tui",
            tr!(
                "Интерактивное меню (по умолчанию)",
                "Interactive menu (default)"
            ),
        ),
        (
            "tray",
            tr!("Значок в области уведомлений", "Notification area icon"),
        ),
        (
            "list [--json]",
            tr!("Адаптеры и GUID", "Adapters and GUIDs"),
        ),
        (
            "new FILE",
            tr!(
                "Создать профиль, не применять",
                "Create a profile without applying it"
            ),
        ),
        (
            "check FILE",
            tr!(
                "Проверить только формат профиля",
                "Validate profile offline"
            ),
        ),
        (
            "preview FILE",
            tr!(
                "Проверить по текущей сети, без изменений",
                "Check live network without changes"
            ),
        ),
        (
            "session FILE",
            tr!(
                "Сеанс с подтверждением, от администратора",
                "Confirmed session, run as administrator"
            ),
        ),
        (
            "demo",
            tr!(
                "Пример без доступа к сети",
                "Offline sample, no network access"
            ),
        ),
    ] {
        println!("  {name:<20} {hint}");
    }
}

fn run(args: &[String]) -> Result<()> {
    match args {
        #[cfg(feature = "wfp-lab")]
        [s, file] if s == "lab-check" => {
            wfp_lab::validate(&read_plan(file.as_ref())?)?;
            println!("LAB FORMAT OK: TCP + UDP, test client only, no network changes");
        }
        #[cfg(all(windows, feature = "wfp-lab"))]
        [s, file] if s == "lab-preview" || s == "lab-bind" => {
            native::bind_lab::run(&read_plan(file.as_ref())?, s == "lab-bind")?
        }
        [s] if matches!(s.as_str(), "--help" | "help" | "-h") => help(),
        [s] if matches!(s.as_str(), "--version" | "-V") => {
            println!("SplitTun {VERSION} (Windows 11 x64)")
        }
        [s] if s == "demo" => {
            let p: Plan = serde_json::from_str(include_str!("../example.json"))?;
            p.validate()?;
            println!(
                "{}",
                tr!("ДЕМО. Пример не применяется.", "DEMO. Not applied.")
            );
            summary(&p);
        }
        [s, file] if s == "check" => {
            let p = read_plan(file.as_ref())?;
            summary(&p);
            println!(
                "{}",
                tr!(
                    "Формат корректен. Система не проверялась, сеть не изменена.",
                    "Valid format. System not checked. No network changes."
                )
            );
        }
        #[cfg(windows)]
        [s, file, ip] if s == "diagnose" => {
            native::diagnose(&read_plan(file.as_ref())?, ip.parse()?)?
        }
        #[cfg(windows)]
        [] => console::menu()?,
        #[cfg(windows)]
        [s] if s == "services" => {
            println!("{}", serde_json::to_string_pretty(&routing::services()?)?)
        }
        #[cfg(windows)]
        [s, file] if s == "route" => routing::start(read_plan(file.as_ref())?)?,
        #[cfg(windows)]
        [s] if s == "web" => web::serve()?,
        #[cfg(windows)]
        [s] if s == "tui" => console::menu()?,
        #[cfg(windows)]
        [s] if s == "tray" => tray::run()?,
        #[cfg(windows)]
        [s] if s == "list" => console::list()?,
        #[cfg(windows)]
        [s, f] if s == "list" && f == "--json" => {
            println!("{}", serde_json::to_string_pretty(&native::adapters()?)?)
        }
        #[cfg(windows)]
        [s, file] if s == "new" => console::new(file)?,
        #[cfg(windows)]
        [s, file] if s == "preview" || s == "session" => {
            console::process(&read_plan(file.as_ref())?, s == "session")?
        }
        _ => bail!(
            "{}",
            tr!(
                "Неизвестная команда или неподдерживаемая ОС. См. --help",
                "Unknown command or unsupported OS. See --help"
            )
        ),
    }
    Ok(())
}
fn entry() -> Result<()> {
    let mut args: Vec<_> = std::env::args().skip(1).collect();
    let mut english = false;
    if args.first().is_some_and(|a| a == "--lang") {
        ensure!(
            args.len() > 1 && matches!(args[1].as_str(), "ru" | "en"),
            "--lang ru|en"
        );
        english = args[1] == "en";
        args.drain(..2);
    }
    i18n::select_cli_language();
    i18n::with_language(english, || run(&args))
}
fn main() -> std::process::ExitCode {
    match entry() {
        Ok(()) => std::process::ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("SplitTun: {e:#}");
            std::process::ExitCode::FAILURE
        }
    }
}
