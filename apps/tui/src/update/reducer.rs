use koteli_shared::id::TaskId;

use crate::app::App;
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
    OpenSubmit,
    BackToTasks,
    ToggleGraph,
    MoveNext,
    MovePrevious,
    ActivateSelection,
    RefreshTasks,
    CancelCurrentTask,
    RetryCurrentTask,
    SubmitCurrent,
    ToggleSubmitField,
    SubmitBackspace,
    SubmitInsert(char),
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
    SubmitTask {
        description: String,
        targets: String,
    },
    SteerAgent {
        agent_id: koteli_shared::id::AgentId,
        steer: koteli_shared::message::AgentSteer,
    },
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
        Action::OpenSubmit => {
            app.task.submit.reset();
            app.mode = Mode::Submit;
            Vec::new()
        }
        Action::BackToTasks => {
            if app.mode == Mode::Submit {
                app.task.submit.reset();
            }
            app.mode = Mode::TaskList;
            Vec::new()
        }
        Action::ToggleGraph => {
            if matches!(
                app.mode,
                Mode::TaskList | Mode::TaskDetail(_) | Mode::Graph(_)
            ) {
                app.mode = Mode::Graph(app.current_task_id());
            }
            Vec::new()
        }
        Action::MoveNext => {
            if let Mode::Graph(task_id) = app.mode {
                app.task
                    .list
                    .graph
                    .select_next(task_id.as_ref().map(ToString::to_string).as_deref());
                crate::update::graph::reveal_selected(app);
            } else {
                app.task.list.select_next();
            }
            Vec::new()
        }
        Action::MovePrevious => {
            if let Mode::Graph(task_id) = app.mode {
                app.task
                    .list
                    .graph
                    .select_prev(task_id.as_ref().map(ToString::to_string).as_deref());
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
        Action::SubmitCurrent => {
            // Trimmed like the CLI and GUI, so whitespace is not a description.
            let description = app.task.submit.description.trim().to_owned();
            let effect = if description.is_empty() {
                app.connection.status_message = "Cannot submit: description is empty".into();
                None
            } else {
                let targets = app.task.submit.targets.clone();
                app.connection.status_message = format!("Submitting task: {description}");
                Some(Effect::SubmitTask {
                    description,
                    targets,
                })
            };
            app.task.submit.reset();
            app.mode = Mode::TaskList;
            effect.into_iter().collect()
        }
        Action::ToggleSubmitField => {
            app.task.submit.toggle_focus();
            Vec::new()
        }
        Action::SubmitBackspace => {
            app.task.submit.pop_char();
            Vec::new()
        }
        Action::SubmitInsert(character) => {
            app.task.submit.push_char(character);
            Vec::new()
        }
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
            Effect::Quit => return true,
            Effect::ConnectDefault => app.retry_connect_default(),
            Effect::ConnectPort(port) => app.retry_connect_with_port(port),
            Effect::ConnectPath(path) => app.retry_connect_with_path(&path),
            Effect::OpenChat => app.switch_to_chat(),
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
            Effect::SubmitTask {
                description,
                targets,
            } => {
                if let Err(error) = app.connection.daemon.submit_task(&description, &targets) {
                    app.connection.status_message = format!("Cannot submit task: {error}");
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
        }];

        assert!(reduce(&mut app, Action::ActivateSelection).is_empty());
        assert!(matches!(app.mode, Mode::TaskDetail(_)));
        assert!(reduce(&mut app, Action::ToggleGraph).is_empty());
        assert!(matches!(app.mode, Mode::Graph(Some(_))));
        assert!(reduce(&mut app, Action::BackToTasks).is_empty());
        assert!(matches!(app.mode, Mode::TaskList));
    }

    #[test]
    fn reducer_describes_submit_effect_without_executing_it() {
        let mut app = App::new_disconnected();
        app.task.submit.description = "Refactor reducer".into();
        app.task.submit.targets = "apps/tui/src/update/reducer.rs".into();
        app.mode = Mode::Submit;

        let effects = reduce(&mut app, Action::SubmitCurrent);

        assert_eq!(
            effects,
            [Effect::SubmitTask {
                description: "Refactor reducer".into(),
                targets: "apps/tui/src/update/reducer.rs".into(),
            }]
        );
        assert!(matches!(app.mode, Mode::TaskList));
        assert!(app.task.submit.description.is_empty());
    }

    #[test]
    fn reducer_validates_manual_connection_and_submit_input_purely() {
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

        app.mode = Mode::Submit;
        assert!(reduce(&mut app, Action::SubmitCurrent).is_empty());
        assert_eq!(
            app.connection.status_message,
            "Cannot submit: description is empty"
        );
    }

    #[test]
    fn submit_trims_the_description_and_rejects_whitespace() {
        let mut app = App::new_disconnected();
        app.task.submit.description = "  Refactor reducer \n".into();
        app.mode = Mode::Submit;
        let effects = reduce(&mut app, Action::SubmitCurrent);
        assert!(matches!(
            effects.as_slice(),
            [Effect::SubmitTask { description, .. }] if description == "Refactor reducer"
        ));

        app.task.submit.description = "   ".into();
        app.mode = Mode::Submit;
        assert!(reduce(&mut app, Action::SubmitCurrent).is_empty());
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
