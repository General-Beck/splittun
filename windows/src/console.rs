use crate::{VERSION, i18n, native, policy::*, summary};
use anyhow::{Context, Result, ensure};
use std::{
    fs::OpenOptions,
    io::{self, IsTerminal, Write},
    sync::atomic::{AtomicBool, Ordering},
    time::{Duration, Instant},
};
use windows_sys::Win32::System::Console::{CTRL_BREAK_EVENT, CTRL_C_EVENT, SetConsoleCtrlHandler};

fn input(prompt: &str) -> Result<String> {
    print!("{prompt} ");
    io::stdout().flush()?;
    let mut s = String::new();
    ensure!(io::stdin().read_line(&mut s)? > 0, "EOF");
    Ok(s.trim().to_owned())
}
fn print_adapters(list: &[Adapter]) {
    println!(
        "  ID     {}     GUID                                  {}",
        tr!("Связь", "Link"),
        tr!("Интерфейс", "Interface")
    );
    for a in list {
        println!(
            "  {:<6} {:<9} {}  {}",
            a.index,
            if a.up { "UP" } else { "DOWN" },
            a.guid,
            a.name
        );
    }
}
pub fn list() -> Result<()> {
    print_adapters(&native::adapters()?);
    Ok(())
}
fn draft() -> Result<Plan> {
    let adapters = native::adapters()?;
    print_adapters(&adapters);
    let index: u32 = input(tr!("Номер активного интерфейса:", "Active interface ID:"))?.parse()?;
    let a = adapters
        .iter()
        .find(|a| a.index == index && a.up)
        .context("ID / DOWN")?;
    println!(
        "{}",
        tr!(
            "EXE: только ограничение интерфейса, без перенаправления. По одному пути в строке. Для пропуска нажмите Enter.",
            "EXE: restrict interface, not redirection. One path per line. Press Enter to skip or finish."
        )
    );
    let mut apps = vec![];
    while apps.len() < 16 {
        let s = input("EXE >")?;
        if s.is_empty() {
            break;
        }
        apps.push(s.trim_matches('"').to_owned());
    }
    let nets = input(tr!(
        "Сети ДЛЯ ВСЕХ программ, частные IPv4 /16…/32 через запятую или Enter:",
        "Networks for ALL apps: private IPv4 /16 to /32, comma-separated or Enter:"
    ))?;
    let networks = if nets.is_empty() {
        vec![]
    } else {
        nets.split(',')
            .map(|n| n.trim().parse())
            .collect::<std::result::Result<Vec<_>, _>>()?
    };
    let gateway = if networks.is_empty() {
        None
    } else {
        Some(
            input(tr!(
                "IPv4 шлюза или 0.0.0.0 для on-link:",
                "Gateway IPv4 or 0.0.0.0 for on-link:"
            ))?
            .parse()?,
        )
    };
    let p = Plan {
        schema: 1,
        services: vec![],
        https_port: None,
        adapter: a.guid.clone(),
        apps,
        networks,
        gateway,
    };
    p.validate()?;
    Ok(p)
}
fn save(p: &Plan, file: &str) -> Result<()> {
    ensure!(file.to_ascii_lowercase().ends_with(".json"), "*.json");
    let bytes = serde_json::to_vec_pretty(p)?;
    let mut f = OpenOptions::new().create_new(true).write(true).open(file)?;
    f.write_all(&bytes)?;
    f.sync_all()?;
    println!("{} {file}", tr!("Сохранено:", "Saved:"));
    Ok(())
}
pub fn new(file: &str) -> Result<()> {
    let p = draft()?;
    summary(&p);
    save(&p, file)
}

static STOP: AtomicBool = AtomicBool::new(false);
unsafe extern "system" fn on_interrupt(event: u32) -> i32 {
    if event == CTRL_C_EVENT || event == CTRL_BREAK_EVENT {
        STOP.store(true, Ordering::SeqCst);
        1
    } else {
        0
    }
}
struct Interrupt;
impl Drop for Interrupt {
    fn drop(&mut self) {
        unsafe {
            SetConsoleCtrlHandler(Some(on_interrupt), 0);
        }
    }
}

