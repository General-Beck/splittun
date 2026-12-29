//! Tray application: starts programs, switches rules and hosts the local Web UI.
use crate::{
    desktop::{self, Item},
    icons, login,
    model::*,
    service, user_command, web,
};
use anyhow::{Context, Result, bail, ensure};
use ksni::{
    Icon, MenuItem, ToolTip, TrayMethods,
    menu::{CheckmarkItem, StandardItem, SubMenu},
};
use std::{
    env, fs,
    io::{Read, Write},
    os::unix::{
        fs::FileTypeExt,
        net::{UnixListener, UnixStream},
    },
    path::{Path, PathBuf},
    process::Stdio,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};
use tokio::sync::Notify;

const REFRESH: Duration = Duration::from_secs(10);

fn runtime_dir() -> PathBuf {
    env::var_os("XDG_RUNTIME_DIR")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .unwrap_or_else(|| format!("/run/user/{}", unsafe { libc::geteuid() }).into())
}

fn autostart_file() -> Result<PathBuf> {
    Ok(login::config_dir()?.join("autostart/splittun-tray.desktop"))
}

pub fn autostart_enabled() -> bool {
    autostart_file().is_ok_and(|f| {
        fs::read_to_string(f).is_ok_and(|s| {
            !s.lines()
                .any(|l| matches!(l.trim(), "Hidden=true" | "X-GNOME-Autostart-enabled=false"))
                && s.lines()
                    .any(|l| l.starts_with("Exec=") && l.contains("tray --background"))
        })
    })
}

pub fn set_autostart(on: bool) -> Result<()> {
    let file = autostart_file()?;
    if !on {
        return match fs::remove_file(&file) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e.into()),
            _ => Ok(()),
        };
    }
    let exe = env::current_exe()?;
    let exe = exe.to_str().context(tr!(
        "Нет пути к исполняемому файлу",
        "Executable path unavailable"
    ))?;
    ensure!(
        !exe.contains(['"', '\\', '$', '`', '%', '\n']),
        tfmt!(
            "Неподдерживаемый путь к программе: {exe}",
            "Unsupported executable path: {exe}"
        )
    );
    fs::create_dir_all(file.parent().context(tr!(
        "Нет каталога автозапуска",
        "Startup directory not found"
    ))?)?;
    fs::write(
        &file,
        format!(
            "[Desktop Entry]\nType=Application\nName=SplitTun\n\
             Comment=Split routing for applications\n\
             Comment[ru]=Раздельная маршрутизация приложений\n\
             Exec=\"{exe}\" tray --background --login\nIcon=splittun\nTerminal=false\n\
             X-GNOME-Autostart-enabled=true\n"
        ),
    )
    .with_context(|| {
        tfmt!(
            "Не удалось записать {}",
            "Could not write {}",
            file.display()
        )
    })
}

fn notify(text: &str) {
    eprintln!("{text}");
    let mut command = user_command("/usr/bin/notify-send");
    command.args(["--app-name=SplitTun", "--icon=splittun", "--", "SplitTun"]);
    let _ = command.arg(text).status();
}

/// A single underscore marks a keyboard shortcut in the menu protocol.
fn label(text: impl AsRef<str>) -> String {
    text.as_ref().replace('_', "__")
}

#[derive(Clone, Debug, Default, PartialEq)]
struct Model {
    error: Option<String>,
    demo: bool,
    active: bool,
    has_rules: bool,
    pending: bool,
    groups: Vec<Group>,
    items: Vec<Item>,
    icons: std::collections::BTreeMap<String, Vec<u8>>,
    autostart: bool,
}

