mod app;
mod clipboard;
mod compaction;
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
