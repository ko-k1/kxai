pub mod chat;
pub mod submit;
pub mod tasks;

use crate::app::App;

pub fn tick(app: &mut App) {
    chat::tick(app);
    app.poll_connection();
    let disconnected = app.daemon.poll_events(&mut app.tasks, &mut app.token_usage);
    if app.connected && disconnected {
        app.handle_daemon_disconnect();
    }
    app.auto_reconnect();

    if let Some(workspace) = app.chat_workspace_mut() {
        for tab in workspace.tabs_mut() {
            tab.chat.poll_events();
            tab.chat.prune_expired_notifications();
        }
    }
    app.sync_chat_session();

    app.thinking_wave_phase += 0.7;
    if app.thinking_wave_phase > std::f64::consts::TAU {
        app.thinking_wave_phase -= std::f64::consts::TAU;
    }
    app.tasks.advance_thinking();
    if let Some(workspace) = app.chat_workspace_mut() {
        for tab in workspace.tabs_mut() {
            if tab.chat.agent_busy {
                tab.chat.advance_thinking();
            }
        }
    }

    app.daemon.auto_refresh();
}
