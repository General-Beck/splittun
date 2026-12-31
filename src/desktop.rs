use crate::{app_names, model::*, prepare, service, user_command};
use anyhow::{Context, Result, bail, ensure};
use serde::Deserialize;
use serde::Serialize;
use std::{
    collections::{BTreeMap, BTreeSet},
    env, fs,
    io::Read,
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
    sync::Mutex,
};

const CATALOG_LIMIT: usize = 2048;
/// The tray application itself.
const OWN_ID: &str = "splittun.desktop";
const WAIT_SECONDS: usize = 600;

/// The caller keeps the file open throughout the operation. Never unlink it:
/// concurrent clients must all lock the same inode.
pub(crate) fn user_lock(path: &Path) -> Result<fs::File> {
    use std::os::{fd::AsRawFd, unix::fs::OpenOptionsExt};
    let lock = fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(false)
        .mode(0o600)
        .open(path)?;
    if unsafe { libc::flock(lock.as_raw_fd(), libc::LOCK_EX) } != 0 {
        return Err(std::io::Error::last_os_error().into());
    }
    Ok(lock)
}
const FILE_LIMIT: u64 = 256 * 1024;

struct Entry {
    name: String,
    icon: String,
    argv: Option<Vec<String>>,
    cwd: Option<PathBuf>,
    unavailable: Option<&'static str>,
    /// Prefixes of scopes that snapd, GNOME Shell or Chromium create for this application.
    scopes: Vec<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct Item {
    pub id: String,
    pub name: String,
    #[serde(skip)]
    pub icon: String,
    pub autostart: bool,
    pub unavailable: Option<&'static str>,
    pub draft_interface: Option<String>,
    pub active_interface: Option<String>,
    pub draft_direct: Vec<Direct>,
    pub active_direct: Vec<Direct>,
    pub draft_group: Option<String>,
    pub active_group: Option<String>,
    /// Has processes inside its SplitTun group.
    pub running: bool,
    /// Open now, but started outside SplitTun, so its rule has no effect.
    pub outside: bool,
}

#[derive(Clone, Copy)]
pub enum Target<'a> {
    Interface(&'a str, &'a [Direct]),
    Group(&'a str),
}

#[derive(Deserialize)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
pub enum DesktopRequest {
    TargetUnits {
        scope: crate::targets::Scope,
    },
    TargetAdd {
        scope: crate::targets::Scope,
        input: String,
        expected: Option<String>,
        interface: String,
        revision: u64,
    },
    Trace {
        id: String,
        address: std::net::IpAddr,
    },
    List,
    #[cfg(feature = "desktop")]
    Icons,
    #[cfg(feature = "desktop")]
    Startup,
    #[cfg(feature = "desktop")]
    SetStartup {
        id: String,
        enabled: bool,
    },
    #[cfg(feature = "desktop")]
    SetTrayStartup {
        enabled: bool,
    },
    Assign {
        ids: Vec<String>,
        interface: Option<String>,
        #[serde(default)]
        direct: Vec<Direct>,
        /// Replaces interface and direct.
        #[serde(default)]
        group: Option<String>,
        revision: u64,
    },
    Launch {
        id: String,
    },
    LaunchGroup {
        group: String,
    },
}

#[derive(Serialize)]
#[serde(tag = "type", content = "data", rename_all = "snake_case")]
pub enum DesktopResponse {
    Units(Vec<crate::targets::Unit>),
    Route(serde_json::Value),
    Apps(Vec<Item>),
    #[cfg(feature = "desktop")]
    Icons(BTreeMap<String, Vec<u8>>),
    #[cfg(feature = "desktop")]
    Startup(crate::login::Settings),
    Status(Box<Status>),
    Launched,
    /// The application starts through SplitTun as soon as its current copy is closed.
    Waiting,
    Group {
        launched: Vec<String>,
        waiting: Vec<String>,
        failed: Vec<String>,
    },
    Error(String),
}

fn slug(id: &str) -> String {
    // Stable identifier for a user slice, not a security or authentication token.
    let n = id.bytes().fold(0xcbf29ce484222325u64, |h, b| {
        (h ^ u64::from(b)).wrapping_mul(0x100000001b3)
    });
    format!("xdg_{n:016x}")
}

pub(crate) fn path_for(id: &str) -> String {
    let uid = unsafe { libc::geteuid() };
    format!(
        "/user.slice/user-{uid}.slice/user@{uid}.service/splittun.slice/splittun-{}.slice",
        slug(id)
    )
}

/// The part of systemd's unit name escaping that applies to desktop identifiers.
fn unit_escape(name: &str) -> String {
    name.bytes()
        .enumerate()
        .map(|(i, b)| {
            if b.is_ascii_alphanumeric() || matches!(b, b':' | b'_') || (b == b'.' && i > 0) {
                char::from(b).to_string()
            } else {
                format!("\\x{b:02x}")
            }
        })
        .collect()
}

fn scope_prefixes(id: &str, snap: Option<(&str, &str)>, program: &str) -> Vec<String> {
    let stem = unit_escape(id.strip_suffix(".desktop").unwrap_or(id));
    let mut out = vec![format!("app-gnome-{stem}-")];
    if let Some((instance, app)) = snap {
        // snapd moves every application into its own snap.<name>.<app>-<uuid>.scope.
        out.push(format!("snap.{instance}.{app}-"));
        return out;
    }
    // Chromium and Electron move their main process into app-<desktop id>-<pid>.scope.
    out.push(format!("app-{stem}-"));
    let vendor = match Path::new(program).file_name().and_then(|x| x.to_str()) {
        Some("google-chrome" | "google-chrome-stable") => "com.google.Chrome",
        Some("chromium" | "chromium-browser") => "org.chromium.Chromium",
        Some("brave-browser" | "brave-browser-stable") => "com.brave.Browser",
        Some("microsoft-edge" | "microsoft-edge-stable") => "com.microsoft.Edge",
        _ => return out,
    };
    out.push(format!("app-{vendor}-"));
    out
}

/// The marker lives as long as the drop-ins, across CLI, tray and Web processes.
/// Serialize writes through reload so a successful reload cannot clear another
/// writer's pending change.
struct ScopeUpdates {
    _lock: fs::File,
    base: PathBuf,
    pending: PathBuf,
}

impl ScopeUpdates {
    fn begin() -> Result<Self> {
        Self::in_dir(Path::new(&format!("/run/user/{}", unsafe {
            libc::geteuid()
        })))
    }

    fn in_dir(runtime: &Path) -> Result<Self> {
        Ok(Self {
            _lock: user_lock(&runtime.join("splittun-scopes.lock"))?,
            base: runtime.join("systemd/user"),
            pending: runtime.join("splittun-scopes.pending"),
        })
    }

    fn write(&self, scopes: &[String], slice: &str) -> Result<()> {
        let text = format!("# SplitTun\n[Scope]\nSlice={slice}\n");
        for prefix in scopes {
            let dir = self.base.join(format!("{prefix}.scope.d"));
            let file = dir.join("50-splittun.conf");
            if fs::read_to_string(&file).is_ok_and(|old| old == text) {
                continue;
            }
            // Record the intent before writing, including partial writes and crashes.
            if !self.pending.try_exists()? {
                fs::File::create_new(&self.pending)?;
            }
            fs::create_dir_all(&dir)
                .and_then(|()| fs::write(&file, &text))
                .with_context(|| {
                    tfmt!(
                        "Не удалось записать {}",
                        "Could not write {}",
                        file.display()
                    )
                })?;
        }
        Ok(())
    }

