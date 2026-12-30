use crate::{
    engine::{self, Diagnostic, DnsCache, Kernel, Plan, Snapshot},
    i18n,
    model::*,
    monitor::{Mode, Monitor},
};
use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeSet, VecDeque},
    fs::{self, File, OpenOptions},
    io::{BufRead, BufReader, Read, Write},
    os::{
        fd::FromRawFd,
        unix::{
            fs::{FileTypeExt, OpenOptionsExt, PermissionsExt},
            net::{UnixListener, UnixStream},
        },
    },
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        atomic::{AtomicUsize, Ordering},
    },
    time::{Duration, Instant},
};

const TIMEOUT: Duration = Duration::from_secs(30);
const MAX_FILE: u64 = 1024 * 1024;
// A compact Status contains a subset of Disk plus a small fixed envelope.
// Leave a further MiB for network metadata; it is never needed to acknowledge a write.
const MAX_RESPONSE: u64 = 2 * MAX_FILE;
const CLIENTS: usize = 16;

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
struct Disk {
    #[serde(flatten)]
    state: StateFile,
    #[serde(default)]
    dns: DnsCache,
    #[serde(default)]
    last_networks: engine::NetworkCache,
    // Preferences are not part of either routing config or the launch guard.
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    paused_groups: BTreeSet<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    failback_timers: Option<Timers>,
}

fn read_json<T: serde::de::DeserializeOwned>(stream: &UnixStream, limit: u64) -> Result<T> {
    let mut buffer = Vec::new();
    BufReader::new(stream)
        .take(limit + 1)
        .read_until(b'\n', &mut buffer)?;
    ensure!(
        buffer.len() as u64 <= limit && buffer.ends_with(b"\n"),
        tr!(
            "Превышен размер сообщения или неполное сообщение",
            "Message is too large or incomplete"
        )
    );
    Ok(serde_json::from_slice(&buffer)?)
}

fn encode(item: &impl Serialize, limit: u64) -> Result<Vec<u8>> {
    let mut payload = serde_json::to_vec(item)?;
    ensure!(
        (payload.len() as u64) < limit,
        tr!("Сообщение слишком велико", "Message is too large")
    );
    payload.push(b'\n');
    Ok(payload)
}

fn reply_bytes(mut reply: Response) -> Result<Vec<u8>> {
    if let Ok(payload) = encode(&reply, MAX_RESPONSE) {
        return Ok(payload);
    }
    if let Response::Status(status) = &mut reply {
        status.interfaces.clear();
        status.networks.clear();
        status.warnings = vec![
            tr!("Слишком много сетевых данных или предупреждений. Показано только сохранённое состояние и признак установки.", "Too much network data or too many warnings. Only saved state and installation status are shown.").into(),
        ];
    } else {
        reply = Response::Error(
            tr!(
                "Слишком большой или недоступный ответ",
                "Response is too large or unavailable"
            )
            .into(),
        );
    }
    encode(&reply, MAX_RESPONSE)
}

// Strip only the optional locale before deserializing the original request.
// Flattening avoids a Value round trip that would silently collapse duplicate keys.
#[derive(Serialize, Deserialize)]
struct Envelope {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    locale: Option<String>,
    #[serde(flatten)]
    request: Request,
}

fn exchange<T: serde::de::DeserializeOwned>(
    path: &Path,
    req: Request,
    timeout: Duration,
) -> Result<T> {
    let mut stream = UnixStream::connect(path).with_context(|| {
        tfmt!(
            "Нет доступа к {} (проверьте сервис и членство в группе splittun)",
            "Cannot access {} (check the service and your membership in the splittun group)",
            path.display()
        )
    })?;
    stream.set_read_timeout(Some(timeout))?;
    stream.set_write_timeout(Some(timeout))?;
    let envelope = Envelope {
        locale: Some(i18n::language().to_owned()),
        request: req,
    };
    stream.write_all(&encode(&envelope, MAX_REQUEST)?)?;
    read_json(&stream, MAX_RESPONSE)
}

pub fn rpc(path: &Path, req: Request) -> Result<Response> {
    rpc_timeout(path, req, TIMEOUT)
}

pub(crate) fn tui_health(path: &Path, request: Request) -> Result<Response> {
    rpc_timeout(path, request, Duration::from_secs(3))
}

fn rpc_timeout(path: &Path, req: Request, timeout: Duration) -> Result<Response> {
    match exchange(path, req, timeout)? {
        Response::Error(e)
            if e.starts_with("unknown variant `failback_settings`")
                || e.starts_with("unknown variant `set_failback`") =>
        {
            bail!(tr!(
                "Таймеры недоступны. Обновите и перезапустите службу SplitTun.",
                "Timers unavailable. Update and restart the SplitTun service."
            ))
        }
        Response::Error(e)
            if ["health", "health_events", "set_group_monitor"]
                .iter()
                .any(|op| e.starts_with(&format!("unknown variant `{op}`"))) =>
        {
            bail!(tr!(
                "Наблюдения недоступны. Обновите и перезапустите службу SplitTun.",
                "Health observations unavailable. Update and restart the SplitTun service."
            ))
        }
        Response::Error(e) if e.starts_with("unknown variant `events`") => bail!(tr!(
            "Журнал недоступен. Обновите и перезапустите службу SplitTun.",
            "Exit history unavailable. Update and restart the SplitTun service."
        )),
        // A strict older daemon may not understand locale. Never replay a write.
        Response::Error(e) if e.starts_with("unknown field `locale`") => bail!(tr!(
            "Служба не поддерживает выбор языка. Обновите и перезапустите службу SplitTun.",
            "The daemon does not support language selection. Update and restart the SplitTun service."
        )),
        Response::Error(e) => bail!("{e}"),
        result => Ok(result),
    }
}

pub fn events(
    path: &Path,
    limit: usize,
    group: Option<String>,
    before: Option<u64>,
) -> Result<Vec<ExitEvent>> {
    match rpc(
        path,
        Request::Events {
            limit,
            group,
            before,
        },
    )? {
        Response::Events(items) => Ok(items),
        _ => bail!(tr!("Неверный ответ службы", "Unexpected service response")),
    }
}

// The package guard must distinguish a positive acknowledgement from the
// serde default used for backwards-compatible reads of pre-0.8.1 state.
pub fn check_disabled(socket: &Path, state: Option<&Path>) -> Result<()> {
    use serde_json::Value;
    let status = if let Some(path) = state {
        let Some(disk) = load::<Value>(path)? else {
            return Ok(()); // Fresh install, no daemon has saved a policy.
        };
        disk
    } else {
        let mut reply: Value = exchange(socket, Request::Status, TIMEOUT)?;
        ensure!(
            reply["type"] == "status",
            tr!("Нет статуса службы", "Service status unavailable")
        );
        reply["data"].take()
    };
    ensure!(
        status.get("active") == Some(&Value::Null) && status["cleanup_pending"] == false,
        tr!(
            "Отключение правил не подтверждено",
            "Rule removal has not been confirmed"
        )
    );
    Ok(())
}

pub fn gateways(path: &Path, interface: &str) -> Result<Vec<Gateway>> {
    let interface = interface.to_owned();
    match rpc(path, Request::Gateways { interface })? {
        Response::Gateways(list) => Ok(list),
        _ => bail!(tr!("Неверный ответ службы", "Unexpected service response")),
    }
}

/// Saves the gateway to the draft; `None` returns to the system routes.
pub fn set_gateway(
    path: &Path,
    state: &Status,
    interface: &str,
    gateway: Option<std::net::Ipv4Addr>,
) -> Result<Status> {
    let mut config = state.state.draft.clone();
    match gateway {
        Some(g) => config.gateways.insert(interface.to_owned(), g),
        None => config.gateways.remove(interface),
    };
    let revision = state.state.revision;
    match rpc(path, Request::Save { revision, config })? {
        Response::Status(s) => Ok(s),
        _ => bail!(tr!("Неверный ответ службы", "Unexpected service response")),
    }
}

pub fn save(path: &Path, revision: u64, config: Config) -> Result<Status> {
    match rpc(path, Request::Save { revision, config })? {
        Response::Status(s) => Ok(s),
        _ => bail!(tr!("Неверный ответ службы", "Unexpected service response")),
    }
}

