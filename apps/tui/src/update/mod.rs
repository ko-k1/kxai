pub mod chat;
pub mod tasks;
pub mod submit;

use crate::app::App;

pub fn tick(app: &mut App) {
    app.daemon.poll_events(&mut app.tasks, &mut app.token_usage);

    if let Some(ref mut chat) = app.chat_model {
        chat.poll_events();
    }

    app.thinking_wave_phase += 0.7;
    if app.thinking_wave_phase > std::f64::consts::TAU {
        app.thinking_wave_phase -= std::f64::consts::TAU;
    }
    app.tasks.advance_thinking();
    if let Some(ref mut chat) = app.chat_model {
        chat.advance_thinking();
    }

    app.daemon.auto_refresh();
}