    fn finish(self, reload: impl FnOnce() -> Result<()>) -> Result<()> {
        if self.pending.try_exists()? {
            reload()?;
            fs::remove_file(&self.pending)?;
        }
        Ok(())
    }
}

fn reload_scopes() -> Result<()> {
    let out = user_command("/usr/bin/systemctl")
        .args(["--user", "daemon-reload"])
        .output()?;
    ensure!(
        out.status.success(),
        tfmt!(
            "systemd --user не принял настройку группы: {}",
            "systemd --user rejected the group configuration: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        )
    );
    Ok(())
}

/// Names of the user's application scopes and services that still contain processes.
fn open_units() -> Vec<String> {
    let uid = unsafe { libc::geteuid() };
    let mut dirs = vec![PathBuf::from(format!(
        "/sys/fs/cgroup/user.slice/user-{uid}.slice/user@{uid}.service/app.slice"
    ))];
    let mut out = Vec::new();
    while let Some(dir) = dirs.pop() {
        for entry in fs::read_dir(dir).into_iter().flatten().flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            if name.ends_with(".slice") {
                dirs.push(entry.path());
            } else if name.ends_with(".scope")
                && fs::read_to_string(entry.path().join("cgroup.events"))
                    .is_ok_and(|s| s.lines().any(|l| l == "populated 1"))
            {
                out.push(name);
            }
        }
    }
    out
}

fn is_running(id: &str, path: &str) -> bool {
    let dir = Path::new("/sys/fs/cgroup").join(path.trim_start_matches('/'));
    let mut pids = BTreeSet::new();
    if let Ok((_, anchor)) = app_names(&slug(id)) {
        group_pids(&dir, &anchor, &mut pids);
    }
    !pids.is_empty()
}

fn is_outside(entry: &Entry, units: &[String]) -> bool {
    units
        .iter()
        .any(|u| entry.scopes.iter().any(|p| u.starts_with(p)))
}

fn group_pids(dir: &Path, anchor: &str, out: &mut BTreeSet<u32>) {
    if let Ok(text) = fs::read_to_string(dir.join("cgroup.procs")) {
        out.extend(text.lines().filter_map(|x| x.parse::<u32>().ok()));
    }
    for entry in fs::read_dir(dir).into_iter().flatten().flatten() {
        if entry.file_type().is_ok_and(|t| t.is_dir()) && entry.file_name() != anchor {
            group_pids(&entry.path(), anchor, out);
        }
    }
}

/// Watches the first seconds of the launch and reports processes that left the group.
fn verify_group(name: &str, path: &str, anchor: &str, main: Option<u32>) -> Result<()> {
    let dir = Path::new("/sys/fs/cgroup").join(path.trim_start_matches('/'));
    let inside = format!("{path}/");
    // The main process may leave the group before the first scan.
    let mut seen: BTreeSet<u32> = main.into_iter().collect();
    let mut alive = BTreeSet::<u32>::new();
    for _ in 0..20 {
        std::thread::sleep(std::time::Duration::from_millis(200));
        alive.clear();
        group_pids(&dir, anchor, &mut alive);
        seen.extend(&alive);
        for pid in &seen {
            let Ok(text) = fs::read_to_string(format!("/proc/{pid}/cgroup")) else {
                continue;
            };
            let Some(now) = text.lines().find_map(|l| l.strip_prefix("0::")) else {
                continue;
            };
            ensure!(
                now == path || now.starts_with(&inside),
                tfmt!(
                    "{name}: процесс {pid} вышел из группы SplitTun ({now}). Правило на него не действует: закройте приложение.",
                    "{name}: process {pid} left the SplitTun group ({now}). The rule no longer applies to it. Close the app."
                )
            );
        }
    }
    ensure!(
        !alive.is_empty(),
        tfmt!(
            "{name}: в группе SplitTun не осталось процессов. Вероятно, приложение уже было открыто обычным способом: полностью закройте его и запустите снова.",
            "{name}: no processes remain in the SplitTun group. The app may already be open outside SplitTun. Quit it completely and try again."
        )
    );
    Ok(())
}

fn dirs() -> Vec<PathBuf> {
    let mut paths = Vec::new();
    let home = env::var_os("HOME").map(PathBuf::from);
    if let Some(user) = env::var_os("XDG_DATA_HOME")
        .map(PathBuf::from)
        .filter(|x| x.is_absolute())
        .or_else(|| home.as_ref().map(|h| h.join(".local/share")))
    {
        paths.push(user);
    }
    if let Some(data_dirs) = env::var_os("XDG_DATA_DIRS").filter(|s| !s.is_empty()) {
        paths.extend(env::split_paths(&data_dirs).filter(|p| p.is_absolute()));
    }
    paths.extend([
        PathBuf::from("/usr/local/share"),
        PathBuf::from("/usr/share"),
    ]);
    if let Some(home) = home {
        paths.push(home.join(".local/share/flatpak/exports/share"));
    }
    paths.extend([
        PathBuf::from("/var/lib/flatpak/exports/share"),
        PathBuf::from("/var/lib/snapd/desktop"),
    ]);
    let mut seen = BTreeSet::new();
    paths
        .into_iter()
        .map(|p| p.join("applications"))
        .filter(|p| seen.insert(p.clone()))
        .collect()
}

fn walk(dir: &Path, relative: &Path, out: &mut Vec<(String, PathBuf)>, depth: u8) {
    if depth > 4 || out.len() >= CATALOG_LIMIT {
        return;
    }
    let mut children: Vec<_> = fs::read_dir(dir).into_iter().flatten().flatten().collect();
    children.sort_by_key(|e| e.file_name());
    for entry in children {
        if out.len() >= CATALOG_LIMIT {
            break;
        }
        let rel = relative.join(entry.file_name());
        if entry.file_type().is_ok_and(|t| t.is_dir()) {
            walk(&entry.path(), &rel, out, depth + 1);
        } else if rel.extension() == Some("desktop".as_ref())
            && let Some(s) = rel.to_str()
        {
            let id = s.replace('/', "-");
            if id.len() <= 240 && !id.chars().any(|c| c.is_control()) {
                out.push((id, entry.path()));
            }
        }
    }
}

fn locale_keys() -> Vec<String> {
    let raw = ["LC_ALL", "LC_MESSAGES", "LANG"]
        .into_iter()
        .filter_map(|k| env::var(k).ok())
        .find(|v| !v.is_empty())
        .unwrap_or_default();
    let (main, modifier) = raw.split_once('@').unwrap_or((&raw, ""));
    let main = main.split('.').next().unwrap_or("");
    let lang = main.split('_').next().unwrap_or("");
    let mut keys = Vec::new();
    for l in [
        format!("{main}@{modifier}"),
        main.to_owned(),
        format!("{lang}@{modifier}"),
        lang.to_owned(),
    ] {
        if !l.is_empty() && !l.ends_with('@') && !l.starts_with('@') {
            keys.push(format!("Name[{l}]"));
        }
    }
    keys.push("Name".into());
    keys
}

fn unescape(value: &str) -> String {
    let mut result = String::new();
    let mut chars = value.chars();
    while let Some(c) = chars.next() {
        if c != '\\' {
            result.push(c);
            continue;
        }
        match chars.next() {
            Some('s') => result.push(' '),
            Some('n') => result.push('\n'),
            Some('t') => result.push('\t'),
            Some('r') => result.push('\r'),
            Some('\\') => result.push('\\'),
            Some(other) => {
                result.push('\\');
                result.push(other);
            }
            None => result.push('\\'),
        }
    }
    result
}

fn split_exec(input: &str) -> Result<Vec<String>> {
    let mut words = Vec::new();
    let (mut quote, mut word, mut present) = (false, String::new(), false);
    let mut chars = input.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '"' => {
                quote = !quote;
                present = true;
            }
            '\\' if quote
                && chars
                    .peek()
                    .is_some_and(|x| matches!(x, '"' | '\\' | '$' | '`')) =>
            {
                word.push(chars.next().expect("peeked"));
                present = true;
            }
            ' ' | '\t' if !quote => {
                if present {
                    words.push(std::mem::take(&mut word));
                    present = false;
                }
            }
            c if c.is_control() => bail!(tr!(
                "Управляющий символ в Exec",
                "Control character in Exec"
            )),
            c => {
                word.push(c);
                present = true;
            }
        }
    }
    ensure!(
        !quote,
        tr!("Незакрытые кавычки в Exec", "Unclosed quotes in Exec")
    );
    if present {
        words.push(word);
    }
    ensure!(
        words
            .first()
            .is_some_and(|w| !w.is_empty() && !w.contains('=') && !w.contains('%')),
        tr!("Неверная команда Exec", "Invalid Exec command")
    );
    Ok(words)
}

