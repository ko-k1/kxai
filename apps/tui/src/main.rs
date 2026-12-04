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

    let mut started = start();
    let app = &mut started.app;
    app.use_remote(remote_daemon(
        std::env::args().skip(1),
        std::env::var("KOTELI_DAEMON").ok(),
    ));
    app.retry_connect_default();

    let result = runtime::run(app);
    // WHY after `run`: it has restored the terminal, so the notice lands in
    // the shell's scrollback instead of the alternate screen.
    if let Some(notice) = app.take_quit_notice() {
        eprintln!("{notice}");
    }
    result
}

/// The TUI as `main` starts it, before it connects or draws.
struct Started {
    app: App,
    // WHY after `app`: fields drop in order, so logging outlives the app.
    _logging: Option<tracing_appender::non_blocking::WorkerGuard>,
}

/// Start logging, then build the app. Building it loads the session store
/// and the TUI settings, which log what they find wrong (a store that failed
/// to load, a session log left unmigrated, invalid settings), and tracing
/// drops whatever is logged before its subscriber is installed.
fn start() -> Started {
    let logging = init_tracing(App::log_dir());
    theme::load_saved_theme();
    Started {
        app: App::new_disconnected(),
        _logging: logging,
    }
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
    log_dir: std::path::PathBuf,
) -> Option<tracing_appender::non_blocking::WorkerGuard> {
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
    use std::process::Command;

    use koteli_core::tool::ChatMessage;

    use super::{remote_daemon, start};
    use crate::session::SessionStore;

    /// Set in the child process `a_problem_found_while_the_tui_starts_reaches_its_log` runs.
    const STARTUP_CHILD: &str = "KOTELI_TUI_STARTUP_TEST_CHILD";

    #[test]
    fn a_problem_found_while_the_tui_starts_reaches_its_log() {
        // WHY a child process: tracing installs one global subscriber per
        // process, and the TUI must start as `main` starts it, under a
        // scratch HOME.
        if std::env::var_os(STARTUP_CHILD).is_some() {
            let _started = start();
            return;
        }
        let home = tempfile::tempdir().unwrap();
        let koteli_dir = home.path().join(".koteli");
        let sessions_dir = SessionStore::sessions_dir_in(&koteli_dir);
        let mut store = SessionStore::from_koteli_dir(&koteli_dir);
        let session = store
            .try_create_session_with_title("Ask", "test-model", "corrupt log")
            .unwrap();
        store
            .append_chat_message(session, ChatMessage::user("kept"), "Ask", "test-model", 0)
            .unwrap();
        let messages = sessions_dir
            .join(session.to_string())
            .join("messages.jsonl");
        let mut contents = b"not json\n".to_vec();
        contents.extend(std::fs::read(&messages).unwrap());
        std::fs::write(&messages, contents).unwrap();
        std::fs::write(koteli_dir.join("tui.toml"), "not = = toml").unwrap();

        let child = Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "tests::a_problem_found_while_the_tui_starts_reaches_its_log",
            ])
            .current_dir(home.path())
            .env(STARTUP_CHILD, "1")
            .env("HOME", home.path())
            .env_remove("RUST_LOG")
            .output()
            .unwrap();
        assert!(child.status.success(), "{child:?}");
        // A filter that matches nothing also exits 0.
        assert!(
            String::from_utf8_lossy(&child.stdout).contains("1 passed"),
            "the child ran no test: {child:?}"
        );

        let log = std::fs::read_to_string(sessions_dir.join("tui.log")).unwrap_or_default();
        assert!(
            log.contains("left a session message log unmigrated")
                && log.contains(&session.to_string()),
            "the session store's warning is missing from tui.log:\n{log}"
        );
        assert!(
            log.contains("invalid TUI configuration"),
            "the settings warning is missing from tui.log:\n{log}"
        );
    }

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
