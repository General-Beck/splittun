use crate::{desktop, model::*, service};
use anyhow::{Context, Result, bail, ensure};
use crossterm::{
    cursor::{Hide, MoveTo, Show},
    event::{self, Event, KeyCode, KeyEvent, KeyEventKind, KeyModifiers},
    execute, queue,
    style::{Attribute, Color, Print, ResetColor, SetAttribute, SetForegroundColor},
    terminal::{self, Clear, ClearType, EnterAlternateScreen, LeaveAlternateScreen},
};
use std::{
    collections::BTreeSet,
    io::{self, Stdout, Write},
    path::Path,
};

mod monitoring;

struct Restore;
impl Drop for Restore {
    fn drop(&mut self) {
        let _ = terminal::disable_raw_mode();
        let _ = execute!(io::stdout(), Show, LeaveAlternateScreen);
    }
}

/// Selection kept while the user visits the gateway and network screens.
#[derive(Clone, Default)]
struct Picker {
    row: usize,
    target: usize,
    chosen: BTreeSet<String>,
    direct: BTreeSet<Direct>,
}

fn known_networks(state: &Status, pick: &Picker) -> Vec<Direct> {
    let iface = state.interfaces.get(pick.target).map(|i| i.name.as_str());
    let offered = state
        .interfaces
        .iter()
        .filter(|i| {
            i.kind != "veth"
                && (state.networks.iter().any(|d| d.interface == i.name)
                    || i.kind == "bridge"
                    || i.kind == "ethernet"
                    || i.name.starts_with("zt"))
        })
        .map(|i| Direct::auto(&i.name));
    offered
        .chain(pick.direct.iter().cloned())
        .filter(|d| Some(d.interface.as_str()) != iface)
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect()
}

fn network_label(state: &Status, d: &Direct) -> String {
    let found = state
        .networks
        .iter()
        .filter(|i| i.interface == d.interface)
        .count();
    let hint = if d.network.is_some() {
        tr!("фиксированная сеть", "fixed network").to_owned()
    } else if found == 0 {
        tr!("ожидание сети", "waiting for network").into()
    } else {
        tfmt!("авто · подсетей: {found}", "auto · subnets: {found}")
    };
    format!("{} · {hint}", d.label())
}

enum Mode {
    List,
    Target {
        scope: crate::targets::Scope,
        entries: Vec<crate::targets::Unit>,
        text: String,
        row: usize,
        dev: usize,
    },
    Monitoring(monitoring::Screen),
    About {
        offset: usize,
    },
    Edit {
        index: Option<usize>,
        rule: Rule,
        field: usize,
    },
    Preview {
        lines: Vec<String>,
        offset: usize,
    },
    Diagnostics {
        lines: Vec<String>,
        offset: usize,
    },
    Trace {
        path: String,
        address: String,
        result: String,
    },
    Interfaces {
        offset: usize,
    },
    Apps {
        items: Vec<desktop::Item>,
        pick: Picker,
    },
    Networks {
        row: usize,
        manual: String,
        pick: Picker,
    },
    Groups {
        row: usize,
        name: String,
        pick: Picker,
    },
    Gateway {
        options: Vec<Gateway>,
        row: usize,
        manual: String,
        pick: Picker,
    },
    Confirm {
        text: &'static str,
        request: Request,
    },
}

struct Ui {
    state: Status,
    row: usize,
    mode: Mode,
    notice: String,
}

fn line(
    out: &mut Stdout,
    y: usize,
    width: usize,
    color: Color,
    bold: bool,
    value: &str,
) -> Result<()> {
    let text: String = value
        .chars()
        .flat_map(char::escape_debug)
        // Unicode should display as itself; filter controls rather than escaping ordinary characters.
        .collect();
    let clipped: String = text.chars().take(width.saturating_sub(1)).collect();
    queue!(
        out,
        MoveTo(0, y as u16),
        SetForegroundColor(color),
        SetAttribute(if bold {
            Attribute::Bold
        } else {
            Attribute::Reset
        }),
        Print(clipped),
        SetAttribute(Attribute::Reset),
        ResetColor
    )?;
    Ok(())
}