fn argv(exec: &str, name: &str, file: &Path, icon: &str) -> Result<Vec<String>> {
    let mut words = split_exec(&unescape(exec))?.into_iter();
    let mut args = vec![
        words
            .next()
            .context(tr!("Пустой Exec", "Empty Exec field"))?,
    ];
    for word in words {
        if word == "%i" {
            if !icon.is_empty() {
                args.extend(["--icon".into(), icon.into()]);
            }
            continue;
        }
        let mut chars = word.chars();
        let mut expanded = String::new();
        let mut removed_code = false;
        while let Some(c) = chars.next() {
            if c != '%' {
                expanded.push(c);
                continue;
            }
            match chars.next() {
                Some('%') => expanded.push('%'),
                Some('c') => expanded.push_str(name),
                Some('k') => expanded.push_str(file.to_str().context(tr!(
                    "Некорректный путь ярлыка",
                    "Invalid desktop entry path"
                ))?),
                Some('f' | 'u' | 'd' | 'D' | 'n' | 'N' | 'v' | 'm') => removed_code = true,
                Some('F' | 'U') if matches!(word.as_str(), "%F" | "%U") => removed_code = true,
                _ => bail!(tr!(
                    "Неподдерживаемый код поля в Exec",
                    "Unsupported field code in Exec"
                )),
            }
        }
        if !expanded.is_empty() || !removed_code {
            args.push(expanded);
        }
    }
    Ok(args)
}

fn executable(program: &str) -> Option<PathBuf> {
    let check = |path: &Path| {
        fs::metadata(path).is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
    };
    let path = PathBuf::from(program);
    if path.is_absolute() {
        return check(&path).then_some(path);
    }
    if program.contains('/') || program.is_empty() {
        return None;
    }
    let paths = env::var_os("PATH").unwrap_or_default();
    env::split_paths(&paths)
        .chain([
            PathBuf::from("/usr/local/bin"),
            PathBuf::from("/usr/bin"),
            PathBuf::from("/snap/bin"),
        ])
        .filter(|p| p.is_absolute())
        .map(|p| p.join(program))
        .find(|p| check(p))
}

fn parse(id: &str, text: &str, file: &Path, locales: &[String], desktop: &[&str]) -> Option<Entry> {
    let (mut main, mut fields) = (false, BTreeMap::new());
    for line in text.trim_start_matches('\u{feff}').lines().map(str::trim) {
        if line.starts_with('[') && line.ends_with(']') {
            if main {
                break;
            }
            main = line == "[Desktop Entry]";
        } else if main
            && !line.starts_with('#')
            && let Some((key, value)) = line.split_once('=')
        {
            fields.entry(key.trim()).or_insert(value);
        }
    }
    let value = |key| fields.get(key).copied().unwrap_or("");
    if value("Type") != "Application" || value("Hidden") == "true" || value("NoDisplay") == "true" {
        return None;
    }
    if !desktop.is_empty() {
        let only = value("OnlyShowIn");
        let not = value("NotShowIn");
        if (!only.is_empty() && !only.split(';').any(|x| desktop.contains(&x)))
            || not.split(';').any(|x| desktop.contains(&x))
        {
            return None;
        }
    }
    let name: String = unescape(locales.iter().map(|k| value(k)).find(|v| !v.is_empty())?)
        .chars()
        .filter(|c| {
            !c.is_control() && !matches!(c, '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
        })
        .take(112)
        .collect();
    if name.trim().is_empty() {
        return None;
    }
    let path = unescape(value("Path"));
    let cwd = (!path.is_empty() && Path::new(&path).is_absolute()).then(|| PathBuf::from(path));
    let mut launch = argv(value("Exec"), &name, file, &unescape(value("Icon"))).ok();
    if let Some(args) = &mut launch {
        if let Some(bin) = executable(&args[0]).and_then(|b| b.to_str().map(str::to_owned)) {
            args[0] = bin;
        } else {
            launch = None;
        }
    }
    let unavailable = if value("Terminal") == "true" {
        Some(tr!(
            "Требуется отдельный терминал",
            "Requires a separate terminal"
        ))
    } else if !value("TryExec").is_empty() && executable(&unescape(value("TryExec"))).is_none() {
        Some(tr!("Исполняемый файл недоступен", "Executable unavailable"))
    } else if launch.is_none() {
        Some(tr!(
            "Нет поддерживаемой команды запуска",
            "No supported launch command"
        ))
    } else {
        None
    };
    let snap = (value("X-SnapInstanceName"), value("X-SnapAppName"));
    let valid = |s: &str| {
        !s.is_empty()
            && s.bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
    };
    let snap = (valid(snap.0) && valid(snap.1)).then_some(snap);
    let program = launch.as_ref().map_or("", |a| a[0].as_str());
    let scopes = scope_prefixes(id, snap, program);
    // Do not hand the window to a terminal server outside the selected slice.
    if id == "org.gnome.Ptyxis.desktop"
        && Path::new(program)
            .file_name()
            .is_some_and(|s| s == "ptyxis")
        && let Some(args) = &mut launch
        && args.len() == 1
    {
        args.push("--standalone".into());
    }
    Some(Entry {
        name,
        icon: unescape(value("Icon")),
        argv: launch,
        cwd,
        unavailable,
        scopes,
    })
}

fn catalog() -> BTreeMap<String, Entry> {
    let desktops = env::var("XDG_CURRENT_DESKTOP").unwrap_or_default();
    let desktops = desktops
        .split(':')
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>();
    let locales = locale_keys();
    let mut seen = BTreeSet::new();
    let mut apps = BTreeMap::new();
    for dir in dirs() {
        let mut files = Vec::new();
        walk(&dir, Path::new(""), &mut files, 0);
        for (id, path) in files {
            if id == OWN_ID || !seen.insert(id.clone()) {
                continue;
            }
            if fs::metadata(&path).is_ok_and(|m| m.is_file() && m.len() <= FILE_LIMIT)
                && let Ok(f) = fs::File::open(&path)
            {
                let mut text = String::new();
                if f.take(FILE_LIMIT + 1).read_to_string(&mut text).is_ok()
                    && text.len() as u64 <= FILE_LIMIT
                    && let Some(entry) = parse(&id, &text, &path, &locales, &desktops)
                {
                    apps.insert(id, entry);
                }
            }
        }
    }
    apps
}

fn match_path(rule: &Rule, path: &str) -> bool {
    rule.kind == Kind::App && rule.value == path
}

pub fn list(state: &Status) -> Vec<Item> {
    list_entries(state, &catalog())
}

fn list_entries(state: &Status, entries: &BTreeMap<String, Entry>) -> Vec<Item> {
    let units = open_units();
    #[cfg(feature = "desktop")]
    let selected = crate::login::selected().unwrap_or_default();
    #[cfg(not(feature = "desktop"))]
    let selected = BTreeSet::<String>::new();
    let mut items: Vec<_> = entries
        .iter()
        .map(|(id, entry)| {
            let outside = is_outside(entry, &units);
            let path = path_for(id);
            let running = is_running(id, &path);
            let draft = state
                .state
                .draft
                .rules
                .iter()
                .find(|r| r.enabled && match_path(r, &path));
            let active = state
                .state
                .active
                .iter()
                .flat_map(|x| &x.rules)
                .find(|r| r.enabled && match_path(r, &path));
            let interface = |r: Option<&Rule>| r.map(|r| r.interface.clone());
            let direct = |r: Option<&Rule>| r.map(|r| r.direct.clone()).unwrap_or_default();
            Item {
                autostart: selected.contains(id),
                icon: entry.icon.clone(),
                id: id.clone(),
                name: entry.name.clone(),
                unavailable: entry.unavailable,
                draft_interface: interface(draft),
                active_interface: interface(active),
                draft_direct: direct(draft),
                active_direct: direct(active),
                draft_group: draft.and_then(|r| r.group.clone()),
                active_group: active.and_then(|r| r.group.clone()),
                running,
                outside,
            }
        })
        .collect();
    items.sort_by_cached_key(|x| (x.name.to_lowercase(), x.id.clone()));
    items
}

fn update(
    mut config: Config,
    apps: &[(String, String, String)],
    target: Option<Target>,
) -> Result<Config> {
    let settings = match target {
        Some(Target::Interface(interface, direct)) => {
            Some((interface.to_owned(), direct.to_vec(), None))
        }
        Some(Target::Group(name)) => {
            let group = config.groups.iter().find(|g| g.name == name);
            let group = group
                .with_context(|| tfmt!("Группа не найдена: {name}", "Group not found: {name}"))?;
            Some((
                group.interface.clone(),
                group.direct.clone(),
                Some(name.to_owned()),
            ))
        }
        None => None,
    };
    for (id, name, path) in apps {
        if let Some((interface, direct, group)) = &settings {
            if let Some(rule) = config.rules.iter_mut().find(|r| match_path(r, path)) {
                rule.interface = interface.clone();
                rule.enabled = true;
                rule.direct = direct.clone();
                rule.group = group.clone();
            } else {
                config.rules.push(Rule {
                    name: format!(
                        "App: {} · {}",
                        name.chars().take(38).collect::<String>().trim(),
                        &slug(id)[4..16]
                    ),
                    enabled: true,
                    kind: Kind::App,
                    value: path.clone(),
                    interface: interface.clone(),
                    direct: direct.clone(),
                    group: group.clone(),
                });
            }
        } else {
            config.rules.retain(|r| !match_path(r, path));
        }
    }
    config.normalized()
}

pub fn assign(
    socket: &Path,
    revision: u64,
    ids: &[String],
    target: Option<Target>,
) -> Result<Status> {
    ensure!(
        !ids.is_empty() && ids.len() <= MAX_RULES,
        tfmt!(
            "Выберите от 1 до {MAX_RULES} приложений",
            "Select 1 to {MAX_RULES} apps"
        )
    );
    let state = service::status(socket)?;
    ensure!(
        revision == state.state.revision,
        tr!(
            "Черновик изменён другим клиентом. Обновите список.",
            "Another client changed the draft. Refresh the list."
        )
    );
    if let Some(Target::Interface(name, direct)) = target {
        for t in std::iter::once(name).chain(direct.iter().map(|d| d.interface.as_str())) {
            ensure!(
                state.interfaces.iter().any(|i| i.name == t),
                tfmt!("Интерфейс {t} не обнаружен", "Interface {t} not found")
            );
        }
    }
    let entries = catalog();
    let mut paths = BTreeSet::new();
    let mut apps = Vec::new();
    for id in ids.iter().collect::<BTreeSet<_>>() {
        let entry = entries.get(id).context(tr!(
            "Приложение не найдено в локальном списке",
            "App not found in the local catalog"
        ))?;
        if target.is_some() {
            ensure!(
                entry.unavailable.is_none(),
                "{}: {}",
                entry.name,
                entry.unavailable.unwrap_or_default()
            );
        }
        let path = path_for(id);
        ensure!(
            paths.insert(path.clone()),
            tr!("Неоднозначный идентификатор приложения", "Ambiguous app ID")
        );
        apps.push((id.clone(), entry.name.clone(), path));
    }
    let config = update(state.state.draft, &apps, target)?;
    match service::rpc(socket, Request::Save { revision, config })? {
        Response::Status(s) => Ok(s),
        _ => bail!(tr!("Неверный ответ службы", "Invalid service response")),
    }
}

/// Waits until the copy opened without SplitTun is closed.
fn wait_closed(entry: &Entry) -> Result<()> {
    for _ in 0..WAIT_SECONDS {
        if !is_outside(entry, &open_units()) {
            return Ok(());
        }
        std::thread::sleep(std::time::Duration::from_secs(1));
    }
    bail!(tfmt!(
        "{}: приложение не закрыли за 10 минут, запуск отменён",
        "{}: launch canceled because the app was not closed within 10 minutes",
        entry.name
    ))
}

fn waiting() -> std::sync::MutexGuard<'static, BTreeSet<String>> {
    static WAITING: Mutex<BTreeSet<String>> = Mutex::new(BTreeSet::new());
    WAITING.lock().unwrap_or_else(|e| e.into_inner())
}

