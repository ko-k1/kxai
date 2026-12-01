use koteli_shared::id::TaskId;

use crate::app::App;
use crate::model::graph::GraphScope;
use crate::model::{ManualConnectField, Mode};

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Action {
    Quit,
    RetryConnection,
    OpenManualConnection,
    ToggleManualField,
    ConnectManualPort,
    ConnectManualPath,
    ManualBackspace,
    ManualInsert(char),
    OpenChat,
    BackToTasks,
    ToggleGraph,
    MoveNext,
    MovePrevious,
    ActivateSelection,
    RefreshTasks,
    CancelCurrentTask,
    RetryCurrentTask,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Effect {
    Quit,
    ConnectDefault,
    ConnectPort(u16),
    ConnectPath(String),
    OpenChat,
    RefreshTasks,
    CancelTask(TaskId),
    RetryTask(TaskId),
    SteerAgent {
        agent_id: koteli_shared::id::AgentId,
        steer: koteli_shared::message::AgentSteer,
    },
    /// Fill in an agent's pane with what it did before the graph snapshot.
    LoadAgentHistory(koteli_shared::id::AgentId),
    /// Fill in a task's Events pane with what the daemon keeps for it.
    LoadTaskEvents(TaskId),
}

pub fn reduce(app: &mut App, action: Action) -> Vec<Effect> {
    match action {
        Action::Quit => vec![Effect::Quit],
        Action::RetryConnection => vec![Effect::ConnectDefault],
        Action::OpenManualConnection => {
            app.mode = Mode::ManualConnect;
            Vec::new()
        }
        Action::ToggleManualField => {
            app.connection.manual_focus = match app.connection.manual_focus {
                ManualConnectField::Port => ManualConnectField::FilePath,
                ManualConnectField::FilePath => ManualConnectField::Port,
            };
            Vec::new()
        }
        Action::ConnectManualPort => match app.connection.manual_port.trim().parse::<u16>() {
            Ok(port) if port > 0 => vec![Effect::ConnectPort(port)],
            // WHY: say why nothing happened; a silent no-op read as a hang.
            _ => {
                app.connection.status_message =
                    "Invalid daemon port: enter a number from 1 to 65535".into();
                Vec::new()
            }
        },
        Action::ConnectManualPath => {
            let path = app.connection.manual_path.trim();
            if path.is_empty() {
                Vec::new()
            } else {
                vec![Effect::ConnectPath(path.to_owned())]
            }
        }
        Action::ManualBackspace => {
            match app.connection.manual_focus {
                ManualConnectField::Port => {
                    app.connection.manual_port.pop();
                }
                ManualConnectField::FilePath => {
                    app.connection.manual_path.pop();
                }
            }
            Vec::new()
        }
        Action::ManualInsert(character) => {
            match app.connection.manual_focus {
                ManualConnectField::Port if character.is_ascii_digit() => {
                    app.connection.manual_port.push(character);
                }
                ManualConnectField::FilePath => app.connection.manual_path.push(character),
                ManualConnectField::Port => {}
            }
            Vec::new()
        }
        Action::OpenChat => vec![Effect::OpenChat],
        Action::BackToTasks => {
            app.mode = Mode::TaskList;
            Vec::new()
        }
        Action::ToggleGraph => {
            if matches!(
                app.mode,
                Mode::TaskList | Mode::TaskDetail(_) | Mode::Graph(_)
            ) {
                app.mode = Mode::Graph(match app.current_task_id() {
                    Some(task_id) => GraphScope::Task(task_id),
                    None => GraphScope::All,
                });
            }
            Vec::new()
        }
        Action::MoveNext => {
            if let Mode::Graph(scope) = app.mode {
                app.task.list.graph.select_next(scope);
                crate::update::graph::reveal_selected(app);
            } else {
                app.task.list.select_next();
            }
            Vec::new()
        }
        Action::MovePrevious => {
            if let Mode::Graph(scope) = app.mode {
                app.task.list.graph.select_prev(scope);
                crate::update::graph::reveal_selected(app);
            } else {
                app.task.list.select_prev();
            }
            Vec::new()
        }
        Action::ActivateSelection => {
            match app.mode {
                Mode::Graph(_) => {
                    return crate::update::graph::reduce(
                        app,
                        crate::update::graph::GraphAction::Open,
                    );
                }
                Mode::TaskList => {
                    if let Some(task_id) = app
                        .task
                        .list
                        .selected_task()
                        .and_then(|task| task.id.parse().ok())
                    {
                        app.mode = Mode::TaskDetail(task_id);
                        app.task.list.open_detail(task_id);
                        return vec![Effect::LoadTaskEvents(task_id)];
                    }
                }
                _ => {}
            }
            Vec::new()
        }
        Action::RefreshTasks => vec![Effect::RefreshTasks],
        Action::CancelCurrentTask => app
            .current_task_id()
            .map(Effect::CancelTask)
            .into_iter()
            .collect(),
        Action::RetryCurrentTask => app
            .current_task_id()
            .map(Effect::RetryTask)
            .into_iter()
            .collect(),
    }
}

pub fn dispatch(app: &mut App, action: Action) -> bool {
    let effects = reduce(app, action);
    run_effects(app, effects)
}

/// Carries out effects; true when one quits.
pub fn run_effects(app: &mut App, effects: Vec<Effect>) -> bool {
    for effect in effects {
        match effect {
            Effect::SteerAgent { agent_id, steer } => {
                if let Err(error) = app.connection.daemon.steer_agent(&agent_id, steer) {
                    app.connection.status_message = format!("Cannot steer agent: {error}");
                }
            }
            Effect::LoadAgentHistory(agent_id) => {
                if let Err(error) = app.connection.daemon.load_agent_history(&agent_id) {
                    app.connection.status_message = format!("Cannot load agent history: {error}");
                }
            }
            Effect::Quit => return true,
            Effect::ConnectDefault => app.retry_connect_default(),
            Effect::ConnectPort(port) => app.retry_connect_with_port(port),
            Effect::ConnectPath(path) => app.retry_connect_with_path(&path),
            Effect::OpenChat => app.switch_to_chat(),
            Effect::LoadTaskEvents(task_id) => {
                if let Err(error) = app.connection.daemon.load_task_events(&task_id) {
                    app.connection.status_message = format!("Cannot load task events: {error}");
                }
            }
            Effect::RefreshTasks => {
                if let Err(error) = app.connection.daemon.refresh() {
                    app.connection.status_message = format!("Cannot refresh daemon: {error}");
                }
            }
            Effect::CancelTask(task_id) => {
                if let Err(error) = app.connection.daemon.cancel_task(&task_id) {
                    app.connection.status_message = format!("Cannot cancel task: {error}");
                }
            }
            Effect::RetryTask(task_id) => {
                if let Err(error) = app.connection.daemon.retry_task(&task_id) {
                    app.connection.status_message = format!("Cannot retry task: {error}");
                }
            }
        }
    }
    false
}

#[cfg(test)]
mod tests {
    use koteli_protocol::TaskSummary;

    use super::*;

    /// F5: opening a task's detail asks for its kept events.
    #[test]
    fn opening_a_task_detail_asks_for_its_events() {
        let mut app = App::new_disconnected();
        app.mode = Mode::TaskList;
        let id = TaskId::new();
        app.task.list.tasks = vec![TaskSummary {
            id: id.to_string(),
            description: "work".into(),
            ..Default::default()
        }];

        let effects = reduce(&mut app, Action::ActivateSelection);

        assert!(matches!(app.mode, Mode::TaskDetail(open) if open == id));
        assert!(matches!(effects.as_slice(), [Effect::LoadTaskEvents(asked)] if *asked == id));
        assert_eq!(
            app.task.list.detail_events.as_ref().map(|e| e.task_id),
            Some(id)
        );
    }

    #[test]
    fn reducer_navigates_without_terminal_or_daemon_effects() {
        let mut app = App::new_disconnected();
        // WHY: navigation test targets the task list, not the chat start page.
        app.mode = Mode::TaskList;
        app.task.list.tasks = vec![TaskSummary {
            id: TaskId::new().to_string(),
            description: "work".into(),
            kind: "test".into(),
            state: "Running".into(),
            created_at: "2026-07-26T00:00:00Z".into(),
            session: None,
            parent_id: None,
            ..Default::default()
        }];

        // WHY one effect: the detail asks for the task's kept events (I-082
        // F5); moving between views asks for nothing.
        assert!(matches!(
            reduce(&mut app, Action::ActivateSelection).as_slice(),
            [Effect::LoadTaskEvents(_)]
        ));
        assert!(matches!(app.mode, Mode::TaskDetail(_)));
        assert!(reduce(&mut app, Action::ToggleGraph).is_empty());
        assert!(matches!(app.mode, Mode::Graph(GraphScope::Task(_))));
        assert!(reduce(&mut app, Action::BackToTasks).is_empty());
        assert!(matches!(app.mode, Mode::TaskList));
    }

    #[test]
    fn reducer_validates_manual_connection_input_purely() {
        let mut app = App::new_disconnected();
        app.connection.manual_port = "42137".into();
        app.connection.manual_path = " daemon.json ".into();

        assert_eq!(
            reduce(&mut app, Action::ConnectManualPort),
            [Effect::ConnectPort(42137)]
        );
        assert_eq!(
            reduce(&mut app, Action::ConnectManualPath),
            [Effect::ConnectPath("daemon.json".into())]
        );
    }

    #[test]
    fn invalid_manual_ports_explain_themselves() {
        for port in ["0", "not-a-port", "70000"] {
            let mut app = App::new_disconnected();
            app.connection.manual_port = port.into();

            assert!(
                reduce(&mut app, Action::ConnectManualPort).is_empty(),
                "{port}"
            );
            assert!(
                app.connection
                    .status_message
                    .starts_with("Invalid daemon port"),
                "{port}"
            );
        }
    }
}
