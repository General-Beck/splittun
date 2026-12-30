//! Monotonic, per-assignment hysteresis for an already committed backup.
//! Never selects a backup, permits a system exit or delays loss handling.
use super::Snapshot;
use crate::model::{Config, Exit, ExitReason, Fallback, Group, Timers};
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, BTreeSet},
    net::Ipv4Addr,
    time::{Duration, Instant},
};

// The route poller normally samples every five seconds. Do not count a
// suspended/stalled worker as evidence that the primary remained available.
const MAX_GAP: Duration = Duration::from_secs(11);

#[derive(Clone, Debug, Eq, PartialEq)]
struct Path {
    primary: String,
    backup: String,
    gateways: [Option<Ipv4Addr>; 2],
}

impl Path {
    fn new(config: &Config, group: &Group) -> Option<Self> {
        let Fallback::Backup(backup) = &group.fallback else {
            return None;
        };
        Some(Self {
            primary: group.interface.clone(),
            backup: backup.clone(),
            gateways: [
                config.gateways.get(&group.interface).copied(),
                config.gateways.get(backup).copied(),
            ],
        })
    }
}

#[derive(Clone)]
struct Watch {
    path: Path,
    entered: Instant,
    stable: Option<(Instant, Instant)>,
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
pub struct Wait {
    pub delay_left: u64,
    pub stable_left: u64,
}

impl Wait {
    pub fn label(self) -> String {
        tfmt!(
            "Возврат: пауза {} с, стабильность {} с",
            "Failback: hold {}s, stability {}s",
            self.delay_left,
            self.stable_left
        )
    }
}

#[derive(Default, Clone)]
pub struct Guard {
    delay: Duration,
    stable: Duration,
    watches: BTreeMap<String, Watch>,
}

impl Guard {
    // Updating thresholds must not restart an existing backup or stability clock.
    pub fn configure(&mut self, settings: Timers) {
        self.delay = Duration::from_secs(settings.failback_delay);
        self.stable = Duration::from_secs(settings.primary_stable);
    }

    #[cfg(test)]
    pub fn new(delay: u64, stable: u64) -> Self {
        let mut guard = Self::default();
        guard.configure(Timers {
            failback_delay: delay,
            primary_stable: stable,
        });
        guard
    }

    pub fn clear(&mut self) {
        self.watches.clear();
    }

    pub fn interrupt(&mut self) {
        for w in self.watches.values_mut() {
            w.stable = None;
        }
    }

    fn remaining(&self, w: &Watch, now: Instant) -> Wait {
        let left = |duration: Duration, start| {
            let d = duration.saturating_sub(now.saturating_duration_since(start));
            d.as_secs() + u64::from(d.subsec_nanos() != 0)
        };
        let since = w
            .stable
            .filter(|&(_, last)| now.saturating_duration_since(last) <= MAX_GAP)
            .map_or(now, |(since, _)| since);
        Wait {
            delay_left: left(self.delay, w.entered),
            stable_left: left(self.stable, since),
        }
    }

    pub fn pending(
        &self,
        reasons: &BTreeMap<String, ExitReason>,
        now: Instant,
    ) -> BTreeMap<String, Wait> {
        self.watches
            .iter()
            .filter(|(name, _)| reasons.get(*name) == Some(&ExitReason::FailbackPending))
            .map(|(name, w)| (name.clone(), self.remaining(w, now)))
            .collect()
    }

    // Operate on a candidate copy. A preview discards it, a successful
    // reconciliation commits it, and a failed reconciliation breaks stability.
    pub fn observe(&mut self, c: &Config, snap: &Snapshot, now: Instant) -> BTreeSet<String> {
        let mut held = BTreeSet::new();
        for g in &c.groups {
            let Some(w) = self.watches.get_mut(&g.name) else {
                continue;
            };
            if Path::new(c, g).as_ref() != Some(&w.path)
                || snap.usable(c, &w.path.primary, true).is_err()
                || snap.usable(c, &w.path.backup, true).is_err()
            {
                w.stable = None;
                continue;
            }
            let start = w
                .stable
                .filter(|&(_, last)| now.saturating_duration_since(last) <= MAX_GAP)
                .map_or(now, |(start, _)| start);
            w.stable = Some((start, now));
            if now.saturating_duration_since(w.entered) < self.delay
                || now.saturating_duration_since(start) < self.stable
            {
                held.insert(g.name.clone());
            }
        }
        held
    }