/// Starts the application now, or in the background once its current copy is closed.
/// Returns true when it has to wait. Browsers showing the Web UI need exactly this.
/// `report` receives an error that happens after the function has returned.
pub fn launch_when_closed(socket: &Path, id: &str, report: fn(&str)) -> Result<bool> {
    let outside = catalog()
        .remove(id)
        .filter(|entry| is_outside(entry, &open_units()));
    let Some(entry) = outside else {
        launch(socket, id)?;
        return Ok(false);
    };
    check_active(&service::status(socket)?, id)?;
    if waiting().insert(id.to_owned()) {
        let (socket, id) = (socket.to_owned(), id.to_owned());
        let en = crate::i18n::english();
        std::thread::spawn(move || {
            crate::i18n::with_language(en, || {
                if let Err(e) = wait_closed(&entry).and_then(|()| launch(&socket, &id)) {
                    report(&format!("{e:#}"));
                }
                waiting().remove(&id);
            })
        });
    }
    Ok(true)
}

#[derive(Default)]
pub struct Started {
    pub launched: Vec<String>,
    pub waiting: Vec<String>,
    pub failed: Vec<String>,
}

/// Starts every application of an applied group that is not running in SplitTun yet.
pub fn launch_group(socket: &Path, group: &str, report: fn(&str)) -> Result<Started> {
    launch_group_inner(socket, group, Some(report))
}

/// Unlike the tray and Web UI, the CLI must stay alive for deferred launches.
pub fn launch_group_cli(socket: &Path, group: &str) -> Result<()> {
    let done = launch_group_inner(socket, group, None)?;
    ensure!(done.failed.is_empty(), "{}", done.failed.join("\n"));
    Ok(())
}

fn group_members(items: Vec<Item>, group: &str, cli: bool) -> Result<(Vec<Item>, Vec<Item>)> {
    let mut found = false;
    let members = items
        .into_iter()
        .filter(|i| i.active_group.as_deref() == Some(group) && (cli || i.unavailable.is_none()));
    let mut ready = Vec::new();
    let mut outside = Vec::new();
    for item in members {
        found = true;
        if !item.running {
            if item.outside {
                outside.push(item);
            } else {
                ready.push(item);
            }
        }
    }
    ensure!(
        found,
        tfmt!(
            "{group}: в действующих правилах нет приложений этой группы",
            "{group}: no apps in this group have active rules"
        )
    );
    Ok((ready, outside))
}

fn launch_group_inner(socket: &Path, group: &str, report: Option<fn(&str)>) -> Result<Started> {
    let state = service::status(socket)?;
    let entries = catalog();
    let (ready, mut outside) =
        group_members(list_entries(&state, &entries), group, report.is_none())?;
    let mut out = Started::default();
    outside.retain(|item| {
        if let Err(e) = check_active(&state, &item.id) {
            out.failed.push(format!("{}: {e:#}", item.name));
            return false;
        }
        if report.is_none() {
            show_waiting(&item.name);
        }
        true
    });
    launch_batch(socket, &state, &entries, &ready, Some(group), &mut out);
    if let Some(report) = report {
        out.waiting = outside.iter().map(|item| item.name.clone()).collect();
        outside.retain(|item| waiting().insert(item.id.clone()));
        if !outside.is_empty() {
            let (socket, group) = (socket.to_owned(), group.to_owned());
            let en = crate::i18n::english();
            std::thread::spawn(move || {
                crate::i18n::with_language(en, || {
                    wait_for_group(&socket, &group, &entries, outside, |batch| {
                        for error in batch.failed {
                            report(&error);
                        }
                    });
                })
            });
        }
    } else {
        wait_for_group(socket, group, &entries, outside, |batch| {
            out.launched.extend(batch.launched);
            out.failed.extend(batch.failed);
        });
    }
    Ok(out)
}

