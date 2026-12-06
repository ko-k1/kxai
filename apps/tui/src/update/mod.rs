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
    if (chat_is_busy || agent_tab_is_working(app)) && !elapsed.is_zero() {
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

/// Whether a chat's agent tabs show an agent at work, whose title shimmers
/// while the chat itself may be idle.
fn agent_tab_is_working(app: &App) -> bool {
    if app.mode != crate::model::Mode::Chat {
        return false;
    }
    let graph = &app.task.list.graph;
    app.chat_workspace().is_some_and(|workspace| {
        workspace.tabs().iter().any(|tab| {
            graph
                .session_agents(tab.chat.conversation_id())
                .into_iter()
                .any(crate::model::graph::is_working)
        })
    })
}

pub fn has_high_frequency_work(app: &App) -> bool {
    app.task.list.is_thinking()
        || agent_tab_is_working(app)
        || has_pending_highlight(app)
        || app.active_shell_is_alive()
        || app.sidebar.model.is_loading()
        || app
            .chat_workspace()
            .is_some_and(|workspace| workspace.tabs().iter().any(|tab| tab.chat.agent_busy))
}

#[cfg(test)]
mod tests {
    use koteli_shared::id::{AgentId, TaskId};

    use super::*;

    /// An app on its chat, idle, whose session has one worker at work.
    fn app_with_worker() -> (App, TaskId) {
        let mut app = App::new_disconnected();
        app.mode = crate::model::Mode::Chat;
        let session = uuid::Uuid::now_v7();
        app.chat_model_mut()
            .unwrap()
            .bind_conversation(Some(session));
        let task = TaskId::new();
        let graph = &mut app.task.list.graph;
        graph.set_tasks(&[koteli_protocol::TaskSummary {
            id: format!("task-{task}"),
            state: "Running".into(),
            session: Some(session.to_string()),
            ..koteli_protocol::TaskSummary::default()
        }]);
        graph.add_node(AgentId::new(), None, "code", &task.to_string());
        (app, task)
    }

    #[test]
    fn agent_tabs_animate_while_an_agent_works_and_stop_once_it_finishes() {
        let (mut app, task) = app_with_worker();
        assert!(agent_tab_is_working(&app));
        assert!(has_high_frequency_work(&app));
        let before = app.render.thinking_wave_phase;
        poll_visible(&mut app, Duration::from_millis(100), true);
        assert_ne!(app.render.thinking_wave_phase, before);

        app.task.list.graph.settle_task(task, false);
        assert!(!agent_tab_is_working(&app));
        let settled = app.render.thinking_wave_phase;
        poll_visible(&mut app, Duration::from_millis(100), true);
        assert_eq!(app.render.thinking_wave_phase, settled);
    }

    #[test]
    fn agent_tabs_do_not_animate_off_the_chat_screen() {
        let (mut app, _) = app_with_worker();
        app.mode = crate::model::Mode::TaskList;
        assert!(!agent_tab_is_working(&app));
    }
}
