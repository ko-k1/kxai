mod app;
mod theme;
mod views;

use gpui::{App as GpuiApp, px, Size, TitlebarOptions, WindowBounds, WindowOptions};
use tracing_subscriber::EnvFilter;

use crate::app::App;

fn main() {
    tracing_subscriber::fmt()
        .with_env_filter(
            EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| EnvFilter::new("info,kxai_gui=debug")),
        )
        .init();

    GpuiApp::new()
        .run(|cx: &mut GpuiApp| {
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
                |cx| {
                    cx.new_view(|cx| {
                        let mut app = App::new();
                        app.connect(cx);
                        app
                    })
                },
            );
        })
        .expect("kxai GUI exited");
}