/// Poll all outside windows together, without occupying a launch worker per
/// window. Every newly closed set goes through the same bounded batch runner.
fn wait_for_group(
    socket: &Path,
    group: &str,
    entries: &BTreeMap<String, Entry>,
    mut outside: Vec<Item>,
    mut completed: impl FnMut(Started),
) {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(WAIT_SECONDS as u64);
    while !outside.is_empty() {
        let units = open_units();
        let (closed, pending): (Vec<_>, Vec<_>) = outside
            .into_iter()
            .partition(|item| !is_outside(&entries[&item.id], &units));
        outside = pending;
        if !closed.is_empty() {
            let mut batch = Started::default();
            match service::status(socket) {
                Ok(state) => {
                    launch_batch(socket, &state, entries, &closed, Some(group), &mut batch)
                }
                Err(e) => batch
                    .failed
                    .extend(closed.iter().map(|item| format!("{}: {e:#}", item.name))),
            }
            for item in closed {
                waiting().remove(&item.id);
            }
            completed(batch);
        }
        if !outside.is_empty() && std::time::Instant::now() >= deadline {
            let mut batch = Started::default();
            for item in outside {
                waiting().remove(&item.id);
                batch.failed.push(tfmt!(
                    "{}: приложение не закрыли за 10 минут, запуск отменён",
                    "{}: launch canceled because the app was not closed within 10 minutes",
                    item.name
                ));
            }
            completed(batch);
            break;
        }
        if !outside.is_empty() {
            std::thread::sleep(std::time::Duration::from_secs(1));
        }
    }
}

/// Adds an application to a group and applies that at once.
/// Refuses to apply unrelated edits that are still waiting in the draft.
pub fn add_to_group(socket: &Path, id: &str, group: &str) -> Result<()> {
    let state = service::status(socket)?;
    let draft = &state.state.draft;
    match &state.state.active {
        Some(active) => ensure!(
            draft.same_traffic(active),
            tr!(
                "В черновике есть неприменённые изменения. Откройте SplitTun, проверьте и примените их.",
                "The draft has unapplied changes. Open SplitTun to review and apply them."
            )
        ),
        None => ensure!(
            draft.rules.is_empty(),
            tr!(
                "Правила выключены. Сначала включите их.",
                "Rules are off. Enable them first."
            )
        ),
    }
    let ids = [id.to_owned()];
    let saved = assign(
        socket,
        state.state.revision,
        &ids,
        Some(Target::Group(group)),
    )?;
    let revision = saved.state.revision;
    service::rpc(socket, Request::Apply { revision })?;
    Ok(())
}

/// Command line variant: stays in the foreground until the application is started.
pub fn launch_waiting(socket: &Path, id: &str) -> Result<()> {
    check_active(&service::status(socket)?, id)?;
    if let Some(entry) = catalog().remove(id)
        && is_outside(&entry, &open_units())
    {
        show_waiting(&entry.name);
        wait_closed(&entry)?;
    }
    launch(socket, id)
}

fn show_waiting(name: &str) {
    println!(
        "{}",
        tfmt!(
            "{name} открыт без SplitTun. Закройте его: он сам откроется через SplitTun.",
            "{name} is open outside SplitTun. Close it to reopen it automatically through SplitTun."
        )
    );
}

fn check_active(state: &Status, id: &str) -> Result<String> {
    ensure!(
        state.mode == "live" && state.installed,
        tr!(
            "Сначала примените правила в рабочем режиме",
            "Apply rules in live mode first"
        )
    );
    let expected = path_for(id);
    ensure!(
        state
            .state
            .active
            .iter()
            .flat_map(|c| &c.rules)
            .any(|r| r.enabled && match_path(r, &expected)),
        tr!(
            "У приложения нет активного правила. Сначала примените черновик.",
            "This app has no active rule. Apply the draft first."
        )
    );
    Ok(expected)
}

const LOGIN_WIDTH: usize = 8;

// Bounded, ordered results. A failed worker must not abort its neighbours or
// cause a second attempt to launch a program which may already have started.
fn parallel<T: Sync, R: Send>(jobs: &[T], f: impl Fn(&T) -> Result<R> + Sync) -> Vec<Result<R>> {
    let mut results = Vec::with_capacity(jobs.len());
    let en = crate::i18n::english();
    for chunk in jobs.chunks(LOGIN_WIDTH) {
        std::thread::scope(|scope| {
            let handles: Vec<_> = chunk
                .iter()
                .map(|job| {
                    std::thread::Builder::new()
                        .spawn_scoped(scope, || crate::i18n::with_language(en, || f(job)))
                })
                .collect();
            for handle in handles {
                results.push(match handle {
                    Ok(h) => h.join().unwrap_or_else(|_| {
                        Err(anyhow::anyhow!(tr!(
                            "Сбой потока запуска",
                            "Launch worker failed"
                        )))
                    }),
                    Err(e) => Err(e.into()),
                });
            }
        });
    }
    results
}

struct LaunchJob<'a> {
    item: &'a Item,
    entry: &'a Entry,
    args: &'a [String],
    name: String,
    path: String,
    scopes: Vec<String>,
}

impl<'a> LaunchJob<'a> {
    fn new(item: &'a Item, state: &Status, entries: &'a BTreeMap<String, Entry>) -> Result<Self> {
        let path = check_active(state, &item.id)?;
        let entry = entries
            .get(&item.id)
            .context(tr!("Ярлык не найден", "Desktop entry not found"))?;
        if let Some(why) = entry.unavailable {
            bail!("{why}");
        }
        let args = entry
            .argv
            .as_deref()
            .context(tr!("Нет команды запуска", "No launch command"))?;
        let name = slug(&item.id);
        let scopes = launch_scopes(entry, args, &name);
        Ok(Self {
            item,
            entry,
            args,
            name,
            path,
            scopes,
        })
    }

    fn prepare(&self) -> Result<()> {
        ensure!(
            prepare(&self.name)? == self.path,
            tr!(
                "Нестандартный путь systemd cgroup",
                "Unexpected systemd cgroup path"
            )
        );
        Ok(())
    }

    fn check_group(&self, state: &Status, group: &str) -> Result<()> {
        check_active(state, &self.item.id)?;
        ensure!(
            state
                .state
                .active
                .iter()
                .flat_map(|c| &c.rules)
                .any(|r| r.enabled
                    && match_path(r, &self.path)
                    && r.group.as_deref() == Some(group)),
            tr!(
                "Назначение изменилось во время запуска",
                "The assignment changed during launch"
            )
        );
        Ok(())
    }

    fn launch(&self, socket: &Path, state: &Status, group: Option<&str>) -> Result<bool> {
        let id = &self.item.id;
        if is_running(id, &self.path) {
            return Ok(false);
        }
        if let Some(group) = group {
            self.check_group(state, group)?;
        } else {
            #[cfg(not(feature = "desktop"))]
            return Ok(false);
            #[cfg(feature = "desktop")]
            if !crate::tray::autostart_enabled() || !crate::login::selected()?.contains(id) {
                return Ok(false);
            }
            #[cfg(feature = "desktop")]
            self.check_login(state)?;
        }
        ensure!(
            !is_outside(self.entry, &open_units()),
            tr!("Уже открыто вне SplitTun", "Already open outside SplitTun")
        );
        confirm_ready(socket, &self.path)?;
        start_pinned(self.entry, self.args, &self.name, &self.path)?;
        Ok(true)
    }

    #[cfg(feature = "desktop")]
    fn check_login(&self, state: &Status) -> Result<()> {
        check_active(state, &self.item.id)?;
        ensure!(
            crate::login::ready(state, self.item),
            tr!("Интерфейс не готов", "Interface not ready")
        );
        for cfg in [
            state
                .state
                .active
                .as_ref()
                .context(tr!("Правила выключены", "Rules are off"))?,
            &state.state.draft,
        ] {
            ensure!(
                cfg.rules.iter().any(|r| r.enabled
                    && match_path(r, &self.path)
                    && Some(&r.interface) == self.item.active_interface.as_ref()
                    && r.direct == self.item.active_direct),
                tr!(
                    "Назначение изменилось во время запуска",
                    "The assignment changed during launch"
                )
            );
        }
        Ok(())
    }
}

