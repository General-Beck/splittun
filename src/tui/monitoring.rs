//! Polls are read-only. F2 controls observations; F3 edits global failback timers.
mod timers;
use super::line;
use crate::{
    health::{Observation, State},
    model::{Request, Response},
    monitor::{GroupReport, Mode, Report},
    service,
};
use anyhow::{Result, anyhow};
use crossterm::{
    event::{self, KeyCode},
    style::Color,
};
use std::{
    io::Stdout,
    path::Path,
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

const PERIOD: Duration = Duration::from_secs(5);
type Reader = JoinHandle<Result<Response>>;

struct Journal {
    group: Option<String>,
    page: Option<Result<Vec<crate::monitor::Event>>>,
    selected: usize,
}

pub(super) struct Screen {
    snapshot: Option<Result<Report>>,
    selected: usize,
    next: Instant,
    pending: bool,
    history: Option<Journal>,
    confirm: Option<Request>,
    write_once: Option<Request>,
    timers: Option<Box<timers::Editor>>,
}

impl Screen {
    pub(super) fn new() -> Self {
        Self {
            snapshot: None,
            selected: 0,
            next: Instant::now(),
            pending: false,
            history: None,
            confirm: None,
            write_once: None,
            timers: None,
        }
    }

    fn rows(&self) -> &[GroupReport] {
        match &self.snapshot {
            Some(Ok(report)) => &report.groups,
            _ => &[],
        }
    }

    fn accept(&mut self, result: Result<Report>) {
        // Retain the same group across a reorder. An error replaces, rather
        // than silently extending, the last successful observation.
        if let Ok(report) = &result {
            self.selected = self
                .rows()
                .get(self.selected)
                .and_then(|old| report.groups.iter().position(|row| row.group == old.group))
                .unwrap_or_else(|| self.selected.min(report.groups.len().saturating_sub(1)));
        }
        self.snapshot = Some(result);
        self.pending = false;
        self.next = Instant::now() + PERIOD;
    }

    // True means a terminal event is ready. False requests a single redraw.
    // Only the UI thread polls the terminal. Never wait for a slow daemon on it.
    pub(super) fn wait_for_event(
        &mut self,
        socket: &Path,
        reader: &mut Option<Reader>,
    ) -> Result<bool> {
        if self.confirm.is_some()
            || (self.timers.is_some() && !self.pending && self.write_once.is_none())
        {
            // Freeze the target shown to the user until confirmation or Esc.
            return Ok(true);
        }
        loop {
            if let Some(job) = reader.take_if(|job| job.is_finished()) {
                let result = job.join().unwrap_or_else(|_| {
                    Err(anyhow!(tr!(
                        "Ошибка чтения отчёта",
                        "Failed to read report"
                    )))
                });
                if self.pending {
                    if let Some(editor) = &mut self.timers {
                        self.pending = false;
                        editor.accept(result);
                    } else if let Some(journal) = &mut self.history {
                        let page = result.and_then(|reply| match reply {
                            Response::HealthEvents(events) => Ok(events),
                            _ => Err(anyhow!(tr!(
                                "Неверный ответ службы",
                                "Unexpected service response"
                            ))),
                        });
                        let old = journal
                            .page
                            .as_ref()
                            .and_then(|p| p.as_ref().ok())
                            .and_then(|p| p.get(journal.selected))
                            .map(|e| e.sequence);
                        journal.selected = page
                            .as_ref()
                            .ok()
                            .and_then(|p| p.iter().position(|e| Some(e.sequence) == old))
                            .unwrap_or_default();
                        journal.page = Some(page);
                        self.pending = false;
                        self.next = Instant::now() + PERIOD;
                    } else {
                        self.accept(result.and_then(|reply| match reply {
                            Response::Health(report) => Ok(report),
                            _ => Err(anyhow!(tr!(
                                "Неверный ответ службы",
                                "Unexpected service response"
                            ))),
                        }));
                    }
                    return Ok(false);
                }
                // Late reply from a previous visit to this screen.
                continue;
            }
            if reader.is_some() {
                if event::poll(Duration::from_millis(50))? {
                    return Ok(true);
                }
            } else if Instant::now() >= self.next {
                let path = socket.to_owned();
                let en = crate::i18n::english();
                let request = self
                    .write_once
                    .take()
                    .unwrap_or_else(|| match &self.history {
                        Some(journal) => Request::HealthEvents {
                            group: journal.group.clone(),
                            limit: 20,
                            before: None,
                        },
                        None => Request::Health,
                    });
                match thread::Builder::new()
                    .name("tui-health".into())
                    .spawn(move || {
                        crate::i18n::with_language(en, || service::tui_health(&path, request))
                    }) {
                    Ok(job) => {
                        *reader = Some(job);
                        self.pending = true;
                    }
                    Err(error) => {
                        if let Some(editor) = &mut self.timers {
                            editor.accept(Err(error.into()));
                        } else if let Some(journal) = &mut self.history {
                            journal.page = Some(Err(error.into()));
                            self.next = Instant::now() + PERIOD;
                        } else {
                            self.accept(Err(error.into()));
                        }
                        return Ok(false);
                    }
                }
            } else if event::poll(self.next.saturating_duration_since(Instant::now()))? {
                return Ok(true);
            }
        }
    }

    pub(super) fn handle_back(&mut self, key: KeyCode) -> bool {
        matches!(key, KeyCode::Esc | KeyCode::Char('q' | 'm'))
            && self.history.is_none()
            && self.confirm.is_none()
            && self.timers.is_none()
    }
    pub(super) fn key(&mut self, key: KeyCode) {
        if let Some(editor) = &mut self.timers {
            if matches!(key, KeyCode::Esc | KeyCode::Char('q' | 'm')) {
                self.timers = None;
                self.pending = false;
                self.write_once = None;
                // Remaining times may have changed while the form was open.
                self.snapshot = None;
                self.next = Instant::now();
            } else if let Some(request) = editor.key(key) {
                self.write_once = Some(request);
                self.next = Instant::now();
            }
            return;
        }
        if self.confirm.is_some() {
            if key == KeyCode::Enter {
                self.write_once = self.confirm.take();
                self.next = Instant::now();
            } else if matches!(key, KeyCode::Esc | KeyCode::Char('q' | 'm')) {
                self.confirm = None;
            }
            return;
        }
        if let Some(journal) = &mut self.history {
            let length = journal
                .page
                .as_ref()
                .and_then(|p| p.as_ref().ok())
                .map_or(0, Vec::len);
            match key {
                KeyCode::Esc | KeyCode::Char('q' | 'm' | 'h') => {
                    self.history = None;
                    self.pending = false;
                    self.snapshot = None;
                    self.next = Instant::now();
                }
                KeyCode::Char('r') => self.next = Instant::now(),
                KeyCode::Home => journal.selected = 0,
                KeyCode::End => journal.selected = length.saturating_sub(1),
                _ => super::scroll(key, &mut journal.selected, length),
            }
            return;
        }
        let last = self.rows().len().saturating_sub(1);
        match key {
            KeyCode::F(3) | KeyCode::Char('f') => {
                self.pending = false; // Discard an outstanding health read, not its worker.
                self.timers = Some(Box::default());
                self.write_once = Some(Request::FailbackSettings);
                self.next = Instant::now();
            }
            KeyCode::Char('h') => {
                self.history = Some(Journal {
                    group: self.rows().get(self.selected).map(|g| g.group.clone()),
                    page: None,
                    selected: 0,
                });
                self.pending = false;
                self.next = Instant::now();
            }
            KeyCode::F(2)
                if !self.pending
                    && matches!(&self.snapshot,Some(Ok(report)) if report.mode==Mode::Routes) =>
            {
                if let Some(row) = self.rows().get(self.selected) {
                    self.confirm = Some(Request::SetGroupMonitor {
                        group: row.group.clone(),
                        interface: row.interface.clone(),
                        paused: !row.paused,
                    });
                }
            }
            KeyCode::Char('r') => self.next = Instant::now(),
            KeyCode::Home => self.selected = 0,
            KeyCode::End => self.selected = last,
            _ => super::scroll(key, &mut self.selected, last + 1),
        }
    }

    pub(super) fn draw(&self, out: &mut Stdout, w: usize, h: usize) -> Result<()> {
        let put = |out: &mut Stdout, y, color, s: &str| line(out, y, w, color, true, s);
        if let Some(editor) = &self.timers {
            return editor.draw(out, w, h);
        }
        if let Some(journal) = &self.history {
            put(
                out,
                0,
                Color::Cyan,
                tr!("  ИСТОРИЯ ДОСТУПНОСТИ · UTC", "  HEALTH HISTORY · UTC"),
            )?;
            put(
                out,
                1,
                Color::White,
                journal
                    .group
                    .as_deref()
                    .unwrap_or(tr!("Все группы", "All groups")),
            )?;
            put(
                out,
                h - 1,
                Color::Grey,
                tr!(
                    "  ↑↓ выбор  r обновить  Esc назад",
                    "  ↑↓ select  r refresh  Esc back"
                ),
            )?;
            put(
                out,
                h - 2,
                Color::DarkCyan,
                tr!(
                    "  Последние 20 · с запуска службы",
                    "  Latest 20 · since daemon start"
                ),
            )?;
            let entries = match &journal.page {
                None => return put(out, 3, Color::Grey, tr!("  Загрузка…", "  Loading…")),
                Some(Err(e)) => return put(out, 3, Color::Yellow, &e.to_string()),
                Some(Ok(entries)) => entries,
            };
            if entries.is_empty() {
                return put(out, 3, Color::Grey, tr!("  Нет записей", "  No entries"));
            }
            let stride = if w >= 80 { 3 } else { 4 };
            let visible = (h - 5) / stride;
            let first = journal.selected / visible * visible;
            for (i, e) in entries.iter().enumerate().skip(first).take(visible) {
                let y = 3 + (i - first) * stride;
                let tone = if i == journal.selected {
                    Color::Cyan
                } else {
                    Color::White
                };
                put(out, y, tone, &format!("  #{}  {}", e.sequence, e.timestamp))?;
                put(out, y + 1, Color::Grey, &e.group)?;
                if stride == 3 {
                    put(
                        out,
                        y + 2,
                        tone,
                        &format!("  {} → {}", e.previous.label(), e.new.label()),
                    )?;
                } else {
                    put(out, y + 2, Color::Grey, e.previous.label())?;
                    put(out, y + 3, tone, &format!("→ {}", e.new.label()))?;
                }
            }
            return Ok(());
        }
        if let Some(Request::SetGroupMonitor {
            group,
            interface,
            paused,
        }) = &self.confirm
        {
            put(
                out,
                0,
                Color::Cyan,
                tr!("  НАСТРОЙКИ МОНИТОРИНГА", "  MONITOR SETTINGS"),
            )?;
            put(out, 2, Color::White, group)?;
            put(out, 3, Color::Grey, interface)?;
            put(
                out,
                5,
                Color::Yellow,
                if *paused {
                    tr!("Приостановить мониторинг?", "Pause monitoring?")
                } else {
                    tr!("Возобновить мониторинг?", "Resume monitoring?")
                },
            )?;
            return put(
                out,
                h - 1,
                Color::Grey,
                tr!("Enter сохранить · Esc отменить", "Enter save · Esc cancel"),
            );
        }
        put(
            out,
            0,
            Color::Cyan,
            tr!(
                "  МОНИТОРИНГ ГРУПП  · F3 возврат",
                "  GROUP MONITOR  · F3 failback"
            ),
        )?;
        put(
            out,
            h - 1,
            Color::Grey,
            tr!(
                "  ↑↓ выбор  r обновить  Esc назад",
                "  ↑↓ select  r refresh  Esc back"
            ),
        )?;
        put(
            out,
            h - 2,
            Color::DarkCyan,
            if matches!(&self.snapshot, Some(Ok(report)) if report.mode == Mode::Routes && !report.groups.is_empty())
            {
                tr!(
                    "  Авто 5 с · h журнал · F2 настройки",
                    "  Auto 5s · h history · F2 settings"
                )
            } else {
                tr!("  Авто 5 с · h журнал", "  Auto 5s · h history")
            },
        )?;
        let report = match &self.snapshot {
            None => return put(out, 2, Color::Grey, tr!("  Загрузка…", "  Loading…")),
            Some(Err(error)) => {
                put(
                    out,
                    2,
                    Color::Yellow,
                    tr!("  Нет данных мониторинга", "  Monitoring unavailable"),
                )?;
                return put(out, 3, Color::Grey, &format!("  {error}"));
            }
            Some(Ok(report)) => report,
        };
        let note = match report.mode {
            Mode::Off => {
                put(
                    out,
                    2,
                    Color::Yellow,
                    tr!("  Мониторинг выключен", "  Monitoring is off"),
                )?;
                return put(
                    out,
                    3,
                    Color::Grey,
                    tr!(
                        "  Параметр демона: --monitor-routes",
                        "  Daemon option: --monitor-routes"
                    ),
                );
            }
            Mode::Routes => tr!(
                "  Связь с узлами не проверяется",
                "  Remote reachability not tested"
            ),
            #[cfg(feature = "health-lab")]
            Mode::Lab => tr!(
                "  Стенд VM · проверка отклика",
                "  VM lab · response checks"
            ),
        };
        let rows = &report.groups;
        if let Some(wait) = rows.get(self.selected).and_then(|r| r.failback) {
            let short = tfmt!(
                "  Пауза {} с · стабильность {} с",
                "  Hold {}s · stability {}s",
                wait.delay_left,
                wait.stable_left
            );
            put(out, 1, Color::Yellow, &short)?;
        } else {
            put(out, 1, Color::Grey, note)?;
        }
        if rows.is_empty() {
            return put(
                out,
                3,
                Color::Grey,
                tr!(
                    "  Нет активных назначений групп",
                    "  No active group assignments"
                ),
            );
        }
        let count = format!("{}/{}", self.selected + 1, rows.len());
        put(
            out,
            2,
            Color::DarkCyan,
            &tfmt!(
                "  {count} · Последняя проверка (UTC)",
                "  {count} · Last check (UTC)"
            ),
        )?;
        let wide = w >= 80;
        let stride = if wide { 2 } else { 4 };
        let visible = (h - 5) / stride;
        let first = (self.selected / visible) * visible;
        for (i, row) in rows.iter().enumerate().skip(first).take(visible) {
            let y = 3 + (i - first) * stride;
            let (marker, color) = if i == self.selected {
                ("›", Color::Cyan)
            } else {
                (" ", Color::White)
            };
            let exit = row.exit.label();
            let (label, tone) = assessment(row);
            let time = row
                .reading
                .last_checked_utc
                .as_deref()
                .and_then(|utc| utc.get(..19))
                .map(|utc| utc.replace('T', " "))
                .unwrap_or_else(|| "-".into());
            if wide {
                put(
                    out,
                    y,
                    color,
                    &format!("{marker} {} ({}) → {exit}", row.group, row.interface),
                )?;
                put(out, y + 1, tone, &format!("  {time}  ·  {label}"))?;
            } else {
                put(out, y, color, &format!("{marker} {}", row.group))?;
                put(out, y + 1, Color::Grey, &format!("  {exit}"))?;
                put(out, y + 2, tone, &format!("  {label}"))?;
                put(out, y + 3, Color::Grey, &format!("  {time}"))?;
            }
        }
        Ok(())
    }
}

fn assessment(row: &GroupReport) -> (&'static str, Color) {
    if row.paused {
        return (
            tr!("Мониторинг приостановлен", "Monitoring paused"),
            Color::Grey,
        );
    }
    if row.reading.last_checked_utc.is_none() {
        return (
            tr!("Ожидание проверки", "Awaiting first check"),
            Color::Grey,
        );
    }
    if !row.fresh {
        return (tr!("Данные устарели", "Stale data"), Color::Yellow);
    }
    match row.reading.observation {
        Some(Observation::RoutePresent) => (
            tr!("Локальный маршрут есть", "Local route present"),
            Color::Cyan,
        ),
        Some(Observation::NoRoute) => (Observation::NoRoute.label(), Color::Red),
        Some(Observation::CheckError) => (Observation::CheckError.label(), Color::Yellow),
        Some(obs @ (Observation::System | Observation::Waiting)) => (obs.label(), Color::Grey),
        None => (State::Unknown.label(), Color::Grey),
        Some(Observation::BothReplied | Observation::OneSilent | Observation::BothSilent) => (
            row.reading.state.label(),
            match row.reading.state {
                State::Responding => Color::Green,
                State::Unconfirmed => Color::Yellow,
                State::Unknown => Color::Grey,
            },
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn sample(name: &str) -> GroupReport {
        serde_json::from_value(json!({
            "group":name, "interface":"vpn0", "exit":{"mode":"primary","interface":"vpn0"},
            "state":"unknown", "observation":"route_present", "fresh":true,
            "failure_streak":0, "success_streak":0, "age_seconds":1,
            "last_checked_utc":"2026-12-30T10:11:12.000Z","last_full_success_utc":null
        }))
        .unwrap()
    }

    #[test]
    fn monitoring_never_promotes_a_local_route_or_stale_result() {
        let mut row = sample("Full");
        row.reading.state = State::Responding;
        for (obs, tone) in [
            (Observation::RoutePresent, Color::Cyan),
            (Observation::Waiting, Color::Grey),
            (Observation::System, Color::Grey),
            (Observation::NoRoute, Color::Red),
            (Observation::CheckError, Color::Yellow),
            (Observation::BothReplied, Color::Green),
        ] {
            row.reading.observation = Some(obs);
            assert_eq!(assessment(&row).1, tone);
        }
        row.fresh = false;
        assert_eq!(assessment(&row).1, Color::Yellow);
        row.reading.last_checked_utc = None;
        assert_eq!(assessment(&row).1, Color::Grey);
    }

    #[test]
    fn monitoring_clamps_selection_and_clears_results_on_failure() {
        let mut screen = Screen::new();
        let report = |n| Report {
            mode: Mode::Routes,
            groups: (0..n).map(|i| sample(&format!("g{i}"))).collect(),
        };
        screen.accept(Ok(report(16)));
        screen.key(KeyCode::PageDown);
        assert_eq!(screen.selected, 8);
        screen.key(KeyCode::End);
        assert_eq!(screen.selected, 15);
        screen.accept(Ok(report(2)));
        assert_eq!(screen.selected, 1);
        screen.accept(Err(anyhow!("unavailable")));
        assert!(screen.rows().is_empty());
        screen.accept(Ok(report(0)));
        assert_eq!(screen.selected, 0);
        screen.key(KeyCode::Down);
        assert_eq!(screen.selected, 0);
    }
}