impl Model {
    fn read(socket: &Path) -> Self {
        let autostart = autostart_enabled();
        match service::status(socket) {
            Ok(status) => {
                let state = &status.state;
                let items = desktop::list(&status);
                Self {
                    error: None,
                    demo: status.mode == "demo",
                    active: status.installed && state.active.is_some(),
                    has_rules: state.draft.rules.iter().any(|r| r.enabled),
                    pending: state
                        .active
                        .as_ref()
                        .is_some_and(|a| !a.same_traffic(&state.draft)),
                    groups: state.draft.groups.clone(),
                    icons: icons::load(&items),
                    items,
                    autostart,
                }
            }
            Err(e) => Self {
                error: Some(format!("{e:#}")),
                autostart,
                ..Self::default()
            },
        }
    }
    fn headline(&self) -> String {
        match (&self.error, self.active, self.pending) {
            (Some(_), ..) => tr!("Нет связи со службой", "Cannot reach the service").into(),
            (None, false, _) => tr!("Правила выключены", "Rules are off").into(),
            (None, true, true) => tr!(
                "Правила действуют, есть неприменённые изменения",
                "Rules are active with unapplied changes"
            )
            .into(),
            (None, true, false) => tr!("Правила действуют", "Rules are active").into(),
        }
    }
}

struct Shared {
    login_started: AtomicBool,
    socket: PathBuf,
    opener: web::Opener,
    refresh: Notify,
}

impl Shared {
    fn on_login(self: &Arc<Self>) {
        if !self.login_started.swap(true, Ordering::AcqRel) {
            self.act(|s| login::run(&s.socket));
        }
    }
    /// Menu handlers must return at once, so every action gets its own thread.
    fn act(
        self: &Arc<Self>,
        action: impl FnOnce(&Self) -> Result<Option<String>> + Send + 'static,
    ) {
        let shared = self.clone();
        std::thread::spawn(move || {
            let result = action(&shared);
            shared.refresh.notify_one();
            match result {
                Ok(None) => {}
                Ok(Some(text)) => notify(&text),
                Err(e) => notify(&format!("{e:#}")),
            }
        });
    }
    fn open(&self) -> Result<()> {
        self.open_view(false)
    }
    fn open_view(&self, about: bool) -> Result<()> {
        let mut url = self.opener.url()?;
        if about {
            url.push_str("&view=about");
        }
        let mut child = user_command("/usr/bin/xdg-open")
            .arg(url)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .context(tr!(
                "Не удалось открыть браузер",
                "Could not open the browser"
            ))?;
        std::thread::spawn(move || child.wait());
        Ok(())
    }
}

fn started(name: &str, waiting: bool) -> Option<String> {
    waiting.then(|| {
        tfmt!(
            "{name} открыт без SplitTun. Закройте его: он сам откроется через SplitTun.",
            "{name} is open outside SplitTun. Close it to reopen it automatically through SplitTun."
        )
    })
}

struct App {
    model: Model,
    shared: Arc<Shared>,
}

