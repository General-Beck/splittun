use super::{Color, KeyCode, Request, Response, Result, Stdout, line};
use crate::model::{FailbackSettings, Timers};

#[derive(Default)]
pub(super) enum Editor {
    #[default]
    Loading,
    Editing {
        current: FailbackSettings,
        fields: [String; 2],
        focus: usize,
        replace: bool,
        review: bool,
    },
    Saving,
    Saved(Timers),
    Error(String),
}

fn parse(fields: &[String; 2]) -> Option<Timers> {
    let timers = Timers {
        failback_delay: fields[0].parse().ok()?,
        primary_stable: fields[1].parse().ok()?,
    };
    timers.valid().then_some(timers)
}

impl Editor {
    pub(super) fn accept(&mut self, response: Result<Response>) {
        *self = match response {
            Ok(Response::FailbackSettings(current)) if matches!(self, Self::Saving) => {
                Self::Saved(current.timers)
            }
            Ok(Response::FailbackSettings(current)) => Self::Editing {
                fields: [
                    current.timers.failback_delay.to_string(),
                    current.timers.primary_stable.to_string(),
                ],
                current,
                focus: 0,
                replace: true,
                review: false,
            },
            Ok(_) => {
                Self::Error(tr!("Неверный ответ службы", "Unexpected service response").into())
            }
            Err(e) => Self::Error(e.to_string()),
        };
    }

    pub(super) fn key(&mut self, key: KeyCode) -> Option<Request> {
        let Self::Editing {
            current,
            fields,
            focus,
            replace,
            review,
        } = self
        else {
            return None;
        };
        if current.locked {
            return None;
        }
        let field = &mut fields[*focus];
        match key {
            KeyCode::Tab | KeyCode::BackTab | KeyCode::Up | KeyCode::Down => {
                *focus ^= 1;
                *replace = true;
            }
            KeyCode::Char(c @ '0'..='9') => {
                if *replace || field == "0" {
                    field.clear();
                }
                if field.len() < 5 {
                    field.push(c);
                }
                *replace = false;
            }
            KeyCode::Backspace => {
                field.pop();
                *replace = false;
            }
            KeyCode::Delete => {
                field.clear();
                *replace = false;
            }
            KeyCode::Enter => {
                let timers = parse(fields)?;
                if timers == current.timers {
                    return None;
                }
                if *review {
                    let expected = current.timers;
                    *self = Self::Saving;
                    return Some(Request::SetFailback { expected, timers });
                }
                *review = true;
                return None;
            }
            _ => return None,
        }
        *review = false;
        None
    }

    pub(super) fn draw(&self, out: &mut Stdout, w: usize, h: usize) -> Result<()> {
        let mut put = |y, color, s: &str| line(out, y, w, color, true, s);
        put(
            0,
            Color::Cyan,
            tr!("  ВОЗВРАТ НА ОСНОВНОЙ ВЫХОД", "  RETURN TO PRIMARY"),
        )?;
        put(
            1,
            Color::Grey,
            tr!(
                "  Все группы с явным резервом",
                "  All groups with explicit backups"
            ),
        )?;
        put(h - 1, Color::Grey, tr!("  Esc назад", "  Esc back"))?;
        match self {
            Self::Loading => put(3, Color::Grey, tr!("  Загрузка…", "  Loading…")),
            Self::Saving => put(3, Color::Yellow, tr!("  Сохранение…", "  Saving…")),
            Self::Saved(t) => {
                put(
                    3,
                    Color::Green,
                    tr!("  Таймеры сохранены", "  Timers saved"),
                )?;
                put(5, Color::White, &summary(*t))
            }
            Self::Error(e) => {
                for (i, chunk) in e
                    .chars()
                    .collect::<Vec<_>>()
                    .chunks(w - 4)
                    .take(h - 5)
                    .enumerate()
                {
                    put(i + 3, Color::Yellow, &chunk.iter().collect::<String>())?;
                }
                Ok(())
            }
            Self::Editing {
                current,
                fields,
                focus,
                review,
                ..
            } => {
                let names = [
                    tr!("Минимум на резерве", "Minimum on backup"),
                    tr!("Стабильность основного", "Primary stability"),
                ];
                for i in 0..2 {
                    let active = !current.locked && *focus == i;
                    let prefix = if active { "›" } else { " " };
                    put(
                        3 + i,
                        if active { Color::Cyan } else { Color::White },
                        &format!("{prefix} {}: [{}] {}", names[i], fields[i], tr!("с", "s")),
                    )?;
                }
                put(
                    6,
                    Color::Grey,
                    tr!(
                        "  0–3600 с · 0 отключает условие",
                        "  0–3600 s · 0 disables a condition"
                    ),
                )?;
                put(
                    7,
                    Color::Grey,
                    tr!(
                        "  Оба таймера идут параллельно",
                        "  Both timers run in parallel"
                    ),
                )?;
                if current.locked {
                    return put(
                        9,
                        Color::Yellow,
                        tr!(
                            "  Задано при запуске службы",
                            "  Locked by daemon startup options"
                        ),
                    );
                }
                let Some(t) = parse(fields) else {
                    return put(
                        9,
                        Color::Yellow,
                        tr!(
                            "  Введите число от 0 до 3600",
                            "  Enter a number from 0 to 3600"
                        ),
                    );
                };
                if *review {
                    put(
                        8,
                        Color::Yellow,
                        tr!(
                            "  Учесть при следующей проверке?",
                            "  Use at the next route check?"
                        ),
                    )?;
                    put(9, Color::White, &summary(t))?;
                    put(
                        h - 1,
                        Color::Grey,
                        tr!(
                            "  Enter сохранить · Esc отменить",
                            "  Enter save · Esc cancel"
                        ),
                    )
                } else {
                    put(
                        9,
                        Color::Grey,
                        tr!(
                            "  Tab поле · 0–9 ввод · Del очистить",
                            "  Tab field · 0–9 type · Del clear"
                        ),
                    )?;
                    if t != current.timers {
                        put(
                            h - 1,
                            Color::Grey,
                            tr!(
                                "  Enter проверить · Esc отменить",
                                "  Enter review · Esc cancel"
                            ),
                        )?;
                    }
                    Ok(())
                }
            }
        }
    }
}

fn summary(t: Timers) -> String {
    tfmt!(
        "  Пауза {} с · стабильность {} с",
        "  Hold {}s · stability {}s",
        t.failback_delay,
        t.primary_stable
    )
}
