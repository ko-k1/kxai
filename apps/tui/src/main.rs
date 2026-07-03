mod app;
#[allow(dead_code, unused_assignments, unused_mut, unused_variables)]
mod compaction;
mod daemon;
mod event;
mod markdown;
mod model;
#[allow(dead_code)]
mod session;
mod shell;
mod update;
mod view;

use std::time::Duration;
use std::{fs, io, path::Path};

use anyhow::Context;
use crossterm::{
    event::{
        DisableBracketedPaste, DisableMouseCapture, EnableBracketedPaste, EnableMouseCapture,
        KeyboardEnhancementFlags, PopKeyboardEnhancementFlags, PushKeyboardEnhancementFlags,
    },
    execute,
    terminal::{EnterAlternateScreen, LeaveAlternateScreen, disable_raw_mode, enable_raw_mode},
};
use ratatui::{Terminal, backend::CrosstermBackend};
use tracing_subscriber::EnvFilter;

use crate::app::App;
use crate::event::{handle_key, handle_mouse, handle_paste};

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

    enable_raw_mode()?;
    let mut stdout = io::stdout();
    execute!(
        stdout,
        EnterAlternateScreen,
        EnableMouseCapture,
        EnableBracketedPaste
    )?;
    execute!(
        stdout,
        PushKeyboardEnhancementFlags(KeyboardEnhancementFlags::DISAMBIGUATE_ESCAPE_CODES)
    )
    .ok();
    let backend = CrosstermBackend::new(stdout);
    let mut terminal = Terminal::new(backend)?;
    terminal.clear()?;

    let tick_rate = Duration::from_millis(100);
    let result = run(&mut terminal, &mut app, tick_rate);

    disable_raw_mode()?;
    execute!(
        terminal.backend_mut(),
        LeaveAlternateScreen,
        DisableMouseCapture,
        DisableBracketedPaste
    )?;
    execute!(terminal.backend_mut(), PopKeyboardEnhancementFlags).ok();
    terminal.show_cursor()?;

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
    EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info,kxai_tui=debug"))
}

fn run(
    terminal: &mut Terminal<CrosstermBackend<io::Stdout>>,
    app: &mut App,
    tick_rate: Duration,
) -> anyhow::Result<()> {
    loop {
        update::tick(app);

        terminal.draw(|f| view::draw(f, app))?;

        if crossterm::event::poll(tick_rate)? {
            match crossterm::event::read()? {
                crossterm::event::Event::Key(key) => {
                    let quit = handle_key(key, app);
                    if quit {
                        return Ok(());
                    }
                }
                crossterm::event::Event::Mouse(m) => {
                    handle_mouse(m, app);
                }
                crossterm::event::Event::Paste(text) => {
                    handle_paste(&text, app);
                }
                crossterm::event::Event::Resize(_, _) => {
                    terminal.clear()?;
                }
                _ => {}
            }
        }
    }
}