pub fn status(path: &Path) -> Result<Status> {
    match rpc(path, Request::Status)? {
        Response::Status(s) => Ok(s),
        _ => bail!(tr!("Неверный ответ службы", "Unexpected service response")),
    }
}

/// Present the installed plan, never recompute a choice from client observations.
pub fn diagnostics(socket: &Path, status: &Status) -> Vec<String> {
    let mut lines = vec![
        tr!(
            "Действующая политика · связь с узлом не проверялась",
            "Active policy · remote reachability not tested"
        )
        .into(),
    ];
    if status.state.active.is_none() {
        lines.push(tr!("Политика выключена", "Policy disabled").into());
    } else if !status.installed {
        lines.push(
            tr!(
                "Установка политики не подтверждена",
                "Policy installation unconfirmed"
            )
            .into(),
        );
    }
    for (name, exit) in &status.exits {
        lines.push(format!("{name} → {}", exit.label()));
        if let Some(wait) = status.failback.get(name) {
            lines.push(format!("  {}", wait.label()));
        }
        if let Some(reason) = status.exit_reasons.get(name) {
            lines.push(format!("  {}", reason.label()));
            match events(socket, 1, Some(name.clone()), None) {
                Ok(page) => {
                    if let Some(event) = page.first() {
                        lines.push(tfmt!(
                            "  Смена #{} · {}",
                            "  Change #{} · {}",
                            event.sequence,
                            event.timestamp
                        ));
                        lines.push(format!(
                            "  {} → {}",
                            event.previous.label(),
                            event.new.label()
                        ));
                        lines.push(format!("  {}", event.reason.label()));
                    }
                }
                Err(_) => lines.push(tr!("  Журнал недоступен", "  History unavailable").into()),
            }
        } else {
            lines.push(
                tr!(
                    "  Обновите службу для просмотра причин и журнала",
                    "  Update the daemon for reasons and history"
                )
                .into(),
            );
        }
    }
    if let Some(active) = &status.state.active {
        for &index in &status.waiting {
            if let Some(rule) = active.rules.get(index) {
                lines.push(tfmt!(
                    "{}: ожидает запуска или обновления cgroup",
                    "{}: waiting for launch or cgroup refresh",
                    rule.name
                ));
            }
        }
    }
    lines.push(
        tr!(
            "Журнал очищается при перезапуске службы.",
            "History resets on daemon restart."
        )
        .into(),
    );
    lines.push(tfmt!("Черновик #{}", "Draft #{}", status.state.revision));
    for g in &status.state.draft.groups {
        lines.push(format!(
            "  {}: {} · {}",
            g.name,
            status.state.draft.label(&g.interface),
            g.fallback.label()
        ));
    }
    lines
}

fn load<T: serde::de::DeserializeOwned>(path: &Path) -> Result<Option<T>> {
    let file = match File::open(path) {
        Ok(file) => file,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e.into()),
    };
    let mut data = vec![];
    file.take(MAX_FILE + 1).read_to_end(&mut data)?;
    ensure!(
        data.len() as u64 <= MAX_FILE,
        tr!("Файл состояния слишком велик", "State file is too large")
    );
    Ok(Some(serde_json::from_slice(&data).with_context(|| {
        tfmt!(
            "Не удалось прочитать {}",
            "Could not read {}",
            path.display()
        )
    })?))
}

fn store(path: &Path, disk: &Disk) -> Result<()> {
    // Check the actual on-disk representation, including caches, before
    // creating a temporary file or changing the kernel. Status can always
    // return the two saved configs, even without runtime metadata.
    let mut data = serde_json::to_vec_pretty(disk)?;
    ensure!(
        (data.len() as u64) < MAX_FILE,
        Diagnostic::new(|| tr!("Файл состояния слишком велик", "State file is too large"))
    );
    data.push(b'\n');
    let dir = path.parent().with_context(|| {
        Diagnostic::new(|| {
            tr!(
                "У файла состояния нет каталога",
                "State file has no parent directory"
            )
        })
    })?;
    let tmp = path.with_extension("tmp");
    if tmp.exists() {
        fs::remove_file(&tmp)?;
    }
    let mut file = OpenOptions::new()
        .create_new(true)
        .write(true)
        .mode(0o600)
        .open(&tmp)?;
    file.write_all(&data)?;
    file.sync_all()?;
    fs::rename(&tmp, path)?;
    File::open(dir)?.sync_all()?;
    Ok(())
}

#[derive(Default)]
struct History(VecDeque<ExitEvent>);

impl History {
    fn record(&mut self, previous: &Plan, next: &Plan, active: Option<&Config>) {
        for (group, new) in &next.exits {
            let Some(old) = previous.exits.get(group).filter(|e| *e != new) else {
                continue;
            };
            let reason = match new {
                Exit::Primary(dev)
                    if !matches!(old, Exit::Primary(_))
                        && active.is_some_and(|c| {
                            c.groups
                                .iter()
                                .any(|g| &g.name == group && &g.interface == dev)
                        }) =>
                {
                    ExitReason::PrimaryRestored
                }
                _ => next.reasons[group],
            };
            let now = time::OffsetDateTime::now_utc();
            let timestamp = format!(
                "{}T{:02}:{:02}:{:02}.{:03}Z",
                now.date(),
                now.hour(),
                now.minute(),
                now.second(),
                now.millisecond()
            );
            let sequence = self.0.back().map_or(1, |e| e.sequence + 1);
            if self.0.len() == 100 {
                self.0.pop_front();
            }
            self.0.push_back(ExitEvent {
                sequence,
                timestamp,
                group: group.clone(),
                previous: old.clone(),
                new: new.clone(),
                reason,
            });
        }
    }
    fn page(&self, limit: usize, group: Option<&str>, before: Option<u64>) -> Vec<ExitEvent> {
        self.0
            .iter()
            .rev()
            .filter(|e| group.is_none_or(|g| e.group == g) && before.is_none_or(|n| e.sequence < n))
            .take(limit.min(20))
            .cloned()
            .collect()
    }
}

struct Controller {
    guard: engine::failback::Guard,
    startup_timers: Option<Timers>,
    path: PathBuf,
    demo: bool,
    disk: Disk,
    current: Option<Plan>,
    monitor: Monitor,
    history: History,
    warnings: Vec<Diagnostic>,
    refresh_error: Option<Diagnostic>,
}

