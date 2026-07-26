pub mod chat;
pub mod reducer;
pub mod submit;
pub mod tasks;

use crate::app::App;

pub fn tick(app: &mut App) {
    chat::tick(app);
    app.poll_connection();
    let daemon_poll = app
        .connection
        .daemon
        .poll_events(&mut app.task.list, &mut app.task.token_usage);
    if let Some(error) = daemon_poll.error {
        app.connection.status_message = error;
    }
    if app.connection.connected && daemon_poll.disconnected {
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

    app.render.thinking_wave_phase += 0.7;
    if app.render.thinking_wave_phase > std::f64::consts::TAU {
        app.render.thinking_wave_phase -= std::f64::consts::TAU;
    }
    app.task.list.advance_thinking();
    if let Some(workspace) = app.chat_workspace_mut() {
        for tab in workspace.tabs_mut() {
            if tab.chat.agent_busy {
                tab.chat.advance_thinking();
            }
        }
    }

    app.connection.daemon.auto_refresh();
}
