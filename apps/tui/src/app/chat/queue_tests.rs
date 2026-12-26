//! Queued messages: Enter queues while a turn runs, Up takes the latest
//! back, and each completed turn hands over to the oldest.

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

use crate::app::App;
use crate::model::chat::ChatModel;
use crate::session::SessionStore;

struct NoopBackend;

#[async_trait::async_trait]
impl koteli_core::chat::ChatBackend for NoopBackend {
    async fn chat(
        &self,
        _messages: &[koteli_core::tool::ChatMessage],
        _system_prompt: Option<&str>,
        _tools: &[koteli_core::tool::ToolDef],
    ) -> Result<koteli_core::chat::ChatResponse, koteli_core::chat::ChatFailure> {
        Ok(koteli_core::chat::ChatResponse {
            content: String::new(),
            reasoning: String::new(),
            reasoning_signature: None,
            provider_state: None,
            tool_calls: Vec::new(),
            token_usage: 0,
            telemetry: None,
        })
    }
}

/// A connected app whose sessions live in a scratch directory.
fn app(home: &tempfile::TempDir) -> App {
    let mut app = App::new_disconnected();
    app.session.store = SessionStore::from_koteli_dir(&home.path().join(".koteli"));
    app.connection.connected = true;
    app
}

fn press(app: &mut App, code: KeyCode) {
    if let Some(chat) = app.chat_model_mut() {
        // WHY: keys closer than 50 ms read as a paste, Enter as a newline.
        chat.last_key_time = None;
    }
    crate::update::chat::on_key(app, &KeyEvent::new(code, KeyModifiers::NONE));
}

fn type_text(app: &mut App, text: &str) {
    for ch in text.chars() {
        press(app, KeyCode::Char(ch));
    }
}

fn queued(app: &App) -> Vec<String> {
    let chat = app.chat_model().unwrap();
    chat.queued_messages()
        .iter()
        .map(|message| message.input.clone())
        .collect()
}

#[tokio::test]
async fn enter_queues_while_a_turn_runs_and_up_takes_the_latest_back() {
    let home = tempfile::tempdir().unwrap();
    let mut app = app(&home);
    app.chat_model_mut().unwrap().agent_busy = true;

    type_text(&mut app, "run the tests");
    press(&mut app, KeyCode::Enter);
    type_text(&mut app, "then fix them");
    press(&mut app, KeyCode::Enter);
    assert_eq!(queued(&app), ["run the tests", "then fix them"]);
    assert_eq!(app.chat_model().unwrap().input, "", "the composer is free");

    press(&mut app, KeyCode::Up);
    assert_eq!(app.chat_model().unwrap().input, "then fix them");
    assert_eq!(queued(&app), ["run the tests"]);
    type_text(&mut app, " first");
    press(&mut app, KeyCode::Enter);
    assert_eq!(queued(&app), ["run the tests", "then fix them first"]);

    // A slash command still runs at once.
    type_text(&mut app, "/help");
    press(&mut app, KeyCode::Enter);
    assert!(app.chat_model().unwrap().show_help);
    assert_eq!(queued(&app).len(), 2, "a command is never queued");
}

#[tokio::test]
async fn each_ended_turn_sends_the_oldest_queued_message_and_keeps_the_draft() {
    let home = tempfile::tempdir().unwrap();
    let mut app = app(&home);
    let chat = app.chat_model_mut().unwrap();
    for message in ["first", "second"] {
        chat.input = message.into();
        chat.queue_input();
    }
    chat.agent_busy = true;
    assert!(!app.send_queued_messages(), "nothing while the turn runs");

    app.chat_model_mut().unwrap().agent_busy = false;
    type_text(&mut app, "a new draft");
    assert!(app.send_queued_messages());
    let chat = app.chat_model().unwrap();
    assert_eq!(chat.queued_turn_prompt(), Some("first"), "oldest first");
    assert_eq!(chat.input, "a new draft", "the draft is left alone");
    assert_eq!(chat.cursor, "a new draft".len());
    assert_eq!(queued(&app), ["second"]);
    assert!(
        !app.send_queued_messages(),
        "one per turn: the sent one has not run yet"
    );
}

