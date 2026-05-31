mod app;
mod daemon;
mod event;
mod markdown;
mod model;
mod update;
mod view;

use std::io;
use std::time::Duration;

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
    let kxai_env = std::path::Path::new(".kxai/.env");
    if kxai_env.exists() {
        dotenvy::from_path(kxai_env).ok();
    }

    tracing_subscriber::fmt()
        .with_env_filter(
            EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| EnvFilter::new("info,kxai_tui=debug")),
        )
        .init();

    let rt = tokio::runtime::Runtime::new().context("create tokio runtime")?;
    let _guard = rt.enter();

    let mut app = match rt.block_on(App::new()) {
        Ok(app) => app,
        Err(_) => App::new_disconnected(),
    };

    enable_raw_mode()?;
    let mut stdout = io::stdout();
    execute!(stdout, EnterAlternateScreen, EnableMouseCapture, EnableBracketedPaste)?;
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