impl Controller {
    fn new(path: PathBuf, demo: bool) -> Result<Self> {
        let mut disk = load::<Disk>(&path)?.unwrap_or_default();
        disk.state.draft = disk.state.draft.normalized()?;
        disk.state.active = disk.state.active.map(Config::normalized).transpose()?;
        ensure!(
            !disk.state.cleanup_pending || disk.state.active.is_none(),
            tr!(
                "Одновременно заданы действующая политика и незавершённая очистка",
                "State contains both an active policy and a pending cleanup"
            )
        );
        ensure!(
            disk.paused_groups.len() <= MAX_GROUPS
                && disk.paused_groups.iter().all(|name| printable(name, 40)),
            tr!(
                "Неверные настройки наблюдения",
                "Invalid monitoring preferences"
            )
        );
        let timers = disk.failback_timers.unwrap_or_default();
        ensure!(
            timers.valid(),
            tr!("Неверные таймеры возврата", "Invalid failback timers")
        );
        let mut guard = engine::failback::Guard::default();
        guard.configure(timers);
        let mut monitor = Monitor::default();
        monitor.set_paused(&disk.paused_groups);
        Ok(Self {
            guard,
            startup_timers: None,
            path,
            demo,
            disk,
            current: None,
            monitor,
            history: History::default(),
            warnings: vec![],
            refresh_error: None,
        })
    }
    fn apply_config(&mut self, config: Config, new: bool) -> Result<()> {
        self.reconcile(config, new, false)
    }
    fn reconcile(&mut self, config: Config, new: bool, quick: bool) -> Result<()> {
        let result = self.try_reconcile(config, new, quick);
        if result.is_err() {
            self.guard.interrupt();
        }
        result
    }
    fn try_reconcile(&mut self, config: Config, new: bool, quick: bool) -> Result<()> {
        ensure!(
            !self.disk.state.cleanup_pending,
            tr!(
                "Сначала завершите отключение предыдущей политики",
                "Finish disabling the previous policy first"
            )
        );
        let snap = Snapshot::read()?;
        let mut guard = self.guard.clone();
        let holds = guard.observe(&config, &snap, Instant::now());
        if quick
            && self
                .current
                .as_ref()
                .is_some_and(|p| !p.needs_update(&config, &snap, &holds))
        {
            self.guard = guard;
            return Ok(());
        }
        let mut next = self.disk.clone();
        let plan = engine::plan(
            &config,
            &snap,
            &mut next.dns,
            &mut next.last_networks,
            true,
            &holds,
        )?;
        next.dns.retain(|name, _| {
            config
                .rules
                .iter()
                .any(|r| r.enabled && r.kind == Kind::Domain && &r.value == name)
        });
        if new {
            next.paused_groups
                .retain(|name| config.groups.iter().any(|g| &g.name == name));
        }
        next.state.active = Some(config);
        let changed = self
            .current
            .as_ref()
            .is_none_or(|current| !current.same_rules(&plan));
        let missing = !self.demo && !changed && !Kernel::intact(&plan, Some(&snap))?;
        let write =
            new || next.dns != self.disk.dns || next.last_networks != self.disk.last_networks;
        if write {
            store(&self.path, &next)?;
        }
        let cleanup =
            if !self.demo && (changed || missing) {
                match Kernel::install(&plan) {
                    Ok(w) => w,
                    Err(e) => {
                        if write {
                            store(&self.path, &self.disk).with_context(|| Diagnostic::new(|| tr!(
                            "Не удалось восстановить файл состояния после сбоя установки",
                            "Could not restore the state file after installation failed"
                        )))?;
                        }
                        return Err(e);
                    }
                }
            } else {
                None
            };
        self.warnings = plan.warnings.clone();
        self.warnings.extend(cleanup);
        self.refresh_error = None;
        self.monitor.set_paused(&next.paused_groups);
        if new {
            self.monitor.reset();
        } else if changed || missing || self.current.as_ref().is_some_and(|p| p.exits != plan.exits)
        {
            self.monitor.reset_path();
        }
        // Start the hold clock only after a successful installation. A
        // preview or failed commit must never create a fictitious backup.
        guard.commit(
            next.state.active.as_ref().unwrap(),
            &plan.exits,
            Instant::now(),
        );
        self.guard = guard;
        let previous = self.current.replace(plan);
        let old = std::mem::replace(&mut self.disk, next);
        if let (Some(previous), Some(current)) = (&previous, &self.current) {
            self.history
                .record(previous, current, old.state.active.as_ref());
        }
        Ok(())
    }
    fn disable(&mut self) -> Result<()> {
        if !self.disk.state.cleanup_pending {
            // Commit intent first: after a crash, never re-install the old policy.
            let mut next = self.disk.clone();
            next.state.active = None;
            next.state.cleanup_pending = !self.demo;
            next.dns.clear();
            store(&self.path, &next)?;
            self.disk = next;
            self.current = None;
            self.guard.clear();
            self.monitor.reset();
            self.warnings.clear();
            self.refresh_error = None;
        }
        if self.disk.state.cleanup_pending {
            ensure!(
                !self.demo,
                Diagnostic::new(|| tr!(
                    "Очистка ядра недоступна в режиме demo",
                    "Kernel cleanup is unavailable in demo mode"
                ))
            );
            // Kernel::disable can be repeated after any partial failure. Even
            // if only the final write fails, leave the in-memory marker set.
            Kernel::disable().with_context(|| {
                Diagnostic::new(|| tr!("Очистка не завершена", "Cleanup is incomplete"))
            })?;
            let mut next = self.disk.clone();
            next.state.cleanup_pending = false;
            store(&self.path, &next).with_context(|| {
                Diagnostic::new(|| {
                    tr!(
                        "Не удалось подтвердить очистку",
                        "Could not confirm cleanup"
                    )
                })
            })?;
            self.disk = next;
            self.warnings.clear();
            self.refresh_error = None;
        }
        Ok(())
    }
    fn restore(&mut self) -> Result<()> {
        if !self.demo && self.disk.state.active.is_none() {
            // Also reconcile older files without an explicit cleanup marker.
            self.disable()
        } else {
            self.refresh()
        }
    }
    fn refresh(&mut self) -> Result<()> {
        if self.disk.state.cleanup_pending {
            return self.disable();
        }
        if let Some(active) = self.disk.state.active.clone() {
            self.apply_config(active, false)?;
        }
        Ok(())
    }
    /// Rejects typos early. Unchanged gateways may belong to an interface that is now absent.
    fn check_gateways(&self, config: &Config) -> Result<()> {
        let old = &self.disk.state.draft.gateways;
        let mut changed = config
            .gateways
            .iter()
            .filter(|(dev, gateway)| old.get(*dev) != Some(*gateway))
            .peekable();
        if changed.peek().is_none() {
            return Ok(());
        }
        let interfaces = Snapshot::read()?.interfaces;
        for (dev, gateway) in changed {
            let iface = interfaces
                .iter()
                .find(|i| &i.name == dev)
                .with_context(|| {
                    tfmt!("Интерфейс {dev} не обнаружен", "Interface {dev} not found")
                })?;
            ensure!(
                iface.on_link(*gateway).is_some(),
                tfmt!(
                    "{dev}: шлюз {gateway} должен быть другим узлом из подсети интерфейса ({})",
                    "{dev}: gateway {gateway} must be a different host on the interface subnet ({})",
                    if iface.ipv4.is_empty() {
                        tr!("нет IPv4", "no IPv4 addresses").to_owned()
                    } else {
                        iface.ipv4.join(", ")
                    }
                )
            );
        }
        Ok(())
    }
    // A failed observation cannot undo an already committed mutation. Return
    // the authoritative state and never claim an unverified live installation.
    fn report(&self) -> Response {
        let mut status = Status {
            failback: Default::default(),
            exits: Default::default(),
            exit_reasons: Default::default(),
            waiting: vec![],
            state: self.disk.state.clone(),
            networks: vec![],
            interfaces: vec![],
            mode: if self.demo { "demo" } else { "live" }.into(),
            installed: false,
            warnings: self
                .warnings
                .iter()
                .chain(&self.refresh_error)
                .map(ToString::to_string)
                .collect(),
        };
        if status.state.cleanup_pending {
            status.warnings.push(
                tr!(
                    "Очистка не завершена. Служба повторит её при обновлении политики.",
                    "Cleanup is incomplete. The service will retry on policy refresh."
                )
                .into(),
            );
        }
        let observed = Snapshot::read().and_then(|snap| {
            if let Some(plan) = &self.current {
                status.installed = self.demo || Kernel::intact(plan, Some(&snap))?;
                if status.installed {
                    status.exits = plan.exits.clone();
                    status.exit_reasons = plan.reasons.clone();
                    status.failback = self.guard.pending(&plan.reasons, Instant::now());
                    if let Some(active) = &status.state.active {
                        status.waiting = active
                            .rules
                            .iter()
                            .enumerate()
                            .filter(|(_, r)| {
                                r.enabled && r.kind == Kind::App && !plan.ready(&r.value)
                            })
                            .map(|(i, _)| i)
                            .collect();
                    }
                }
            }
            status.networks = snap.networks();
            status.interfaces = snap.interfaces;
            Ok(())
        });
        if let Err(e) = observed {
            status.warnings.push(tfmt!(
                "Не удалось проверить состояние сети: {e:#}",
                "Could not check network status: {e:#}"
            ));
        }
        Response::Status(status)
    }
    fn health_report(&self) -> Response {
        let mut report = self
            .monitor
            .report(self.disk.state.active.as_ref(), self.current.as_ref());
        if let Some(plan) = &self.current {
            let waits = self.guard.pending(&plan.reasons, Instant::now());
            for row in &mut report.groups {
                row.failback = waits.get(&row.group).copied();
            }
        }
        Response::Health(report)
    }
    fn failback_settings(&self) -> FailbackSettings {
        FailbackSettings {
            timers: self
                .startup_timers
                .or(self.disk.failback_timers)
                .unwrap_or_default(),
            locked: self.startup_timers.is_some(),
        }
    }
    fn set_startup_timers(&mut self, timers: Option<Timers>) {
        self.startup_timers = timers;
        self.guard.configure(self.failback_settings().timers);
    }
    fn execute(&mut self, req: Request) -> Result<Response> {
        match req {
            Request::FailbackSettings => {
                return Ok(Response::FailbackSettings(self.failback_settings()));
            }
            Request::SetFailback { expected, timers } => {
                let current = self.failback_settings();
                ensure!(
                    !current.locked,
                    tr!(
                        "Таймеры заданы при запуске службы. Измените параметры запуска.",
                        "Timers are locked by daemon startup options."
                    )
                );
                ensure!(
                    timers.valid(),
                    tr!(
                        "Введите целые числа от 0 до 3600 секунд.",
                        "Enter whole seconds from 0 to 3600."
                    )
                );
                ensure!(
                    current.timers == expected,
                    tr!(
                        "Таймеры уже изменены. Откройте настройки заново.",
                        "Timers have changed. Reopen settings."
                    )
                );
                if timers != current.timers {
                    let mut next = self.disk.clone();
                    next.failback_timers = (timers != Timers::default()).then_some(timers);
                    store(&self.path, &next)?;
                    self.disk = next;
                    self.guard.configure(timers);
                }
                return Ok(Response::FailbackSettings(self.failback_settings()));
            }
            Request::HealthEvents {
                limit,
                group,
                before,
            } => {
                return Ok(Response::HealthEvents(self.monitor.events(
                    group.as_deref(),
                    before,
                    limit,
                )));
            }
            Request::SetGroupMonitor {
                group,
                interface,
                paused,
            } => {
                ensure!(
                    self.monitor.mode == Mode::Routes,
                    tr!("Нужен режим --monitor-routes", "Requires --monitor-routes")
                );
                ensure!(
                    self.current
                        .as_ref()
                        .is_some_and(|p| p.exits.contains_key(&group))
                        && self.disk.state.active.as_ref().is_some_and(|c| c
                            .groups
                            .iter()
                            .any(|g| g.name == group && g.interface == interface)),
                    tr!(
                        "Назначение изменилось или неактивно. Обновите отчёт.",
                        "Assignment changed or inactive. Refresh the report."
                    )
                );
                let mut next = self.disk.clone();
                let changed = if paused {
                    next.paused_groups.insert(group)
                } else {
                    next.paused_groups.remove(&group)
                };
                if changed {
                    store(&self.path, &next)?;
                    self.monitor.set_paused(&next.paused_groups);
                    self.disk = next;
                }
                return Ok(self.health_report());
            }
            Request::Health => return Ok(self.health_report()),
            Request::Events {
                limit,
                group,
                before,
            } => {
                return Ok(Response::Events(self.history.page(
                    limit,
                    group.as_deref(),
                    before,
                )));
            }
            Request::Route { path, address } => {
                ensure!(cgroup(&path), tr!("Неверная cgroup", "Invalid cgroup"));
                let plan = self
                    .current
                    .as_ref()
                    .context(tr!("Нет действующей политики", "No active policy"))?;
                ensure!(
                    self.demo || Kernel::intact(plan, None)?,
                    tr!("Сначала обновите политику", "Refresh the policy first")
                );
                ensure!(
                    plan.ready(&path),
                    tr!(
                        "Ожидается запуск приложения или обновление правила cgroup. Поиск маршрута не выполнен.",
                        "Waiting for the application or cgroup rule refresh. Route lookup not performed."
                    )
                );
                ensure!(
                    !address.is_loopback() && !address.is_multicast() && !address.is_unspecified(),
                    tr!(
                        "Нужен адрес удалённого узла",
                        "Use a remote unicast address"
                    )
                );
                let snapshot = Snapshot::read()?;
                ensure!(
                    !snapshot
                        .interfaces
                        .iter()
                        .flat_map(|i| i.ipv4.iter().chain(&i.ipv6))
                        .any(|n| n.split('/').next().and_then(|a| a.parse().ok()) == Some(address)),
                    tr!("Это локальный адрес хоста", "This is a host-local address")
                );
                return Ok(Response::Route(plan.trace(&path, address, self.demo)?));
            }
            Request::Status => {}
            Request::Preview => {
                let snap = Snapshot::read()?;
                let holds =
                    self.guard
                        .clone()
                        .observe(&self.disk.state.draft, &snap, Instant::now());
                let plan = engine::plan(
                    &self.disk.state.draft,
                    &snap,
                    &mut self.disk.dns.clone(),
                    &mut self.disk.last_networks.clone(),
                    true,
                    &holds,
                )?;
                return Ok(Response::Preview {
                    text: plan.preview(),
                    warnings: plan.warnings.iter().map(ToString::to_string).collect(),
                });
            }
            Request::Save { revision, config } => {
                ensure!(
                    revision == self.disk.state.revision,
                    tr!(
                        "Черновик изменён другим клиентом. Обновите состояние.",
                        "Another client changed the draft. Refresh the status."
                    )
                );
                let config = config.normalized()?;
                self.check_gateways(&config)?;
                let mut next = self.disk.clone();
                next.state.revision = revision.checked_add(1).context(tr!(
                    "Переполнение версии черновика",
                    "Draft revision overflow"
                ))?;
                next.state.draft = config;
                store(&self.path, &next)?;
                self.disk = next;
            }
            Request::Apply { revision } => {
                ensure!(
                    revision == self.disk.state.revision,
                    tr!(
                        "Черновик изменён другим клиентом. Обновите состояние.",
                        "Another client changed the draft. Refresh the status."
                    )
                );
                ensure!(
                    self.disk.state.draft.rules.iter().any(|r| r.enabled),
                    tr!(
                        "Нет включённых правил. Чтобы очистить маршрутизацию, используйте «Отключить».",
                        "No rules are enabled. Use Disable to clear the routing policy."
                    )
                );
                self.apply_config(self.disk.state.draft.clone(), true)?;
            }
            Request::Disable => self.disable()?,
            Request::Refresh => self.refresh()?,
            Request::Gateways { interface } => {
                return Ok(Response::Gateways(engine::gateways(
                    &Snapshot::read()?,
                    &interface,
                )?));
            }
            Request::Ready { path } => {
                ensure!(
                    crate::model::cgroup(&path),
                    tr!("Неверный путь cgroup", "Invalid cgroup path")
                );
                ensure!(
                    !self.demo,
                    tr!(
                        "Запуск приложения разрешён только в рабочем режиме",
                        "Applications can only be launched in live mode"
                    )
                );
                // Refresh only on cache miss: most application launches need no DNS lookup.
                if !self.current.as_ref().is_some_and(|p| p.ready(&path)) {
                    self.refresh()?;
                }
                let plan = self
                    .current
                    .as_ref()
                    .filter(|p| p.ready(&path))
                    .with_context(|| {
                        tfmt!(
                            "Для {path} нет действующего App-правила",
                            "No active application rule for {path}"
                        )
                    })?;
                ensure!(
                    Kernel::intact(plan, None)?,
                    tfmt!(
                        "Для {path} нет установленного правила. Добавьте и примените App-правило.",
                        "No rule is installed for {path}. Add and apply an application rule."
                    )
                );
                return Ok(Response::Ready);
            }
        }
        Ok(self.report())
    }
}

