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

/// Collect what changed on screen and, when `animate`, run the animations
/// `elapsed` further. Returns whether a frame is needed.
///
/// `animate` is false while the terminal is unfocused and also on every
/// maintenance tick, which polls events between fast frames: it means "do
/// not advance", never "the terminal is unfocused" ([`finish_motions`]).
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

    for pane in app.render.chat_panes.values_mut() {
        visible_changed |= pane.motion.advance(elapsed);
    }

    let chat_is_busy = app
        .chat_workspace()
        .is_some_and(|workspace| workspace.tabs().iter().any(|tab| tab.chat.agent_busy));
    if (chat_is_busy || agent_tab_is_working(app) || search_is_reading(app)) && !elapsed.is_zero() {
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

/// End every pane's motions at once. Returns whether any was playing.
///
/// WHY: an unfocused terminal draws no fast frames, so a motion would hang
/// halfway until focus returns; it shows its end instead. Only focus says
/// so: `poll_visible` also runs without animating on every maintenance
/// tick, and a motion ended there never plays.
pub fn finish_motions(app: &mut App) -> bool {
    let mut finished = false;
    for pane in app.render.chat_panes.values_mut() {
        finished |= pane.motion.finish();
    }
    finished
}

/// A shown Find bar's search still reads entries, so its count shimmers.
fn search_is_reading(app: &App) -> bool {
    app.render.chat_panes.values().any(|pane| {
        pane.search
            .as_ref()
            .is_some_and(|search| !search.parked && !search.query.is_empty() && !search.complete)
    })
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
            .render
            .chat_panes
            .values()
            .any(|pane| pane.motion.is_running())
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

    /// An idle chat app whose focused pane plays a bar's intro.
    fn app_with_intro() -> (App, crate::model::chat::ChatTabId) {
        let mut app = App::new_disconnected();
        app.mode = crate::model::Mode::Chat;
        let tab = app.chat_workspace().unwrap().focused_tab_id();
        app.render
            .chat_panes
            .entry(tab)
            .or_default()
            .motion
            .bar_intro = Some(crate::app::Motion::new(crate::app::motion::BAR_INTRO));
        (app, tab)
    }

    #[test]
    fn a_motion_draws_fast_frames_until_it_ends_and_then_none() {
        let (mut app, tab) = app_with_intro();
        assert!(has_high_frequency_work(&app));
        assert!(poll_visible(&mut app, Duration::from_secs(60), true));
        let intro = |app: &App| app.render.chat_panes[&tab].motion.bar_intro;
        assert_eq!(
            intro(&app).unwrap().linear(),
            0.0,
            "the idle step is skipped"
        );

        assert!(poll_visible(&mut app, Duration::from_millis(100), true));
        assert!(intro(&app).unwrap().linear() > 0.0);
        assert!(poll_visible(&mut app, crate::app::motion::BAR_INTRO, true));
        assert!(intro(&app).is_none());
        assert!(
            !has_high_frequency_work(&app),
            "an idle pane draws no fast frames"
        );
        assert!(!poll_visible(&mut app, Duration::from_millis(16), true));
    }

    #[test]
    fn a_search_still_reading_moves_the_shimmer_and_a_finished_one_does_not() {
        let (mut app, tab) = app_with_intro();
        app.render.chat_panes.get_mut(&tab).unwrap().motion = Default::default();
        app.render.chat_panes.get_mut(&tab).unwrap().search = Some(crate::app::TranscriptSearch {
            query: "needle".into(),
            complete: false,
            ..Default::default()
        });
        let before = app.render.thinking_wave_phase;
        assert!(poll_visible(&mut app, Duration::from_millis(100), true));
        assert_ne!(app.render.thinking_wave_phase, before);

        let search = app
            .render
            .chat_panes
            .get_mut(&tab)
            .unwrap()
            .search
            .as_mut()
            .unwrap();
        search.complete = true;
        let settled = app.render.thinking_wave_phase;
        poll_visible(&mut app, Duration::from_millis(100), true);
        assert_eq!(app.render.thinking_wave_phase, settled);
    }

    #[test]
    fn a_maintenance_tick_leaves_a_motion_playing() {
        let (mut app, tab) = app_with_intro();
        poll_visible(&mut app, Duration::ZERO, false);
        maintenance_tick(&mut app);
        let intro = app.render.chat_panes[&tab].motion.bar_intro;
        assert!(intro.is_some_and(|intro| intro.is_running()));
        assert!(has_high_frequency_work(&app));
    }

    #[test]
    fn an_unfocused_terminal_shows_a_motion_at_its_end() {
        let (mut app, tab) = app_with_intro();
        assert!(finish_motions(&mut app));
        assert!(app.render.chat_panes[&tab].motion.bar_intro.is_none());
        assert!(!has_high_frequency_work(&app));
        assert!(!finish_motions(&mut app), "nothing left to end");
    }

    #[test]
    fn agent_tabs_do_not_animate_off_the_chat_screen() {
        let (mut app, _) = app_with_worker();
        app.mode = crate::model::Mode::TaskList;
        assert!(!agent_tab_is_working(&app));
    }
}