pub fn process(p: &Plan, apply: bool) -> Result<()> {
    ensure!(
        !apply || p.https_port.is_none(),
        "HTTPS: use option 7 / route FILE"
    );
    summary(p);
    let a = native::preflight(p)?;
    println!(
        "{}: {} / {} / {}",
        tr!("Проверено", "Checked"),
        a.index,
        a.name,
        a.guid
    );
    if !apply {
        println!(
            "{}",
            tr!(
                "Только просмотр. Сеть не изменена.",
                "Preview only. Network unchanged."
            )
        );
        return Ok(());
    }
    ensure!(
        io::stdin().is_terminal() && io::stdout().is_terminal(),
        "Interactive console required"
    );
    let word = format!("APPLY {}", a.index);
    if input(&tfmt!(
        "Только в тестовой VM. Для применения введите {word}, иначе Enter:",
        "Test VM only. Type {word} to apply, or press Enter to cancel:"
    ))? != word
    {
        println!("{}", tr!("Отменено.", "Cancelled."));
        return Ok(());
    }
    STOP.store(false, Ordering::SeqCst);
    ensure!(
        unsafe { SetConsoleCtrlHandler(Some(on_interrupt), 1) } != 0,
        "SetConsoleCtrlHandler"
    );
    let _interrupt = Interrupt;
    let mut session = native::Session::start(p, &a)?;
    println!(
        "{}",
        tr!(
            "Сеанс активен. Для остановки закройте выбранные программы и нажмите Ctrl+C.",
            "Session active. Close selected applications and press Ctrl+C to stop."
        )
    );
    let start = Instant::now();
    let mut active_routes = !p.networks.is_empty();
    let mut last_up = true;
    let mut last_tick = Instant::now();
    while !STOP.load(Ordering::SeqCst) {
        if last_tick.elapsed() >= Duration::from_secs(3) {
            last_tick = Instant::now();
            let up = native::adapters().is_ok_and(|adapters| adapters.contains(&a));
            if up != last_up {
                println!(
                    "{}",
                    if up {
                        tr!("Интерфейс снова активен.", "Interface is up again.")
                    } else {
                        tr!(
                            "Интерфейс не подтверждён. Автопереключения нет.",
                            "Interface not confirmed. No automatic switch."
                        )
                    }
                );
                last_up = up;
            }
        }
        if active_routes && start.elapsed() >= Duration::from_secs(TTL as u64) {
            active_routes = false;
            if let Err(e) = session.clear() {
                eprintln!("Cleanup: {e}");
            }
            if p.apps.is_empty() {
                break;
            }
            println!(
                "{}",
                tr!(
                    "Срок маршрутов истёк. Фильтры EXE остаются до Ctrl+C.",
                    "Route lease ended. EXE filters remain until Ctrl+C."
                )
            );
        }
        std::thread::sleep(Duration::from_millis(150));
    }
    session.clear()?;
    drop(session);
    println!("{}", tr!("Сеанс завершён.", "Session ended."));
    Ok(())
}

fn choice(s: &str) -> Result<()> {
    match s {
        "1" => list(),
        "2" => {
            let p = draft()?;
            summary(&p);
            let name = input(tr!(
                "Новый файл .json (Enter: отмена):",
                "New .json file (Enter: cancel):"
            ))?;
            if name.is_empty() {
                Ok(())
            } else {
                save(&p, &name)
            }
        }
        "3" | "4" => {
            let f = input("JSON >")?;
            process(&read_plan(f.trim_matches('"').as_ref())?, s == "4")
        }
        "5" => crate::run(&["demo".to_owned()]),
        "6" => crate::web::serve(),
        "8" => {
            let file = input("JSON >")?;
            let ip = input("IPv4 >")?;
            crate::native::diagnose(&read_plan(file.trim_matches('"').as_ref())?, ip.parse()?)
        }
        "7" => {
            let file = input("JSON >")?;
            crate::routing::start(read_plan(file.trim_matches('"').as_ref())?)
        }
        _ => Ok(()),
    }
}
pub fn menu() -> Result<()> {
    let mut en = i18n::english();
    loop {
        let s = i18n::with_language(en, || {
            println!("\n  SplitTun   /   Windows 11 x64   /   {VERSION}\n");
            println!(
                "{}",
                tr!(
                    "  1   Сетевые адаптеры\n  2   Создать профиль\n  3   Проверить и просмотреть профиль\n  4   Начать временный сеанс (администратор)\n  5   Пример без сети\n  6   Web-интерфейс (локальный)\n  7   Маршрут HTTPS для приложений и служб\n  8   Проверить маршрут IPv4 без отправки пакетов\n  L   English\n  0   Выход",
                    "  1   Network adapters\n  2   Create profile\n  3   Check and preview profile\n  4   Start temporary session (administrator)\n  5   Offline example\n  6   Local Web interface\n  7   HTTPS route for apps and services\n  8   Inspect IPv4 route without sending packets\n  L   Русский\n  0   Exit"
                )
            );
            input("\n  >")
        })?;
        match s.as_str() {
            "0" => return Ok(()),
            "l" | "L" => en = !en,
            _ => {
                if let Err(e) = i18n::with_language(en, || choice(&s)) {
                    eprintln!("SplitTun: {e:#}");
                }
            }
        }
    }
}
