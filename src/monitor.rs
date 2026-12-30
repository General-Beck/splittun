//! Per-generation observations only. No policy writes or outstanding work queue.
use crate::{
    engine::{Kernel, Plan, Snapshot},
    health::{Observation, State},
    model::{Config, Exit},
};
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

#[cfg(feature = "health-lab")]
#[path = "monitor_lab.rs"]
mod lab;

const STALE: Duration = Duration::from_secs(20);
mod history;
pub use history::Event;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Mode {
    #[default]
    Off,
    Routes,
    #[cfg(feature = "health-lab")]
    Lab,
}

impl Mode {
    pub fn interval(self) -> Option<Duration> {
        match self {
            Self::Off => None,
            Self::Routes => Some(Duration::from_secs(5)),
            #[cfg(feature = "health-lab")]
            Self::Lab => Some(Duration::from_secs(1)),
        }
    }

    #[cfg(feature = "health-lab")]
    pub fn validate(self, path: &std::path::Path) -> anyhow::Result<()> {
        if self == Self::Lab {
            lab::validate(path)?;
        }
        Ok(())
    }
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub(crate) struct Reading {
    pub(crate) state: State,
    pub(crate) observation: Option<Observation>,
    failure_streak: usize,
    success_streak: usize,
    pub(crate) last_checked_utc: Option<String>,
    last_full_success_utc: Option<String>,
}

#[derive(Debug, Serialize, Deserialize)]
pub(crate) struct GroupReport {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) failback: Option<crate::engine::failback::Wait>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub(crate) paused: bool,
    pub(crate) group: String,
    pub(crate) interface: String,
    pub(crate) exit: Exit,
    #[serde(flatten)]
    pub(crate) reading: Reading,
    age_seconds: Option<u64>,
    pub(crate) fresh: bool,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct Report {
    pub(crate) mode: Mode,
    pub(crate) groups: Vec<GroupReport>,
}

impl Report {
    pub fn print(&self) {
        println!(
            "{}",
            match self.mode {
                Mode::Off => tr!("Наблюдение отключено", "Monitoring is off"),
                Mode::Routes => tr!(
                    "Локальные маршруты: связь с узлами не проверяется",
                    "Local routes only: remote reachability not tested"
                ),
                #[cfg(feature = "health-lab")]
                Mode::Lab => tr!(
                    "Стенд VM: отсутствие ответов не доказывает отказ VPN",
                    "VM lab: silence does not establish a VPN failure"
                ),
            }
        );
        if self.mode != Mode::Off && self.groups.is_empty() {
            println!(
                "{}",
                tr!(
                    "Нет действующих назначений групп",
                    "No active group assignments"
                )
            );
        }
        for row in &self.groups {
            if let Some(wait) = row.failback {
                println!("{} · {}", row.group, wait.label());
            }
            if row.paused {
                println!(
                    "{} ({}) → {} · {}",
                    row.group,
                    row.interface,
                    row.exit.label(),
                    tr!("мониторинг приостановлен", "monitoring paused")
                );
                continue;
            }
            let r = &row.reading;
            let age = match (row.age_seconds, row.fresh) {
                (None, _) => tr!("ожидание опроса", "pending").into(),
                (Some(s), true) => tfmt!("{s} с назад", "{s}s ago"),
                (Some(s), false) => tfmt!("устарело, {s} с назад", "stale, {s}s ago"),
            };
            println!(
                "{} ({}) → {} · {age}",
                row.group,
                row.interface,
                row.exit.label()
            );
            println!(
                "  {}: {} · {}: {}",
                tr!("Оценка", "Assessment"),
                r.state.label(),
                tr!("Последнее наблюдение", "Last observation"),
                r.observation.map_or("-", Observation::label)
            );
            println!(
                "  {}: {} · {}: {}",
                tr!("Неудач подряд", "Consecutive failures"),
                r.failure_streak,
                tr!("Успехов подряд", "Consecutive successes"),
                r.success_streak
            );
            println!(
                "  {}: {} · {}: {}",
                tr!("Опрос UTC", "Checked UTC"),
                r.last_checked_utc.as_deref().unwrap_or("-"),
                tr!("Полный успех UTC", "Full success UTC"),
                r.last_full_success_utc.as_deref().unwrap_or("-")
            );
        }
    }
}

#[derive(Default)]
pub struct Monitor {
    pub mode: Mode,
    // Each policy generation gets a unique cancellation token, even on A → B → A.
    cancelled: Arc<AtomicBool>,
    // One current reading per assigned group, separate from the bounded journal.
    samples: BTreeMap<String, (Instant, Reading)>,
    paused: BTreeSet<String>,
    history: history::History,
}

pub struct Job {
    paused: BTreeSet<String>,
    #[cfg(feature = "health-lab")]
    mode: Mode,
    cancelled: Arc<AtomicBool>,
    config: Config,
    plan: Plan,
}

pub struct Batch {
    cancelled: Arc<AtomicBool>,
    finished: Instant,
    utc: String,
    observations: Vec<(String, Observation)>,
}

impl Monitor {
    pub fn events(&self, group: Option<&str>, before: Option<u64>, limit: usize) -> Vec<Event> {
        self.history.page(group, before, limit)
    }
    fn cancel(&mut self) {
        self.cancelled.store(true, Ordering::Release);
        self.cancelled = Arc::default();
    }
    pub fn set_paused(&mut self, paused: &BTreeSet<String>) {
        if self.paused == *paused {
            return;
        }
        self.cancel();
        for name in self.paused.symmetric_difference(paused) {
            self.samples.remove(name);
            self.history.baseline.remove(name);
        }
        self.paused.clone_from(paused);
    }
    pub fn reset(&mut self) {
        self.history.baseline.clear();
        self.reset_path();
    }
    pub fn reset_path(&mut self) {
        self.cancel();
        self.samples.clear();
    }

