use std::collections::VecDeque;
use std::path::PathBuf;

use koteli_protocol::{DaemonEndpoint, EventFrame, TaskSummary};
use koteli_shared::event::Event;
use koteli_shared::id::TaskId;

pub const EVENT_HISTORY_CAPACITY: usize = 200;
const THINKING_BUFFER_CAPACITY: usize = 800;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ManualField {
    Port,
    FilePath,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum FormField {
    Description,
    Targets,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Nav {
    TaskList,
    TaskDetail(TaskId),
    SubmitTask,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum ConnectionStatus {
    Disconnected,
    Connecting,
    Connected,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum ConnectionTarget {
    DiscoverFrom(PathBuf),
    Endpoint(DaemonEndpoint),
    EndpointFile(PathBuf),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum TextEdit {
    Backspace,
    Insert(char),
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SubmitNotice {
    pub is_error: bool,
    pub message: String,
}

#[derive(Debug)]
pub enum Action {
    RequestConnect(ConnectionTarget),
    Connected {
        endpoint: DaemonEndpoint,
        tasks: Vec<TaskSummary>,
    },
    ConnectionFailed(String),
    EventStreamClosed(String),
    EventReceived(EventFrame),
    RequestRefresh,
    TasksLoaded(Result<Vec<TaskSummary>, String>),
    RequestSubmit,
    SubmitFinished(Result<(), String>),
    RequestCancel(TaskId),
    CancelFinished(Result<(), String>),
    RequestRetry(TaskId),
    RetryFinished(Result<(), String>),
    Navigate(Nav),
    OpenManualDialog,
    CloseManualDialog,
    CycleManualFocus,
    EditManual(TextEdit),
    RequestManualConnect,
    CycleFormFocus,
    EditForm(TextEdit),
    ResetForm,
    ClearSubmitNotice,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Effect {
    Connect(ConnectionTarget),
    RefreshTasks,
    SubmitTask {
        description: String,
        targets: Vec<String>,
    },
    CancelTask(TaskId),
    RetryTask(TaskId),
    ScheduleSubmitNoticeClear,
}

pub struct GuiModel {
    pub nav: Nav,
    pub connection: ConnectionStatus,
    pub active_endpoint: Option<DaemonEndpoint>,
    pub connection_error: Option<String>,
    pub operation_error: Option<String>,
    pub tasks: Vec<TaskSummary>,
    events: VecDeque<String>,
    pub show_terminal: bool,
    pub description: String,
    pub targets: String,
    pub focus_field: FormField,
    pub submitting: bool,
    pub submit_notice: Option<SubmitNotice>,
    thinking_buffer: Option<String>,
    think_event_index: Option<usize>,
    pub showing_manual_dialog: bool,
    pub manual_port: String,
    pub manual_path: String,
    pub manual_focus: ManualField,
}

impl GuiModel {
    pub fn new(show_terminal: bool) -> Self {
        Self {
            nav: Nav::TaskList,
            connection: ConnectionStatus::Disconnected,
            active_endpoint: None,
            connection_error: None,
            operation_error: None,
            tasks: Vec::new(),
            events: VecDeque::with_capacity(EVENT_HISTORY_CAPACITY),
            show_terminal,
            description: String::new(),
            targets: String::new(),
            focus_field: FormField::Description,
            submitting: false,
            submit_notice: None,
            thinking_buffer: None,
            think_event_index: None,
            showing_manual_dialog: false,
            manual_port: String::new(),
            manual_path: String::new(),
            manual_focus: ManualField::Port,
        }
    }

    pub fn is_connected(&self) -> bool {
        self.connection == ConnectionStatus::Connected
    }

    pub fn is_connecting(&self) -> bool {
        self.connection == ConnectionStatus::Connecting
    }

    pub fn current_task(&self) -> Option<&TaskSummary> {
        match &self.nav {
            Nav::TaskDetail(task_id) => {
                let id = task_id.to_string();
                self.tasks.iter().find(|task| task.id == id)
            }
            Nav::TaskList | Nav::SubmitTask => None,
        }
    }

    pub fn is_thinking(&self) -> bool {
        self.thinking_buffer.is_some()
    }

    pub fn recent_events(&self, limit: usize) -> Vec<String> {
        self.events.iter().rev().take(limit).cloned().collect()
    }

    fn reset_form(&mut self) {
        self.description.clear();
        self.targets.clear();
        self.focus_field = FormField::Description;
        self.submitting = false;
    }

    fn active_text_mut(&mut self, manual: bool) -> &mut String {
        if manual {
            match self.manual_focus {
                ManualField::Port => &mut self.manual_port,
                ManualField::FilePath => &mut self.manual_path,
            }
        } else {
            match self.focus_field {
                FormField::Description => &mut self.description,
                FormField::Targets => &mut self.targets,
            }
        }
    }

    fn apply_text_edit(&mut self, manual: bool, edit: TextEdit) {
        let text = self.active_text_mut(manual);
        match edit {
            TextEdit::Backspace => {
                text.pop();
            }
            TextEdit::Insert(character) => text.push(character),
        }
    }

    fn push_event_line(&mut self, line: String) -> usize {
        if self.events.len() == EVENT_HISTORY_CAPACITY {
            self.events.pop_front();
            self.think_event_index = self
                .think_event_index
                .and_then(|index| index.checked_sub(1));
        }
        self.events.push_back(line);
        self.events.len() - 1
    }

    fn apply_event(&mut self, frame: EventFrame) {
        if !self.show_terminal {
            return;
        }
        match &frame.event.event {
            Event::AIThinkStarted { .. } => {
                self.thinking_buffer = Some(String::new());
                let index = self.push_event_line("🧠 Agent thinking...".into());
                self.think_event_index = Some(index);
            }
            Event::AIThinkToken { token, .. } => {
                if let Some(buffer) = &mut self.thinking_buffer {
                    let remaining = THINKING_BUFFER_CAPACITY.saturating_sub(buffer.chars().count());
                    buffer.extend(token.chars().take(remaining));
                    let display = format!("🧠 {}", truncate(buffer, 600));
                    if let Some(index) = self.think_event_index
                        && index < self.events.len()
                    {
                        self.events[index] = display;
                    }
                }
            }
            Event::AIThinkCompleted { .. } => {
                let reasoning = frame.event.reasoning.as_deref().unwrap_or("");
                let final_text = if !reasoning.is_empty() {
                    truncate(reasoning, 800)
                } else if let Some(buffer) = &self.thinking_buffer {
                    let text = buffer.trim();
                    if text.is_empty() {
                        "Agent finished thinking".into()
                    } else {
                        truncate(text, 800)
                    }
                } else {
                    "Agent finished thinking".into()
                };
                let display = format!("🧠 {final_text}");
                if let Some(index) = self.think_event_index
                    && index < self.events.len()
                {
                    self.events[index] = display;
                } else {
                    self.push_event_line(display);
                }
                self.thinking_buffer = None;
                self.think_event_index = None;
            }
            _ => {
                let line = frame
                    .event
                    .event
                    .format_readable_with_reasoning(frame.event.reasoning.as_deref());
                if !line.is_empty() && !self.events.contains(&line) {
                    self.push_event_line(line);
                }
            }
        }
    }
}

impl Default for GuiModel {
    fn default() -> Self {
        Self::new(false)
    }
}

pub fn reduce(model: &mut GuiModel, action: Action) -> Vec<Effect> {
    match action {
        Action::RequestConnect(target) => {
            model.connection = ConnectionStatus::Connecting;
            model.active_endpoint = None;
            model.connection_error = None;
            model.operation_error = None;
            vec![Effect::Connect(target)]
        }
        Action::Connected { endpoint, tasks } => {
            model.connection = ConnectionStatus::Connected;
            model.active_endpoint = Some(endpoint);
            model.connection_error = None;
            model.tasks = tasks;
            model.showing_manual_dialog = false;
            Vec::new()
        }
        Action::ConnectionFailed(error) | Action::EventStreamClosed(error) => {
            model.connection = ConnectionStatus::Disconnected;
            model.active_endpoint = None;
            model.connection_error = Some(error);
            Vec::new()
        }
        Action::EventReceived(frame) => {
            model.apply_event(frame);
            Vec::new()
        }
        Action::RequestRefresh => {
            if model.is_connected() {
                model.operation_error = None;
                vec![Effect::RefreshTasks]
            } else {
                model.operation_error = Some("Cannot refresh tasks while disconnected.".into());
                Vec::new()
            }
        }
        Action::TasksLoaded(result) => {
            match result {
                Ok(tasks) => {
                    model.tasks = tasks;
                    model.operation_error = None;
                }
                Err(error) => model.operation_error = Some(format!("Refresh failed: {error}")),
            }
            Vec::new()
        }
        Action::RequestSubmit => {
            if model.submitting {
                return Vec::new();
            }
            if !model.is_connected() {
                model.submit_notice = Some(SubmitNotice {
                    is_error: true,
                    message: "Submit failed: daemon is disconnected".into(),
                });
                return Vec::new();
            }
            let description = model.description.trim().to_string();
            if description.is_empty() {
                model.submit_notice = Some(SubmitNotice {
                    is_error: true,
                    message: "Description is required.".into(),
                });
                return Vec::new();
            }
            let targets = model
                .targets
                .lines()
                .map(str::trim)
                .filter(|line| !line.is_empty())
                .map(str::to_owned)
                .collect();
            model.submitting = true;
            model.submit_notice = None;
            model.operation_error = None;
            vec![Effect::SubmitTask {
                description,
                targets,
            }]
        }
        Action::SubmitFinished(result) => {
            model.submitting = false;
            match result {
                Ok(()) => {
                    model.reset_form();
                    model.submit_notice = Some(SubmitNotice {
                        is_error: false,
                        message: "Task submitted successfully".into(),
                    });
                    vec![Effect::RefreshTasks, Effect::ScheduleSubmitNoticeClear]
                }
                Err(error) => {
                    model.submit_notice = Some(SubmitNotice {
                        is_error: true,
                        message: format!("Submit failed: {error}"),
                    });
                    Vec::new()
                }
            }
        }
        Action::RequestCancel(task_id) => {
            if model.is_connected() {
                model.operation_error = None;
                vec![Effect::CancelTask(task_id)]
            } else {
                model.operation_error = Some("Cannot cancel a task while disconnected.".into());
                Vec::new()
            }
        }
        Action::CancelFinished(result) => {
            match result {
                Ok(()) => {
                    model.nav = Nav::TaskList;
                    return vec![Effect::RefreshTasks];
                }
                Err(error) => model.operation_error = Some(format!("Cancel failed: {error}")),
            }
            Vec::new()
        }
        Action::RequestRetry(task_id) => {
            if model.is_connected() {
                model.operation_error = None;
                vec![Effect::RetryTask(task_id)]
            } else {
                model.operation_error = Some("Cannot retry a task while disconnected.".into());
                Vec::new()
            }
        }
        Action::RetryFinished(result) => {
            match result {
                Ok(()) => {
                    model.nav = Nav::TaskList;
                    return vec![Effect::RefreshTasks];
                }
                Err(error) => model.operation_error = Some(format!("Retry failed: {error}")),
            }
            Vec::new()
        }
        Action::Navigate(nav) => {
            model.nav = nav;
            Vec::new()
        }
        Action::OpenManualDialog => {
            model.showing_manual_dialog = true;
            model.connection_error = None;
            Vec::new()
        }
        Action::CloseManualDialog => {
            model.showing_manual_dialog = false;
            Vec::new()
        }
        Action::CycleManualFocus => {
            model.manual_focus = match model.manual_focus {
                ManualField::Port => ManualField::FilePath,
                ManualField::FilePath => ManualField::Port,
            };
            Vec::new()
        }
        Action::EditManual(edit) => {
            model.apply_text_edit(true, edit);
            Vec::new()
        }
        Action::RequestManualConnect => {
            let port = model.manual_port.trim();
            if !port.is_empty() {
                return match port.parse::<u16>() {
                    Ok(0) => {
                        model.connection_error =
                            Some("Invalid daemon port: port 0 is not connectable".into());
                        Vec::new()
                    }
                    Ok(port) => reduce(
                        model,
                        Action::RequestConnect(ConnectionTarget::Endpoint(
                            DaemonEndpoint::loopback(port),
                        )),
                    ),
                    Err(error) => {
                        model.connection_error = Some(format!("Invalid daemon port: {error}"));
                        Vec::new()
                    }
                };
            }
            let path = model.manual_path.trim();
            if path.is_empty() {
                model.connection_error = Some("Enter a daemon port or endpoint-file path.".into());
                Vec::new()
            } else {
                reduce(
                    model,
                    Action::RequestConnect(ConnectionTarget::EndpointFile(path.into())),
                )
            }
        }
        Action::CycleFormFocus => {
            model.focus_field = match model.focus_field {
                FormField::Description => FormField::Targets,
                FormField::Targets => FormField::Description,
            };
            Vec::new()
        }
        Action::EditForm(edit) => {
            model.apply_text_edit(false, edit);
            Vec::new()
        }
        Action::ResetForm => {
            model.reset_form();
            model.submit_notice = None;
            Vec::new()
        }
        Action::ClearSubmitNotice => {
            model.submit_notice = None;
            Vec::new()
        }
    }
}

pub fn truncate(value: &str, max: usize) -> String {
    let total_chars = value.chars().count();
    if total_chars <= max {
        value.to_string()
    } else {
        let prefix: String = value.chars().take(max).collect();
        let remaining = total_chars - max;
        format!("{prefix}... [{remaining} more chars]")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn manual_port_connect_preserves_the_requested_endpoint() {
        let mut model = GuiModel {
            manual_port: "43199".into(),
            ..GuiModel::default()
        };

        let effects = reduce(&mut model, Action::RequestManualConnect);

        assert_eq!(
            effects,
            vec![Effect::Connect(ConnectionTarget::Endpoint(
                DaemonEndpoint::loopback(43199)
            ))]
        );
        assert_eq!(model.connection, ConnectionStatus::Connecting);
    }

    #[test]
    fn invalid_manual_port_is_visible_without_starting_a_connection() {
        let mut model = GuiModel {
            manual_port: "not-a-port".into(),
            ..GuiModel::default()
        };

        assert!(reduce(&mut model, Action::RequestManualConnect).is_empty());
        assert!(
            model
                .connection_error
                .as_deref()
                .unwrap()
                .starts_with("Invalid daemon port:")
        );
    }

    #[test]
    fn port_zero_is_rejected_like_the_tui() {
        let mut model = GuiModel {
            manual_port: "0".into(),
            ..GuiModel::default()
        };

        assert!(reduce(&mut model, Action::RequestManualConnect).is_empty());
        assert!(
            model
                .connection_error
                .as_deref()
                .unwrap()
                .starts_with("Invalid daemon port:")
        );
    }

    #[test]
    fn submit_uses_trimmed_model_input_and_requires_the_active_connection() {
        let mut model = GuiModel {
            connection: ConnectionStatus::Connected,
            description: "  refactor GUI  ".into(),
            targets: " app.rs \n\n views.rs\n".into(),
            ..GuiModel::default()
        };

        assert_eq!(
            reduce(&mut model, Action::RequestSubmit),
            vec![Effect::SubmitTask {
                description: "refactor GUI".into(),
                targets: vec!["app.rs".into(), "views.rs".into()],
            }]
        );
        assert!(model.submitting);
    }

    #[test]
    fn submit_failure_and_stream_disconnect_are_model_state() {
        let mut model = GuiModel {
            connection: ConnectionStatus::Connected,
            submitting: true,
            ..GuiModel::default()
        };

        reduce(
            &mut model,
            Action::SubmitFinished(Err("daemon rejected task".into())),
        );
        assert_eq!(
            model.submit_notice.as_ref().unwrap().message,
            "Submit failed: daemon rejected task"
        );

        reduce(
            &mut model,
            Action::EventStreamClosed("event stream closed".into()),
        );
        assert_eq!(model.connection, ConnectionStatus::Disconnected);
        assert_eq!(
            model.connection_error.as_deref(),
            Some("event stream closed")
        );
    }

    #[test]
    fn successful_submit_keeps_notice_and_reuses_the_active_gateway() {
        let mut model = GuiModel {
            connection: ConnectionStatus::Connected,
            description: "task".into(),
            submitting: true,
            ..GuiModel::default()
        };

        assert_eq!(
            reduce(&mut model, Action::SubmitFinished(Ok(()))),
            vec![Effect::RefreshTasks, Effect::ScheduleSubmitNoticeClear]
        );
        assert!(model.description.is_empty());
        assert_eq!(
            model.submit_notice.as_ref().unwrap().message,
            "Task submitted successfully"
        );
    }

    #[test]
    fn event_history_is_bounded() {
        let mut model = GuiModel::default();
        for index in 0..EVENT_HISTORY_CAPACITY + 7 {
            model.push_event_line(format!("event-{index}"));
        }

        assert_eq!(model.events.len(), EVENT_HISTORY_CAPACITY);
        assert_eq!(model.events.front().unwrap(), "event-7");
    }

    #[test]
    fn one_text_edit_path_serves_submit_and_manual_fields() {
        let mut model = GuiModel::default();
        reduce(&mut model, Action::EditForm(TextEdit::Insert('a')));
        reduce(&mut model, Action::CycleManualFocus);
        reduce(&mut model, Action::EditManual(TextEdit::Insert('p')));
        reduce(&mut model, Action::EditManual(TextEdit::Backspace));

        assert_eq!(model.description, "a");
        assert!(model.manual_path.is_empty());
    }

    #[test]
    fn unicode_truncation_is_character_safe() {
        assert_eq!(truncate("é界🙂z", 3), "é界🙂... [1 more chars]");
    }
}