#[cfg(feature = "desktop")]
pub fn launch_at_login(socket: &Path, state: &Status, items: &[&Item]) -> Vec<String> {
    let mut out = Started::default();
    launch_batch(
        socket,
        state,
        &catalog(),
        items.iter().copied(),
        None,
        &mut out,
    );
    out.failed
}

/// Prepare every anchor before the first Ready RPC so the daemon can install
/// the whole batch during one refresh. Write shared systemd configuration on
/// one thread; launch and monitor independent applications concurrently.
fn launch_batch<'a>(
    socket: &Path,
    state: &Status,
    entries: &BTreeMap<String, Entry>,
    items: impl IntoIterator<Item = &'a Item>,
    group: Option<&str>,
    out: &mut Started,
) {
    let mut jobs = Vec::new();
    let mut owners = BTreeMap::new();
    for item in items {
        match LaunchJob::new(item, state, entries).and_then(|job| {
            if let Some(group) = group {
                job.check_group(state, group)?;
            }
            Ok(job)
        }) {
            Ok(job) => {
                if let Some(other) = job.scopes.iter().find_map(|s| owners.get(s)) {
                    out.failed.push(tfmt!(
                        "{}: общая область systemd с {other}, запуск пропущен",
                        "{}: shares a systemd scope with {other}, skipping launch",
                        item.name
                    ));
                    continue;
                }
                for scope in &job.scopes {
                    owners.insert(scope.clone(), &item.name);
                }
                jobs.push(job);
            }
            Err(e) => out.failed.push(format!("{}: {e:#}", item.name)),
        }
    }
    if jobs.is_empty() {
        return;
    }
    let pinned = match pin_jobs(jobs, &mut out.failed) {
        Ok(pinned) => pinned,
        Err(e) => {
            out.failed
                .push(tfmt!("Запуск отменён: {e:#}", "Launch canceled: {e:#}"));
            return;
        }
    };
    if pinned.is_empty() {
        return;
    }
    let current = match service::status(socket) {
        Ok(s) => s,
        Err(e) => {
            out.failed.push(tfmt!(
                "Не удалось подтвердить правила: {e:#}",
                "Could not verify rules: {e:#}"
            ));
            return;
        }
    };
    run_pinned(&pinned, out, |job| job.launch(socket, &current, group));
}

fn pin_jobs<'a>(jobs: Vec<LaunchJob<'a>>, errors: &mut Vec<String>) -> Result<Vec<LaunchJob<'a>>> {
    let prepared = parallel(&jobs, LaunchJob::prepare);
    let mut pinned = Vec::new();
    let updates = ScopeUpdates::begin()?;
    for (job, result) in jobs.into_iter().zip(prepared) {
        match result.and_then(|()| updates.write(&job.scopes, &app_names(&job.name)?.0)) {
            Ok(()) => pinned.push(job),
            Err(e) => errors.push(format!("{}: {e:#}", job.item.name)),
        }
    }
    if !pinned.is_empty() {
        updates.finish(reload_scopes)?;
    }
    Ok(pinned)
}

