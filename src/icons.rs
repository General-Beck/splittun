//! Render the current desktop's icons once per catalog, outside the daemon.
use crate::desktop::Item;
use std::{
    collections::BTreeMap,
    io::Write,
    process::{Command, Stdio},
    sync::Mutex,
    time::{Duration, Instant},
};

type Pictures = BTreeMap<String, Vec<u8>>;
type Names = BTreeMap<String, String>;

fn render(names: &Names) -> Option<Pictures> {
    let mut child = Command::new("/usr/bin/timeout")
        .args([
            "-k",
            "1",
            "8",
            "/usr/bin/python3",
            "-I",
            "-c",
            include_str!("icons.py"),
        ])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    let data = serde_json::to_vec(names).ok()?;
    let _ = child.stdin.take()?.write_all(&data);
    let out = child.wait_with_output().ok()?;
    if !out.status.success() {
        return None;
    }
    serde_json::from_slice(&out.stdout).ok()
}

const RETRY_DELAY: Duration = Duration::from_secs(30);

#[derive(Default)]
struct Cache {
    names: Names,
    icons: Pictures,
    retry_at: Option<Instant>,
}

impl Cache {
    fn get(
        &mut self,
        names: Names,
        now: impl Fn() -> Instant,
        render: impl FnOnce(&Names) -> Option<Pictures>,
    ) -> Pictures {
        if self.names == names && self.retry_at.is_none_or(|deadline| now() < deadline) {
            return self.icons.clone();
        }
        let icons = if names.is_empty() {
            Pictures::new()
        } else {
            render(&names).unwrap_or_default()
        };
        // GTK may not yet have a display at login. Even a successful helper
        // returning no pictures then should not poison this catalog forever.
        self.retry_at = (!names.is_empty() && icons.is_empty()).then(|| now() + RETRY_DELAY);
        self.names = names;
        self.icons = icons.clone();
        icons
    }
}

pub fn load(items: &[Item]) -> Pictures {
    static CACHE: std::sync::LazyLock<Mutex<Cache>> = std::sync::LazyLock::new(Mutex::default);
    let names: Names = items
        .iter()
        .filter(|i| !i.icon.is_empty() && i.icon.len() <= 1024)
        .map(|i| (i.id.clone(), i.icon.clone()))
        .collect();
    CACHE
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .get(names, Instant::now, render)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn retries_failed_and_empty_renders_after_backoff_and_caches_recovery() {
        let start = Instant::now();
        let names = Names::from([("id".into(), "icon".into())]);
        let icons = Pictures::from([("id".into(), vec![1])]);
        for failure in [None, Some(Pictures::new())] {
            let mut cache = Cache::default();
            assert!(cache.get(names.clone(), || start, |_| failure).is_empty());
            assert!(
                cache
                    .get(
                        names.clone(),
                        || start + RETRY_DELAY / 2,
                        |_| panic!("too soon")
                    )
                    .is_empty()
            );
            assert_eq!(
                cache.get(
                    names.clone(),
                    || start + RETRY_DELAY,
                    |_| Some(icons.clone())
                ),
                icons
            );
            assert_eq!(
                cache.get(
                    names.clone(),
                    || start + RETRY_DELAY * 2,
                    |_| panic!("cached")
                ),
                icons
            );
        }
    }

    #[test]
    fn changed_catalog_bypasses_negative_cache() {
        let mut cache = Cache::default();
        let names = |name: &str| Names::from([("id".into(), name.into())]);
        let icons = Pictures::from([("id".into(), vec![1])]);
        cache.get(names("old"), Instant::now, |_| None);
        assert_eq!(
            cache.get(names("new"), Instant::now, |_| Some(icons.clone())),
            icons
        );
        assert!(
            cache
                .get(Names::new(), Instant::now, |_| panic!("empty catalog"))
                .is_empty()
        );
    }
}
