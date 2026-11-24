#![windows_subsystem = "windows"]
#![recursion_limit = "512"]

mod app;
mod graph_view;
mod input;
mod theme;
mod views;

use clap::Parser;
use gpui::{AppContext, Application, Size, TitlebarOptions, WindowBounds, WindowOptions, px};
use tracing_subscriber::EnvFilter;

use crate::app::App;

#[derive(Parser)]
#[command(name = "koteli-gui", about = "Koteli GUI client")]
struct Args {
    /// Show the event log / terminal output panel
    #[arg(short, long)]
    verbose: bool,

    /// Connect to this remote daemon (see `koteli-cli remote`) instead of the
    /// local one; `KOTELI_DAEMON` when absent
    #[arg(long, value_name = "NAME")]
    daemon: Option<String>,
}

#[cfg(windows)]
fn setup_console(verbose: bool) {
    if verbose {
        unsafe extern "system" {
            fn AttachConsole(dwProcessId: u32) -> i32;
            fn AllocConsole() -> i32;
            fn SetConsoleTitleW(title: *const u16) -> i32;
        }
        unsafe {
            // Try parent console first (launched from cmd/pwsh/terminal)
            if AttachConsole(0xFFFFFFFF) == 0 {
                // No parent console — create a new one (launched by double-click)
                AllocConsole();
                let title: Vec<u16> = "koteli-gui [verbose]\0".encode_utf16().collect();
                SetConsoleTitleW(title.as_ptr());
            }
        }
    }
}

#[cfg(not(windows))]
fn setup_console(_verbose: bool) {}

fn main() {
    let args = Args::parse();
    setup_console(args.verbose);

    tracing_subscriber::fmt()
        .with_env_filter(EnvFilter::try_from_default_env().unwrap_or_else(|_| {
            EnvFilter::new("info,koteli_gui=debug,blade_graphics=warn,naga=warn")
        }))
        .init();

    let verbose = args.verbose;
    let remote = args
        .daemon
        .or_else(|| std::env::var("KOTELI_DAEMON").ok())
        .filter(|name| !name.is_empty());
    let rt = tokio::runtime::Runtime::new().expect("failed to create tokio runtime");
    let _guard = rt.enter();

    Application::new().run(move |cx: &mut gpui::App| {
        input::bind_keys(cx);
        app::bind_keys(cx);
        cx.open_window(
            WindowOptions {
                window_bounds: Some(WindowBounds::centered(
                    Size {
                        width: px(1200.),
                        height: px(800.),
                    },
                    cx,
                )),
                window_min_size: Some(Size {
                    width: px(720.),
                    height: px(480.),
                }),
                titlebar: Some(TitlebarOptions {
                    title: Some("koteli".into()),
                    appears_transparent: false,
                    ..Default::default()
                }),
                app_id: Some("koteli".into()),
                ..Default::default()
            },
            |window, cx| {
                cx.new(|cx| {
                    let mut app = App::new(verbose, window, cx);
                    app.use_remote(remote.clone());
                    app.connect(cx);
                    app
                })
            },
        )
        .expect("failed to open window");
        cx.activate(true);
    });
}