impl App {
    fn button(
        text: impl AsRef<str>,
        enabled: bool,
        activate: impl Fn(&mut Self) + Send + 'static,
    ) -> MenuItem<Self> {
        StandardItem {
            label: label(text),
            enabled,
            activate: Box::new(activate),
            ..Default::default()
        }
        .into()
    }
    fn caption(text: impl AsRef<str>) -> MenuItem<Self> {
        Self::button(text, false, |_| {})
    }
    fn submenu(text: impl AsRef<str>, submenu: Vec<MenuItem<Self>>) -> MenuItem<Self> {
        SubMenu {
            label: label(text),
            enabled: !submenu.is_empty(),
            submenu,
            ..Default::default()
        }
        .into()
    }
    fn picture(&self, item: &Item) -> (String, Vec<u8>) {
        if let Some(png) = self.model.icons.get(&item.id) {
            return (String::new(), png.clone());
        }
        let name = if !item.icon.is_empty() && !item.icon.contains('/') {
            &item.icon
        } else {
            "application-x-executable"
        };
        (name.into(), vec![])
    }
    fn app_button(
        &self,
        item: &Item,
        text: &str,
        enabled: bool,
        action: impl Fn(&mut Self) + Send + 'static,
    ) -> MenuItem<Self> {
        let (icon_name, icon_data) = self.picture(item);
        StandardItem {
            label: label(text),
            icon_name,
            icon_data,
            enabled,
            activate: Box::new(action),
            ..Default::default()
        }
        .into()
    }
    fn startup_menu(&self) -> MenuItem<Self> {
        let m = &self.model;
        let mut menu = vec![Self::caption(if m.autostart {
            tr!("При входе в систему", "At login")
        } else {
            tr!(
                "Сначала включите автозапуск SplitTun",
                "Enable SplitTun at login first"
            )
        })];
        let mut count = 0;
        for item in m
            .items
            .iter()
            .filter(|i| i.autostart || i.draft_interface.is_some())
        {
            let (icon_name, icon_data) = self.picture(item);
            let id = item.id.clone();
            let enabled = !item.autostart;
            if item.autostart {
                count += 1;
            }
            menu.push(
                CheckmarkItem {
                    label: label(&item.name),
                    icon_name,
                    icon_data,
                    checked: item.autostart,
                    enabled: !m.demo && (item.autostart || item.unavailable.is_none()),
                    activate: Box::new(move |this: &mut Self| {
                        let id = id.clone();
                        this.shared.act(move |s| {
                            login::set(&s.socket, &[id], enabled)?;
                            Ok(None)
                        });
                    }),
                    ..Default::default()
                }
                .into(),
            );
        }
        if menu.len() == 1 {
            menu.push(Self::caption(tr!(
                "Назначьте приложениям группу или интерфейс",
                "Assign apps to a group or interface"
            )));
        }
        Self::submenu(
            tfmt!("Автозапуск приложений ({count})", "Apps at login ({count})"),
            menu,
        )
    }
    fn launcher(&self, item: &Item) -> MenuItem<Self> {
        let applied = item.active_interface.is_some()
            && item.active_interface == item.draft_interface
            && item.active_direct == item.draft_direct;
        let note = if item.unavailable.is_some() {
            tr!(" · запуск недоступен", " · launch unavailable")
        } else if !applied {
            tr!(" · не применено", " · not applied")
        } else if item.outside {
            tr!(" · открыто без SplitTun", " · open outside SplitTun")
        } else if item.running {
            tr!(" · работает", " · running")
        } else {
            ""
        };
        let ready = self.model.active && applied && item.unavailable.is_none();
        let (id, name) = (item.id.clone(), item.name.clone());
        self.app_button(item, &format!("{name}{note}"), ready, move |this| {
            let (id, name) = (id.clone(), name.clone());
            this.shared.act(move |s| {
                let waiting = desktop::launch_when_closed(&s.socket, &id, notify)?;
                Ok(started(&name, waiting))
            });
        })
    }
    fn group(&self, group: &Group) -> MenuItem<Self> {
        let members: Vec<_> = self
            .model
            .items
            .iter()
            .filter(|i| i.draft_group.as_ref() == Some(&group.name))
            .collect();
        let mut menu = vec![Self::caption(describe(group))];
        menu.extend(members.iter().map(|i| self.launcher(i)));
        if members.len() > 1 {
            let name = group.name.clone();
            menu.push(Self::button(
                tr!("Запустить все", "Launch all"),
                self.model.active && !self.model.pending,
                move |this| {
                    let name = name.clone();
                    this.shared.act(move |s| {
                        let done = desktop::launch_group(&s.socket, &name, notify)?;
                        Ok(summary(&done))
                    });
                },
            ));
        }
        menu.push(MenuItem::Separator);
        let others = self
            .model
            .items
            .iter()
            .filter(|i| i.unavailable.is_none() && i.draft_group.as_ref() != Some(&group.name));
        let allowed =
            !self.model.demo && !self.model.pending && (self.model.active || !self.model.has_rules);
        let add = others
            .map(|item| {
                let (id, name) = (item.id.clone(), item.name.clone());
                let target = group.name.clone();
                self.app_button(item, &item.name, allowed, move |this| {
                    let (id, name, target) = (id.clone(), name.clone(), target.clone());
                    this.shared.act(move |s| {
                        desktop::add_to_group(&s.socket, &id, &target)?;
                        let waiting = desktop::launch_when_closed(&s.socket, &id, notify)?;
                        Ok(started(&name, waiting))
                    });
                })
            })
            .collect();
        menu.push(Self::submenu(
            tr!("Добавить и запустить", "Add and launch"),
            add,
        ));
        let title = match members.len() {
            0 => group.name.clone(),
            n => format!("{} ({n})", group.name),
        };
        Self::submenu(title, menu)
    }
}

