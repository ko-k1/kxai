pub mod chat;
pub mod graph;
pub mod reducer;
pub mod tasks;

use std::time::Duration;

use crate::app::App;

pub fn maintenance_tick(app: &mut App) -> bool {
    let mut visible_changed = false;
    let was_connected = app.connection.connected;
    let previous_status = app.connection.status_message.clone();

    visible_changed |= chat::tick(app);
    app.poll_connection();
    let daemon_poll = app
        .connection
        .daemon
        .poll_events(&mut app.task.list, &mut app.task.token_usage);
    visible_changed |= daemon_poll.visible_changed;
    if let Some(error) = daemon_poll.error {
        app.connection.status_message = error;
    }
    if app.connection.connected && daemon_poll.disconnected {
        app.handle_daemon_disconnect();
    }
    app.reread_noticed_conversations(&daemon_poll.noticed);
    app.auto_reconnect();

    app.monitor_focused_live_chat();
    visible_changed |= app.poll_live_chat_observations();
    visible_changed |= app.poll_stored_conversation_reads();
    visible_changed |= app.poll_model_list();
    visible_changed |= app.poll_daemon_conversations();
    visible_changed |= poll_visible(app, Duration::ZERO, false);
    if let Some(workspace) = app.chat_workspace_mut() {
        for tab in workspace.tabs_mut() {
            let notification_count = tab.chat.notifications.len();
            tab.chat.prune_expired_notifications();
            visible_changed |= tab.chat.notifications.len() != notification_count;
        }
    }
    app.sync_chat_session();
    visible_changed |= app.session.git_head.refresh(
        std::path::Path::new(&app.session.terminal_dir),
        std::time::Instant::now(),
    );

    app.connection.daemon.auto_refresh();
    visible_changed
        || was_connected != app.connection.connected
        || previous_status != app.connection.status_message
}

pub fn poll_visible(app: &mut App, elapsed: Duration, animate: bool) -> bool {
    let mut visible_changed = false;
    // Code left plain past a frame's highlight budget finishes on later frames.
    visible_changed |= has_pending_highlight(app);
    if let Some(workspace) = app.chat_workspace_mut() {
        for tab in workspace.tabs_mut() {
            visible_changed |= tab.chat.poll_events();
        }
    }

    visible_changed |= app.poll_sidebar();

    let shell_generation = app.active_shell_output_generation().unwrap_or(0);
    if shell_generation != app.render.last_shell_output_generation {
        app.render.last_shell_output_generation = shell_generation;
        visible_changed = true;
    }

    if !animate {
        return visible_changed;
    }

    let chat_is_busy = app
        .chat_workspace()
        .is_some_and(|workspace| workspace.tabs().iter().any(|tab| tab.chat.agent_busy));
    if chat_is_busy && !elapsed.is_zero() {
        // One full shimmer sweep every two seconds.
        app.render.thinking_wave_phase = (app.render.thinking_wave_phase
            + elapsed.as_secs_f64() * std::f64::consts::PI)
            % std::f64::consts::TAU;
        visible_changed = true;
    }

    visible_changed |= app.task.list.advance_thinking(elapsed);
    if let Some(workspace) = app.chat_workspace_mut() {
        for tab in workspace.tabs_mut() {
            if tab.chat.agent_busy {
                visible_changed |= tab.chat.advance_thinking(elapsed);
            }
        }
    }
    visible_changed
}

fn has_pending_highlight(app: &App) -> bool {
    app.render
        .chat_panes
        .values()
        .any(|pane| pane.highlight_pending)
}

pub fn has_high_frequency_work(app: &App) -> bool {
    app.task.list.is_thinking()
        || has_pending_highlight(app)
        || app.active_shell_is_alive()
        || app.sidebar.model.is_loading()
        || app
            .chat_workspace()
            .is_some_and(|workspace| workspace.tabs().iter().any(|tab| tab.chat.agent_busy))
}