fn request_reply(input: Result<Envelope>, ctl: &Mutex<Controller>) -> Result<Vec<u8>> {
    let envelope = match input {
        Ok(envelope) => envelope,
        Err(e) => return reply_bytes(Response::Error(format!("{e:#}"))),
    };
    let en = match envelope.locale.as_deref() {
        Some("ru") => false,
        Some("en") => true,
        None => i18n::english(),
        Some(_) => {
            return reply_bytes(Response::Error(
                tr!("Неподдерживаемый язык", "Unsupported language").into(),
            ));
        }
    };
    i18n::with_language(en, || {
        let result = ctl
            .lock()
            .map_err(|_| anyhow::anyhow!(tr!("Служба недоступна", "Service unavailable")))
            .and_then(|mut ctl| ctl.execute(envelope.request));
        // Localize even size-limit fallback replies before restoring the thread locale.
        reply_bytes(result.unwrap_or_else(|e| Response::Error(format!("{e:#}"))))
    })
}

fn activated() -> Result<UnixListener> {
    ensure!(
        std::env::var("LISTEN_PID")
            .ok()
            .and_then(|x| x.parse().ok())
            == Some(std::process::id())
            && std::env::var("LISTEN_FDS").as_deref() == Ok("1"),
        tr!(
            "Рабочую службу нужно запускать через splittun.socket / splittun.service",
            "Start the live service through splittun.socket / splittun.service"
        )
    );
    let listener = unsafe { UnixListener::from_raw_fd(3) };
    ensure!(
        listener.local_addr()?.as_pathname() == Some(Path::new(SOCKET)),
        tr!("Неверный сокет активации", "Invalid activation socket")
    );
    // Prevent command helpers from inheriting the administrative socket.
    ensure!(
        unsafe { libc::fcntl(3, libc::F_SETFD, libc::FD_CLOEXEC) } != -1,
        tr!("Не удалось задать CLOEXEC", "Could not set CLOEXEC")
    );
    Ok(listener)
}