impl Ui {
    fn draw(&self, out: &mut Stdout) -> Result<()> {
        let (w, h) = terminal::size()?;
        let (w, h) = (usize::from(w), usize::from(h));
        queue!(out, Clear(ClearType::All))?;
        if h < 12 || w < 40 {
            line(
                out,
                0,
                w,
                Color::Yellow,
                true,
                tr!(
                    "Увеличьте терминал до 40×12. Esc / q: выход.",
                    "Resize to 40×12. Esc / q: quit."
                ),
            )?;
            out.flush()?;
            return Ok(());
        }
        if let Mode::Monitoring(screen) = &self.mode {
            screen.draw(out, w, h)?;
            out.flush()?;
            return Ok(());
        }
        let l = |out: &mut Stdout, y, color, bright, s: &str| line(out, y, w, color, bright, s);
        l(
            out,
            0,
            Color::Cyan,
            true,
            tr!(
                "  SPLITTUN / РАЗДЕЛЬНАЯ МАРШРУТИЗАЦИЯ",
                "  SPLITTUN / SPLIT TUNNELING"
            ),
        )?;
        let state = match (
            self.state.mode.as_str(),
            self.state.state.active.is_some(),
            self.state.installed,
        ) {
            ("demo", _, _) => tr!("ДЕМОРЕЖИМ: сеть не меняется", "DEMO: no network changes"),
            (_, true, true) => tr!("ПОЛИТИКА ВКЛЮЧЕНА", "POLICY ENABLED"),
            (_, true, false) => tr!("ПОЛИТИКА НЕ ВОССТАНОВЛЕНА", "POLICY NOT RESTORED"),
            (_, false, _) => tr!("ПОЛИТИКА ВЫКЛЮЧЕНА", "POLICY DISABLED"),
        };
        l(
            out,
            1,
            Color::Grey,
            false,
            &tfmt!(
                "  {state}  |  Черновик #{}  |  {}",
                "  {state}  |  Draft #{}  |  {}",
                self.state.state.revision,
                if self.state.state.active.as_ref() == Some(&self.state.state.draft) {
                    tr!(
                        "Совпадает с действующей конфигурацией",
                        "Matches active configuration"
                    )
                } else {
                    tr!("Не применён", "Not applied")
                }
            ),
        )?;
        match &self.mode {
            Mode::Monitoring(_) => unreachable!(),
            Mode::Target {
                scope,
                entries,
                text,
                row,
                dev,
            } => {
                use crate::targets::Scope;
                let heading = match scope {
                    Scope::File => tr!("Исполняемый файл", "Executable file"),
                    Scope::System => tr!("Системные службы", "System services"),
                    Scope::User => tr!("Службы пользователя", "User services"),
                };
                l(out, 3, Color::Cyan, true, &format!("  {heading}  ·  Tab"))?;
                let name = self
                    .state
                    .interfaces
                    .iter()
                    .filter(|i| i.up && i.name != "lo")
                    .nth(*dev)
                    .map(|i| self.state.state.draft.label(&i.name))
                    .unwrap_or_else(|| {
                        tr!("Нет активных интерфейсов", "No active interfaces").into()
                    });
                l(out, 4, Color::White, true, &format!("  ← {name} →"))?;
                if *scope == Scope::File {
                    l(
                        out,
                        5,
                        Color::Grey,
                        false,
                        tr!(
                            "  Полный путь, например /opt/client",
                            "  Absolute path, e.g. /opt/client"
                        ),
                    )?;
                    let skip = text.chars().count().saturating_sub(w.saturating_sub(5));
                    l(
                        out,
                        6,
                        Color::White,
                        true,
                        &format!("  {}▏", text.chars().skip(skip).collect::<String>()),
                    )?;
                } else {
                    let visible = h.saturating_sub(9).max(1);
                    let first = (row + 1).saturating_sub(visible);
                    if entries.is_empty() {
                        l(
                            out,
                            5,
                            Color::Grey,
                            false,
                            tr!("  Нет подходящих служб", "  No eligible services"),
                        )?;
                    }
                    for (n, u) in entries.iter().enumerate().skip(first).take(visible) {
                        l(
                            out,
                            5 + n - first,
                            if n == *row { Color::Cyan } else { Color::White },
                            n == *row,
                            &format!(
                                "{} {}  {}",
                                if n == *row { "›" } else { " " },
                                u.name,
                                u.group
                            ),
                        )?;
                    }
                }
                l(
                    out,
                    h - 4,
                    Color::Grey,
                    false,
                    tr!(
                        "  Tab тип  ↑↓ служба  ←→ выход  F5 обновить",
                        "  Tab type  ↑↓ service  ←→ interface  F5 reload"
                    ),
                )?;
                l(
                    out,
                    h - 3,
                    Color::Grey,
                    false,
                    tr!(
                        "  Enter в черновик  Esc назад",
                        "  Enter save draft  Esc back"
                    ),
                )?;
            }
            Mode::List | Mode::Confirm { .. } => {
                l(
                    out,
                    3,
                    Color::DarkCyan,
                    true,
                    tr!(
                        "  №   ПРАВИЛО / УСЛОВИЕ → ИНТЕРФЕЙС",
                        "  #   RULE / CONDITION → INTERFACE"
                    ),
                )?;
                let visible = h.saturating_sub(9).max(1);
                let first = self.row.saturating_add(1).saturating_sub(visible);
                for (n, r) in self
                    .state
                    .state
                    .draft
                    .rules
                    .iter()
                    .enumerate()
                    .skip(first)
                    .take(visible)
                {
                    let label = format!(
                        "{} {:02} {} {} · {}: {} → {}{}",
                        if n == self.row { "›" } else { " " },
                        n + 1,
                        if r.enabled { "+" } else { "-" },
                        r.name,
                        r.kind.label(),
                        r.value,
                        r.interface,
                        if r.direct.is_empty() {
                            String::new()
                        } else {
                            tfmt!(" (+ сетей: {})", " (+ networks: {})", r.direct.len())
                        }
                    );
                    l(
                        out,
                        4 + n - first,
                        if n == self.row {
                            Color::Cyan
                        } else {
                            Color::White
                        },
                        n == self.row,
                        &label,
                    )?;
                }
                if self.state.state.draft.rules.is_empty() {
                    l(
                        out,
                        4,
                        Color::Grey,
                        false,
                        tr!(
                            "  Пока нет правил. Нажмите n, чтобы добавить первое.",
                            "  No rules yet. Press n to add one."
                        ),
                    )?;
                }
                if let Mode::Confirm { text, .. } = self.mode {
                    l(out, h - 4, Color::Yellow, true, text)?;
                    l(
                        out,
                        h - 3,
                        Color::White,
                        false,
                        tr!(
                            "  Enter — подтвердить  /  Esc — отменить",
                            "  Enter: confirm  /  Esc: cancel"
                        ),
                    )?;
                } else {
                    l(
                        out,
                        h - 4,
                        Color::Grey,
                        false,
                        tr!(
                            "  s путь/службы  m мониторинг  F1/?  n новое  e правка  d удалить  Space ±  [ ]",
                            "  s path/services  m monitor  F1/?  n new  e edit  d delete  Space ±  [ ]"
                        ),
                    )?;
                    l(
                        out,
                        h - 3,
                        Color::Grey,
                        false,
                        tr!(
                            "  h выходы  t маршрут  g приложения  i сеть  p план  a вкл  x выкл  r обновить  q выход",
                            "  h exits  t route  g apps  i network  p preview  a apply  x disable  r refresh  q quit"
                        ),
                    )?;
                }
            }
            Mode::Edit { rule, field, .. } => {
                let items = [
                    (tr!("Имя", "Name"), rule.name.as_str()),
                    (tr!("Тип", "Type"), rule.kind.label()),
                    (tr!("Значение", "Value"), &rule.value),
                    (tr!("Интерфейс", "Interface"), &rule.interface),
                    (
                        tr!("Включено", "Enabled"),
                        if rule.enabled {
                            tr!("Да", "Yes")
                        } else {
                            tr!("Нет", "No")
                        },
                    ),
                ];
                for (i, (name, value)) in items.iter().enumerate() {
                    l(
                        out,
                        3 + i,
                        if i == *field {
                            Color::Cyan
                        } else {
                            Color::White
                        },
                        i == *field,
                        &format!(
                            "{} {name}: {value}{}",
                            if i == *field { "›" } else { " " },
                            if i == *field && matches!(i, 0 | 2) {
                                "_"
                            } else {
                                ""
                            }
                        ),
                    )?;
                }
                l(
                    out,
                    h - 4,
                    Color::Yellow,
                    false,
                    match rule.kind {
                        Kind::Network => tr!(
                            "  Пример: 192.0.2.0/24 или 2001:db8::/32",
                            "  Example: 192.0.2.0/24 or 2001:db8::/32"
                        ),
                        Kind::Domain => tr!(
                            "  Пример: example.org (не URL; без *. )",
                            "  Example: example.org (no URL or *.)"
                        ),
                        Kind::App => tr!(
                            "  Путь из: splittun prepare firefox",
                            "  Use the path from: splittun prepare firefox"
                        ),
                    },
                )?;
                l(
                    out,
                    h - 3,
                    Color::Grey,
                    false,
                    tr!(
                        "  ↑↓ / Tab поле  ←→ выбор  Ctrl+U очистить  Enter сохранить  Esc отменить",
                        "  ↑↓ / Tab field  ←→ select  Ctrl+U clear  Enter save  Esc cancel"
                    ),
                )?;
            }
            Mode::About { offset } => {
                l(out, 3, Color::Cyan, true, tr!("  О ПРОГРАММЕ", "  ABOUT"))?;
                let text = crate::about::description();
                for (i, s) in text.lines().skip(*offset).take(h - 8).enumerate() {
                    l(
                        out,
                        i + 4,
                        Color::White,
                        i == 0 && *offset == 0,
                        &format!("  {s}"),
                    )?;
                }
                l(
                    out,
                    h - 3,
                    Color::Grey,
                    false,
                    tr!("  ↑↓ прокрутка  Esc назад", "  ↑↓ scroll  Esc back"),
                )?;
            }
            Mode::Trace {
                path,
                address,
                result,
            } => {
                l(
                    out,
                    3,
                    Color::Cyan,
                    true,
                    tr!(
                        "  МАРШРУТ · ДЕЙСТВУЮЩАЯ ПОЛИТИКА",
                        "  ROUTE · ACTIVE POLICY"
                    ),
                )?;
                l(out, 4, Color::White, false, path)?;
                l(out, 5, Color::White, true, &format!("IP: {address}_"))?;
                l(out, 6, Color::Yellow, false, result)?;
                l(
                    out,
                    h - 3,
                    Color::Grey,
                    false,
                    tr!(
                        "  Enter поиск без отправки пакетов  Esc назад",
                        "  Enter lookup without sending packets  Esc back"
                    ),
                )?;
            }
            Mode::Preview { lines, offset } | Mode::Diagnostics { lines, offset } => {
                l(
                    out,
                    3,
                    Color::Cyan,
                    true,
                    if matches!(self.mode, Mode::Diagnostics { .. }) {
                        tr!("  ВЫХОДЫ И ПОСЛЕДНИЕ СМЕНЫ", "  EXITS AND LAST CHANGES")
                    } else {
                        tr!(
                            "  ПЛАН / БЕЗ ИЗМЕНЕНИЙ СЕТИ",
                            "  PREVIEW / NO NETWORK CHANGES"
                        )
                    },
                )?;
                for (i, s) in lines.iter().skip(*offset).take(h - 8).enumerate() {
                    l(out, i + 4, Color::White, false, s)?;
                }
                l(
                    out,
                    h - 3,
                    Color::Grey,
                    false,
                    tr!(
                        "  ↑↓ / PgUp / PgDn прокрутка  Esc назад",
                        "  ↑↓ / PgUp / PgDn scroll  Esc back"
                    ),
                )?;
            }
            Mode::Interfaces { offset } => {
                l(
                    out,
                    3,
                    Color::Cyan,
                    true,
                    tr!(
                        "  ИНТЕРФЕЙСЫ / МАРШРУТЫ ПО УМОЛЧАНИЮ",
                        "  INTERFACES / DEFAULT ROUTES"
                    ),
                )?;
                for (i, inf) in self
                    .state
                    .interfaces
                    .iter()
                    .skip(*offset)
                    .take(h - 8)
                    .enumerate()
                {
                    let addr = inf
                        .ipv4
                        .iter()
                        .chain(&inf.ipv6)
                        .cloned()
                        .collect::<Vec<_>>()
                        .join(", ");
                    l(
                        out,
                        i + 4,
                        Color::White,
                        false,
                        &format!(
                            "  {}  {}  {}  {}{}  {addr}",
                            inf.name,
                            inf.kind,
                            if inf.up { "UP" } else { "DOWN" },
                            if inf.default4 { "v4 " } else { "" },
                            if inf.default6 { "v6" } else { "" }
                        ),
                    )?;
                }
                l(
                    out,
                    h - 3,
                    Color::Grey,
                    false,
                    tr!(
                        "  ↑↓ / PgUp / PgDn прокрутка  Esc назад",
                        "  ↑↓ / PgUp / PgDn scroll  Esc back"
                    ),
                )?;
            }
            Mode::Networks { .. } | Mode::Groups { .. } => {}
            Mode::Apps { items, pick } => {
                let Picker {
                    row,
                    target,
                    chosen,
                    direct,
                } = pick;
                let iface = self
                    .state
                    .interfaces
                    .get(*target)
                    .map(|i| i.name.as_str())
                    .unwrap_or(tr!("нет интерфейса", "no interface"));
                let gateway = self
                    .state
                    .state
                    .draft
                    .gateways
                    .get(iface)
                    .map(|g| tfmt!(" через {g}", " via {g}"))
                    .unwrap_or_default();
                l(
                    out,
                    3,
                    Color::Cyan,
                    true,
                    &tfmt!(
                        "  ПРИЛОЖЕНИЯ · {iface}{gateway} · Доп. сетей: {} · Отмечено: {}",
                        "  APPS · {iface}{gateway} · Extra networks: {} · Selected: {}",
                        direct.len(),
                        chosen.len()
                    ),
                )?;
                let visible = h.saturating_sub(9).max(1);
                let first = row.saturating_add(1).saturating_sub(visible);
                for (n, item) in items.iter().enumerate().skip(first).take(visible) {
                    let draft = item.draft_interface.as_deref().unwrap_or("—");
                    let active = item.active_interface.as_deref().unwrap_or("—");
                    let draft = item.draft_group.as_deref().unwrap_or(draft);
                    let active = item.active_group.as_deref().unwrap_or(active);
                    let label = tfmt!(
                        "{} [{}] {}{}  |  черн.: {draft}{}  актив.: {active}{}{}",
                        "{} [{}] {}{}  |  draft: {draft}{}  active: {active}{}{}",
                        if n == *row { "›" } else { " " },
                        if chosen.contains(&item.id) { "×" } else { " " },
                        item.name,
                        if item.autostart {
                            tr!(" [авто]", " [auto]")
                        } else {
                            ""
                        },
                        plus(&item.draft_direct),
                        plus(&item.active_direct),
                        if item.unavailable.is_some() {
                            tr!("  (запуск недоступен)", "  (launch unavailable)")
                        } else if item.outside && item.active_interface.is_some() {
                            tr!("  (открыто без SplitTun)", "  (opened outside SplitTun)")
                        } else if item.running {
                            tr!("  (работает)", "  (running)")
                        } else {
                            ""
                        }
                    );
                    l(
                        out,
                        4 + n - first,
                        if n == *row { Color::Cyan } else { Color::White },
                        n == *row,
                        &label,
                    )?;
                }
                if items.is_empty() {
                    l(
                        out,
                        4,
                        Color::Grey,
                        false,
                        tr!(
                            "  Графические приложения не найдены.",
                            "  No desktop apps found."
                        ),
                    )?;
                }
                l(
                    out,
                    h - 4,
                    Color::Grey,
                    false,
                    tr!(
                        "  ↑↓ строка  Space отметка  ←→ интерфейс  Enter назначить  d снять",
                        "  ↑↓ move  Space select  ←→ interface  Enter assign  d unassign"
                    ),
                )?;
                l(
                    out,
                    h - 3,
                    Color::Grey,
                    false,
                    #[cfg(feature = "desktop")]
                    tr!(
                        "  p группы  n сети  w шлюз  l запуск  a автозапуск  r обновить  Esc назад",
                        "  p groups  n networks  w gateway  l launch  a autostart  r refresh  Esc back"
                    ),
                    #[cfg(not(feature = "desktop"))]
                    tr!(
                        "  p группы  n сети  w шлюз  l запуск  r обновить  Esc назад",
                        "  p groups  n networks  w gateway  l launch  r refresh  Esc back"
                    ),
                )?;
            }
            Mode::Gateway {
                options,
                row,
                manual,
                pick,
            } => {
                let iface = self
                    .state
                    .interfaces
                    .get(pick.target)
                    .map(|i| i.name.as_str())
                    .unwrap_or_default();
                let saved = self.state.state.draft.gateways.get(iface);
                l(
                    out,
                    3,
                    Color::Cyan,
                    true,
                    &tfmt!(
                        "  ШЛЮЗ IPv4 · {iface} · В черновике: {}",
                        "  IPv4 GATEWAY · {iface} · Draft: {}",
                        saved.map_or(tr!("не задан", "not set").into(), ToString::to_string)
                    ),
                )?;
                let last = options.len() + 1;
                let visible = h.saturating_sub(9).max(1);
                let first = row.saturating_add(1).saturating_sub(visible);
                for n in (first..=last).take(visible) {
                    let label = if n == 0 {
                        tr!("Не задан: системные маршруты", "Not set: use system routes").into()
                    } else if n == last {
                        tfmt!("Ввести вручную: {manual}_", "Enter manually: {manual}_")
                    } else {
                        options[n - 1].label()
                    };
                    l(
                        out,
                        4 + n - first,
                        if n == *row { Color::Cyan } else { Color::White },
                        n == *row,
                        &format!("{} {label}", if n == *row { "›" } else { " " }),
                    )?;
                }
                l(
                    out,
                    h - 4,
                    Color::Grey,
                    false,
                    tr!(
                        "  Шлюз общий для всех правил интерфейса. Адрес можно сразу набрать.",
                        "  All rules for this interface share the gateway. Start typing an address."
                    ),
                )?;
                l(
                    out,
                    h - 3,
                    Color::Grey,
                    false,
                    tr!(
                        "  ↑↓ выбор  Enter сохранить в черновик  Esc назад к приложениям",
                        "  ↑↓ choose  Enter save to draft  Esc back to apps"
                    ),
                )?;
            }
        }
        if let Mode::Networks { row, manual, pick } = &self.mode {
            l(
                out,
                3,
                Color::Cyan,
                true,
                tr!(
                    "  СЕТИ, ДОСТУПНЫЕ ПРИЛОЖЕНИЯМ НАПРЯМУЮ",
                    "  NETWORKS APPS CAN REACH DIRECTLY"
                ),
            )?;
            let known = known_networks(&self.state, pick);
            let visible = h.saturating_sub(9).max(1);
            let first = row.saturating_add(1).saturating_sub(visible);
            for n in (first..=known.len()).take(visible) {
                let label = match known.get(n) {
                    Some(d) => format!(
                        "[{}] {}",
                        if pick.direct.contains(d) { "×" } else { " " },
                        network_label(&self.state, d)
                    ),
                    None => tfmt!(
                        "Дополнительно: интерфейс или сеть вручную: {manual}_",
                        "Add an interface or network manually: {manual}_"
                    ),
                };
                l(
                    out,
                    4 + n - first,
                    if n == *row { Color::Cyan } else { Color::White },
                    n == *row,
                    &format!("{} {label}", if n == *row { "›" } else { " " }),
                )?;
            }
            l(
                out,
                h - 4,
                Color::Grey,
                false,
                tr!(
                    "  Подсети определяются автоматически. DNS: системный.",
                    "  Subnets are detected automatically. DNS: system default."
                ),
            )?;
            l(
                out,
                h - 3,
                Color::Grey,
                false,
                tr!(
                    "  ↑↓ строка  Space отметка  Enter добавить/готово  Esc готово",
                    "  ↑↓ move  Space select  Enter add/done  Esc done"
                ),
            )?;
        }
        if let Mode::Groups { row, name, pick } = &self.mode {
            let title = tfmt!(
                "  ГРУППЫ · Отмечено приложений: {}",
                "  GROUPS · Selected apps: {}",
                pick.chosen.len()
            );
            l(out, 3, Color::Cyan, true, &title)?;
            let groups = &self.state.state.draft.groups;
            let visible = h.saturating_sub(9).max(1);
            let first = row.saturating_add(1).saturating_sub(visible);
            for n in (first..=groups.len()).take(visible) {
                let label = match groups.get(n) {
                    Some(g) => format!(
                        "{}: {} → {}{} · {} · {}: {}",
                        tr!("Черновик", "Draft"),
                        g.name,
                        self.state.state.draft.label(&g.interface),
                        plus(&g.direct),
                        g.fallback.label(),
                        tr!("Активно", "Active"),
                        self.state
                            .exits
                            .get(&g.name)
                            .map(Exit::label)
                            .unwrap_or_default()
                    ),
                    None => tfmt!(
                        "Новая группа из {}{}: {name}_",
                        "New group using {}{}: {name}_",
                        self.state
                            .interfaces
                            .get(pick.target)
                            .map_or("—", |i| i.name.as_str()),
                        plus(&pick.direct.iter().cloned().collect::<Vec<_>>())
                    ),
                };
                l(
                    out,
                    4 + n - first,
                    if n == *row { Color::Cyan } else { Color::White },
                    n == *row,
                    &format!("{} {label}", if n == *row { "›" } else { " " }),
                )?;
            }
            l(
                out,
                h - 4,
                Color::Grey,
                false,
                tr!(
                    "  Enter добавить отмеченные в группу; на последней строке создать группу",
                    "  Enter adds selected apps to a group or creates one on the last row"
                ),
            )?;
            l(
                out,
                h - 3,
                Color::Grey,
                false,
                tr!(
                    "  b резерв из выбора  x блок  S системная сеть  Del удалить  Esc назад",
                    "  b selected exit as backup  x block  S system routes  Del delete  Esc back"
                ),
            )?;
        }
        if let Some(warning) = self.state.warnings.first() {
            l(
                out,
                h - 2,
                Color::Yellow,
                false,
                &tfmt!(
                    "  Внимание ({}): {warning}",
                    "  Warning ({}): {warning}",
                    self.state.warnings.len()
                ),
            )?;
        }
        l(
            out,
            h - 1,
            Color::Cyan,
            false,
            &format!("  {}", self.notice),
        )?;
        out.flush()?;
        Ok(())
    }
    fn request(&mut self, socket: &Path, req: Request) -> Result<()> {
        match service::rpc(socket, req)? {
            Response::Status(s) => self.state = s,
            Response::Preview { text, warnings } => {
                self.mode = Mode::Preview {
                    lines: warnings
                        .into_iter()
                        .map(|s| format!("! {s}"))
                        .chain(text.lines().map(str::to_owned))
                        .collect(),
                    offset: 0,
                };
            }
            _ => bail!(tr!("Неверный ответ службы", "Invalid service response")),
        }
        Ok(())
    }
    fn save(&mut self, socket: &Path, draft: Config) -> Result<()> {
        self.request(
            socket,
            Request::Save {
                revision: self.state.state.revision,
                config: draft,
            },
        )?;
        self.mode = Mode::List;
        self.notice = tr!(
            "Сохранён черновик. Сеть не менялась.",
            "Draft saved. No network changes."
        )
        .into();
        Ok(())
    }
    fn on_key(&mut self, socket: &Path, key: KeyEvent) -> Result<bool> {
        if key.modifiers.contains(KeyModifiers::CONTROL) && key.code == KeyCode::Char('c') {
            return Ok(false);
        }
        if let Mode::Monitoring(screen) = &mut self.mode {
            if screen.handle_back(key.code) {
                self.mode = Mode::List;
            } else {
                screen.key(key.code);
            }
            return Ok(true);
        }
        let mut draft = self.state.state.draft.clone();
        match &mut self.mode {
            Mode::Monitoring(_) => unreachable!(),
            Mode::Target {
                scope,
                entries,
                text,
                row,
                dev,
            } => {
                use crate::targets::{self, Scope};
                let mut adapters = self
                    .state
                    .interfaces
                    .iter()
                    .filter(|i| i.up && i.name != "lo");
                match key.code {
                    KeyCode::Esc => self.mode = Mode::List,
                    KeyCode::Left => *dev = dev.saturating_sub(1),
                    KeyCode::Right => *dev = (*dev + 1).min(adapters.count().saturating_sub(1)),
                    KeyCode::Up => *row = row.saturating_sub(1),
                    KeyCode::Down => *row = (*row + 1).min(entries.len().saturating_sub(1)),
                    KeyCode::Tab | KeyCode::F(5) => {
                        if key.code == KeyCode::Tab {
                            *scope = match scope {
                                Scope::File => Scope::System,
                                Scope::System => Scope::User,
                                Scope::User => Scope::File,
                            };
                        }
                        *row = 0;
                        entries.clear();
                        self.notice.clear();
                        if *scope != Scope::File {
                            *entries = targets::units(*scope, self.state.mode == "demo")?;
                        }
                    }
                    KeyCode::Char(c)
                        if *scope == Scope::File && !c.is_control() && text.len() < 4095 =>
                    {
                        text.push(c)
                    }
                    KeyCode::Backspace if *scope == Scope::File => {
                        text.pop();
                    }
                    KeyCode::Enter => {
                        let interface = adapters
                            .nth(*dev)
                            .context(tr!("Нет интерфейса", "No interface"))?
                            .name
                            .clone();
                        let (value, expected) = if *scope == Scope::File {
                            (text.as_str(), None)
                        } else {
                            let unit = entries
                                .get(*row)
                                .context(tr!("Выберите службу", "Select a service"))?;
                            (unit.name.as_str(), Some(unit.group.as_str()))
                        };
                        self.state = targets::assign(
                            socket,
                            self.state.state.revision,
                            *scope,
                            value,
                            expected,
                            interface,
                        )?;
                        self.row = self.state.state.draft.rules.len().saturating_sub(1);
                        self.notice = if *scope == Scope::File {
                            tr!(
                                "Черновик. После применения: splittun run-path /путь/к/файлу",
                                "Draft. After apply: splittun run-path /path/to/file"
                            )
                        } else {
                            tr!(
                                "Служба добавлена в черновик. Сеть не менялась.",
                                "Service saved to draft. No network changes."
                            )
                        }
                        .into();
                        self.mode = Mode::List;
                    }
                    _ => {}
                }
            }
            Mode::List => match key.code {
                KeyCode::Char('s') => {
                    self.notice.clear();
                    self.mode = Mode::Target {
                        scope: crate::targets::Scope::File,
                        entries: Vec::new(),
                        text: String::new(),
                        row: 0,
                        dev: 0,
                    };
                }
                KeyCode::Char('m') => self.mode = Mode::Monitoring(monitoring::Screen::new()),
                KeyCode::F(1) | KeyCode::Char('?') => self.mode = Mode::About { offset: 0 },
                KeyCode::Esc | KeyCode::Char('q') => return Ok(false),
                KeyCode::Up => self.row = self.row.saturating_sub(1),
                KeyCode::Down => self.row = self.row.saturating_add(1),
                KeyCode::Char('n') => {
                    self.mode = Mode::Edit {
                        index: None,
                        rule: Rule {
                            name: String::new(),
                            value: String::new(),
                            interface: self
                                .state
                                .interfaces
                                .iter()
                                .find(|i| i.up)
                                .or(self.state.interfaces.first())
                                .map(|i| i.name.clone())
                                .unwrap_or_default(),
                            enabled: true,
                            kind: Kind::Network,
                            direct: vec![],
                            group: None,
                        },
                        field: 0,
                    };
                }
                KeyCode::Char('e') | KeyCode::Enter => {
                    if let Some(rule) = draft.rules.get(self.row) {
                        self.mode = Mode::Edit {
                            index: Some(self.row),
                            rule: rule.clone(),
                            field: 0,
                        };
                    }
                }
                KeyCode::Char('d') if self.row < draft.rules.len() => {
                    draft.rules.remove(self.row);
                    self.mode = Mode::Confirm {
                        text: tr!(
                            "  Удалить правило из черновика?",
                            "  Delete this rule from the draft?"
                        ),
                        request: Request::Save {
                            revision: self.state.state.revision,
                            config: draft,
                        },
                    };
                }
                KeyCode::Char(' ') => {
                    if let Some(r) = draft.rules.get_mut(self.row) {
                        r.enabled = !r.enabled;
                        self.save(socket, draft)?;
                    }
                }
                KeyCode::Char('[') if self.row > 0 && self.row < draft.rules.len() => {
                    draft.rules.swap(self.row, self.row - 1);
                    self.save(socket, draft)?;
                    self.row -= 1;
                }
                KeyCode::Char(']') if self.row < draft.rules.len().saturating_sub(1) => {
                    draft.rules.swap(self.row, self.row + 1);
                    self.save(socket, draft)?;
                    self.row += 1;
                }
                KeyCode::Char('p') => self.request(socket, Request::Preview)?,
                KeyCode::Char('h') => {
                    self.state = service::status(socket)?;
                    self.mode = Mode::Diagnostics {
                        lines: service::diagnostics(socket, &self.state),
                        offset: 0,
                    };
                }
                KeyCode::Char('t') => {
                    let rule = draft
                        .rules
                        .get(self.row)
                        .filter(|r| r.kind == Kind::App)
                        .ok_or_else(|| {
                            anyhow::anyhow!(tr!(
                                "Выберите правило приложения",
                                "Select an app rule"
                            ))
                        })?;
                    let index = self
                        .state
                        .state
                        .active
                        .as_ref()
                        .and_then(|c| {
                            c.rules.iter().position(|r| {
                                r.enabled && r.kind == Kind::App && r.value == rule.value
                            })
                        })
                        .ok_or_else(|| {
                            anyhow::anyhow!(tr!(
                                "Нет действующего правила приложения",
                                "No active app rule"
                            ))
                        })?;
                    self.mode = Mode::Trace {
                        path: rule.value.clone(),
                        address: String::new(),
                        result: if self.state.waiting.contains(&index) {
                            tr!(
                                "Ожидает запуска или обновления cgroup",
                                "Waiting for launch or cgroup refresh"
                            )
                            .into()
                        } else {
                            String::new()
                        },
                    };
                }
                KeyCode::Char('i') => self.mode = Mode::Interfaces { offset: 0 },
                KeyCode::Char('g') => {
                    let target = self
                        .state
                        .interfaces
                        .iter()
                        .position(|i| {
                            let name = i.name.to_ascii_lowercase();
                            i.up && (name.starts_with("zt")
                                || name.contains("amnezia")
                                || name.starts_with("awg"))
                        })
                        .unwrap_or(0);
                    self.mode = Mode::Apps {
                        items: desktop::list(&self.state),
                        pick: Picker {
                            target,
                            ..Picker::default()
                        },
                    };
                }
                KeyCode::Char('r') => {
                    self.request(socket, Request::Status)?;
                    self.notice = tr!("Состояние обновлено.", "Status refreshed.").into();
                }
                KeyCode::Char('a') => {
                    self.mode = Mode::Confirm {
                        text: tr!(
                            "  Применить черновик? Это изменит маршрутизацию.",
                            "  Apply draft? This will change routing."
                        ),
                        request: Request::Apply {
                            revision: self.state.state.revision,
                        },
                    }
                }
                KeyCode::Char('x') => {
                    self.mode = Mode::Confirm {
                        text: tr!(
                            "  Отключить маршрутизацию SplitTun?",
                            "  Disable SplitTun routing?"
                        ),
                        request: Request::Disable,
                    }
                }
                _ => {}
            },
            Mode::Edit { index, rule, field } => match key.code {
                KeyCode::Esc => self.mode = Mode::List,
                KeyCode::Up | KeyCode::BackTab => *field = (*field + 4) % 5,
                KeyCode::Down | KeyCode::Tab => *field = (*field + 1) % 5,
                KeyCode::Left | KeyCode::Right if *field == 1 => {
                    let kinds = [Kind::Network, Kind::Domain, Kind::App];
                    let i = kinds.iter().position(|k| k == &rule.kind).unwrap_or(0);
                    rule.kind = kinds[(i + if key.code == KeyCode::Left { 2 } else { 1 }) % 3];
                    rule.direct.clear();
                    rule.group = None;
                }
                KeyCode::Left | KeyCode::Right
                    if *field == 3 && !self.state.interfaces.is_empty() =>
                {
                    let n = self.state.interfaces.len();
                    let i = self
                        .state
                        .interfaces
                        .iter()
                        .position(|x| x.name == rule.interface);
                    rule.interface = self.state.interfaces[i.map_or(0, |i| {
                        (i + if key.code == KeyCode::Left { n - 1 } else { 1 }) % n
                    })]
                    .name
                    .clone();
                    // A group would replace this choice.
                    rule.group = None;
                }
                KeyCode::Left | KeyCode::Right | KeyCode::Char(' ') if *field == 4 => {
                    rule.enabled = !rule.enabled
                }
                KeyCode::Backspace if matches!(*field, 0 | 2) => {
                    if *field == 0 {
                        &mut rule.name
                    } else {
                        &mut rule.value
                    }
                    .pop();
                }
                KeyCode::Char('u')
                    if key.modifiers.contains(KeyModifiers::CONTROL) && matches!(*field, 0 | 2) =>
                {
                    if *field == 0 {
                        &mut rule.name
                    } else {
                        &mut rule.value
                    }
                    .clear()
                }
                KeyCode::Char(c) if !c.is_control() && matches!(*field, 0 | 2) => {
                    let target = if *field == 0 {
                        &mut rule.name
                    } else {
                        &mut rule.value
                    };
                    if target.len() < 512 {
                        target.push(c);
                    }
                }
                KeyCode::Enter => {
                    let row = index.unwrap_or(draft.rules.len());
                    if let Some(i) = *index {
                        let Some(current) = draft.rules.get_mut(i) else {
                            self.mode = Mode::List;
                            self.row = 0;
                            bail!(tr!("Правило больше не существует", "Rule no longer exists"));
                        };
                        *current = rule.clone();
                    } else {
                        draft.rules.push(rule.clone());
                    }
                    self.save(socket, draft)?;
                    self.row = row;
                }
                _ => {}
            },
            Mode::About { offset } => match key.code {
                KeyCode::Esc | KeyCode::Char('?') | KeyCode::Char('q') | KeyCode::F(1) => {
                    self.mode = Mode::List;
                }
                _ => scroll(
                    key.code,
                    offset,
                    crate::about::description().lines().count(),
                ),
            },
            Mode::Trace {
                path,
                address,
                result,
            } => match key.code {
                KeyCode::Esc => self.mode = Mode::List,
                KeyCode::Backspace => {
                    address.pop();
                    result.clear();
                }
                KeyCode::Char(c)
                    if address.len() < 45 && (c.is_ascii_hexdigit() || matches!(c, ':' | '.')) =>
                {
                    address.push(c);
                    result.clear();
                }
                KeyCode::Enter => {
                    *result = match address.parse() {
                        Err(_) => tr!("Укажите IP-адрес", "Enter an IP address").into(),
                        Ok(address) => match service::rpc(
                            socket,
                            Request::Route {
                                path: path.clone(),
                                address,
                            },
                        ) {
                            Ok(Response::Route(v)) => route_summary(&v),
                            Ok(_) => {
                                tr!("Неверный ответ службы", "Invalid service response").into()
                            }
                            Err(e) => format!("{e:#}"),
                        },
                    };
                }
                _ => {}
            },
            Mode::Preview { offset, lines } | Mode::Diagnostics { offset, lines } => {
                if key.code == KeyCode::Esc {
                    self.mode = Mode::List;
                } else {
                    scroll(key.code, offset, lines.len());
                }
            }
            Mode::Interfaces { offset } => {
                if key.code == KeyCode::Esc {
                    self.mode = Mode::List;
                } else {
                    scroll(key.code, offset, self.state.interfaces.len());
                }
            }
            Mode::Apps { items, pick } => match key.code {
                KeyCode::Esc => self.mode = Mode::List,
                KeyCode::Up => pick.row = pick.row.saturating_sub(1),
                KeyCode::Down => pick.row = (pick.row + 1).min(items.len().saturating_sub(1)),
                KeyCode::PageUp => pick.row = pick.row.saturating_sub(8),
                KeyCode::PageDown => pick.row = (pick.row + 8).min(items.len().saturating_sub(1)),
                KeyCode::Left | KeyCode::Right if !self.state.interfaces.is_empty() => {
                    let n = self.state.interfaces.len();
                    pick.target =
                        (pick.target + if key.code == KeyCode::Left { n - 1 } else { 1 }) % n;
                }
                KeyCode::Char(' ') => {
                    if let Some(item) = items.get(pick.row) {
                        if item.unavailable.is_some() && item.draft_interface.is_none() {
                            self.notice = item.unavailable.unwrap_or_default().into();
                        } else if !pick.chosen.remove(&item.id) {
                            // Editing one assigned application starts from its current settings.
                            if pick.chosen.is_empty()
                                && let Some(dev) = &item.draft_interface
                            {
                                pick.direct = item.draft_direct.iter().cloned().collect();
                                if let Some(i) =
                                    self.state.interfaces.iter().position(|i| &i.name == dev)
                                {
                                    pick.target = i;
                                }
                            }
                            pick.chosen.insert(item.id.clone());
                        }
                    }
                }
                KeyCode::Enter | KeyCode::Char('d') if !pick.chosen.is_empty() => {
                    let ids = pick.chosen.iter().cloned().collect::<Vec<_>>();
                    let name = if key.code == KeyCode::Char('d') {
                        None
                    } else {
                        Some(
                            self.state
                                .interfaces
                                .get(pick.target)
                                .map(|i| i.name.as_str())
                                .ok_or_else(|| {
                                    anyhow::anyhow!(tr!(
                                        "Нет выбранного интерфейса",
                                        "No interface selected"
                                    ))
                                })?,
                        )
                    };
                    let direct: Vec<_> = pick.direct.iter().cloned().collect();
                    self.state = desktop::assign(
                        socket,
                        self.state.state.revision,
                        &ids,
                        name.map(|name| desktop::Target::Interface(name, &direct)),
                    )?;
                    *items = desktop::list(&self.state);
                    pick.chosen.clear();
                    pick.direct.clear();
                    self.notice = tr!(
                        "Черновик сохранён. Esc, затем a, чтобы применить.",
                        "Draft saved. Press Esc, then a to apply."
                    )
                    .into();
                }
                KeyCode::Char('p') => {
                    self.mode = Mode::Groups {
                        row: 0,
                        name: String::new(),
                        pick: std::mem::take(pick),
                    };
                }
                KeyCode::Char('n') => {
                    self.mode = Mode::Networks {
                        row: 0,
                        manual: String::new(),
                        pick: std::mem::take(pick),
                    };
                }
                KeyCode::Char('w') => {
                    if let Some(iface) = self.state.interfaces.get(pick.target) {
                        let options = service::gateways(socket, &iface.name)?;
                        let saved = self.state.state.draft.gateways.get(&iface.name);
                        let known = saved
                            .and_then(|s| options.iter().position(|g| g.address == *s))
                            .map(|i| i + 1);
                        self.mode = Mode::Gateway {
                            row: known.unwrap_or(if saved.is_some() {
                                options.len() + 1
                            } else {
                                0
                            }),
                            manual: match (saved, known) {
                                (Some(s), None) => s.to_string(),
                                _ => String::new(),
                            },
                            options,
                            pick: std::mem::take(pick),
                        };
                    }
                }
                #[cfg(feature = "desktop")]
                KeyCode::Char('a') => {
                    if let Some(item) = items.get_mut(pick.row) {
                        crate::login::set(socket, std::slice::from_ref(&item.id), !item.autostart)?;
                        item.autostart = !item.autostart;
                        self.notice = format!(
                            "{}: {}",
                            item.name,
                            if !item.autostart {
                                tr!("только вручную", "manual launch only")
                            } else if crate::tray::autostart_enabled() {
                                tr!(
                                    "автозапуск при входе по применённому правилу",
                                    "starts at login using the applied rule"
                                )
                            } else {
                                tr!(
                                    "выбрано, но автозапуск SplitTun выключен",
                                    "selected, but SplitTun autostart is off"
                                )
                            }
                        );
                    }
                }
                KeyCode::Char('l') => {
                    if let Some(item) = items.get(pick.row) {
                        self.notice = if desktop::launch_when_closed(socket, &item.id, |_| {})? {
                            tfmt!(
                                "Закройте {}: он сам откроется через SplitTun. Не выходите из TUI.",
                                "Close {} to reopen it via SplitTun automatically. Keep the TUI open.",
                                item.name
                            )
                        } else {
                            tfmt!(
                                "Команда запуска передана: {}.",
                                "Launch request sent for {}.",
                                item.name
                            )
                        };
                    }
                }
                KeyCode::Char('r') => {
                    self.state = service::status(socket)?;
                    *items = desktop::list(&self.state);
                    pick.chosen.retain(|id| items.iter().any(|a| &a.id == id));
                }
                _ => {}
            },
            Mode::Gateway {
                options,
                row,
                manual,
                pick,
            } => {
                let last = options.len() + 1;
                match key.code {
                    KeyCode::Up => *row = row.saturating_sub(1),
                    KeyCode::Down => *row = (*row + 1).min(last),
                    KeyCode::PageUp => *row = row.saturating_sub(8),
                    KeyCode::PageDown => *row = (*row + 8).min(last),
                    KeyCode::Char(c) if (c.is_ascii_digit() || c == '.') && manual.len() < 15 => {
                        *row = last;
                        manual.push(c);
                    }
                    KeyCode::Backspace if *row == last => {
                        manual.pop();
                    }
                    KeyCode::Enter | KeyCode::Esc => {
                        if key.code == KeyCode::Enter {
                            let gateway = match *row {
                                0 => None,
                                n if n == last => Some(manual.parse().map_err(|_| {
                                    anyhow::anyhow!(tr!(
                                        "Введите адрес IPv4, например 10.55.0.245",
                                        "Enter an IPv4 address, e.g. 10.55.0.245"
                                    ))
                                })?),
                                n => Some(
                                    options
                                        .get(n - 1)
                                        .context(tr!("Шлюз недоступен", "Gateway unavailable"))?
                                        .address,
                                ),
                            };
                            let iface = self
                                .state
                                .interfaces
                                .get(pick.target)
                                .map(|i| i.name.clone())
                                .ok_or_else(|| {
                                    anyhow::anyhow!(tr!(
                                        "Нет выбранного интерфейса",
                                        "No interface selected"
                                    ))
                                })?;
                            self.state =
                                service::set_gateway(socket, &self.state, &iface, gateway)?;
                            self.notice = tr!(
                                "Шлюз сохранён в черновике. Esc, затем a, чтобы применить.",
                                "Gateway saved to draft. Press Esc, then a to apply."
                            )
                            .into();
                            pick.target = self
                                .state
                                .interfaces
                                .iter()
                                .position(|i| i.name == iface)
                                .unwrap_or(0);
                        }
                        let items = desktop::list(&self.state);
                        self.mode = Mode::Apps {
                            items,
                            pick: std::mem::take(pick),
                        };
                    }
                    _ => {}
                }
            }
            Mode::Groups { row, name, pick } => {
                let mut draft = self.state.state.draft.clone();
                let last = draft.groups.len();
                let mut leave = key.code == KeyCode::Esc;
                match key.code {
                    KeyCode::Up => *row = row.saturating_sub(1),
                    KeyCode::Down => *row = (*row + 1).min(last),
                    KeyCode::Backspace if *row == last => {
                        name.pop();
                    }
                    KeyCode::Char(c) if *row == last && !c.is_control() => name.push(c),
                    KeyCode::Char(key @ ('b' | 'x' | 'S')) if *row < last => {
                        let group = &mut draft.groups[*row];
                        group.fallback = match key {
                            'b' => Fallback::Backup(
                                self.state
                                    .interfaces
                                    .get(pick.target)
                                    .context(tr!(
                                        "Сначала выберите резервный выход",
                                        "Select a backup interface first"
                                    ))?
                                    .name
                                    .clone(),
                            ),
                            'S' => Fallback::System,
                            _ => Fallback::Block,
                        };
                        let notice = if key == 'S' {
                            tr!(
                                "Черновик: при обрыве возможен выход без VPN. Проверьте план.",
                                "Draft: traffic may leave without VPN on loss. Review the plan."
                            )
                        } else {
                            tr!(
                                "Режим обрыва сохранён в черновике",
                                "Loss policy saved to draft"
                            )
                        };
                        self.state = service::save(socket, self.state.state.revision, draft)?;
                        self.notice = notice.into();
                    }
                    KeyCode::Delete if *row < last => {
                        let group = draft.groups[*row].name.clone();
                        draft.remove_group(&group)?;
                        self.state = service::save(socket, self.state.state.revision, draft)?;
                        self.notice = tr!(
                            "Группа удалена. Назначения приложений сохранены.",
                            "Group deleted. App assignments kept."
                        )
                        .into();
                    }
                    KeyCode::Enter if *row == last => {
                        ensure!(
                            !draft.groups.iter().any(|g| g.name == name.trim()),
                            tr!(
                                "Такая группа уже есть",
                                "A group with this name already exists"
                            )
                        );
                        let iface = self.state.interfaces.get(pick.target);
                        draft.groups.push(Group {
                            fallback: Fallback::Block,
                            name: name.trim().to_owned(),
                            interface: iface
                                .context(tr!("Нет выбранного интерфейса", "No interface selected"))?
                                .name
                                .clone(),
                            direct: pick.direct.iter().cloned().collect(),
                            local_dns: vec![],
                        });
                        self.state = service::save(socket, self.state.state.revision, draft)?;
                        name.clear();
                        self.notice = tr!(
                            "Группа создана. Enter добавит в неё отмеченные.",
                            "Group created. Press Enter to add the selected apps."
                        )
                        .into();
                    }
                    KeyCode::Enter if *row < last => {
                        ensure!(
                            !pick.chosen.is_empty(),
                            tr!("Сначала отметьте приложения", "Select apps first")
                        );
                        let ids: Vec<_> = pick.chosen.iter().cloned().collect();
                        let group = &draft.groups[*row].name;
                        self.state = desktop::assign(
                            socket,
                            self.state.state.revision,
                            &ids,
                            Some(desktop::Target::Group(group)),
                        )?;
                        pick.chosen.clear();
                        pick.direct.clear();
                        self.notice = tr!(
                            "Черновик сохранён. Esc, затем a, чтобы применить.",
                            "Draft saved. Press Esc, then a to apply."
                        )
                        .into();
                        leave = true;
                    }
                    _ => {}
                }
                if leave {
                    self.mode = Mode::Apps {
                        items: desktop::list(&self.state),
                        pick: std::mem::take(pick),
                    };
                }
            }
            Mode::Networks { row, manual, pick } => {
                let known = known_networks(&self.state, pick);
                let last = known.len();
                match key.code {
                    KeyCode::Up => *row = row.saturating_sub(1),
                    KeyCode::Down => *row = (*row + 1).min(last),
                    KeyCode::Char(' ') => {
                        if let Some(d) = known.get(*row)
                            && !pick.direct.remove(d)
                        {
                            pick.direct.insert(d.clone());
                        }
                        // An unchecked manual entry disappears from the list.
                        *row = (*row).min(known_networks(&self.state, pick).len());
                    }
                    KeyCode::Char(c) if atom(&c.to_string()) || matches!(c, '/' | ':' | '@') => {
                        *row = last;
                        if manual.len() < 80 {
                            manual.push(c);
                        }
                    }
                    KeyCode::Backspace if *row == last => {
                        manual.pop();
                    }
                    KeyCode::Enter if *row == last && !manual.is_empty() => {
                        pick.direct.insert(manual.parse()?);
                        manual.clear();
                        *row = known_networks(&self.state, pick).len();
                    }
                    KeyCode::Enter | KeyCode::Esc => {
                        self.notice = tr!(
                            "Отметьте приложения и нажмите Enter, чтобы сохранить назначение.",
                            "Select apps and press Enter to save the assignment."
                        )
                        .into();
                        self.mode = Mode::Apps {
                            items: desktop::list(&self.state),
                            pick: std::mem::take(pick),
                        };
                    }
                    _ => {}
                }
            }
            Mode::Confirm { .. } => {
                if key.code == KeyCode::Esc {
                    self.mode = Mode::List;
                } else if key.code == KeyCode::Enter
                    && let Mode::Confirm { request, .. } =
                        std::mem::replace(&mut self.mode, Mode::List)
                {
                    self.request(socket, request)?;
                    self.notice = tr!("Действие выполнено.", "Action completed.").into();
                }
            }
        }
        // App assignments and refreshes can replace the draft without going
        // through request(). Clamp after all changes, including a reorder.
        self.row = self
            .row
            .min(self.state.state.draft.rules.len().saturating_sub(1));
        if let Mode::Apps { items, pick } = &mut self.mode {
            pick.row = pick.row.min(items.len().saturating_sub(1));
            pick.target = pick
                .target
                .min(self.state.interfaces.len().saturating_sub(1));
        }
        Ok(true)
    }
}