    pub fn commit(&mut self, c: &Config, exits: &BTreeMap<String, Exit>, now: Instant) {
        // Remember when a backup was installed even if both thresholds are
        // currently zero. Enabling a hold later must not invent a new entry.
        let mut previous = std::mem::take(&mut self.watches);
        for group in &c.groups {
            let Some(Exit::Backup(dev)) = exits.get(&group.name) else {
                continue;
            };
            let Some(path) = Path::new(c, group).filter(|p| p.backup == *dev) else {
                continue;
            };
            let watch = previous
                .remove(&group.name)
                .filter(|w| w.path == path)
                .unwrap_or(Watch {
                    path,
                    entered: now,
                    stable: None,
                });
            self.watches.insert(group.name.clone(), watch);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::Interface;
    use serde_json::json;

    fn config() -> Config {
        serde_json::from_value(json!({
            "rules":[],
            "groups":[
                {"name":"A","interface":"vpn0","fallback":{"backup":"wan0"}},
                {"name":"B","interface":"vpn1","fallback":{"backup":"wan0"}}
            ]
        }))
        .unwrap()
    }

    fn snapshot(a: bool, b: bool, backup: bool) -> Snapshot {
        let dev = |name: &str, up| Interface {
            name: name.into(),
            kind: "ethernet".into(),
            up,
            ipv4: vec![],
            ipv6: vec![],
            default4: true,
            default6: false,
        };
        Snapshot {
            interfaces: vec![dev("vpn0", a), dev("vpn1", b), dev("wan0", backup)],
            xfrm: Default::default(),
            policy: Default::default(),
            routes: Default::default(),
            ports: Default::default(),
            early_policy: false,
        }
    }

    fn installed() -> BTreeMap<String, Exit> {
        ["A", "B"]
            .into_iter()
            .map(|n| (n.into(), Exit::Backup("wan0".into())))
            .collect()
    }

    #[test]
    fn independent_timers_overlap_and_flap_only_resets_one_group() {
        let c = config();
        let now = Instant::now();
        let at = |s| now + Duration::from_secs(s);
        let mut guard = Guard::new(20, 12);
        let both = snapshot(true, true, true);
        assert!(guard.observe(&c, &both, now).is_empty());
        guard.commit(&c, &installed(), now);
        assert_eq!(guard.observe(&c, &both, at(1)).len(), 2);
        guard.observe(&c, &both, at(6));
        let only_b = guard.observe(&c, &snapshot(false, true, true), at(10));
        assert!(!only_b.contains("A") && only_b.contains("B"));
        guard.commit(&c, &installed(), at(10));
        guard.observe(&c, &both, at(14));
        let last = guard.observe(&c, &both, at(19));
        assert_eq!(last.len(), 2);
        let reasons = BTreeMap::from([("A".into(), ExitReason::FailbackPending)]);
        let wait = guard.pending(&reasons, at(19))["A"];
        assert_eq!((wait.delay_left, wait.stable_left), (1, 7));
        let held = guard.observe(&c, &both, at(20));
        assert!(held.contains("A") && !held.contains("B"));
        assert!(guard.observe(&c, &both, at(26)).is_empty());
    }

    #[test]
    fn guard_never_holds_a_dead_backup_or_a_system_exit() {
        let mut c = config();
        let now = Instant::now();
        let mut guard = Guard::new(3600, 3600);
        guard.commit(&c, &installed(), now);
        for (primary, backup, expected) in [
            (true, true, Exit::Backup("wan0".into())),
            (false, true, Exit::Backup("wan0".into())),
            (false, false, Exit::Blocked),
            (true, false, Exit::Primary("vpn0".into())),
        ] {
            let snap = snapshot(primary, false, backup);
            let held = guard.observe(&c, &snap, now);
            assert_eq!(
                snap.guarded(&c, &c.groups[0], held.contains("A")).0,
                expected
            );
        }
        c.groups[0].fallback = Fallback::System;
        c.groups[1].fallback = Fallback::Block;
        assert!(
            guard
                .observe(&c, &snapshot(true, true, true), now)
                .is_empty()
        );
        guard.commit(
            &c,
            &BTreeMap::from([("A".into(), Exit::System), ("B".into(), Exit::Blocked)]),
            now,
        );
        assert!(guard.watches.is_empty());
    }

    #[test]
    fn failed_observation_gap_or_reconfiguration_cannot_reuse_stability() {
        let mut c = config();
        let now = Instant::now();
        let at = |s| now + Duration::from_secs(s);
        let snap = snapshot(true, true, true);
        let mut guard = Guard::new(0, 5);
        guard.commit(&c, &installed(), now);
        guard.observe(&c, &snap, now);
        guard.interrupt();
        assert_eq!(guard.observe(&c, &snap, at(5)).len(), 2);
        assert_eq!(guard.observe(&c, &snap, at(20)).len(), 2);
        assert!(guard.observe(&c, &snap, at(25)).is_empty());
        guard.interrupt();
        let _ = guard.clone().observe(&c, &snap, at(26)); // preview
        assert_eq!(guard.observe(&c, &snap, at(31)).len(), 2);
        c.groups[0].interface = "vpn1".into();
        assert!(!guard.observe(&c, &snap, at(32)).contains("A"));
        guard.clear();
        assert!(guard.observe(&c, &snap, at(33)).is_empty());
    }

    #[test]
    fn live_edits_reuse_both_clocks_and_never_hold_an_unusable_backup() {
        let c = config();
        let now = Instant::now();
        let at = |s| now + Duration::from_secs(s);
        let mut guard = Guard::default();
        guard.commit(&c, &installed(), now);
        guard.configure(Timers {
            failback_delay: 30,
            primary_stable: 15,
        });
        let both = snapshot(true, true, true);
        assert_eq!(guard.observe(&c, &both, at(10)).len(), 2);
        guard.configure(Timers {
            failback_delay: 20,
            primary_stable: 10,
        });
        assert_eq!(guard.observe(&c, &both, at(19)).len(), 2);
        assert!(guard.observe(&c, &both, at(20)).is_empty());
        guard.configure(Timers {
            failback_delay: 3600,
            primary_stable: 3600,
        });
        assert!(
            guard
                .observe(&c, &snapshot(true, true, false), at(21))
                .is_empty()
        );
        guard.configure(Timers::default());
        assert!(guard.observe(&c, &both, at(22)).is_empty());
    }

    #[test]
    fn delay_only_and_zero_defaults_are_exact() {
        let now = Instant::now();
        let c = config();
        let snap = snapshot(true, true, true);
        for delay in [0, 10] {
            let mut g = Guard::new(delay, 0);
            g.commit(&c, &installed(), now);
            assert_eq!(
                g.observe(&c, &snap, now + Duration::from_millis(9999))
                    .is_empty(),
                delay == 0
            );
            assert!(
                g.observe(&c, &snap, now + Duration::from_secs(10))
                    .is_empty()
            );
        }
    }
}
