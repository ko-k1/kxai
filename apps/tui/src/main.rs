mod app;
#[allow(dead_code, unused_assignments, unused_mut, unused_variables)]
mod compaction;
mod daemon;
mod event;
mod markdown;
mod model;
mod runtime;
#[allow(dead_code)]
mod session;
mod shell;
mod update;
mod view;

use std::{fs, io, path::Path};

use anyhow::Context;
use tracing_subscriber::EnvFilter;

use crate::app::App;

fn main() -> anyhow::Result<()> {
    dotenvy::dotenv().ok();
    let kxai_env = Path::new(".kxai/.env");
    if kxai_env.exists() {
        dotenvy::from_path(kxai_env).ok();
    }

    let rt = tokio::runtime::Runtime::new().context("create tokio runtime")?;
    let _guard = rt.enter();

    let mut app = match rt.block_on(App::new()) {
        Ok(app) => app,
        Err(_) => App::new_disconnected(),
    };
    let _tracing_guard = init_tracing(app.tui_log_dir());

    runtime::run(&mut app)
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
    EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info,kxai_tui=debug"))
}