pub fn daemon(
    socket: &Path,
    state: PathBuf,
    demo: bool,
    mode: Mode,
    startup_timers: Option<Timers>,
) -> Result<()> {
    let mode = if demo { Mode::Off } else { mode };
    #[cfg(feature = "health-lab")]
    mode.validate(&state)?;
    let listener = if demo {
        ensure!(
            socket != Path::new(SOCKET),
            tr!(
                "Для demo укажите собственный --socket",
                "Specify a separate --socket for demo mode"
            )
        );
        let parent = socket.parent().context(tr!(
            "Нет родительского каталога сокета",
            "Socket has no parent directory"
        ))?;
        let meta = fs::metadata(parent)?;
        use std::os::unix::fs::MetadataExt;
        ensure!(
            meta.is_dir()
                && meta.uid() == unsafe { libc::geteuid() }
                && meta.permissions().mode() & 0o077 == 0,
            tr!(
                "Каталог demo-сокета должен принадлежать вам и иметь режим 0700",
                "You must own the demo socket directory and set its permissions to 0700"
            )
        );
        if socket.exists() {
            ensure!(
                fs::symlink_metadata(socket)?.file_type().is_socket(),
                tr!("Путь не является сокетом", "Path is not a socket")
            );
            ensure!(
                UnixStream::connect(socket).is_err(),
                tr!(
                    "Демон уже слушает этот сокет",
                    "A daemon is already listening on this socket"
                )
            );
            fs::remove_file(socket)?;
        }
        let listener = UnixListener::bind(socket)?;
        fs::set_permissions(socket, fs::Permissions::from_mode(0o600))?;
        listener
    } else {
        activated()?
    };
    let mut controller = Controller::new(state, demo)?;
    controller.set_startup_timers(startup_timers);
    controller.monitor.mode = mode;
    if let Err(e) = controller.restore() {
        let msg = Diagnostic::new(|| {
            tfmt!(
                "Не удалось восстановить состояние: {e:#}",
                "Could not restore state: {e:#}"
            )
        });
        eprintln!("{msg}");
        controller.warnings.push(msg);
    }
    let ctl = Arc::new(Mutex::new(controller));
    if let Some(interval) = mode.interval() {
        let observer = ctl.clone();
        std::thread::Builder::new()
            .name("health".into())
            .spawn(move || {
                loop {
                    std::thread::sleep(interval);
                    let job = {
                        let Ok(ctl) = observer.lock() else { return };
                        ctl.monitor
                            .job(ctl.disk.state.active.as_ref(), ctl.current.as_ref())
                    };
                    if let Some(job) = job {
                        let batch = job.run();
                        let Ok(mut ctl) = observer.lock() else { return };
                        ctl.monitor.accept(batch);
                    }
                }
            })?;
    }
    let poll = ctl.clone();
    std::thread::spawn(move || {
        let mut ticks = 0;
        loop {
            std::thread::sleep(Duration::from_secs(5));
            let Ok(mut ctl) = poll.lock() else {
                return;
            };
            ticks = (ticks + 1) % 6;
            let result = if ticks != 0 {
                // Only re-resolve DNS or rewrite a policy early when the group decision changes.
                let Some(active) = ctl.disk.state.active.as_ref() else {
                    continue;
                };
                if !active.groups.iter().any(|g| g.fallback != Fallback::Block) {
                    continue;
                }
                let config = active.clone();
                ctl.reconcile(config, false, true)
            } else {
                ctl.refresh()
            };
            if let Err(e) = result {
                let msg = Diagnostic::new(|| {
                    tfmt!(
                        "Не удалось обновить политику: {e:#}",
                        "Could not refresh policy: {e:#}"
                    )
                });
                if ctl.refresh_error.as_ref() != Some(&msg) {
                    eprintln!("{msg}");
                    ctl.refresh_error = Some(msg);
                }
            }
        }
    });
    let clients = Arc::new(AtomicUsize::new(0));
    for conn in listener.incoming() {
        let mut conn = conn?;
        if clients.fetch_add(1, Ordering::AcqRel) >= CLIENTS {
            clients.fetch_sub(1, Ordering::AcqRel);
            continue;
        }
        let (ctl, clients) = (ctl.clone(), clients.clone());
        std::thread::spawn(move || {
            struct Slot(Arc<AtomicUsize>);
            impl Drop for Slot {
                fn drop(&mut self) {
                    self.0.fetch_sub(1, Ordering::AcqRel);
                }
            }
            let _slot = Slot(clients);
            let result = (|| {
                conn.set_read_timeout(Some(Duration::from_secs(3)))?;
                conn.set_write_timeout(Some(Duration::from_secs(3)))?;
                read_json(&conn, MAX_REQUEST)
            })();
            // Never append a second JSON document after a partial stream write.
            if let Ok(payload) = request_reply(result, &ctl) {
                let _ = conn.write_all(&payload);
            }
        });
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::cell::RefCell;

    struct Fixture(PathBuf);
    impl Fixture {
        fn new() -> Self {
            static ID: AtomicUsize = AtomicUsize::new(0);
            let dir = std::env::temp_dir().join(format!(
                "splittun-state-{}-{}",
                std::process::id(),
                ID.fetch_add(1, Ordering::Relaxed)
            ));
            fs::create_dir(&dir).unwrap();
            Self(dir.join("state.json"))
        }
    }
    impl Drop for Fixture {
        fn drop(&mut self) {
            fs::remove_dir_all(self.0.parent().unwrap()).unwrap();
        }
    }

    fn config() -> Config {
        serde_json::from_value(json!({
            "rules": [{"name":"vpn", "kind":"network", "value":"192.0.2.0/24", "interface":"tun0"}]
        }))
        .unwrap()
    }

    #[derive(Debug, Clone, Copy, PartialEq)]
    struct Objects {
        nft: bool,
        rules: [bool; 2],
    }
    thread_local! {
        static OBJECTS: RefCell<Objects> = const {
            RefCell::new(Objects { nft: true, rules: [true, true] })
        };
    }

    // Emulate only the kernel objects. The production controller, persistence,
    // nft recognition, rule matching and both cleanup passes run unchanged.
    fn backend(args: &[&str]) -> Result<String> {
        OBJECTS.with_borrow_mut(|objects| {
            let output = match args {
                ["-j", "list", "tables"] if objects.nft => {
                    json!({"nftables":[{"table":{"family":"inet","name":"splittun_managed"}}]})
                }
                ["-j", "list", "tables"] => json!({"nftables":[]}),
                ["-j", "list", "table", "inet", "splittun_managed"] => json!({
                    "nftables":[{"chain":{"name":"bank_1"}},{"chain":{"name":"classify"}},
                        {"chain":{"name":"guard"}},{"chain":{"name":"egress_nat"}}]
                }),
                ["delete", "table", "inet", "splittun_managed"] => {
                    assert!(objects.nft);
                    objects.nft = false;
                    return Ok(String::new());
                }
                ["-j", "-N", "-4", "rule", "show"] => {
                    let mut rules = vec![json!({"priority":8000, "fwmark":"0x5a000000",
                        "fwmask":"0xffff0000","table":42100,"protocol":99})];
                    for (i, present) in objects.rules.iter().enumerate() {
                        if *present {
                            rules.push(json!({"priority":8000+64*i,"table":42100+64*i,
                                "fwmark":0x5a000000+0x400000*i,"fwmask":"0xffff0000","protocol":242}));
                        }
                    }
                    json!(rules)
                }
                ["-4", "rule", "del", "priority", pref, "fwmark", _, "lookup", _, "protocol", "242"] => {
                    let bank = match *pref {
                        "8000" => 0,
                        "8064" => 1,
                        _ => panic!("unexpected priority {pref}"),
                    };
                    assert!(!objects.nft && objects.rules[bank]);
                    objects.rules[bank] = false;
                    return Ok(String::new());
                }
                ["-j", "-N", "-6", "rule", "show"]
                | ["-j", "-N", "-details", "address", "show"]
                | ["-j", "-N", "-4" | "-6", "route", "show", "table", "all"] => json!([]),
                _ => panic!("unexpected command {args:?}"),
            };
            Ok(output.to_string())
        })
    }

    #[test]
    fn exit_history_commit_only_and_restart() {
        let file = Fixture::new();
        fs::write(&file.0, include_bytes!("../tests/state-0.11.json")).unwrap();
        engine::TEST_COMMAND.set(|_, args| backend(args));
        let mut ctl = Controller::new(file.0.clone(), true).unwrap();
        ctl.restore().unwrap();
        assert_eq!(ctl.disk.state.revision, 113);
        assert_eq!(ctl.disk.state.draft.groups[0].interface, "wan0");
        let mut config = ctl.disk.state.active.clone().unwrap();
        assert_eq!(config.groups[0].interface, "vpn0");
        assert_eq!(ctl.current.as_ref().unwrap().exits["Work"], Exit::Blocked);
        assert_eq!(
            ctl.current.as_ref().unwrap().reasons["Work"],
            ExitReason::BackupUnavailable
        );
        ctl.execute(Request::Preview).unwrap();
        ctl.execute(Request::Refresh).unwrap();
        ctl.apply_config(config.clone(), true).unwrap();
        assert!(ctl.history.0.is_empty());
        let before = fs::read(&file.0).unwrap();
        config.groups[0].fallback = Fallback::System;
        ctl.demo = false;
        engine::TEST_COMMAND.set(|_, args| {
            ensure!(args != ["-c", "-f", "-"], "fixture install failure");
            backend(args)
        });
        let e = ctl.apply_config(config.clone(), true).unwrap_err();
        assert!(format!("{e:#}").contains("fixture install failure"));
        assert!(ctl.history.0.is_empty());
        assert_eq!(fs::read(&file.0).unwrap(), before);
        ctl.demo = true;
        ctl.apply_config(config, true).unwrap();
        ctl.refresh().unwrap();
        let events = ctl.history.page(20, Some("Work"), None);
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].previous, Exit::Blocked);
        assert_eq!(events[0].new, Exit::System);
        assert_eq!(events[0].reason, ExitReason::LinkDown);
        assert!(events[0].timestamp.ends_with('Z'));
        assert!(!fs::read_to_string(&file.0).unwrap().contains("sequence"));
        let mut restarted = Controller::new(file.0.clone(), true).unwrap();
        restarted.restore().unwrap();
        assert!(restarted.history.0.is_empty());
    }

    #[test]
    fn exit_history_bounded_pages_and_legacy_status() {
        let file = Fixture::new();
        engine::TEST_COMMAND.set(|_, args| backend(args));
        let mut ctl = Controller::new(file.0.clone(), true).unwrap();
        let mut c: Config = serde_json::from_value(json!({
            "groups":[{"name":"Work","interface":"tun0"}],
            "rules":[{"name":"private","kind":"app","value":"/private.service","interface":"tun0","group":"Work"}]
        })).unwrap();
        for n in 0..=101 {
            c.groups[0].fallback = if n % 2 == 0 {
                Fallback::Block
            } else {
                Fallback::System
            };
            ctl.apply_config(c.clone(), false).unwrap();
        }
        assert_eq!(ctl.history.0.len(), 100);
        assert_eq!(ctl.history.0.front().unwrap().sequence, 2);
        let Response::Events(page) = ctl
            .execute(Request::Events {
                limit: 101,
                before: None,
                group: None,
            })
            .unwrap()
        else {
            panic!()
        };
        assert_eq!(page.len(), 20);
        assert_eq!(page[0].sequence, 101);
        assert_eq!(page[19].sequence, 82);
        assert!(!serde_json::to_string(&page).unwrap().contains("private"));
        assert_eq!(ctl.history.page(1, Some("Work"), Some(82))[0].sequence, 81);
        assert!(ctl.history.page(20, Some("Other"), None).is_empty());
        let mut old = ctl.current.unwrap();
        old.exits.insert("Work".into(), Exit::Backup("wan0".into()));
        let mut new = old.clone();
        new.exits
            .insert("Work".into(), Exit::Primary("tun0".into()));
        new.reasons.insert("Work".into(), ExitReason::PrimaryReady);
        ctl.history.record(&old, &new, Some(&c));
        assert_eq!(
            ctl.history.0.back().unwrap().reason,
            ExitReason::PrimaryRestored
        );
        let status: Status = serde_json::from_value(json!({
            "draft":{"rules":[]},"revision":1,"active":null,"interfaces":[],
            "mode":"live","installed":false,"warnings":[]
        }))
        .unwrap();
        assert!(status.exit_reasons.is_empty() && status.waiting.is_empty());
    }

    #[test]
    fn request_language_is_scoped_including_cached_warnings() {
        let file = Fixture::new();
        engine::TEST_COMMAND.set(|_, args| backend(args));
        let ctl = Mutex::new(Controller::new(file.0.clone(), true).unwrap());
        let call = |value| {
            let req: Envelope = serde_json::from_value(value).unwrap();
            let reply = request_reply(Ok(req), &ctl).unwrap();
            serde_json::from_slice::<Response>(&reply).unwrap()
        };
        let default = i18n::language();
        // A legacy write without locale is still valid.
        let Response::Status(saved) = call(json!({"op":"save","revision":0,"config":config()}))
        else {
            panic!()
        };
        assert_eq!(saved.state.revision, 1);
        let Response::Status(applied) = call(json!({"op":"apply","revision":1,"locale":"ru"}))
        else {
            panic!()
        };
        assert!(applied.warnings[0].contains("интерфейс отсутствует"));
        for (locale, warning, error) in [
            ("en", "interface not found", "Another client"),
            ("ru", "интерфейс отсутствует", "Черновик изменён"),
        ] {
            let Response::Status(state) = call(json!({"op":"status","locale":locale})) else {
                panic!()
            };
            assert!(state.warnings[0].contains(warning));
            assert_eq!(state.state.draft, config());
            let Response::Error(msg) = call(json!({"op":"apply","revision":0,"locale":locale}))
            else {
                panic!()
            };
            assert!(msg.contains(error));
            assert_eq!(i18n::language(), default);
        }
        let Response::Status(legacy) = call(json!({"op":"status"})) else {
            panic!()
        };
        assert!(legacy.warnings[0].contains(tr!("интерфейс отсутствует", "interface not found")));
    }

    #[test]
    fn nested_background_errors_follow_the_reader_locale() {
        let file = Fixture::new();
        engine::TEST_COMMAND.set(|_, _| Ok("{}".into()));
        let mut ctl = Controller::new(file.0.clone(), false).unwrap();
        let error = i18n::with_language(false, || ctl.restore().unwrap_err());
        assert_eq!(
            i18n::with_language(true, || format!("{error:#}")),
            "Cleanup is incomplete: Invalid nft response"
        );
        assert_eq!(
            i18n::with_language(false, || format!("{error:#}")),
            "Очистка не завершена: Некорректный ответ nft"
        );
    }

    #[test]
    fn localized_requests_keep_validation_and_size_limits() {
        for input in [
            r#"{"op":"apply","revision":1,"extra":0,"locale":"en"}"#,
            r#"{"op":"apply","revision":1,"revision":2,"locale":"en"}"#,
            r#"{"op":"save","revision":0,"locale":"en","config":{"rules":[],"locale":"en"}}"#,
            r#"{"op":"status","locale":"ru","locale":"en"}"#,
        ] {
            assert!(serde_json::from_str::<Envelope>(input).is_err(), "{input}");
        }
        let req = Request::Ready {
            path: String::new(),
        };
        let overhead = encode(&req, MAX_REQUEST).unwrap().len();
        let request = Request::Ready {
            path: "x".repeat(MAX_REQUEST as usize - overhead),
        };
        assert_eq!(
            encode(&request, MAX_REQUEST).unwrap().len() as u64,
            MAX_REQUEST
        );
        let envelope = Envelope {
            locale: Some("en".into()),
            request,
        };
        assert!(encode(&envelope, MAX_REQUEST).is_err());
    }

    #[test]
    fn failback_preferences_are_atomic_persistent_and_independent() -> Result<()> {
        let file = Fixture::new();
        fs::write(&file.0, include_bytes!("../tests/state-0.11.json"))?;
        let mut ctl = Controller::new(file.0.clone(), true)?;
        let old = serde_json::to_value(&ctl.disk.state)?;
        let zero = Timers::default();
        let chosen = Timers {
            failback_delay: 3600,
            primary_stable: 15,
        };
        let update = |expected, timers| Request::SetFailback { expected, timers };
        let bytes = fs::read(&file.0)?;
        assert_eq!(ctl.failback_settings().timers, zero);
        ctl.execute(Request::FailbackSettings)?;
        ctl.execute(update(zero, zero))?;
        for bad in [
            Timers {
                failback_delay: 3601,
                ..zero
            },
            Timers {
                primary_stable: 3601,
                ..zero
            },
        ] {
            assert!(ctl.execute(update(zero, bad)).is_err());
        }
        assert_eq!(fs::read(&file.0)?, bytes);
        ctl.execute(update(zero, chosen))?;
        assert!(ctl.execute(update(zero, zero)).is_err());
        let mut ctl = Controller::new(file.0.clone(), true)?;
        assert_eq!(ctl.failback_settings().timers, chosen);
        assert_eq!(ctl.monitor.mode, Mode::Off);
        assert_eq!(serde_json::to_value(&ctl.disk.state)?, old);
        ctl.set_startup_timers(Some(zero));
        assert!(ctl.failback_settings().locked);
        assert_eq!(ctl.failback_settings().timers, zero);
        assert!(ctl.execute(update(zero, chosen)).is_err());
        ctl.set_startup_timers(None);
        assert_eq!(ctl.failback_settings().timers, chosen);
        ctl.path = file.0.join("not-a-directory");
        assert!(ctl.execute(update(chosen, zero)).is_err());
        assert_eq!(ctl.failback_settings().timers, chosen);
        ctl.path = file.0.clone();
        ctl.execute(update(chosen, zero))?;
        assert!(!fs::read_to_string(&file.0)?.contains("failback_timers"));
        assert_eq!(serde_json::to_value(&ctl.disk.state)?, old);
        let mut broken = old;
        broken["failback_timers"] = json!({"failback_delay":3601,"primary_stable":0});
        fs::write(&file.0, serde_json::to_vec(&broken)?)?;
        assert!(Controller::new(file.0.clone(), true).is_err());
        Ok(())
    }

    #[test]
    fn group_pause_persists_without_editing_rules_or_starting_monitor() {
        let file = Fixture::new();
        fs::write(&file.0, include_bytes!("../tests/state-0.11.json")).unwrap();
        engine::TEST_COMMAND.set(|_, args| backend(args));
        let mut ctl = Controller::new(file.0.clone(), true).unwrap();
        ctl.restore().unwrap();
        let setting = |dev: &str, paused| Request::SetGroupMonitor {
            group: "Work".into(),
            interface: dev.into(),
            paused,
        };
        assert!(ctl.execute(setting("vpn0", true)).is_err());
        ctl.monitor.mode = Mode::Routes;
        assert!(ctl.execute(setting("wan0", true)).is_err()); // draft only
        let before = serde_json::to_value(&ctl.disk.state).unwrap();
        let late = ctl
            .monitor
            .job(ctl.disk.state.active.as_ref(), ctl.current.as_ref())
            .unwrap();
        let Response::Health(paused) = ctl.execute(setting("vpn0", true)).unwrap() else {
            panic!()
        };
        assert!(paused.groups[0].paused);
        ctl.monitor.accept(late.run());
        assert!(
            ctl.monitor
                .job(ctl.disk.state.active.as_ref(), ctl.current.as_ref())
                .is_none()
        );
        assert_eq!(before, serde_json::to_value(&ctl.disk.state).unwrap());
        assert!(ctl.history.0.is_empty());
        let mut ctl = Controller::new(file.0.clone(), true).unwrap();
        ctl.restore().unwrap();
        assert_eq!(ctl.monitor.mode, Mode::Off);
        ctl.monitor.mode = Mode::Routes;
        let Response::Health(report) = ctl.execute(Request::Health).unwrap() else {
            panic!()
        };
        assert!(report.groups[0].paused);
        let Response::Health(report) = ctl.execute(setting("vpn0", false)).unwrap() else {
            panic!()
        };
        assert!(!report.groups[0].paused && !report.groups[0].fresh);
        assert_eq!(before, serde_json::to_value(&ctl.disk.state).unwrap());
        assert!(
            !serde_json::to_value(&ctl.disk)
                .unwrap()
                .as_object()
                .unwrap()
                .contains_key("paused_groups")
        );
        ctl.disable().unwrap();
        assert!(ctl.execute(setting("vpn0", true)).is_err());
    }

    #[test]
    fn health_only_tracks_active_assignments_and_discards_late_batches() {
        let file = Fixture::new();
        fs::write(&file.0, include_bytes!("../tests/state-0.11.json")).unwrap();
        engine::TEST_COMMAND.set(|_, args| backend(args));
        let mut ctl = Controller::new(file.0.clone(), true).unwrap();
        ctl.restore().unwrap();
        let read = |ctl: &mut Controller| {
            let Response::Health(report) = ctl.execute(Request::Health).unwrap() else {
                panic!()
            };
            serde_json::to_value(report).unwrap()
        };
        assert_eq!(read(&mut ctl), json!({"mode":"off", "groups":[]}));
        assert!(
            ctl.monitor
                .job(ctl.disk.state.active.as_ref(), ctl.current.as_ref())
                .is_none()
        );
        // Exercise the live monitor lifecycle without installing a real policy.
        ctl.monitor.mode = Mode::Routes;
        let job = |ctl: &Controller| {
            ctl.monitor
                .job(ctl.disk.state.active.as_ref(), ctl.current.as_ref())
                .unwrap()
        };
        let pending = read(&mut ctl);
        assert_eq!(pending["groups"][0]["interface"], "vpn0"); // draft is wan0
        assert_eq!(pending["groups"][0]["fresh"], false);
        let active = ctl.disk.state.active.clone().unwrap();
        let batch = job(&ctl).run();
        ctl.execute(Request::Save {
            revision: 113,
            config: Config::default(),
        })
        .unwrap();
        let saved = fs::read(&file.0).unwrap();
        ctl.monitor.accept(batch);
        ctl.refresh().unwrap();
        let current = read(&mut ctl);
        assert_eq!(current["groups"][0]["fresh"], true);
        assert_eq!(current["groups"][0]["state"], "unknown");
        assert_eq!(current["groups"][0]["interface"], "vpn0");
        assert!(
            current["groups"][0]["last_checked_utc"]
                .as_str()
                .unwrap()
                .ends_with('Z')
        );
        assert!(current["groups"][0]["last_full_success_utc"].is_null());
        assert_eq!(saved, fs::read(&file.0).unwrap());
        assert!(ctl.history.0.is_empty());
        let Response::Status(status) = ctl.execute(Request::Status).unwrap() else {
            panic!()
        };
        assert!(
            serde_json::to_value(status)
                .unwrap()
                .get("health")
                .is_none()
        );

        let late = job(&ctl);
        ctl.apply_config(active.clone(), true).unwrap();
        ctl.monitor.accept(late.run());
        assert_eq!(read(&mut ctl), pending);
        let late = job(&ctl);
        let mut changed = active.clone();
        changed.groups[0].fallback = Fallback::System;
        ctl.apply_config(changed, false).unwrap();
        ctl.monitor.accept(late.run());
        let current = read(&mut ctl);
        assert_eq!(current["groups"][0]["exit"]["mode"], "system");
        assert_eq!(current["groups"][0]["fresh"], false);
        let late = job(&ctl);
        ctl.disable().unwrap();
        ctl.monitor.accept(late.run());
        assert_eq!(read(&mut ctl)["groups"], json!([]));
        ctl.apply_config(active, true).unwrap();
        assert_eq!(read(&mut ctl), pending);
    }

    #[test]
    fn health_older_daemon_returns_localized_restart_hint() {
        let file = Fixture::new();
        let socket = file.0.with_extension("sock");
        let listener = UnixListener::bind(&socket).unwrap();
        let server = std::thread::spawn(move || {
            for _ in 0..2 {
                let (mut conn, _) = listener.accept().unwrap();
                let value: serde_json::Value = read_json(&conn, MAX_REQUEST).unwrap();
                assert_eq!(value["op"], "health");
                assert_eq!(value.as_object().unwrap().len(), 2);
                let error = Response::Error("unknown variant `health`, expected `status`".into());
                conn.write_all(&reply_bytes(error).unwrap()).unwrap();
            }
        });
        for (en, hint) in [(true, "restart"), (false, "перезапустите")] {
            let error = i18n::with_language(en, || rpc(&socket, Request::Health)).unwrap_err();
            assert!(error.to_string().contains(hint));
        }
        server.join().unwrap();
    }

    #[test]
    fn exit_history_older_daemon_returns_localized_restart_hint() {
        let file = Fixture::new();
        let socket = file.0.with_extension("sock");
        let listener = UnixListener::bind(&socket).unwrap();
        let server = std::thread::spawn(move || {
            for _ in 0..2 {
                let (mut conn, _) = listener.accept().unwrap();
                let value: serde_json::Value = read_json(&conn, MAX_REQUEST).unwrap();
                assert_eq!(value["op"], "events");
                let error = Response::Error("unknown variant `events`, expected `status`".into());
                conn.write_all(&reply_bytes(error).unwrap()).unwrap();
            }
        });
        for (en, hint) in [(true, "restart"), (false, "перезапустите")] {
            let error = i18n::with_language(en, || events(&socket, 20, None, None)).unwrap_err();
            assert!(error.to_string().contains(hint));
        }
        server.join().unwrap();
    }

    #[test]
    fn older_daemon_rejecting_locale_gets_one_request_and_a_restart_hint() {
        let file = Fixture::new();
        let socket = file.0.with_extension("sock");
        let listener = UnixListener::bind(&socket).unwrap();
        let server = std::thread::spawn(move || {
            let (mut conn, _) = listener.accept().unwrap();
            let value: serde_json::Value = read_json(&conn, MAX_REQUEST).unwrap();
            assert_eq!(value["locale"], "en");
            assert_eq!(value["op"], "apply");
            let error = serde_json::from_value::<Request>(value).unwrap_err();
            conn.write_all(&reply_bytes(Response::Error(error.to_string())).unwrap())
                .unwrap();
        });
        let error =
            i18n::with_language(true, || rpc(&socket, Request::Apply { revision: 0 })).unwrap_err();
        server.join().unwrap();
        assert!(error.to_string().contains("restart"), "{error}");
    }

    #[test]
    fn interrupted_disable_retries_on_refresh_or_restart() {
        for fail_before_nft in [true, false] {
            let file = Fixture::new();
            // Legacy state: the daemon can read it, but prerm needs positive confirmation.
            let legacy = json!({"revision":7, "draft":config(), "active":config()});
            fs::write(&file.0, legacy.to_string()).unwrap();
            let mut ctl = Controller::new(file.0.clone(), false).unwrap();
            assert!(!ctl.disk.state.cleanup_pending);
            OBJECTS.set(Objects {
                nft: true,
                rules: [true, true],
            });
            engine::TEST_COMMAND.set(if fail_before_nft {
                |_, args| {
                    ensure!(args.first() != Some(&"delete"), "nft failure");
                    backend(args)
                }
            } else {
                |_, args| {
                    ensure!(
                        !args.starts_with(&["-4", "rule", "del", "priority", "8064"]),
                        "bank failure"
                    );
                    backend(args)
                }
            });
            assert!(ctl.execute(Request::Disable).is_err());
            let Response::Status(status) = ctl.execute(Request::Status).unwrap() else {
                panic!()
            };
            assert!(status.state.active.is_none() && status.state.cleanup_pending);
            assert!(!status.installed && !status.warnings.is_empty());
            assert!(ctl.execute(Request::Apply { revision: 7 }).is_err());
            assert!(check_disabled(Path::new(""), Some(&file.0)).is_err());
            OBJECTS.with_borrow(|o| {
                assert_eq!(o.nft, fail_before_nft);
                assert_eq!(o.rules, [fail_before_nft, true]);
            });
            engine::TEST_COMMAND.set(|_, args| backend(args));
            if fail_before_nft {
                ctl.execute(Request::Refresh).unwrap();
            } else {
                ctl = Controller::new(file.0.clone(), false).unwrap();
                assert!(ctl.disk.state.cleanup_pending);
                ctl.restore().unwrap();
            }
            OBJECTS.with_borrow(|o| assert!(!o.nft && o.rules == [false, false]));
            assert!(!ctl.disk.state.cleanup_pending && ctl.disk.state.active.is_none());
            assert_eq!(ctl.disk.state.draft, config());
            check_disabled(Path::new(""), Some(&file.0)).unwrap();
            ctl.execute(Request::Disable).unwrap();
        }
    }

    #[test]
    fn committed_save_survives_failed_snapshot_and_oversized_runtime_data() {
        let file = Fixture::new();
        engine::TEST_COMMAND.set(|_, _| bail!("no snapshot"));
        let mut ctl = Controller::new(file.0.clone(), true).unwrap();
        ctl.disk.state.active = Some(Config::default());
        let Response::Status(mut status) = ctl
            .execute(Request::Save {
                revision: 0,
                config: config(),
            })
            .unwrap()
        else {
            panic!()
        };
        assert_eq!(status.state.revision, 1);
        assert!(status.warnings.iter().any(|w| w.contains("no snapshot")));
        assert!(!status.installed);
        assert!(ctl.execute(Request::Apply { revision: 1 }).is_err());
        status.warnings.push("x".repeat(MAX_RESPONSE as usize));
        let data = reply_bytes(Response::Status(status)).unwrap();
        assert!(data.len() as u64 <= MAX_RESPONSE);
        let Response::Status(ack) = serde_json::from_slice(&data).unwrap() else {
            panic!()
        };
        let disk = Controller::new(file.0.clone(), true).unwrap().disk;
        assert_eq!(ack.state.draft, disk.state.draft);
        assert_eq!(ack.state.active, disk.state.active);
        assert_eq!(ack.state.revision, 1);
        assert!(!ack.warnings.is_empty());
    }

    #[test]
    fn limits_reject_oversized_writes_before_commit() {
        let file = Fixture::new();
        check_disabled(Path::new(""), Some(&file.0)).unwrap();
        let mut disk = Disk::default();
        store(&file.0, &disk).unwrap();
        disk.dns
            .insert("x".repeat(MAX_FILE as usize), Default::default());
        assert!(store(&file.0, &disk).is_err());
        assert!(load::<Disk>(&file.0).unwrap().unwrap().dns.is_empty());
        let message = "x".repeat(MAX_REQUEST as usize);
        assert!(encode(&message, MAX_REQUEST).is_err());
        assert!(encode(&message, MAX_RESPONSE).is_ok());
        fs::write(&file.0, r#"{"active":null}"#).unwrap();
        assert!(check_disabled(Path::new(""), Some(&file.0)).is_err());
    }
}