    pub fn job(&self, config: Option<&Config>, plan: Option<&Plan>) -> Option<Job> {
        let plan = plan?;
        if self.mode == Mode::Off || plan.exits.keys().all(|g| self.paused.contains(g)) {
            return None;
        }
        Some(Job {
            paused: self.paused.clone(),
            #[cfg(feature = "health-lab")]
            mode: self.mode,
            cancelled: self.cancelled.clone(),
            config: config?.clone(),
            plan: plan.clone(),
        })
    }

    pub fn accept(&mut self, batch: Batch) {
        if !Arc::ptr_eq(&batch.cancelled, &self.cancelled) {
            return;
        }
        for (group, obs) in batch.observations {
            let (when, r) = self
                .samples
                .entry(group.clone())
                .or_insert_with(|| (batch.finished, Reading::default()));
            if batch.finished.saturating_duration_since(*when) >= STALE {
                r.invalidate();
            }
            *when = batch.finished;
            r.state
                .observe(obs, &mut r.failure_streak, &mut r.success_streak);
            r.observation = Some(obs);
            r.last_checked_utc = Some(batch.utc.clone());
            if obs == Observation::BothReplied {
                r.last_full_success_utc = Some(batch.utc.clone());
            }
            self.history.record(group, batch.finished, &batch.utc, r);
        }
    }

    pub fn report(&self, config: Option<&Config>, plan: Option<&Plan>) -> Report {
        let mut report = Report {
            mode: self.mode,
            groups: vec![],
        };
        let (Some(config), Some(plan)) = (config, plan) else {
            return report;
        };
        if self.mode == Mode::Off {
            return report;
        }
        let now = Instant::now();
        for g in &config.groups {
            let Some(exit) = plan.exits.get(&g.name) else {
                continue;
            };
            let sample = self.samples.get(&g.name);
            let age = sample.map(|(when, _)| now.saturating_duration_since(*when));
            let fresh = age.is_some_and(|d| d < STALE);
            let mut reading = sample.map(|(_, r)| r.clone()).unwrap_or_default();
            if !fresh {
                reading.invalidate();
            }
            report.groups.push(GroupReport {
                failback: None,
                paused: self.paused.contains(&g.name),
                group: g.name.clone(),
                interface: g.interface.clone(),
                exit: exit.clone(),
                reading,
                age_seconds: age.map(|d| d.as_secs()),
                fresh,
            });
        }
        report
    }
}

impl Reading {
    fn invalidate(&mut self) {
        self.state = State::Unknown;
        self.failure_streak = 0;
        self.success_streak = 0;
    }
}

impl Job {
    // All kernel inspection, cgroup reads and optional guest I/O run without
    // the controller lock. Snapshot and plan are never used to apply policy.
    pub fn run(self) -> Batch {
        let snapshot = Snapshot::read().ok().filter(|s| {
            !self.plan.exit_changed(&self.config, s)
                && Kernel::intact(&self.plan, Some(s)).unwrap_or(false)
        });
        let observations = self
            .plan
            .exits
            .iter()
            .filter(|(name, _)| !self.paused.contains(*name))
            .map(|(name, exit)| {
                let obs = match &snapshot {
                    Some(s) => self.observe(name, exit, s),
                    None => Observation::CheckError,
                };
                (name.clone(), obs)
            })
            .collect();
        let finished = Instant::now();
        let now = time::OffsetDateTime::now_utc();
        let utc = format!(
            "{}T{:02}:{:02}:{:02}.{:03}Z",
            now.date(),
            now.hour(),
            now.minute(),
            now.second(),
            now.millisecond()
        );
        Batch {
            cancelled: self.cancelled,
            finished,
            utc,
            observations,
        }
    }

