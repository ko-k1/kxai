//! Messages sent into a running turn: each joins it before the next model
//! call, or after its answer, and a turn rolled back takes them with it.

use std::collections::VecDeque;

use serde_json::json;

use super::*;

/// One scripted model call: what it answers, and whether a message is sent
/// into the turn while it runs.
struct Step {
    answer: Result<ChatResponse, ChatFailure>,
    steer: Option<&'static str>,
}

/// Answers from its script in order and keeps every request it got.
#[derive(Default)]
struct Scripted {
    script: std::sync::Mutex<VecDeque<Step>>,
    seen: std::sync::Mutex<Vec<Vec<ChatMessage>>>,
    inbox: std::sync::Mutex<Option<TurnInbox>>,
}

#[async_trait]
impl ChatBackend for Scripted {
    async fn chat(
        &self,
        messages: &[ChatMessage],
        _system_prompt: Option<&str>,
        _tools: &[ToolDef],
    ) -> Result<ChatResponse, ChatFailure> {
        self.seen.lock().unwrap().push(messages.to_vec());
        let step = self
            .script
            .lock()
            .unwrap()
            .pop_front()
            .expect("a scripted answer");
        if let Some(text) = step.steer {
            let inbox = self.inbox.lock().unwrap().clone().expect("the inbox");
            inbox.push(steered(text)).expect("a running turn takes it");
        }
        step.answer
    }
}

fn steered(text: &str) -> SteeredMessage {
    SteeredMessage {
        id: format!("id-{text}"),
        messages: vec![ChatMessage::user(text)],
        by: "client-2".into(),
    }
}

fn answer(text: &str) -> Result<ChatResponse, ChatFailure> {
    Ok(ChatResponse {
        content: text.into(),
        reasoning: String::new(),
        reasoning_signature: None,
        provider_state: None,
        tool_calls: Vec::new(),
        token_usage: 1,
        telemetry: None,
    })
}

fn probe_call() -> Result<ChatResponse, ChatFailure> {
    Ok(ChatResponse {
        tool_calls: vec![ToolCall {
            id: "call-1".into(),
            name: "probe".into(),
            args: json!({}),
        }],
        ..answer("")?
    })
}

struct Probe;

#[async_trait]
impl crate::tool::Tool for Probe {
    fn def(&self) -> ToolDef {
        ToolDef {
            name: "probe".into(),
            description: "probe".into(),
            input_schema: json!({"type": "object", "properties": {}}),
            is_destructive: false,
        }
    }

    async fn call(&self, _args: serde_json::Value) -> ToolResult {
        ToolResult::Text("probed".into())
    }
}

/// Run one turn on `script`; the agent, its result, the requests the model
/// got, and the turn's events.
async fn run(
    script: Vec<Step>,
) -> (
    ConversationalAgent,
    Result<(), ChatFailure>,
    Vec<Vec<ChatMessage>>,
    Vec<ChatEvent>,
) {
    let backend = Arc::new(Scripted::default());
    backend.script.lock().unwrap().extend(script);
    let mut agent = ConversationalAgent::new(
        backend.clone(),
        vec![Arc::new(Probe)],
        ChatConfig::default(),
    )
    .with_provider_cooldowns(Vec::new());
    *backend.inbox.lock().unwrap() = Some(agent.inbox_handle());
    let (tx, mut rx) = mpsc::channel(CHAT_EVENT_CHANNEL_CAPACITY);
    let result = agent.process_turn("go".into(), tx).await;
    let mut events = Vec::new();
    while let Ok(event) = rx.try_recv() {
        events.push(event);
    }
    let seen = backend.seen.lock().unwrap().clone();
    (agent, result, seen, events)
}

fn texts(messages: &[ChatMessage]) -> Vec<(String, String)> {
    messages
        .iter()
        .map(|message| (format!("{:?}", message.role), message.content.clone()))
        .collect()
}

fn joined_ids(events: &[ChatEvent]) -> Vec<String> {
    events
        .iter()
        .filter_map(|event| match event {
            ChatEvent::MessageJoined { id, by, .. } => {
                assert_eq!(by, "client-2", "it names its sender");
                Some(id.clone())
            }
            _ => None,
        })
        .collect()
}

#[tokio::test]
async fn a_message_sent_during_a_tool_round_reaches_the_next_call_after_its_results() {
    let (_, result, seen, events) = run(vec![
        Step {
            answer: probe_call(),
            steer: Some("use the other file"),
        },
        Step {
            answer: answer("done with the other file"),
            steer: None,
        },
    ])
    .await;
    result.unwrap();
    assert_eq!(seen.len(), 2);
    let second = texts(&seen[1]);
    assert_eq!(
        second.last().unwrap(),
        &("User".to_string(), "use the other file".to_string())
    );
    assert_eq!(
        second[second.len() - 2].0,
        "Tool",
        "it follows the tool's result"
    );
    assert_eq!(joined_ids(&events), ["id-use the other file"]);
}