#[tokio::test]
async fn a_disconnected_app_keeps_its_queue() {
    let home = tempfile::tempdir().unwrap();
    let mut app = app(&home);
    let chat = app.chat_model_mut().unwrap();
    chat.input = "later".into();
    chat.queue_input();
    app.connection.connected = false;
    assert!(!app.send_queued_messages());
    assert_eq!(queued(&app), ["later"], "kept for the reconnect");
}

#[tokio::test]
async fn a_tab_out_of_sight_sends_its_queue_too() {
    let home = tempfile::tempdir().unwrap();
    let mut app = app(&home);
    let shown = app.chat_workspace().unwrap().focused_tab_id();
    let mut other = ChatModel::new(
        std::sync::Arc::new(NoopBackend),
        Vec::new(),
        koteli_core::chat::ChatConfig::default(),
    );
    other.input = "in the background".into();
    other.queue_input();
    let hidden = app.chat_workspace_mut().unwrap().add_tab(None, other);
    assert_eq!(app.chat_workspace().unwrap().focused_tab_id(), shown);
    assert!(app.send_queued_messages());
    let tab = app.chat_workspace().unwrap().tab(hidden).unwrap();
    assert_eq!(tab.chat.queued_turn_prompt(), Some("in the background"));
}

#[tokio::test]
async fn a_hidden_tab_due_a_compaction_waits_to_be_shown() {
    let home = tempfile::tempdir().unwrap();
    let mut app = app(&home);
    let mut other = ChatModel::new(
        std::sync::Arc::new(NoopBackend),
        Vec::new(),
        koteli_core::chat::ChatConfig {
            context_window: Some(4_000),
            auto_compact: true,
            auto_compact_threshold: 51,
            ..koteli_core::chat::ChatConfig::default()
        },
    );
    other.messages = (0..20)
        .flat_map(|turn| {
            [
                koteli_core::tool::ChatMessage::user(format!("{turn}{}", "u".repeat(200))),
                koteli_core::tool::ChatMessage::assistant(format!("{turn}{}", "a".repeat(200))),
            ]
        })
        .collect();
    for message in ["after the compaction", "and then this"] {
        other.input = message.into();
        other.queue_input();
    }
    let hidden = app.chat_workspace_mut().unwrap().add_tab(None, other);

    assert!(!app.send_queued_messages());
    assert!(app.chat.queue_waits_for_view.contains(&hidden));
    let tab = app.chat_workspace().unwrap().tab(hidden).unwrap();
    assert!(!tab.chat.has_queued_turn(), "nothing sent behind its back");
    let kept: Vec<_> = tab
        .chat
        .queued_messages()
        .iter()
        .map(|message| message.input.as_str())
        .collect();
    assert_eq!(
        kept,
        ["after the compaction", "and then this"],
        "kept in order"
    );
}

#[tokio::test]
async fn up_leaves_the_queue_alone_while_a_bash_call_takes_the_line() {
    let home = tempfile::tempdir().unwrap();
    let mut app = app(&home);
    let chat = app.chat_model_mut().unwrap();
    chat.agent_busy = true;
    chat.input = "queued".into();
    chat.queue_input();
    chat.interactive_call_id = Some("call-1".into());
    press(&mut app, KeyCode::Up);
    assert_eq!(queued(&app), ["queued"]);
    assert_eq!(app.chat_model().unwrap().input, "", "the hidden draft too");
}

#[tokio::test]
async fn a_compacting_tab_queues_and_sends_once_the_compaction_lands() {
    let home = tempfile::tempdir().unwrap();
    let mut app = app(&home);
    let tab_id = app.chat_workspace().unwrap().focused_tab_id();
    let (_compactor_tx, compactor_rx) = tokio::sync::oneshot::channel();
    app.chat.pending_compactions.insert(
        tab_id,
        super::PendingCompaction {
            session_id: uuid::Uuid::now_v7(),
            raw_message_count: 0,
            removed: Vec::new(),
            kept: Vec::new(),
            agent: "Ask".into(),
            model: "test".into(),
            queued_turn: None,
            before_tokens: 0,
            base_usage: 0,
            base_telemetry: None,
            rx: compactor_rx,
            _task: crate::supervisor::OwnedTask::new(tokio::spawn(async {})),
        },
    );
    // WHY two: the compaction holds a single turn, and a second message
    // used to be dropped.
    for message in ["one", "two"] {
        type_text(&mut app, message);
        press(&mut app, KeyCode::Enter);
    }
    assert_eq!(queued(&app), ["one", "two"]);
    assert!(!app.send_queued_messages(), "the compaction goes first");

    app.chat.pending_compactions.remove(&tab_id);
    assert!(app.send_queued_messages());
    assert_eq!(app.chat_model().unwrap().queued_turn_prompt(), Some("one"));
}