    fn observe(&self, name: &str, exit: &Exit, _snapshot: &Snapshot) -> Observation {
        use Observation::*;
        match exit {
            Exit::Blocked => return NoRoute,
            Exit::System => return System,
            _ => {}
        }
        if !self
            .config
            .rules
            .iter()
            .any(|r| r.enabled && r.group.as_deref() == Some(name) && self.plan.ready(&r.value))
        {
            return Waiting;
        }
        #[cfg(feature = "health-lab")]
        if self.mode == Mode::Lab {
            return lab::observe(self, _snapshot).unwrap_or(CheckError);
        }
        RoutePresent
    }
}

#[cfg(test)]
mod tests {
    use super::history::Condition;
    use super::*;
    use crate::engine;
    use serde_json::json;

    fn feed(m: &mut Monitor, group: &str, obs: Observation, at: Instant) {
        m.accept(Batch {
            cancelled: m.cancelled.clone(),
            finished: at,
            utc: "2026-12-30T12:00:00.000Z".into(),
            observations: vec![(group.into(), obs)],
        });
    }

    #[test]
    fn journal_uses_thresholds_and_does_not_bridge_stale_or_replaced_policies() {
        use Observation::*;
        let mut m = Monitor::default();
        let now = Instant::now();
        for obs in [
            BothReplied,
            BothReplied,
            OneSilent,
            BothSilent,
            BothSilent,
            OneSilent,
        ] {
            feed(&mut m, "A", obs, now);
        }
        assert_eq!(m.events(None, None, 20).len(), 1);
        for obs in [
            BothSilent,
            BothSilent,
            BothSilent,
            BothSilent,
            BothReplied,
            BothReplied,
        ] {
            feed(&mut m, "A", obs, now);
        }
        let events = m.events(None, None, 20);
        assert_eq!(events.len(), 3);
        assert_eq!(events[0].previous, Condition::Unconfirmed);
        assert_eq!(events[0].new, Condition::Responding);
        assert_eq!(events[1].previous, Condition::Responding);
        assert_eq!(events[1].new, Condition::Unconfirmed);
        feed(&mut m, "A", Waiting, now + STALE);
        m.reset();
        feed(&mut m, "A", RoutePresent, now + STALE);
        assert_eq!(m.events(None, None, 20).len(), 3);
        m.reset_path();
        feed(&mut m, "A", NoRoute, now + STALE);
        let event = m.events(None, None, 1).pop().unwrap();
        assert_eq!(
            (event.previous, event.new),
            (Condition::RoutePresent, Condition::NoRoute)
        );
    }

    #[test]
    fn bounded_journal_pages_filter_before_limiting() {
        let mut m = Monitor::default();
        let now = Instant::now();
        for i in 0..=55 {
            for group in ["A", "B"] {
                let obs = if i % 2 == 0 {
                    Observation::Waiting
                } else {
                    Observation::RoutePresent
                };
                feed(&mut m, group, obs, now);
            }
        }
        assert_eq!(m.events(None, None, 999).len(), 20);
        assert_eq!(m.events(None, Some(11), 20).len(), 0);
        assert_eq!(m.events(None, Some(12), 20)[0].sequence, 11);
        let page = m.events(Some("B"), Some(110), 2);
        assert_eq!(
            page.iter().map(|e| e.sequence).collect::<Vec<_>>(),
            [108, 106]
        );
        assert!(m.events(None, None, 0).is_empty());
    }