fn describe(group: &Group) -> String {
    if group.direct.is_empty() {
        return tfmt!("Через {}", "Via {}", network_name(&group.interface));
    }
    let networks: Vec<_> = group
        .direct
        .iter()
        .map(|d| d.label().split(" · ").next().unwrap_or_default().to_owned())
        .collect();
    tfmt!(
        "Через {}, напрямую: {}",
        "Via {}, direct: {}",
        network_name(&group.interface),
        networks.join(", ")
    )
}

fn summary(done: &desktop::Started) -> Option<String> {
    let mut text = Vec::new();
    if !done.waiting.is_empty() {
        text.push(tfmt!(
            "Закройте: {}. Они сами откроются через SplitTun.",
            "Close these apps to reopen them automatically through SplitTun: {}.",
            done.waiting.join(", ")
        ));
    }
    text.extend(done.failed.iter().cloned());
    if text.is_empty() && done.launched.is_empty() {
        text.push(
            tr!(
                "Все приложения группы уже работают.",
                "All apps in the group are already running."
            )
            .into(),
        );
    }
    (!text.is_empty()).then(|| text.join("\n"))
}

impl ksni::Tray for App {
    const MENU_ON_ACTIVATE: bool = true;

    fn id(&self) -> String {
        "splittun".into()
    }
    fn title(&self) -> String {
        "SplitTun".into()
    }
    fn icon_pixmap(&self) -> Vec<Icon> {
        let color = match (&self.model.error, self.model.active) {
            (Some(_), _) => [255, 190, 90],
            (None, true) => [162, 232, 204],
            (None, false) => [150, 158, 168],
        };
        [22, 32, 48, 64].map(|size| icon(size, color)).into()
    }
    fn tool_tip(&self) -> ToolTip {
        ToolTip {
            title: "SplitTun".into(),
            description: self.model.headline(),
            ..Default::default()
        }
    }
    fn menu_about_to_show(&mut self) {
        self.shared.refresh.notify_one();
    }
    fn menu(&self) -> Vec<MenuItem<Self>> {
        let m = &self.model;
        let open = |text: &str| {
            Self::button(text, true, |this| {
                this.shared.act(|s| s.open().map(|()| None))
            })
        };
        let mut menu = Vec::new();
        if let Some(error) = &m.error {
            let error = error.clone();
            menu.push(Self::button(
                tfmt!("{}: подробности", "{}: details", m.headline()),
                true,
                move |this| {
                    let text = tfmt!(
                        "{error}. Если вас недавно добавили в группу splittun, выйдите из сеанса и войдите снова.", "{error}. If you recently joined the splittun group, log out and back in."
                    );
                    this.shared.act(|_| Ok(Some(text)));
                },
            ));
        } else {
            menu.push(
                CheckmarkItem {
                    label: label(m.headline()),
                    checked: m.active,
                    enabled: m.active || m.has_rules,
                    activate: Box::new(|this: &mut Self| {
                        let on = !this.model.active;
                        this.shared.act(move |s| switch(&s.socket, on));
                    }),
                    ..Default::default()
                }
                .into(),
            );
            if m.pending {
                menu.push(Self::button(
                    tr!("Применить изменения", "Apply changes"),
                    true,
                    |this| {
                        this.shared.act(|s| switch(&s.socket, true));
                    },
                ));
            }
            menu.push(MenuItem::Separator);
            menu.extend(m.groups.iter().map(|g| self.group(g)));
            if m.groups.is_empty() {
                menu.push(open(tr!(
                    "Создать первую группу…",
                    "Create your first group…"
                )));
            }
            let single: Vec<_> = m
                .items
                .iter()
                .filter(|i| i.draft_interface.is_some() && i.draft_group.is_none())
                .map(|i| self.launcher(i))
                .collect();
            if !single.is_empty() {
                menu.push(Self::submenu(
                    tfmt!("Без группы ({})", "Ungrouped ({})", single.len()),
                    single,
                ));
            }
        }
        menu.push(MenuItem::Separator);
        menu.push(open(tr!("Открыть SplitTun", "Open SplitTun")));
        if m.error.is_none() {
            menu.push(self.startup_menu());
        }
        menu.push(
            CheckmarkItem {
                label: tr!("Запускать SplitTun при входе", "Start SplitTun at login").into(),
                checked: m.autostart,
                activate: Box::new(|this: &mut Self| {
                    let on = !this.model.autostart;
                    this.shared.act(move |_| set_autostart(on).map(|()| None));
                }),
                ..Default::default()
            }
            .into(),
        );
        menu.push(Self::button(
            tr!("О программе", "About"),
            true,
            |this| {
                this.shared.act(|s| s.open_view(true).map(|()| None));
            },
        ));
        menu.push(Self::button(tr!("Выйти", "Quit"), true, |_| {
            // The next start will reclaim the socket under its startup lock.
            std::process::exit(0);
        }));
        menu
    }
}

