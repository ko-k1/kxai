//! Messages sent into the running turn: they show as steering, join where
//! the turn reads them, and otherwise wait for the next turn or return to
//! the composer.

use std::sync::{Arc, Mutex};

use koteli_core::chat::{CHAT_EVENT_CHANNEL_CAPACITY, ChatConfig, ChatEvent, ChatFailure};
use koteli_core::tool::ChatMessage;
use tokio::sync::{mpsc, oneshot};

use super::QueuedState;
use crate::model::chat::{
    AgentTurnResult, ChatEntryKind, ChatModel, SteerOutcome, TurnInput, TurnLauncher, TurnRequest,
    TurnStream,
};

type Steer = (String, String, Vec<ChatMessage>);

/// Hands the test each turn's event and result senders, and keeps every
/// message sent into a turn with the sender of its answer.
#[derive(Default)]
struct Scripted {
    events: Mutex<Option<mpsc::Sender<ChatEvent>>>,
    result: Mutex<Option<oneshot::Sender<AgentTurnResult>>>,
    launched: Mutex<Vec<Vec<ChatMessage>>>,
    steers: Mutex<Vec<Steer>>,
    answers: Mutex<Vec<Option<oneshot::Sender<SteerOutcome>>>>,
}

impl TurnLauncher for Scripted {
    fn launch(&self, request: TurnRequest) -> TurnStream {
        if let TurnInput::Fresh(messages) = request.input {
            self.launched.lock().unwrap().push(messages);
        }
        let (events_tx, events) = mpsc::channel(CHAT_EVENT_CHANNEL_CAPACITY);
        let (result_tx, result) = oneshot::channel();
        *self.events.lock().unwrap() = Some(events_tx);
        *self.result.lock().unwrap() = Some(result_tx);
        TurnStream {
            events,
            result,
            task: tokio::spawn(async {}),
            run: Default::default(),
        }
    }

    fn steer(
        &self,
        conversation_id: String,
        id: String,
        messages: Vec<ChatMessage>,
    ) -> Option<oneshot::Receiver<SteerOutcome>> {
        let (answer, reply) = oneshot::channel();
        self.steers
            .lock()
            .unwrap()
            .push((conversation_id, id, messages));
        self.answers.lock().unwrap().push(Some(answer));
        Some(reply)
    }
}

impl Scripted {
    async fn emit(&self, chat: &mut ChatModel, event: ChatEvent) {
        let events = self.events.lock().unwrap().clone().expect("a turn");
        events.send(event).await.unwrap();
        chat.poll_events();
    }

    fn answer(&self, chat: &mut ChatModel, steer: usize, outcome: SteerOutcome) {
        let answer = self.answers.lock().unwrap()[steer]
            .take()
            .expect("unanswered");
        // WHY ignored: a model that forgot the message dropped its end.
        let _ = answer.send(outcome);
        chat.poll_events();
    }

    fn id(&self, steer: usize) -> String {
        self.steers.lock().unwrap()[steer].1.clone()
    }

    /// The turn completes with `messages` as the daemon's transcript.
    async fn complete(&self, chat: &mut ChatModel, messages: Vec<ChatMessage>) {
        let result = self.result.lock().unwrap().take().expect("a turn");
        let _ = result.send(AgentTurnResult {
            messages,
            failed_turn: None,
            session_id: None,
        });
        self.emit(chat, ChatEvent::Done).await;
    }
}

/// A chat whose turn "go" runs.
fn running() -> (Arc<Scripted>, ChatModel) {
    let launcher = Arc::new(Scripted::default());
    let mut chat = ChatModel::with_launcher(launcher.clone(), Vec::new(), ChatConfig::default());
    chat.bind_conversation(Some(uuid::Uuid::now_v7()));
    chat.send("go".into());
    chat.poll_events();
    assert!(chat.agent_busy);
    (launcher, chat)
}

/// Type `text` and press Enter while the turn runs.
fn steer(chat: &mut ChatModel, text: &str) -> bool {
    chat.input = text.into();
    assert!(chat.queue_input());
    chat.steer_newest_queued(vec![ChatMessage::user(text)])
}

fn states(chat: &ChatModel) -> Vec<(String, bool)> {
    chat.queued_messages()
        .iter()
        .map(|message| (message.input.clone(), message.is_steering()))
        .collect()
}