fn plus(direct: &[Direct]) -> String {
    if direct.is_empty() {
        String::new()
    } else {
        format!(" +{}", direct.len())
    }
}

fn scroll(code: KeyCode, offset: &mut usize, length: usize) {
    match code {
        KeyCode::Up => *offset = offset.saturating_sub(1),
        KeyCode::Down => *offset = (*offset + 1).min(length.saturating_sub(1)),
        KeyCode::PageUp => *offset = offset.saturating_sub(8),
        KeyCode::PageDown => *offset = (*offset + 8).min(length.saturating_sub(1)),
        _ => {}
    }
}

pub fn run(socket: &Path) -> Result<()> {
    let mut ui = Ui {
        state: service::status(socket)?,
        row: 0,
        mode: Mode::List,
        notice: tr!(
            "Первое совпадение определяет маршрут.",
            "The first matching rule determines the route."
        )
        .into(),
    };
    terminal::enable_raw_mode()?;
    let _restore = Restore;
    let mut out = io::stdout();
    execute!(out, EnterAlternateScreen, Hide)?;
    // Keep at most one in-flight read, even across rapid close/reopen cycles.
    let mut reader = None;
    loop {
        ui.draw(&mut out)?;
        if let Mode::Monitoring(screen) = &mut ui.mode
            && !screen.wait_for_event(socket, &mut reader)?
        {
            continue;
        }
        if let Event::Key(key) = event::read()?
            && key.kind != KeyEventKind::Release
        {
            match ui.on_key(socket, key) {
                Ok(false) => return Ok(()),
                Ok(true) => {}
                Err(e) => ui.notice = format!("{e:#}"),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_status() -> Status {
        Status {
            failback: Default::default(),
            exits: Default::default(),
            exit_reasons: Default::default(),
            waiting: vec![],
            state: StateFile::default(),
            interfaces: vec![],
            mode: "demo".into(),
            installed: false,
            warnings: vec![],
            networks: vec![],
        }
    }

    #[test]
    fn draft_target_picker() -> Result<()> {
        use crate::targets::Scope;
        let mut ui = Ui {
            state: test_status(),
            row: 0,
            mode: Mode::List,
            notice: String::new(),
        };
        let press = |ui: &mut Ui, code| {
            ui.on_key(
                Path::new("/unavailable"),
                KeyEvent::new(code, KeyModifiers::NONE),
            )
        };
        press(&mut ui, KeyCode::Char('s'))?;
        for c in "/opt/Мой клиент".chars() {
            press(&mut ui, KeyCode::Char(c))?;
        }
        for scope in [Scope::System, Scope::User, Scope::File] {
            press(&mut ui, KeyCode::Tab)?;
            let Mode::Target {
                scope: active,
                text,
                entries,
                ..
            } = &ui.mode
            else {
                panic!()
            };
            assert_eq!(*active, scope);
            assert_eq!(entries.is_empty(), scope == Scope::File);
            assert_eq!(text, "/opt/Мой клиент");
        }
        assert!(press(&mut ui, KeyCode::Enter).is_err());
        press(&mut ui, KeyCode::Esc)?;
        assert!(matches!(ui.mode, Mode::List));
        assert!(ui.state.state.draft.rules.is_empty());
        Ok(())
    }
    #[test]
    fn exit_history_tui_read_only_diagnostics_in_both_languages() -> Result<()> {
        let mut state = test_status();
        state.state = serde_json::from_str(include_str!("../tests/state-0.11.json"))?;
        state.installed = true;
        state.exits.insert("Work".into(), Exit::Blocked);
        state.waiting.push(0);
        let mut ui = Ui {
            state,
            row: 0,
            mode: Mode::List,
            notice: String::new(),
        };
        let draft = ui.state.state.draft.clone();
        for (en, blocked, waiting, found, error, old) in [
            (
                true,
                "blocked",
                "waiting for launch",
                "Remote reachability not tested",
                "lookup failed",
                "Update the daemon",
            ),
            (
                false,
                "заблокировано",
                "ожидает запуска",
                "Связь с узлом не проверялась",
                "Ошибка поиска",
                "Обновите службу",
            ),
        ] {
            crate::i18n::with_language(en, || -> Result<()> {
                let lines = service::diagnostics(Path::new(""), &ui.state).join("\n");
                for expected in [blocked, waiting, old, "Draft LAN"] {
                    assert!(lines.contains(expected), "{lines}");
                }
                assert!(
                    route_summary(&serde_json::json!({"kernel_interface":"vpn0"})).contains(found)
                );
                assert!(
                    route_summary(&serde_json::json!({"lookup":"unavailable"})).contains(error)
                );
                ui.on_key(
                    Path::new(""),
                    KeyEvent::new(KeyCode::Char('t'), KeyModifiers::NONE),
                )?;
                assert!(
                    matches!(&ui.mode, Mode::Trace { result, .. } if result.to_lowercase().contains(waiting))
                );
                ui.on_key(
                    Path::new(""),
                    KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE),
                )?;
                assert_eq!(ui.state.state.draft, draft);
                Ok(())
            })?;
        }
        Ok(())
    }

    #[test]
    fn network_hints_follow_language_without_changing_interface() {
        let mut status = test_status();
        let direct = Direct::auto("custom0");
        for (en, waiting, auto) in [
            (
                true,
                "custom0 · waiting for network",
                "custom0 · auto · subnets: 1",
            ),
            (
                false,
                "custom0 · ожидание сети",
                "custom0 · авто · подсетей: 1",
            ),
        ] {
            crate::i18n::with_language(en, || {
                status.networks.clear();
                assert_eq!(network_label(&status, &direct), waiting);
                status.networks.push(direct.clone());
                assert_eq!(network_label(&status, &direct), auto);
            });
        }
    }

    #[test]
    fn app_list_shrink_and_stale_rule_actions_are_safe() -> Result<()> {
        let rule = Rule {
            name: "Example".into(),
            enabled: true,
            kind: Kind::App,
            value: "example".into(),
            interface: "eth0".into(),
            direct: vec![],
            group: None,
        };
        let mut ui = Ui {
            state: test_status(),
            row: 0,
            mode: Mode::List,
            notice: String::new(),
        };
        // No action below should try to save a draft or contact a daemon.
        let press =
            |ui: &mut Ui, code| ui.on_key(Path::new(""), KeyEvent::new(code, KeyModifiers::NONE));
        for remaining in [1, 0] {
            ui.state.state.draft.rules = vec![rule.clone(); 3];
            ui.row = 2;
            ui.mode = Mode::Apps {
                items: vec![],
                pick: Picker::default(),
            };
            // Simulate a smaller draft returned by assignment or refresh.
            ui.state.state.draft.rules.truncate(remaining);
            press(&mut ui, KeyCode::Esc)?;
            assert_eq!(ui.row, 0);
            assert!(matches!(ui.mode, Mode::List));
            let draft = ui.state.state.draft.clone();
            for key in ['[', ']'] {
                press(&mut ui, KeyCode::Char(key))?;
                assert_eq!(ui.row, 0);
            }
            for key in ['[', ']', 'e', 'd', ' '] {
                ui.row = usize::MAX;
                press(&mut ui, KeyCode::Char(key))?;
                assert!(matches!(ui.mode, Mode::List));
                assert_eq!(ui.row, 0);
                assert_eq!(ui.state.state.draft, draft);
            }
        }
        Ok(())
    }
}