#[tokio::test]
async fn a_message_sent_while_the_model_answers_is_answered_in_the_same_turn() {
    let (agent, result, seen, events) = run(vec![
        Step {
            answer: answer("first answer"),
            steer: Some("and the tests?"),
        },
        Step {
            answer: answer("the tests pass"),
            steer: None,
        },
    ])
    .await;
    result.unwrap();
    assert_eq!(seen.len(), 2, "the turn went on to answer it");
    let messages = texts(&agent.conversation.messages);
    let tail: Vec<_> = messages.iter().map(|(_, text)| text.as_str()).collect();
    assert_eq!(
        tail,
        ["go", "first answer", "and the tests?", "the tests pass"]
    );
    assert!(
        events
            .iter()
            .filter(|event| matches!(event, ChatEvent::Done))
            .count()
            == 1,
        "one turn"
    );
    assert_eq!(joined_ids(&events), ["id-and the tests?"]);
}

#[tokio::test]
async fn a_turn_with_nothing_sent_ends_after_its_answer() {
    let (_, result, seen, events) = run(vec![Step {
        answer: answer("only answer"),
        steer: None,
    }])
    .await;
    result.unwrap();
    assert_eq!(seen.len(), 1);
    assert!(joined_ids(&events).is_empty());
}

#[tokio::test]
async fn no_turn_takes_a_message_before_it_starts_or_after_it_ends() {
    let (agent, result, _, _) = run(vec![Step {
        answer: answer("only answer"),
        steer: None,
    }])
    .await;
    result.unwrap();
    let inbox = agent.inbox_handle();
    let refused = inbox.push(steered("too late")).unwrap_err();
    assert_eq!(refused.id, "id-too late", "given back whole");

    let fresh = ConversationalAgent::new(
        Arc::new(Scripted::default()),
        Vec::new(),
        ChatConfig::default(),
    );
    assert!(fresh.inbox_handle().push(steered("too early")).is_err());
}

#[tokio::test]
async fn a_turn_rolled_back_before_any_tool_call_replays_its_joined_messages() {
    let (agent, result, _, _) = run(vec![
        Step {
            answer: answer("first answer"),
            steer: Some("and the tests?"),
        },
        Step {
            answer: Err(ChatFailure::invalid("boom")),
            steer: None,
        },
    ])
    .await;
    assert!(result.is_err());
    assert!(agent.conversation.messages.is_empty(), "rolled back");
    let failed = agent.failed_turn().expect("a retry");
    assert_eq!(
        texts(&failed.prepared),
        [
            ("User".to_string(), "go".to_string()),
            ("User".to_string(), "and the tests?".to_string()),
        ],
        "the retry replays the request and what joined it"
    );
    assert!(
        agent
            .inbox_handle()
            .push(steered("after the failure"))
            .is_err(),
        "a failed turn takes no more"
    );
}

#[tokio::test]
async fn a_turn_that_kept_its_work_keeps_the_messages_that_joined_it() {
    let (agent, result, _, _) = run(vec![
        Step {
            answer: probe_call(),
            steer: Some("use the other file"),
        },
        Step {
            answer: Err(ChatFailure::invalid("boom")),
            steer: None,
        },
    ])
    .await;
    assert!(result.is_err());
    let kept = texts(&agent.conversation.messages);
    assert_eq!(
        kept.last().unwrap(),
        &("User".to_string(), "use the other file".to_string()),
        "kept with the completed tool round"
    );
}

/// I-100 S4: a message sent while a model repeats one refused call joins
/// the next call, which may still run tools: after three refusals the
/// turn would end on a call asking for text, but a human's message is new
/// input, perhaps the correction, so the turn goes on to act on it.
#[tokio::test]
async fn a_message_sent_while_a_model_repeats_itself_is_acted_on() {
    let mut script: Vec<Step> = (0..4)
        .map(|_| Step {
            answer: probe_call(),
            steer: None,
        })
        .collect();
    script.push(Step {
        answer: probe_call(),
        steer: Some("use the other file"),
    });
    script.push(Step {
        answer: answer("done with the other file"),
        steer: None,
    });

    let (agent, result, seen, events) = run(script).await;

    result.unwrap();
    assert_eq!(seen.len(), 6);
    assert_eq!(
        texts(&seen[5]).last().unwrap(),
        &("User".to_string(), "use the other file".to_string()),
        "the call it joins is not the last call, told to answer"
    );
    assert_eq!(joined_ids(&events), ["id-use the other file"]);
    assert_eq!(
        texts(&agent.conversation.messages).last().unwrap(),
        &(
            "Assistant".to_string(),
            "done with the other file".to_string()
        ),
        "no stop line"
    );
}
