mod app;
mod clipboard;
mod daemon;
mod event;
mod export;
mod markdown;
mod model;
mod render;
mod runtime;
mod session;
mod shell;
mod sidebar;
mod supervisor;
mod theme;
mod update;
mod view;

use std::{fs, io};

use anyhow::Context;
use tracing_subscriber::EnvFilter;

use crate::app::App;

fn main() -> anyhow::Result<()> {
    let rt = tokio::runtime::Runtime::new().context("create tokio runtime")?;
    let _guard = rt.enter();

    theme::load_saved_theme();
    let mut app = App::new_disconnected();
    app.use_remote(remote_daemon(
        std::env::args().skip(1),
        std::env::var("KOTELI_DAEMON").ok(),
    ));
    app.retry_connect_default();
    let _tracing_guard = init_tracing(app.tui_log_dir());

    let result = runtime::run(&mut app);
    // WHY after `run`: it has restored the terminal, so the notice lands in
    // the shell's scrollback instead of the alternate screen.
    if let Some(notice) = app.take_quit_notice() {
        eprintln!("{notice}");
    }
    result
}

/// The remote daemon to connect to: `--daemon <name>` (or `--daemon=<name>`)
/// first, then `KOTELI_DAEMON` (ADR-0016 Decision 3).
fn remote_daemon(args: impl IntoIterator<Item = String>, env: Option<String>) -> Option<String> {
    let mut args = args.into_iter();
    while let Some(arg) = args.next() {
        if arg == "--daemon" {
            return args.next();
        }
        if let Some(name) = arg.strip_prefix("--daemon=") {
            return Some(name.to_owned());
        }
    }
    env
}

fn init_tracing(
    log_dir: Option<std::path::PathBuf>,
) -> Option<tracing_appender::non_blocking::WorkerGuard> {
    let Some(log_dir) = log_dir else {
        tracing_subscriber::fmt()
            .with_env_filter(log_filter())
            .with_writer(io::sink)
            .with_ansi(false)
            .init();
        return None;
    };

    if fs::create_dir_all(&log_dir).is_ok() {
        let file_appender = tracing_appender::rolling::never(&log_dir, "tui.log");
        let (non_blocking, guard) = tracing_appender::non_blocking(file_appender);
        tracing_subscriber::fmt()
            .with_env_filter(log_filter())
            .with_writer(non_blocking)
            .with_ansi(false)
            .init();
        Some(guard)
    } else {
        tracing_subscriber::fmt()
            .with_env_filter(log_filter())
            .with_writer(io::sink)
            .with_ansi(false)
            .init();
        None
    }
}

fn log_filter() -> EnvFilter {
    EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info,koteli=debug"))
}

#[cfg(test)]
mod tests {
    use super::remote_daemon;

    fn args(list: &[&str]) -> Vec<String> {
        list.iter().map(|arg| (*arg).to_owned()).collect()
    }

    #[test]
    fn the_daemon_option_wins_over_the_environment() {
        assert_eq!(
            remote_daemon(args(&["--daemon", "home"]), Some("env".into())),
            Some("home".into())
        );
        assert_eq!(
            remote_daemon(args(&["--daemon=home"]), None),
            Some("home".into())
        );
        assert_eq!(
            remote_daemon(args(&[]), Some("env".into())),
            Some("env".into())
        );
        assert_eq!(remote_daemon(args(&[]), None), None);
    }
}