fn run_pinned(
    jobs: &[LaunchJob<'_>],
    out: &mut Started,
    launch: impl Fn(&LaunchJob<'_>) -> Result<bool> + Sync,
) {
    let results = parallel(jobs, launch);
    for (job, result) in jobs.iter().zip(results) {
        match result {
            Ok(true) => out.launched.push(job.item.name.clone()),
            Ok(false) => (),
            Err(e) => out.failed.push(format!("{}: {e:#}", job.item.name)),
        }
    }
}

pub fn launch(socket: &Path, id: &str) -> Result<()> {
    let state = service::status(socket)?;
    let expected = check_active(&state, id)?;
    let entries = catalog();
    let entry = entries.get(id).context(tr!(
        "Приложение не найдено в локальном списке",
        "App not found in the local catalog"
    ))?;
    if let Some(why) = entry.unavailable {
        bail!("{why}");
    }
    let args = entry
        .argv
        .as_ref()
        .context(tr!("Нет команды запуска", "No launch command"))?;
    let name = slug(id);
    let path = prepare(&name)?;
    ensure!(
        path == expected,
        tfmt!(
            "Нестандартный путь systemd cgroup: {path}",
            "Unexpected systemd cgroup path: {path}"
        )
    );
    confirm_ready(socket, &path)?;
    start(entry, args, &name, &expected)
}

fn confirm_ready(socket: &Path, path: &str) -> Result<()> {
    ensure!(
        matches!(
            service::rpc(
                socket,
                Request::Ready {
                    path: path.to_owned()
                }
            )?,
            Response::Ready
        ),
        tr!(
            "Служба не подтвердила запуск",
            "The service did not confirm the launch"
        )
    );
    Ok(())
}

fn launch_scopes(entry: &Entry, args: &[String], name: &str) -> Vec<String> {
    let mut scopes = entry.scopes.clone();
    // Ptyxis moves each shell to its own transient scope. Do not use this
    // prefix for outside-window detection: a shell can outlive its window.
    if args.get(1).is_some_and(|s| s == "--standalone")
        && args
            .first()
            .is_some_and(|s| Path::new(s).file_name().is_some_and(|v| v == "ptyxis"))
        && name == slug("org.gnome.Ptyxis.desktop")
    {
        scopes.push("ptyxis-spawn-".into());
    }
    scopes
}

fn start(entry: &Entry, args: &[String], name: &str, expected: &str) -> Result<()> {
    let updates = ScopeUpdates::begin()?;
    updates.write(&launch_scopes(entry, args, name), &app_names(name)?.0)?;
    updates.finish(reload_scopes)?;
    start_pinned(entry, args, name, expected)
}

fn start_pinned(entry: &Entry, args: &[String], name: &str, expected: &str) -> Result<()> {
    let (slice, anchor) = app_names(name)?;
    let unit = format!(
        "splittun-run-{name}-{}.service",
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)?
            .as_micros()
    );
    let mut command = user_command("/usr/bin/systemd-run");
    command.args([
        "--user",
        "--quiet",
        "--collect",
        "--unit",
        &unit,
        "--slice",
        &slice,
        "--property=Type=exec",
    ]);
    if let Some(cwd) = &entry.cwd {
        command.arg("--working-directory").arg(cwd);
    }
    for key in [
        "DISPLAY",
        "WAYLAND_DISPLAY",
        "XAUTHORITY",
        "XDG_CURRENT_DESKTOP",
    ] {
        if let Some(value) = env::var(key).ok().filter(|s| !s.is_empty()) {
            command.arg(format!("--setenv={key}={value}"));
        }
    }
    let output = command.arg("--").args(args).output()?;
    ensure!(
        output.status.success(),
        tfmt!(
            "Не удалось запустить {}: {}",
            "Could not launch {}: {}",
            entry.name,
            String::from_utf8_lossy(&output.stderr).trim()
        )
    );
    let main = user_command("/usr/bin/systemctl")
        .args([
            "--user",
            "show",
            "--property=MainPID",
            "--value",
            "--",
            &unit,
        ])
        .output()
        .ok()
        .and_then(|o| String::from_utf8(o.stdout).ok()?.trim().parse().ok())
        .filter(|pid| *pid != 0);
    verify_group(&entry.name, expected, &anchor, main)
}

pub fn log(text: &str) {
    eprintln!("{text}");
}

pub fn handle(socket: &Path, req: DesktopRequest) -> Result<DesktopResponse> {
    Ok(match req {
        DesktopRequest::TargetUnits { scope } => DesktopResponse::Units(crate::targets::units(
            scope,
            service::status(socket)?.mode == "demo",
        )?),
        DesktopRequest::TargetAdd {
            scope,
            input,
            expected,
            interface,
            revision,
        } => DesktopResponse::Status(Box::new(crate::targets::assign(
            socket,
            revision,
            scope,
            &input,
            expected.as_deref(),
            interface,
        )?)),
        DesktopRequest::Trace { id, address } => {
            ensure!(
                catalog().contains_key(&id),
                tr!("Ярлык не найден", "Desktop entry not found")
            );
            match service::rpc(
                socket,
                Request::Route {
                    path: path_for(&id),
                    address,
                },
            )? {
                Response::Route(data) => DesktopResponse::Route(data),
                _ => bail!(tr!("Неверный ответ службы", "Unexpected service response")),
            }
        }
        DesktopRequest::List => DesktopResponse::Apps(list(&service::status(socket)?)),
        #[cfg(feature = "desktop")]
        DesktopRequest::Icons => {
            DesktopResponse::Icons(crate::icons::load(&list(&service::status(socket)?)))
        }
        #[cfg(feature = "desktop")]
        DesktopRequest::Startup => DesktopResponse::Startup(crate::login::settings()?),
        #[cfg(feature = "desktop")]
        DesktopRequest::SetStartup { id, enabled } => {
            crate::login::set(socket, &[id], enabled)?;
            DesktopResponse::Startup(crate::login::settings()?)
        }
        #[cfg(feature = "desktop")]
        DesktopRequest::SetTrayStartup { enabled } => {
            ensure!(
                service::status(socket)?.mode == "live",
                tr!(
                    "Автозапуск трея недоступен в деморежиме",
                    "Tray startup is unavailable in demo mode"
                )
            );
            crate::tray::set_autostart(enabled)?;
            DesktopResponse::Startup(crate::login::settings()?)
        }
        DesktopRequest::Assign {
            ids,
            interface,
            direct,
            group,
            revision,
        } => {
            let target = match (&group, &interface) {
                (Some(name), _) => Some(Target::Group(name)),
                (None, Some(name)) => Some(Target::Interface(name, &direct)),
                (None, None) => None,
            };
            DesktopResponse::Status(Box::new(assign(socket, revision, &ids, target)?))
        }
        DesktopRequest::LaunchGroup { group } => {
            let done = launch_group(socket, &group, log)?;
            DesktopResponse::Group {
                launched: done.launched,
                waiting: done.waiting,
                failed: done.failed,
            }
        }
        DesktopRequest::Launch { id } => {
            if launch_when_closed(socket, &id, log)? {
                DesktopResponse::Waiting
            } else {
                DesktopResponse::Launched
            }
        }
    })
}

#[cfg(all(test, feature = "desktop"))]
#[path = "parallel_login.rs"]
mod parallel_login;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn failed_reload_is_retried_by_a_new_writer_with_identical_drop_ins() {
        let dir = env::temp_dir().join(format!("splittun-scopes-{}", std::process::id()));
        fs::create_dir(&dir).unwrap();
        let write = || {
            let updates = ScopeUpdates::in_dir(&dir).unwrap();
            updates.write(&["app-one-".into()], "one.slice").unwrap();
            updates
        };
        let first = write();
        let marker = first.pending.clone();
        assert!(first.finish(|| bail!("systemctl failed")).is_err());
        assert!(marker.exists());
        let batch = write();
        batch.write(&["app-two-".into()], "two.slice").unwrap();
        assert!(batch.finish(|| bail!("still failing")).is_err());
        let mut reloads = 0;
        write()
            .finish(|| {
                reloads += 1;
                Ok(())
            })
            .unwrap();
        assert_eq!(reloads, 1);
        assert!(!marker.exists());
        let unchanged = write();
        unchanged.write(&["app-two-".into()], "two.slice").unwrap();
        unchanged.finish(|| panic!("already reloaded")).unwrap();
        // Dropping the writer before it can reload is also recoverable.
        let interrupted = write();
        interrupted
            .write(&["app-one-".into()], "new.slice")
            .unwrap();
        drop(interrupted);
        let retry = ScopeUpdates::in_dir(&dir).unwrap();
        retry.write(&["app-one-".into()], "new.slice").unwrap();
        retry
            .finish(|| {
                reloads += 1;
                Ok(())
            })
            .unwrap();
        assert_eq!(reloads, 2);
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn manual_group_uses_active_members_and_separates_outside_windows() {
        let member = Item {
            active_group: Some("g".into()),
            ..Item::default()
        };
        let items = vec![
            Item {
                name: "ready".into(),
                ..member.clone()
            },
            Item {
                name: "waiting".into(),
                outside: true,
                ..member.clone()
            },
            Item {
                running: true,
                ..member.clone()
            },
            Item {
                draft_group: Some("g".into()),
                ..Item::default()
            },
            Item {
                name: "unsupported".into(),
                unavailable: Some("missing"),
                ..member
            },
        ];
        assert!(group_members(items.clone(), "other", false).is_err());
        let (ready, outside) = group_members(items.clone(), "g", false).unwrap();
        assert_eq!(ready.len(), 1);
        assert_eq!(ready[0].name, "ready");
        assert_eq!(outside.len(), 1);
        assert_eq!(outside[0].name, "waiting");
        // Preserve the CLI error for an unavailable application.
        let (ready, _) = group_members(items, "g", true).unwrap();
        assert_eq!(ready[1].name, "unsupported");
    }

    #[test]
    fn manual_batch_overlaps_checks_and_reports_failures_without_using_draft() {
        use std::sync::atomic::{AtomicUsize, Ordering::SeqCst};
        use std::time::{Duration, Instant};
        let items: Vec<_> = (0..9)
            .map(|n| Item {
                id: format!("app{n}.desktop"),
                name: n.to_string(),
                active_group: Some("g".into()),
                ..Item::default()
            })
            .collect();
        let mut entries = BTreeMap::new();
        let mut config = Config::default();
        for item in &items {
            entries.insert(
                item.id.clone(),
                Entry {
                    name: item.name.clone(),
                    icon: String::new(),
                    argv: Some(vec!["fake".into()]),
                    cwd: None,
                    unavailable: None,
                    scopes: vec![],
                },
            );
            config.rules.push(Rule {
                name: item.name.clone(),
                enabled: true,
                kind: Kind::App,
                value: path_for(&item.id),
                interface: "test0".into(),
                direct: vec![],
                group: item.active_group.clone(),
            });
        }
        let mut state = Status {
            failback: Default::default(),
            exits: Default::default(),
            exit_reasons: Default::default(),
            waiting: vec![],
            state: StateFile {
                active: Some(config),
                ..StateFile::default()
            },
            installed: true,
            mode: "live".into(),
            networks: vec![],
            warnings: vec![],
            interfaces: vec![],
        };
        let jobs: Vec<_> = items
            .iter()
            .map(|i| LaunchJob::new(i, &state, &entries).unwrap())
            .collect();
        // The app still has a rule but is no longer assigned to this group.
        state.state.active.as_mut().unwrap().rules[1].group = None;
        let count = AtomicUsize::new(0);
        let mut out = Started::default();
        crate::i18n::with_language(true, || {
            run_pinned(&jobs, &mut out, |job| {
                assert!(std::ptr::eq(job.entry, &entries[&job.item.id]));
                count.fetch_add(1, SeqCst);
                let end = Instant::now() + Duration::from_secs(2);
                while count.load(SeqCst) < 8 && Instant::now() < end {
                    std::thread::sleep(Duration::from_millis(1));
                }
                ensure!(count.load(SeqCst) >= 8, "serial execution");
                job.check_group(&state, "g")?;
                ensure!(job.item.name != "3", "worker failure");
                Ok(job.item.name != "4")
            })
        });
        assert_eq!(count.load(SeqCst), 9);
        assert_eq!(out.launched, ["0", "2", "5", "6", "7", "8"]);
        assert_eq!(
            out.failed,
            [
                "1: The assignment changed during launch",
                "3: worker failure"
            ]
        );
    }

    #[test]
    fn workers_overlap_and_keep_one_result_per_job_even_on_failure() {
        use std::sync::atomic::{AtomicUsize, Ordering::SeqCst};
        use std::time::{Duration, Instant};
        let active = AtomicUsize::new(0);
        let peak = AtomicUsize::new(0);
        let jobs: Vec<_> = (0..LOGIN_WIDTH * 2 + 1).collect();
        let results = parallel(&jobs, |n| {
            let current = active.fetch_add(1, SeqCst) + 1;
            peak.fetch_max(current, SeqCst);
            let end = Instant::now() + Duration::from_secs(2);
            while peak.load(SeqCst) < LOGIN_WIDTH && Instant::now() < end {
                std::thread::sleep(Duration::from_millis(1));
            }
            active.fetch_sub(1, SeqCst);
            ensure!(*n != 2, "ошибка запуска");
            Ok(())
        });
        assert_eq!(results.len(), jobs.len());
        assert_eq!(peak.load(SeqCst), LOGIN_WIDTH);
        assert_eq!(active.load(SeqCst), 0);
        for (i, result) in results.iter().enumerate() {
            assert_eq!(result.is_err(), i == 2);
        }
    }

    #[test]
    #[ignore = "needs a real systemd user session"]
    fn real_session_waits_until_the_outside_copy_is_closed() {
        let entry = Entry {
            icon: String::new(),
            name: "test".into(),
            argv: None,
            cwd: None,
            unavailable: None,
            scopes: scope_prefixes("splittun-wait.desktop", None, ""),
        };
        assert!(!is_outside(&entry, &open_units()));
        let unit = format!("{}1.scope", entry.scopes[0]);
        let mut child = user_command("/usr/bin/systemd-run")
            .args([
                "--user",
                "--scope",
                "--quiet",
                "--slice=app.slice",
                "--unit",
            ])
            .args([&unit, "--", "/usr/bin/sleep", "3"])
            .spawn()
            .unwrap();
        std::thread::sleep(std::time::Duration::from_secs(1));
        assert!(is_outside(&entry, &open_units()));
        let start = std::time::Instant::now();
        wait_closed(&entry).unwrap();
        assert!(start.elapsed().as_secs_f32() > 0.9);
        child.wait().unwrap();
    }

    #[test]
    fn expands_exec_without_shell_or_dbus_activation() {
        assert_eq!(
            argv(
                r#"/usr/bin/example "a b" %U %i %c %k 100%% "x; y""#,
                "A B",
                Path::new("/a b.desktop"),
                "icon"
            )
            .unwrap(),
            [
                "/usr/bin/example",
                "a b",
                "--icon",
                "icon",
                "A B",
                "/a b.desktop",
                "100%",
                "x; y"
            ]
        );
        assert!(argv("app %z", "", Path::new("/x"), "").is_err());
        assert!(split_exec("app \"bad").is_err());
    }

    #[test]
    fn localized_and_hidden_desktop_entries() {
        let locales = ["Name[ru]".into(), "Name".into()];
        let entry = parse("one.desktop", "[Desktop Entry]\nType=Application\nName=Base\nName[ru]=Пример\nExec=/usr/bin/true %U\n[Desktop Action other]\nExec=wrong",
            Path::new("/one.desktop"), &locales, &[]).unwrap();
        assert_eq!(entry.name, "Пример");
        assert_eq!(entry.argv.unwrap(), ["/usr/bin/true"]);
        assert!(
            parse(
                "e.desktop",
                "[Desktop Entry]\nType=Application\nName=Base\nNoDisplay=true",
                Path::new("/e"),
                &locales,
                &[]
            )
            .is_none()
        );
    }

    #[test]
    fn terminal_gets_an_independent_window_and_icon() {
        if executable("ptyxis").is_none() {
            return;
        }
        let entry = parse(
            "org.gnome.Ptyxis.desktop",
            "[Desktop Entry]\nType=Application\nName=Terminal\nExec=ptyxis\nIcon=org.gnome.Ptyxis",
            Path::new("/test.desktop"),
            &["Name".into()],
            &[],
        )
        .unwrap();
        assert_eq!(entry.icon, "org.gnome.Ptyxis");
        assert_eq!(entry.argv.unwrap()[1], "--standalone");
    }

    #[test]
    fn scope_prefixes_cover_snap_gnome_and_chromium() {
        assert_eq!(
            scope_prefixes(
                "magnitude-desktop.desktop",
                None,
                "/usr/bin/magnitude-desktop"
            ),
            [
                r"app-gnome-magnitude\x2ddesktop-",
                r"app-magnitude\x2ddesktop-"
            ]
        );
        assert_eq!(
            scope_prefixes(
                "firefox_firefox.desktop",
                Some(("firefox", "firefox")),
                "/snap/bin/firefox"
            ),
            ["app-gnome-firefox_firefox-", "snap.firefox.firefox-"]
        );
        assert!(
            scope_prefixes(
                "google-chrome.desktop",
                None,
                "/usr/bin/google-chrome-stable"
            )
            .contains(&"app-com.google.Chrome-".to_owned())
        );
    }

    /// Needs a real user session, snapd with Firefox and Google Chrome:
    /// cargo test -- --ignored real_session
    #[test]
    #[ignore]
    fn real_session_keeps_snap_and_chrome_in_group() {
        let id = "splittun-selftest.desktop";
        let name = slug(id);
        let path = prepare(&name).unwrap();
        assert_eq!(path, path_for(id));
        let run = |args: &[&str], scopes: Vec<String>| {
            let args: Vec<String> = args.iter().map(|s| s.to_string()).collect();
            let entry = Entry {
                icon: String::new(),
                name: "selftest".into(),
                argv: None,
                cwd: None,
                unavailable: None,
                scopes,
            };
            start(&entry, &args, &name, &path).map_err(|e| e.to_string())
        };
        let snap = [
            "/usr/bin/snap",
            "run",
            "--shell",
            "firefox",
            "-c",
            "sleep 9",
        ];
        let chrome = [
            "/usr/bin/google-chrome-stable",
            "--headless=new",
            "--remote-debugging-port=0",
            "--no-first-run",
            "--user-data-dir=/tmp/splittun-selftest",
            "about:blank",
        ];
        let escaped = run(&snap, vec![]).unwrap_err();
        assert!(escaped.contains("вышел из группы"), "{escaped}");
        assert!(
            run(&["/usr/bin/true"], vec![])
                .unwrap_err()
                .contains("не осталось")
        );
        run(
            &snap,
            scope_prefixes(id, Some(("firefox", "firefox")), "/snap/bin/firefox"),
        )
        .unwrap();
        run(&chrome, scope_prefixes(id, None, chrome[0])).unwrap();
    }

    #[test]
    fn batch_assign_reassign_and_remove_preserve_unrelated_rule_order() {
        let net = Rule {
            name: "LAN".into(),
            enabled: true,
            kind: Kind::Network,
            value: "192.0.2.0/24".into(),
            interface: "eth0".into(),
            direct: vec![],
            group: None,
        };
        let lan: Vec<Direct> = vec!["192.168.44.0/24@eth0".parse().unwrap()];
        let both = [
            ("a.desktop".into(), "A".into(), "/a.slice".into()),
            ("b.desktop".into(), "B".into(), "/b.slice".into()),
        ];
        let first = update(
            Config {
                connections: Default::default(),
                rules: vec![net.clone()],
                gateways: BTreeMap::new(),
                groups: vec![Group {
                    fallback: Fallback::Block,
                    name: "VPN".into(),
                    interface: "tun7".into(),
                    local_dns: vec![],
                    direct: lan.clone(),
                }],
            },
            &both,
            Some(Target::Interface("zt123", &lan)),
        )
        .unwrap();
        let second = update(first, &both[..1], Some(Target::Interface("awg0", &[]))).unwrap();
        assert_eq!(second.rules.len(), 3);
        assert_eq!(second.rules[0], net);
        assert_eq!(second.rules[1].interface, "awg0");
        assert_eq!(second.rules[2].interface, "zt123");
        assert!(second.rules[1].direct.is_empty());
        assert_eq!(second.rules[2].direct, lan);
        let grouped = update(second.clone(), &both[..1], Some(Target::Group("VPN"))).unwrap();
        assert_eq!(grouped.rules[1].interface, "tun7");
        assert_eq!(grouped.rules[1].direct, lan);
        let back = update(grouped, &both[..1], Some(Target::Interface("eth0", &[]))).unwrap();
        assert_eq!(back.rules[1].group, None);
        assert_eq!(back.rules[1].interface, "eth0");
        assert!(update(second.clone(), &both, Some(Target::Group("нет"))).is_err());
        let third = update(second, &both[..1], None).unwrap();
        assert_eq!(third.rules.len(), 2);
        assert_eq!(third.rules[1].value, "/b.slice");
    }
}