/// Keeps every message sent into a turn; never answers, so each stays
/// steering.
#[derive(Default)]
struct RecordsSteers(std::sync::Mutex<Vec<Vec<koteli_core::tool::ChatMessage>>>);

impl crate::model::chat::TurnLauncher for RecordsSteers {
    fn launch(&self, _request: crate::model::chat::TurnRequest) -> crate::model::chat::TurnStream {
        let (_events_tx, events) = tokio::sync::mpsc::channel(1);
        let (_result_tx, result) = tokio::sync::oneshot::channel();
        crate::model::chat::TurnStream {
            events,
            result,
            task: tokio::spawn(async {}),
            run: Default::default(),
        }
    }

    fn steer(
        &self,
        _conversation_id: String,
        _id: String,
        messages: Vec<koteli_core::tool::ChatMessage>,
    ) -> Option<tokio::sync::oneshot::Receiver<crate::model::chat::SteerOutcome>> {
        self.0.lock().unwrap().push(messages);
        let (answer, reply) = tokio::sync::oneshot::channel();
        // WHY leaked: an answer never sent keeps the message steering.
        std::mem::forget(answer);
        Some(reply)
    }
}

/// An app whose shown tab runs a turn on `launcher`.
fn app_steering(home: &tempfile::TempDir, launcher: std::sync::Arc<RecordsSteers>) -> App {
    let mut app = app(home);
    let chat = app.chat_model_mut().unwrap();
    *chat = ChatModel::with_launcher(
        launcher,
        Vec::new(),
        koteli_core::chat::ChatConfig::default(),
    );
    chat.bind_conversation(Some(uuid::Uuid::now_v7()));
    chat.agent_busy = true;
    app
}

#[tokio::test]
async fn enter_on_a_running_turn_sends_the_prepared_message_into_it() {
    let home = tempfile::tempdir().unwrap();
    let launcher = std::sync::Arc::new(RecordsSteers::default());
    let mut app = app_steering(&home, launcher.clone());

    type_text(&mut app, "  use the other file ");
    press(&mut app, KeyCode::Enter);

    let sent = launcher.0.lock().unwrap().clone();
    assert_eq!(sent.len(), 1);
    assert!(
        sent[0]
            .iter()
            .any(|message| message.is_direct_user_request()
                && message.content == "use the other file"),
        "{sent:?}"
    );
    let chat = app.chat_model().unwrap();
    assert!(chat.queued_messages()[0].is_steering());
    assert_eq!(chat.input, "", "the composer is free");
}

#[tokio::test]
async fn a_compacting_tab_holds_the_message_instead_of_sending_it_into_a_turn() {
    let home = tempfile::tempdir().unwrap();
    let launcher = std::sync::Arc::new(RecordsSteers::default());
    let mut app = app_steering(&home, launcher.clone());
    let tab_id = app.chat_workspace().unwrap().focused_tab_id();
    let (_compactor_tx, compactor_rx) = tokio::sync::oneshot::channel();
    app.chat.pending_compactions.insert(
        tab_id,
        super::PendingCompaction {
            session_id: uuid::Uuid::now_v7(),
            raw_message_count: 0,
            removed: Vec::new(),
            kept: Vec::new(),
            agent: "Ask".into(),
            model: "test".into(),
            queued_turn: None,
            before_tokens: 0,
            base_usage: 0,
            base_telemetry: None,
            rx: compactor_rx,
            _task: crate::supervisor::OwnedTask::new(tokio::spawn(async {})),
        },
    );

    type_text(&mut app, "after the compaction");
    press(&mut app, KeyCode::Enter);

    assert!(launcher.0.lock().unwrap().is_empty(), "nothing sent");
    assert_eq!(queued(&app), ["after the compaction"]);
    assert!(!app.chat_model().unwrap().queued_messages()[0].is_steering());
}
