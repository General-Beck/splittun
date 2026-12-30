//! Health changes are observations, not decisions about routing.
use super::{Observation, Reading, STALE, State};
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, VecDeque},
    time::Instant,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Condition {
    RoutePresent,
    NoRoute,
    Waiting,
    System,
    CheckError,
    Unknown,
    Responding,
    Unconfirmed,
}

impl Condition {
    pub fn label(self) -> &'static str {
        match self {
            Self::RoutePresent => tr!("локальный маршрут есть", "local route present"),
            Self::NoRoute => Observation::NoRoute.label(),
            Self::Waiting => Observation::Waiting.label(),
            Self::System => tr!("системный выход", "system exit"),
            Self::CheckError => Observation::CheckError.label(),
            Self::Unknown => State::Unknown.label(),
            Self::Responding => State::Responding.label(),
            Self::Unconfirmed => State::Unconfirmed.label(),
        }
    }

    fn from_reading(r: &Reading) -> Self {
        match r.observation {
            Some(Observation::RoutePresent) => Self::RoutePresent,
            Some(Observation::NoRoute) => Self::NoRoute,
            Some(Observation::Waiting) => Self::Waiting,
            Some(Observation::System) => Self::System,
            Some(Observation::CheckError) => Self::CheckError,
            _ => match r.state {
                State::Unknown => Self::Unknown,
                State::Responding => Self::Responding,
                State::Unconfirmed => Self::Unconfirmed,
            },
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Event {
    pub sequence: u64,
    pub timestamp: String,
    pub group: String,
    pub previous: Condition,
    pub new: Condition,
}

#[derive(Default)]
pub(super) struct History {
    // Retained on automatic plan reconciliation only for comparisons.
    pub(super) baseline: BTreeMap<String, (Instant, Condition)>,
    entries: VecDeque<Event>,
}

impl History {
    pub(super) fn record(&mut self, group: String, when: Instant, utc: &str, reading: &Reading) {
        let new = Condition::from_reading(reading);
        let Some((last, previous)) = self.baseline.insert(group.clone(), (when, new)) else {
            return;
        };
        if previous == new || when.saturating_duration_since(last) >= STALE {
            return;
        }
        let sequence = self.entries.back().map_or(1, |e| e.sequence + 1);
        if self.entries.len() == 100 {
            self.entries.pop_front();
        }
        self.entries.push_back(Event {
            sequence,
            timestamp: utc.to_owned(),
            group,
            previous,
            new,
        });
    }
    pub(super) fn page(
        &self,
        group: Option<&str>,
        before: Option<u64>,
        limit: usize,
    ) -> Vec<Event> {
        self.entries
            .iter()
            .rev()
            .filter(|e| group.is_none_or(|g| g == e.group) && before.is_none_or(|n| e.sequence < n))
            .take(limit.min(20))
            .cloned()
            .collect()
    }
}