    #[test]
    fn pause_cancels_inflight_batch_but_does_not_reset_another_group() {
        let mut m = Monitor::default();
        let now = Instant::now();
        for g in ["A", "B"] {
            feed(&mut m, g, Observation::Waiting, now);
        }
        let late = Batch {
            cancelled: m.cancelled.clone(),
            finished: now,
            utc: String::new(),
            observations: vec![("A".into(), Observation::NoRoute)],
        };
        m.set_paused(&BTreeSet::from(["A".into()]));
        m.accept(late);
        assert!(!m.samples.contains_key("A"));
        assert!(m.samples.contains_key("B"));
        m.set_paused(&BTreeSet::new());
        for g in ["A", "B"] {
            feed(&mut m, g, Observation::RoutePresent, now);
        }
        let page = m.events(None, None, 20);
        assert_eq!(page.len(), 1);
        assert_eq!(page[0].group, "B");
    }

    #[test]
    fn no_route_or_local_information_never_confirms_reachability() {
        use Observation::*;
        for passive in [NoRoute, RoutePresent, Waiting, System, CheckError] {
            let (mut state, mut failures, mut successes) = (State::Responding, 2, 0);
            for _ in 0..3 {
                state.observe(passive, &mut failures, &mut successes);
            }
            assert_eq!((state, failures, successes), (State::Unknown, 0, 0));
        }
        let (mut state, mut failures, mut successes) = (State::Unknown, usize::MAX, 0);
        state.observe(BothSilent, &mut failures, &mut successes);
        assert_eq!(failures, usize::MAX);
        assert_eq!(state, State::Unconfirmed);
    }

    #[test]
    fn stale_assessment_expires_and_does_not_seed_another_streak() {
        use Observation::*;
        engine::TEST_COMMAND.set(|_, _| Ok("[]".into()));
        let config: Config = serde_json::from_value(json!({
            "groups":[{"name":"A","interface":"vpn0"},{"name":"Unused","interface":"vpn1"}],
            "rules":[{"name":"Test","kind":"app","value":"/absent.service","interface":"vpn0","group":"A"}]
        })).unwrap();
        let mut plan = engine::plan(
            &config,
            &Snapshot::read().unwrap(),
            &mut Default::default(),
            &mut Default::default(),
            true,
            &BTreeSet::new(),
        )
        .unwrap();
        plan.exits.insert("A".into(), Exit::Primary("vpn0".into()));
        let mut monitor = Monitor {
            mode: Mode::Routes,
            ..Default::default()
        };
        let old = Instant::now() - STALE;
        let submit = |m: &mut Monitor, obs, finished| {
            m.accept(Batch {
                cancelled: m.cancelled.clone(),
                finished,
                utc: "2026-12-30T12:00:00.000Z".into(),
                observations: vec![("A".into(), obs)],
            });
        };
        let report = |m: &Monitor| m.report(Some(&config), Some(&plan));
        submit(&mut monitor, BothReplied, old);
        submit(&mut monitor, BothReplied, old);
        let stale = report(&monitor);
        assert_eq!(stale.groups.len(), 1);
        let row = &stale.groups[0];
        assert!(!row.fresh && row.age_seconds.unwrap() >= STALE.as_secs());
        assert_eq!(row.reading.state, State::Unknown);
        assert_eq!(row.reading.success_streak, 0);
        assert!(row.reading.last_full_success_utc.is_some());
        submit(&mut monitor, BothReplied, Instant::now());
        assert_eq!(report(&monitor).groups[0].reading.state, State::Unknown);
        submit(&mut monitor, BothReplied, Instant::now());
        submit(&mut monitor, OneSilent, Instant::now());
        let data = serde_json::to_value(report(&monitor)).unwrap();
        assert_eq!(data["groups"][0]["state"], "responding");
        assert_eq!(data["groups"][0]["observation"], "one_silent");
        assert_eq!(data["groups"][0]["success_streak"], 0);
        assert_eq!(data["groups"][0]["fresh"], true);
        assert_eq!(monitor.samples.len(), 1);
        let cancelled = monitor.cancelled.clone();
        monitor.reset();
        assert!(cancelled.load(Ordering::Acquire));
        assert!(monitor.samples.is_empty());
    }
}