fn switch(socket: &Path, on: bool) -> Result<Option<String>> {
    let request = if on {
        let revision = service::status(socket)?.state.revision;
        Request::Apply { revision }
    } else {
        Request::Disable
    };
    match service::rpc(socket, request)? {
        Response::Status(_) => Ok(None),
        _ => bail!(tr!("Неверный ответ службы", "Invalid service response")),
    }
}

/// One route that splits in two, drawn with soft edges.
fn icon(size: i32, [r, g, b]: [u8; 3]) -> Icon {
    const LINES: [[f32; 4]; 5] = [
        [0.5, 0.86, 0.5, 0.62],
        [0.5, 0.62, 0.2, 0.42],
        [0.2, 0.42, 0.2, 0.2],
        [0.5, 0.62, 0.8, 0.42],
        [0.8, 0.42, 0.8, 0.2],
    ];
    const DOTS: [[f32; 2]; 3] = [[0.5, 0.86], [0.2, 0.16], [0.8, 0.16]];
    let mut data = Vec::with_capacity((size * size * 4) as usize);
    for y in 0..size {
        for x in 0..size {
            let (px, py) = (
                (x as f32 + 0.5) / size as f32,
                (y as f32 + 0.5) / size as f32,
            );
            let mut edge = f32::MAX;
            for [x1, y1, x2, y2] in LINES {
                let (dx, dy) = (x2 - x1, y2 - y1);
                let t = ((px - x1) * dx + (py - y1) * dy) / (dx * dx + dy * dy);
                let t = t.clamp(0.0, 1.0);
                edge = edge.min((px - x1 - t * dx).hypot(py - y1 - t * dy) - 0.05);
            }
            for [cx, cy] in DOTS {
                edge = edge.min((px - cx).hypot(py - cy) - 0.125);
            }
            let alpha = (0.5 - edge * size as f32).clamp(0.0, 1.0);
            data.extend([(alpha * 255.0) as u8, r, g, b]);
        }
    }
    Icon {
        width: size,
        height: size,
        data,
    }
}

/// Only one copy runs per user. A second start asks the first one to open the window.
fn single_instance(background: bool, login: bool) -> Result<Option<UnixListener>> {
    single_instance_in(&runtime_dir(), background, login)
}

fn single_instance_in(dir: &Path, background: bool, login: bool) -> Result<Option<UnixListener>> {
    let _lock = login::user_lock(&dir.join("splittun-tray.lock"))?;
    let path = dir.join("splittun-tray.sock");
    match UnixStream::connect(&path) {
        Ok(mut stream) => {
            stream.write_all(if login {
                b"L"
            } else if background {
                b"B"
            } else {
                b"O"
            })?;
            return Ok(None);
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) if e.kind() == std::io::ErrorKind::ConnectionRefused => {
            // Linux can also return ECONNREFUSED for an ordinary file.
            if !fs::symlink_metadata(&path)?.file_type().is_socket() {
                return Err(e.into());
            }
            fs::remove_file(&path)?;
        }
        Err(e) => return Err(e.into()),
    }
    let listener = UnixListener::bind(&path).with_context(|| {
        tfmt!(
            "Не удалось создать {}",
            "Could not create {}",
            path.display()
        )
    })?;
    Ok(Some(listener))
}