fn prompts(chat: &ChatModel) -> Vec<String> {
    chat.entries
        .iter()
        .filter(|entry| matches!(entry.kind, ChatEntryKind::UserMessage))
        .map(|entry| entry.text.clone())
        .collect()
}

fn joined(launcher: &Scripted, steer: usize, text: &str, by: &str) -> ChatEvent {
    ChatEvent::MessageJoined {
        id: launcher.id(steer),
        messages: vec![ChatMessage::user(text)],
        by: by.into(),
    }
}

fn notices(chat: &ChatModel) -> Vec<String> {
    chat.notifications
        .iter()
        .map(|notice| notice.text.clone())
        .collect()
}

#[tokio::test]
async fn a_message_sent_into_the_turn_shows_steering_then_joins_where_the_turn_read_it() {
    let (launcher, mut chat) = running();

    assert!(steer(&mut chat, "use the other file"));
    let (conversation, _, messages) = launcher.steers.lock().unwrap()[0].clone();
    assert_eq!(Some(conversation), chat.conversation_id.clone());
    assert_eq!(messages[0].content, "use the other file");
    assert_eq!(states(&chat), [("use the other file".into(), true)]);
    assert_eq!(chat.input, "", "the composer is free");

    launcher.answer(&mut chat, 0, SteerOutcome::Turn);
    assert_eq!(
        chat.queued_messages()[0].state,
        QueuedState::Taken(launcher.id(0))
    );
    launcher
        .emit(&mut chat, ChatEvent::Token("reading".into()))
        .await;
    launcher
        .emit(
            &mut chat,
            joined(&launcher, 0, "use the other file", "client-1"),
        )
        .await;

    assert!(chat.queued_messages().is_empty(), "it left the strip");
    assert_eq!(prompts(&chat), ["go", "use the other file"]);
    let at = chat
        .entries
        .iter()
        .rposition(|entry| matches!(entry.kind, ChatEntryKind::UserMessage))
        .unwrap();
    assert!(
        matches!(chat.entries[at - 1].kind, ChatEntryKind::Separator),
        "under its time"
    );
    assert!(
        chat.input_history
            .contains(&"use the other file".to_string())
    );
    assert!(
        notices(&chat)
            .iter()
            .all(|notice| !notice.contains("Message from")),
        "its own is not announced"
    );
    assert_eq!(
        chat.pending_retry_turn().unwrap(),
        [
            ChatMessage::user("go"),
            ChatMessage::user("use the other file")
        ],
        "a quit now replays it too"
    );

    launcher
        .emit(&mut chat, ChatEvent::Token("done".into()))
        .await;
    assert_eq!(
        chat.entries.last().unwrap().text,
        "done",
        "the answer follows it"
    );
    launcher
        .complete(
            &mut chat,
            vec![
                ChatMessage::user("go"),
                ChatMessage::assistant("reading"),
                ChatMessage::user("use the other file"),
                ChatMessage::assistant("done"),
            ],
        )
        .await;
    assert!(!chat.agent_busy);
    assert!(chat.take_next_queued().is_none(), "nothing left to send");
    assert_eq!(launcher.launched.lock().unwrap().len(), 1, "one turn");

    let live = prompts(&chat);
    chat.render_transcript();
    assert_eq!(prompts(&chat), live, "a reopened session shows it the same");
}

#[tokio::test]
async fn a_refused_message_waits_and_goes_as_the_next_turn() {
    let (launcher, mut chat) = running();
    assert!(steer(&mut chat, "and the docs"));

    launcher.answer(&mut chat, 0, SteerOutcome::Refused);

    assert_eq!(states(&chat), [("and the docs".into(), false)]);
    launcher
        .complete(
            &mut chat,
            vec![ChatMessage::user("go"), ChatMessage::assistant("ok")],
        )
        .await;
    assert_eq!(
        chat.take_next_queued().map(|message| message.input),
        Some("and the docs".into())
    );
}

#[tokio::test]
async fn a_message_the_turn_took_but_never_read_waits_for_the_next_turn() {
    let (launcher, mut chat) = running();
    assert!(steer(&mut chat, "and the docs"));
    launcher.answer(&mut chat, 0, SteerOutcome::Turn);

    launcher
        .complete(
            &mut chat,
            vec![ChatMessage::user("go"), ChatMessage::assistant("ok")],
        )
        .await;

    assert_eq!(states(&chat), [("and the docs".into(), false)]);
    assert!(chat.take_next_queued().is_some());
}

