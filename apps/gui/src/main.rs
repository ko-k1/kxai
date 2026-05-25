mod app;
mod theme;
mod views;

use gpui::{AppContext, Application, Size, TitlebarOptions, WindowBounds, WindowOptions, px};
use tracing_subscriber::EnvFilter;

use crate::app::App;

fn main() {
    tracing_subscriber::fmt()
        .with_env_filter(
            EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| EnvFilter::new("info,kxai_gui=debug")),
        )
        .init();

    let rt = tokio::runtime::Runtime::new().expect("failed to create tokio runtime");
    let _guard = rt.enter();

    Application::new().run(|cx: &mut gpui::App| {
        cx.open_window(
            WindowOptions {
                window_bounds: Some(WindowBounds::centered(
                    Size {
                        width: px(1024.),
                        height: px(720.),
                    },
                    cx,
                )),
                titlebar: Some(TitlebarOptions {
                    title: Some("kxai".into()),
                    appears_transparent: false,
                    ..Default::default()
                }),
                ..Default::default()
            },
            |_window, cx| {
                cx.new(|cx| {
                    let mut app = App::new();
                    app.connect(cx);
                    app
                })
            },
        )
        .expect("failed to open window");
    });
}