#[tokio::main]
pub async fn run(socket: PathBuf, background: bool, login: bool) -> Result<()> {
    ensure!(
        unsafe { libc::geteuid() } != 0,
        tr!(
            "Запустите приложение от обычного пользователя",
            "Run the app as a regular user"
        )
    );
    let Some(instance) = single_instance(background, login)? else {
        println!(
            "{}",
            tr!("SplitTun уже запущен.", "SplitTun is already running.")
        );
        return Ok(());
    };
    // Another copy of the Web UI may own the usual port.
    let server = match web::Server::bind(&socket, 9177).await {
        Ok(server) => server,
        Err(_) => web::Server::bind(&socket, 0).await?,
    };
    let shared = Arc::new(Shared {
        login_started: AtomicBool::new(false),
        socket: socket.clone(),
        opener: server.opener(),
        refresh: Notify::new(),
    });
    tokio::spawn(server.serve());
    let read = {
        let socket = socket.clone();
        move || {
            let socket = socket.clone();
            tokio::task::spawn_blocking(move || Model::read(&socket))
        }
    };
    let app = App {
        model: read().await?,
        shared: shared.clone(),
    };
    // At login the tray itself may appear later than this application.
    let handle = app.assume_sni_available(true).spawn().await.context(tr!(
        "Не удалось создать значок в трее",
        "Could not create the tray icon"
    ))?;
    let second = shared.clone();
    std::thread::spawn(move || {
        for mut stream in instance.incoming().flatten() {
            let _ = stream.set_read_timeout(Some(Duration::from_secs(1)));
            let mut command = [0];
            if stream.read_exact(&mut command).is_ok() {
                match command[0] {
                    b'L' => second.on_login(),
                    b'O' => second.act(|s| s.open().map(|()| None)),
                    _ => (),
                }
            }
        }
    });
    if login {
        shared.on_login();
    }
    if !background {
        shared.act(|s| s.open().map(|()| None));
    }
    let mut shown = None;
    while !handle.is_closed() {
        let model = read().await?;
        if shown.as_ref() != Some(&model) {
            shown = Some(model.clone());
            handle.update(move |app| app.model = model).await;
        }
        let _ = tokio::time::timeout(REFRESH, shared.refresh.notified()).await;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn concurrent_starts_reclaim_a_stale_socket_once_and_forward_commands() {
        let dir = env::temp_dir().join(format!("splittun-tray-{}", std::process::id()));
        fs::create_dir(&dir).unwrap();
        let path = dir.join("splittun-tray.sock");
        drop(UnixListener::bind(&path).unwrap());
        let barrier = std::sync::Barrier::new(8);
        let listeners = std::thread::scope(|scope| {
            let handles: Vec<_> = (0..8)
                .map(|_| {
                    scope.spawn(|| {
                        barrier.wait();
                        single_instance_in(&dir, true, false).unwrap()
                    })
                })
                .collect();
            handles
                .into_iter()
                .filter_map(|h| h.join().unwrap())
                .collect::<Vec<_>>()
        });
        assert_eq!(listeners.len(), 1);
        assert!(single_instance_in(&dir, false, false).unwrap().is_none());
        assert!(single_instance_in(&dir, true, true).unwrap().is_none());
        listeners[0].set_nonblocking(true).unwrap();
        for expected in b"BBBBBBBOL" {
            let (mut client, _) = listeners[0].accept().unwrap();
            let mut command = [0];
            client.read_exact(&mut command).unwrap();
            assert_eq!(command[0], *expected);
        }
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn tray_does_not_remove_a_non_socket_or_symlink() {
        let dir = env::temp_dir().join(format!("splittun-tray-file-{}", std::process::id()));
        fs::create_dir(&dir).unwrap();
        let path = dir.join("splittun-tray.sock");
        fs::write(&path, "keep").unwrap();
        assert!(single_instance_in(&dir, false, false).is_err());
        assert_eq!(fs::read_to_string(&path).unwrap(), "keep");
        fs::remove_file(&path).unwrap();
        std::os::unix::fs::symlink(&path, &path).unwrap();
        assert!(single_instance_in(&dir, false, false).is_err());
        assert!(path.is_symlink());
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn labels_and_icon_are_valid_for_the_tray_protocol() {
        assert_eq!(label("Amnezia_AM"), "Amnezia__AM");
        let i = icon(32, [1, 2, 3]);
        assert_eq!(i.data.len(), 32 * 32 * 4);
        let alpha = |x: usize, y: usize| i.data[(y * 32 + x) * 4];
        assert_eq!((alpha(0, 0), alpha(16, 27), alpha(6, 5)), (0, 255, 255));
        assert_eq!(alpha(16, 5), 0);
    }
}
