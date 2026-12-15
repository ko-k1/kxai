//! A message sent into a running daemon turn (`session.steer`) joins it at
//! its next model call, is told to the clients that ask, and waits in the
//! stored replay until the turn ends.

use std::sync::OnceLock;
use std::time::Duration;

use koteli_core::chat::SteeredMessage;

use super::super::super::session_store::{SessionStore, TurnStart};
use super::*;

/// While its first call runs, sends "add a title too" into the turn through
/// its session; asks for one write, then answers. Keeps the request that
/// answered and, before answering, the replay the record held.
#[derive(Default)]
struct SteeredWhileWriting {
    calls: AtomicUsize,
    session: OnceLock<Arc<ChatSession>>,
    record: OnceLock<(SessionStore, String)>,
    answered: std::sync::Mutex<Vec<ChatMessage>>,
    replay: std::sync::Mutex<Vec<koteli_protocol::ChatMessage>>,
}

#[async_trait]
impl ChatBackend for SteeredWhileWriting {
    async fn chat(
        &self,
        messages: &[ChatMessage],
        _system_prompt: Option<&str>,
        _tools: &[ToolDef],
    ) -> Result<ChatResponse, ChatFailure> {
        let first = self.calls.fetch_add(1, Ordering::SeqCst) == 0;
        if first {
            self.session
                .get()
                .expect("the session")
                .steer(SteeredMessage {
                    id: "steer-1".into(),
                    messages: vec![ChatMessage::user("add a title too")],
                    by: "client-2".into(),
                })
                .expect("the running turn takes it");
        } else {
            *self.answered.lock().unwrap() = messages.to_vec();
            *self.replay.lock().unwrap() = self.stored_replay(2).await;
        }
        Ok(ChatResponse {
            content: if first {
                String::new()
            } else {
                "wrote it, titled".into()
            },
            tool_calls: if first {
                vec![ToolCall {
                    id: "call-1".into(),
                    name: "write_file".into(),
                    args: serde_json::json!({"path": "notes.txt", "content": "notes"}),
                }]
            } else {
                Vec::new()
            },
            reasoning: String::new(),
            reasoning_signature: None,
            provider_state: None,
            token_usage: 0,
            telemetry: None,
        })
    }
}

impl SteeredWhileWriting {
    /// The stored replay once it holds `len` messages, or as it is after
    /// five seconds. WHY waited for: the relay writes it as it passes the
    /// event on, beside the turn.
    async fn stored_replay(&self, len: usize) -> Vec<koteli_protocol::ChatMessage> {
        let (store, id) = self.record.get().expect("the record");
        let read = || {
            store
                .load(id)
                .unwrap()
                .0
                .failed_turn
                .map(|turn| turn.prepared)
                .unwrap_or_default()
        };
        for _ in 0..250 {
            let prepared = read();
            if prepared.len() >= len {
                return prepared;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        read()
    }
}

/// Every agent event published to a finished session, as an attachment
/// that asks for `accepted` sees them.
async fn seen_by(session: &Arc<ChatSession>, accepted: &[&str]) -> Vec<ChatAgentEvent> {
    let accepted: Vec<String> = accepted.iter().map(|name| (*name).to_owned()).collect();
    let (tx, mut rx) = mpsc::channel(256);
    let attach = {
        let session = session.clone();
        tokio::spawn(async move { session.attach_accepting(0, tx, &accepted).await })
    };
    let mut events = Vec::new();
    while let Some(delta) = rx.recv().await {
        if let Some(event) = delta.event {
            events.push(*event);
        }
    }
    let _ = attach.await;
    events
}

#[tokio::test]
async fn a_message_sent_into_a_running_turn_joins_its_next_model_call() {
    let root = tempfile::tempdir().unwrap();
    let state = tempfile::tempdir().unwrap();
    let store = SessionStore::new(state.path().join("conversations"));
    let id = store.create(None, None).unwrap().session_id;
    store
        .begin_turn(TurnStart {
            conversation_id: id.clone(),
            import: None,
            expected_revision: None,
            pending: koteli_protocol::ChatFailedTurn {
                prepared: vec![koteli_protocol::ChatMessage::user("write notes")],
                turn_start: 0,
                checkpoint_len: 0,
                retry_allowed: true,
            },
            profile: None,
            model_profile: None,
            model: None,
            reasoning_effort: None,
            unattended: None,
            turn_id: None,
        })
        .unwrap();
    let backend = Arc::new(SteeredWhileWriting::default());
    let session = session();
    backend.session.set(session.clone()).ok().unwrap();
    backend
        .record
        .set((store.clone(), id.clone()))
        .ok()
        .unwrap();
    let prepared = turn_with(&root, backend.clone(), true).with_recorder(Some(TurnRecorder {
        store: store.clone(),
        session_id: id.clone(),
    }));
    session.store_inbox(prepared.inbox_handle());
    let pending: PendingConfirmations = Arc::new(Mutex::new(HashMap::new()));

    tokio::time::timeout(
        Duration::from_secs(20),
        run_turn(prepared, session.clone(), pending, CONFIRMATION_TIMEOUT),
    )
    .await
    .expect("the turn ends");

    let answered = backend.answered.lock().unwrap().clone();
    let tail: Vec<_> = answered
        .iter()
        .rev()
        .take(2)
        .map(|message| (message.role, message.content.as_str()))
        .collect();
    assert_eq!(
        tail,
        [
            (koteli_core::model::MessageRole::User, "add a title too"),
            (koteli_core::model::MessageRole::Tool, tail[1].1),
        ],
        "it follows the write's result"
    );
    assert_eq!(
        *backend.replay.lock().unwrap(),
        vec![
            koteli_protocol::ChatMessage::user("write notes"),
            koteli_protocol::ChatMessage::user("add a title too"),
        ],
        "a daemon stopped now would replay it"
    );

    let events = seen_by(&session, &[koteli_protocol::EVENT_MESSAGE_JOINED]).await;
    let steps = names(&events);
    let joined = steps.iter().position(|step| step == "message_joined");
    let wrote = steps.iter().position(|step| step == "tool_success");
    assert!(
        joined.is_some() && joined > wrote,
        "told after the write's result: {steps:?}"
    );
    let Some(ChatAgentEvent::MessageJoined {
        id: steer_id,
        messages,
        by_client,
    }) = events
        .iter()
        .find(|event| matches!(event, ChatAgentEvent::MessageJoined { .. }))
    else {
        unreachable!()
    };
    assert_eq!(
        (steer_id.as_str(), by_client.as_str()),
        ("steer-1", "client-2")
    );
    assert_eq!(messages[0].content, "add a title too");
    assert!(
        !names(&published(&session).await).contains(&"message_joined".to_string()),
        "an attachment that does not ask is not told"
    );

    let (record, _) = store.load(&id).unwrap();
    assert!(
        record
            .messages
            .iter()
            .any(|message| message.content == "add a title too"),
        "kept in the conversation"
    );
    assert!(
        session
            .steer(SteeredMessage {
                id: "late".into(),
                messages: vec![ChatMessage::user("too late")],
                by: "client-2".into(),
            })
            .is_err(),
        "an ended turn takes none"
    );
}
