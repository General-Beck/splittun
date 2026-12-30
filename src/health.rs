//! Shared thresholds and offline interpretation of tests/health-lab.sh serial output.
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use std::{collections::BTreeMap, io::Read};

const MAX_BYTES: usize = 1024 * 1024;
const MAX_INTERFACES: usize = 64;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum State {
    #[default]
    Unknown,
    Unconfirmed,
    Responding,
}

impl State {
    pub fn label(self) -> &'static str {
        match self {
            Self::Unknown => tr!("неизвестно", "unknown"),
            Self::Unconfirmed => tr!("доступность не подтверждена", "unconfirmed"),
            Self::Responding => tr!("отклик подтверждён", "responding"),
        }
    }

    pub fn observe(
        &mut self,
        observation: Observation,
        failures: &mut usize,
        successes: &mut usize,
    ) {
        if observation != Observation::BothSilent {
            *failures = 0;
        }
        if observation != Observation::BothReplied {
            *successes = 0;
        }
        match observation {
            Observation::BothReplied => {
                *successes = successes.saturating_add(1);
                if *successes >= 2 {
                    *self = Self::Responding;
                }
            }
            Observation::BothSilent => {
                *failures = failures.saturating_add(1);
                if *failures >= 3 {
                    *self = Self::Unconfirmed;
                }
            }
            Observation::OneSilent => {}
            Observation::NoRoute
            | Observation::RoutePresent
            | Observation::System
            | Observation::Waiting
            | Observation::CheckError => *self = Self::Unknown,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Observation {
    BothReplied,
    OneSilent,
    BothSilent,
    NoRoute,
    RoutePresent,
    System,
    Waiting,
    CheckError,
}

impl Observation {
    pub fn label(self) -> &'static str {
        match self {
            Self::BothReplied => tr!("два ответа", "two replies"),
            Self::OneSilent => tr!("один ответ", "one reply"),
            Self::BothSilent => tr!("нет ответов", "no replies"),
            Self::NoRoute => tr!("нет маршрута", "no route"),
            Self::RoutePresent => tr!(
                "локальный маршрут есть, связь не проверялась",
                "local route present, reachability not tested"
            ),
            Self::System => tr!("системный выход не проверяется", "system exit not checked"),
            Self::Waiting => tr!("ожидание приложения", "waiting for application"),
            Self::CheckError => tr!("проверка не выполнена", "check unavailable"),
        }
    }
}

#[derive(Debug, Serialize)]
struct Transition {
    round: usize,
    from: State,
    to: State,
}

#[derive(Debug, Default, Serialize)]
struct History {
    rounds: usize,
    state: State,
    last_observation: Option<Observation>,
    failure_streak: usize,
    success_streak: usize,
    last_full_success_round: Option<usize>,
    transitions: Vec<Transition>,
}

impl History {
    fn observe(&mut self, observation: Observation) {
        self.rounds += 1;
        self.last_observation = Some(observation);
        let from = self.state;
        self.state.observe(
            observation,
            &mut self.failure_streak,
            &mut self.success_streak,
        );
        if observation == Observation::BothReplied {
            self.last_full_success_round = Some(self.rounds);
        }
        if self.state != from {
            self.transitions.push(Transition {
                round: self.rounds,
                from,
                to: self.state,
            });
        }
    }
}

// Accept a bare observation or the full lab record. The suffix is syntax
// only: never initialize or adjust a streak or a state from its values.
fn record(line: &[u8]) -> Option<(&str, Observation)> {
    let (name, data) = std::str::from_utf8(line).ok()?.split_once(": ")?;
    if !crate::model::ifname(name) {
        return None;
    }
    let raw = if let Some((raw, fields)) = data.split_once(", ") {
        let (failures, rest) = fields
            .strip_prefix("failures=")?
            .split_once(" successes=")?;
        let (successes, verdict) = rest.split_once(" verdict=")?;
        if ![failures, successes]
            .iter()
            .all(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
            || !matches!(verdict, "unknown" | "responding" | "unconfirmed")
        {
            return None;
        }
        raw
    } else {
        data
    };
    let observation = match raw {
        "both_replied" => Observation::BothReplied,
        "one_silent" => Observation::OneSilent,
        "both_silent" => Observation::BothSilent,
        "no_route" => Observation::NoRoute,
        _ => return None,
    };
    Some((name, observation))
}

#[derive(Debug, Serialize)]
struct Report {
    mode: &'static str,
    interfaces: BTreeMap<String, History>,
}

fn replay(input: impl Read) -> Result<Report> {
    let mut bytes = Vec::new();
    input
        .take(MAX_BYTES as u64 + 1)
        .read_to_end(&mut bytes)
        .context(tr!(
            "Не удалось прочитать журнал из stdin",
            "Could not read the log from stdin"
        ))?;
    ensure!(
        bytes.len() <= MAX_BYTES,
        tr!("Журнал превышает 1 МиБ", "Log exceeds 1 MiB")
    );
    let mut interfaces = BTreeMap::<String, History>::new();
    for (index, line) in bytes.split(|&b| b == b'\n').enumerate() {
        let Some(data) = line.strip_prefix(b"HEALTH ") else {
            continue;
        };
        let (name, observation) =
            record(data.strip_suffix(b"\r").unwrap_or(data)).with_context(|| {
                tfmt!(
                    "Некорректная запись HEALTH в строке {}",
                    "Invalid HEALTH record on line {}",
                    index + 1
                )
            })?;
        let history = match interfaces.get_mut(name) {
            Some(history) => history,
            None => {
                ensure!(
                    interfaces.len() < MAX_INTERFACES,
                    tfmt!(
                        "В журнале больше {MAX_INTERFACES} интерфейсов",
                        "Log contains more than {MAX_INTERFACES} interfaces"
                    )
                );
                interfaces.entry(name.to_owned()).or_default()
            }
        };
        history.observe(observation);
    }
    ensure!(
        !interfaces.is_empty(),
        tr!(
            "В журнале нет записей HEALTH",
            "No HEALTH records in the log"
        )
    );
    Ok(Report {
        mode: "offline_replay",
        interfaces,
    })
}

pub fn run(input: impl Read, json: bool) -> Result<()> {
    let report = replay(input)?;
    if json {
        println!("{}", serde_json::to_string_pretty(&report)?);
        return Ok(());
    }
    println!(
        "{}",
        tr!(
            "Анализ журнала HEALTH, не текущее состояние сети",
            "Offline HEALTH replay, not live network status"
        )
    );
    for (name, h) in report.interfaces {
        println!("{name} ({}: {})", tr!("раундов", "rounds"), h.rounds);
        println!(
            "  {}: {}",
            tr!("Состояние по порогам", "Threshold state"),
            h.state.label()
        );
        if let Some(last) = h.last_observation {
            println!(
                "  {}: {}",
                tr!("Последнее наблюдение", "Last observation"),
                last.label()
            );
        }
        println!(
            "  {}: {}; {}: {}",
            tr!("Неудач подряд", "Consecutive failures"),
            h.failure_streak,
            tr!("Успехов подряд", "Consecutive successes"),
            h.success_streak
        );
        let last = h
            .last_full_success_round
            .map_or_else(|| tr!("нет", "none").to_owned(), |n| n.to_string());
        println!(
            "  {}: {last}",
            tr!(
                "Последний раунд с двумя ответами",
                "Last round with two replies"
            )
        );
        for t in h.transitions {
            println!(
                "  {} {}: {} → {}",
                tr!("Раунд", "Round"),
                t.round,
                t.from.label(),
                t.to.label()
            );
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{Observation::*, State::*, *};

    #[test]
    fn thresholds_change_state_once_per_streak() {
        let mut h = History::default();
        for (observation, expected) in [
            (BothSilent, Unknown),
            (BothSilent, Unknown),
            (BothSilent, Unconfirmed),
            (BothSilent, Unconfirmed),
            (BothReplied, Unconfirmed),
            (BothReplied, Responding),
            (BothReplied, Responding),
            (BothSilent, Responding),
            (BothSilent, Responding),
            (BothSilent, Unconfirmed),
        ] {
            h.observe(observation);
            assert_eq!(h.state, expected, "round {}", h.rounds);
        }
        assert_eq!(h.last_full_success_round, Some(7));
        assert_eq!((h.failure_streak, h.success_streak), (3, 0));
        assert_eq!(
            h.transitions.iter().map(|t| t.round).collect::<Vec<_>>(),
            [3, 6, 10]
        );
    }

    #[test]
    fn partial_reply_cancels_both_streaks_and_route_loss_resets_state() {
        let mut h = History::default();
        for observation in [
            BothReplied,
            BothReplied,
            BothSilent,
            BothSilent,
            OneSilent,
            BothSilent,
            BothSilent,
        ] {
            h.observe(observation);
        }
        assert_eq!(h.state, Responding);
        assert_eq!(h.failure_streak, 2);
        h.observe(NoRoute);
        assert_eq!(h.state, Unknown);
        assert_eq!(h.last_full_success_round, Some(2));
        assert_eq!((h.failure_streak, h.success_streak), (0, 0));
        for observation in [
            BothReplied,
            OneSilent,
            BothReplied,
            NoRoute,
            BothReplied,
            BothSilent,
            BothReplied,
        ] {
            h.observe(observation);
            assert_eq!(h.state, Unknown);
        }
        assert_eq!(h.success_streak, 1);
        assert_eq!(h.transitions.len(), 2);
    }

    #[test]
    fn interleaved_rounds_ignore_logged_streaks_and_verdicts() {
        let input = b"HEALTH: heading\r\n\
                      HEALTH vpn0: both_replied, failures=99 successes=0 verdict=unconfirmed\r\n\
                      HEALTH awg0: both_silent, failures=0 successes=2 verdict=responding\r\n\
                      ignored serial output\r\n\
                      HEALTH vpn0: both_replied\r\n";
        let report = replay(&input[..]).unwrap();
        let vpn = &report.interfaces["vpn0"];
        let awg = &report.interfaces["awg0"];
        assert_eq!((vpn.rounds, vpn.state), (2, Responding));
        assert_eq!((awg.rounds, awg.state), (1, Unknown));
        assert_eq!(awg.last_full_success_round, None);
        assert_eq!(awg.failure_streak, 1);
        assert_eq!(vpn.transitions.len(), 1);
        assert_eq!(vpn.transitions[0].round, 2);
    }

    #[test]
    fn exact_limits_are_inclusive() {
        let mut data = (0..MAX_INTERFACES)
            .map(|i| format!("HEALTH dev{i}: no_route\n"))
            .collect::<String>();
        data.push_str("HEALTH dev0: one_silent\n");
        assert_eq!(
            replay(data.as_bytes()).unwrap().interfaces["dev0"].rounds,
            2
        );
        data.push_str("HEALTH extra: no_route\n");
        assert!(replay(data.as_bytes()).is_err());
        let mut bytes = b"HEALTH dev0: no_route\n".to_vec();
        bytes.resize(MAX_BYTES, b'x');
        assert!(replay(&bytes[..]).is_ok());
        bytes.push(b'x');
        assert!(replay(&bytes[..]).is_err());
    }
}
