//! English by default. Explicit choice wins over the process locale.
use std::cell::Cell;

static CLI: std::sync::OnceLock<bool> = std::sync::OnceLock::new();

/// Clap renders its help before returning a parsed command. Only inspect
/// parent options; the command after "run ... --" belongs to the application.
pub fn select_cli_language() {
    let mut args = std::env::args_os().skip(1).take_while(|a| a != "--");
    while let Some(arg) = args.next() {
        let value = if arg == "--lang" {
            args.next().and_then(|s| s.into_string().ok())
        } else {
            arg.to_str()
                .and_then(|s| s.strip_prefix("--lang="))
                .map(str::to_owned)
        };
        if let Some(lang @ ("ru" | "en")) = value.as_deref() {
            let _ = CLI.set(lang == "en");
            break;
        }
    }
}

thread_local! {
    static REQUEST: Cell<Option<bool>> = const { Cell::new(None) };
}

pub fn english() -> bool {
    static DEFAULT: std::sync::LazyLock<bool> = std::sync::LazyLock::new(|| {
        ["SPLITTUN_LANG", "LC_ALL", "LC_MESSAGES", "LANG"]
            .iter()
            .filter_map(|k| std::env::var(k).ok())
            .find(|s| !s.is_empty())
            .is_none_or(|value| !value.to_ascii_lowercase().starts_with("ru"))
    });
    REQUEST
        .get()
        .or_else(|| CLI.get().copied())
        .unwrap_or(*DEFAULT)
}

pub fn language() -> &'static str {
    if english() { "en" } else { "ru" }
}

pub fn with_language<T>(en: bool, f: impl FnOnce() -> T) -> T {
    struct Restore(Option<bool>);
    impl Drop for Restore {
        fn drop(&mut self) {
            REQUEST.set(self.0);
        }
    }
    let _reset = Restore(REQUEST.replace(Some(en)));
    f()
}

macro_rules! tr {
    ($ru:literal, $en:literal $(,)?) => {
        if $crate::i18n::english() { $en } else { $ru }
    };
}

macro_rules! tfmt {
    ($ru:literal, $en:literal $(, $arg:expr)* $(,)?) => {
        if $crate::i18n::english() { format!($en $(, $arg)*) } else { format!($ru $(, $arg)*) }
    };
}