#[tokio::test]
async fn the_oldest_still_on_its_way_holds_the_next_turn_back() {
    let (launcher, mut chat) = running();
    assert!(steer(&mut chat, "first"));
    chat.input = "second".into();
    chat.queue_input();
    launcher
        .complete(
            &mut chat,
            vec![ChatMessage::user("go"), ChatMessage::assistant("ok")],
        )
        .await;

    assert!(chat.take_next_queued().is_none(), "none overtakes it");
    launcher.answer(&mut chat, 0, SteerOutcome::Turn);
    assert_eq!(
        chat.take_next_queued().map(|message| message.input),
        Some("first".into()),
        "a turn that ended took it unread"
    );
}

#[tokio::test]
async fn a_message_a_running_task_took_leaves_with_a_notice() {
    let (launcher, mut chat) = running();
    assert!(steer(&mut chat, "use a map in src/lib.rs"));

    launcher.answer(&mut chat, 0, SteerOutcome::Task(Some("task-7".into())));

    assert!(chat.queued_messages().is_empty());
    assert!(
        notices(&chat)
            .iter()
            .any(|notice| notice.contains("task-7"))
    );
    assert_eq!(prompts(&chat), ["go"], "it never joins the turn");
}

#[tokio::test]
async fn a_failed_turn_returns_what_it_never_read_to_the_composer() {
    let (launcher, mut chat) = running();
    assert!(steer(&mut chat, "joined"));
    launcher
        .emit(&mut chat, joined(&launcher, 0, "joined", "client-1"))
        .await;
    assert!(steer(&mut chat, "taken"));
    launcher.answer(&mut chat, 1, SteerOutcome::Turn);
    assert!(steer(&mut chat, "on its way"));
    chat.input = "draft".into();

    // WHY dropped: a turn that fails sends no transcript here.
    drop(launcher.result.lock().unwrap().take());
    launcher
        .emit(
            &mut chat,
            ChatEvent::Error(ChatFailure::invalid("provider refused")),
        )
        .await;

    assert!(!chat.agent_busy);
    assert_eq!(chat.input, "taken\n\non its way\n\ndraft");
    assert!(chat.queued_messages().is_empty());
    launcher.answer(&mut chat, 2, SteerOutcome::Turn);
    assert!(
        chat.queued_messages().is_empty(),
        "a late answer changes nothing"
    );
    assert_eq!(
        prompts(&chat),
        ["go", "joined"],
        "the joined one stays shown"
    );
    assert_eq!(
        chat.pending_retry_turn().unwrap(),
        [ChatMessage::user("go"), ChatMessage::user("joined")],
        "its retry sends it again"
    );
}

#[tokio::test]
async fn up_takes_back_only_a_message_still_waiting() {
    let (launcher, mut chat) = running();
    assert!(steer(&mut chat, "sent"));

    assert!(!chat.pull_last_queued(), "one sent into the turn stays");
    chat.input = "waiting".into();
    chat.queue_input();
    launcher.answer(&mut chat, 0, SteerOutcome::Turn);

    assert!(chat.pull_last_queued());
    assert_eq!(chat.input, "waiting");
    assert_eq!(states(&chat), [("sent".into(), true)]);
}

#[tokio::test]
async fn another_clients_message_joins_with_its_sender_named() {
    let (launcher, mut chat) = running();

    launcher
        .emit(
            &mut chat,
            ChatEvent::MessageJoined {
                id: "theirs".into(),
                messages: vec![ChatMessage::user("from the laptop")],
                by: "client-2".into(),
            },
        )
        .await;

    assert_eq!(prompts(&chat), ["go", "from the laptop"]);
    assert!(
        notices(&chat)
            .iter()
            .any(|notice| notice == "Message from `client-2`")
    );
    assert!(!chat.input_history.contains(&"from the laptop".to_string()));
}

#[tokio::test]
async fn a_tab_whose_turns_cannot_take_a_message_keeps_it_waiting() {
    let mut chat = crate::model::chat::tests::test_chat();
    chat.agent_busy = true;
    chat.input = "later".into();
    chat.queue_input();

    assert!(!chat.steer_newest_queued(vec![ChatMessage::user("later")]));
    assert_eq!(states(&chat), [("later".into(), false)]);
}
