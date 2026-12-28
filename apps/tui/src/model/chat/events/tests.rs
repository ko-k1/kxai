use super::*;

/// F15: a call's running time leaves out the time its approval prompt
/// waited on the user, and the composer and heading say it waits.
#[test]
fn an_approval_wait_is_left_out_of_the_calls_running_time() {
    use std::time::{Duration, Instant};
    let mut chat = ChatModel::new(Arc::new(NoopBackend), Vec::new(), ChatConfig::default());
    let mut action = ToolActionState::running("call-1".into());
    if let ToolActionState::Running { started_at, .. } = &mut action {
        *started_at = Instant::now() - Duration::from_secs(10);
    }
    chat.entries.push(ChatEntry {
        kind: ChatEntryKind::ToolCall,
        text: r#"[run_coding_task] {"description":"add sub"}"#.into(),
        action: Some(action),
    });
    let (response_tx, _rx) = tokio::sync::oneshot::channel();
    chat.set_waiting("call-1", true);
    chat.pending_confirmation = Some(PendingConfirmation {
        id: "call-1".into(),
        details: String::new(),
        name: "run_coding_task".into(),
        response_tx,
        selection: 0,
        ask_text: String::new(),
        ask_mode: false,
    });
    // Six seconds of the ten went to the prompt.
    let Some(ToolActionState::Running { waiting_since, .. }) = &mut chat.entries[0].action else {
        panic!("expected a running call");
    };
    *waiting_since = Some(Instant::now() - Duration::from_secs(6));

    let prompt = chat.take_confirmation().unwrap();

    assert_eq!(prompt.id, "call-1");
    let Some(ToolActionState::Running {
        started_at,
        waited,
        waiting_since,
        ..
    }) = &chat.entries[0].action
    else {
        panic!("expected a running call");
    };
    assert_eq!(*waiting_since, None);
    let ran = super::super::entry::running_elapsed(*started_at, *waited, None);
    assert!(
        (Duration::from_millis(3_900)..Duration::from_millis(4_500)).contains(&ran),
        "ran {ran:?}, waited {waited:?}"
    );
}
use async_trait::async_trait;
use koteli_core::chat::ChatBackend;
use koteli_core::chat::ChatResponse;
use koteli_core::chat::ChatRetryStatus;
use koteli_core::chat::LlmRequestContext;
use koteli_core::tool::ToolDef;
use koteli_shared::error::ProviderErrorKind;

/// Render a footer together with its anchor, as a closed turn does.
fn push_footer(chat: &mut ChatModel, after_message_count: usize, text: &str) {
    chat.entries.push(ChatEntry {
        kind: ChatEntryKind::ResponseFooter,
        text: text.into(),
        action: None,
    });
    chat.turn_footers.push(TurnFooterAnchor {
        after_message_count,
        text: text.into(),
        log: Vec::new(),
        tool_durations_ms: Default::default(),
    });
}

/// A worker's question opens in its answer box; a tool's prompt opens
/// on its buttons.
#[test]
fn a_workers_question_opens_ready_for_a_text_answer() {
    let mut chat = ChatModel::new(Arc::new(NoopBackend), Vec::new(), ChatConfig::default());
    let (tx, rx) = mpsc::channel(CHAT_EVENT_CHANNEL_CAPACITY);
    chat.event_rx = rx;
    for (name, question) in [("ask_human", true), ("write_file", false)] {
        let (response, _answer) = tokio::sync::oneshot::channel();
        tx.try_send(ChatEvent::ConfirmRequest {
            id: format!("{name}-1"),
            name: name.into(),
            details: "Which marker?".into(),
            response,
        })
        .unwrap();
        chat.poll_events();

        let prompt = chat.pending_confirmation.take().unwrap();
        assert_eq!(prompt.is_question(), question, "{name}");
        assert_eq!(prompt.ask_mode, question, "{name}");
    }
}

#[test]
fn a_later_step_closes_a_confirmation_answered_elsewhere() {
    let mut chat = ChatModel::new(Arc::new(NoopBackend), Vec::new(), ChatConfig::default());
    let (tx, rx) = mpsc::channel(CHAT_EVENT_CHANNEL_CAPACITY);
    chat.event_rx = rx;
    let (response, _answer) = tokio::sync::oneshot::channel();
    tx.try_send(ChatEvent::ConfirmRequest {
        id: "c1".into(),
        name: "write_file".into(),
        details: "notes.txt".into(),
        response,
    })
    .unwrap();
    chat.poll_events();
    assert!(chat.pending_confirmation.is_some());

    // Another client answered (or the daemon expired it): the turn moved on.
    tx.try_send(ChatEvent::ToolError {
        id: "c1".into(),
        name: "write_file".into(),
        error: "denied".into(),
    })
    .unwrap();
    chat.poll_events();

    assert!(chat.pending_confirmation.is_none());
}

#[test]
fn details_before_a_tool_call_expands_the_new_call_through_settlement() {
    let mut chat = ChatModel::new(Arc::new(NoopBackend), Vec::new(), ChatConfig::default());
    let (tx, rx) = mpsc::channel(CHAT_EVENT_CHANNEL_CAPACITY);
    chat.event_rx = rx;

    // Nothing exists yet: the first `/details` must still become the
    // preference the next call starts with.
    assert!(chat.toggle_all_details());

    tx.try_send(ChatEvent::ToolCallMade {
        id: "call-1".into(),
        name: "bash".into(),
        args: serde_json::json!({"command": "make"}),
    })
    .unwrap();
    tx.try_send(ChatEvent::ToolOutput {
        id: "call-1".into(),
        text: "one\ntwo\nthree\nfour\nfive\n".into(),
        total_lines: 5,
    })
    .unwrap();
    chat.poll_events();
    assert!(
        matches!(
            chat.entries[0].action,
            Some(ToolActionState::Running { expanded: true, .. })
        ),
        "a running call started after /details must show its whole tail"
    );

    tx.try_send(ChatEvent::ToolSuccess {
        id: "call-1".into(),
        output: "exit code: 0\n\nstdout:\none\ntwo\nthree\nfour\nfive\n".into(),
    })
    .unwrap();
    chat.poll_events();
    assert!(
        matches!(
            chat.entries[0].action,
            Some(ToolActionState::Finished { expanded: true, .. })
        ),
        "the call must stay expanded when it settles"
    );
}

#[test]
fn details_before_a_completed_thought_keeps_it_expanded() {
    let mut chat = ChatModel::new(Arc::new(NoopBackend), Vec::new(), ChatConfig::default());
    let (tx, rx) = mpsc::channel(CHAT_EVENT_CHANNEL_CAPACITY);
    chat.event_rx = rx;

    assert!(chat.toggle_all_details());
    tx.try_send(ChatEvent::ThoughtCompleted {
        text: "checking the parser".into(),
        duration: Duration::from_secs(1),
    })
    .unwrap();
    chat.poll_events();

    assert!(
        matches!(
            chat.entries[0].kind,
            ChatEntryKind::Thought {
                duration: Some(_),
                expanded: true
            }
        ),
        "a completed thought started after /details must stay expanded"
    );
}

#[test]
fn details_off_before_a_tool_call_keeps_the_new_call_folded() {
    let mut chat = ChatModel::new(Arc::new(NoopBackend), Vec::new(), ChatConfig::default());
    let (tx, rx) = mpsc::channel(CHAT_EVENT_CHANNEL_CAPACITY);
    chat.event_rx = rx;

    assert!(chat.toggle_all_details());
    assert!(chat.toggle_all_details());
    tx.try_send(ChatEvent::ToolCallMade {
        id: "call-1".into(),
        name: "bash".into(),
        args: serde_json::json!({"command": "make"}),
    })
    .unwrap();
    chat.poll_events();

    assert!(
        matches!(
            chat.entries[0].action,
            Some(ToolActionState::Running {
                expanded: false,
                ..
            })
        ),
        "turning /details off must fold later calls again"
    );
}

#[test]
fn details_between_a_call_start_and_its_first_output_expands_it() {
    let mut chat = ChatModel::new(Arc::new(NoopBackend), Vec::new(), ChatConfig::default());
    let (tx, rx) = mpsc::channel(CHAT_EVENT_CHANNEL_CAPACITY);
    chat.event_rx = rx;

    tx.try_send(ChatEvent::ToolCallMade {
        id: "call-1".into(),
        name: "bash".into(),
        args: serde_json::json!({"command": "make"}),
    })
    .unwrap();
    chat.poll_events();
    assert!(
        matches!(
            chat.entries[0].action,
            Some(ToolActionState::Running {
                expanded: false,
                ..
            })
        ),
        "a call starts folded by default"
    );

    assert!(chat.toggle_all_details());
    assert!(
        matches!(
            chat.entries[0].action,
            Some(ToolActionState::Running { expanded: true, .. })
        ),
        "an outputless running call must follow /details"
    );

    tx.try_send(ChatEvent::ToolOutput {
        id: "call-1".into(),
        text: "one\ntwo\n".into(),
        total_lines: 2,
    })
    .unwrap();
    chat.poll_events();
    assert!(
        matches!(
            chat.entries[0].action,
            Some(ToolActionState::Running { expanded: true, .. })
        ),
        "the first output must arrive expanded"
    );

    tx.try_send(ChatEvent::ToolSuccess {
        id: "call-1".into(),
        output: "exit code: 0\n\nstdout:\none\ntwo\n".into(),
    })
    .unwrap();
    chat.poll_events();
    assert!(
        matches!(
            chat.entries[0].action,
            Some(ToolActionState::Finished { expanded: true, .. })
        ),
        "the call must stay expanded when it settles"
    );
}

#[test]
fn details_off_between_a_call_start_and_its_first_output_folds_it() {
    let mut chat = ChatModel::new(Arc::new(NoopBackend), Vec::new(), ChatConfig::default());
    let (tx, rx) = mpsc::channel(CHAT_EVENT_CHANNEL_CAPACITY);
    chat.event_rx = rx;

    assert!(chat.toggle_all_details());
    tx.try_send(ChatEvent::ToolCallMade {
        id: "call-1".into(),
        name: "bash".into(),
        args: serde_json::json!({"command": "make"}),
    })
    .unwrap();
    chat.poll_events();
    assert!(
        matches!(
            chat.entries[0].action,
            Some(ToolActionState::Running { expanded: true, .. })
        ),
        "the call follows the enabled preference"
    );

    assert!(chat.toggle_all_details());
    assert!(
        matches!(
            chat.entries[0].action,
            Some(ToolActionState::Running {
                expanded: false,
                ..
            })
        ),
        "turning /details off must fold an outputless running call"
    );

    tx.try_send(ChatEvent::ToolOutput {
        id: "call-1".into(),
        text: "one\ntwo\n".into(),
        total_lines: 2,
    })
    .unwrap();
    chat.poll_events();
    assert!(
        matches!(
            chat.entries[0].action,
            Some(ToolActionState::Running {
                expanded: false,
                ..
            })
        ),
        "the first output must arrive folded"
    );

    tx.try_send(ChatEvent::ToolSuccess {
        id: "call-1".into(),
        output: "exit code: 0\n\nstdout:\none\ntwo\n".into(),
    })
    .unwrap();
    chat.poll_events();
    assert!(
        matches!(
            chat.entries[0].action,
            Some(ToolActionState::Finished {
                expanded: false,
                ..
            })
        ),
        "the call must stay folded when it settles"
    );
}

#[test]
fn completing_a_streamed_thought_keeps_a_manual_collapse() {
    let mut chat = ChatModel::new(Arc::new(NoopBackend), Vec::new(), ChatConfig::default());
    let (tx, rx) = mpsc::channel(CHAT_EVENT_CHANNEL_CAPACITY);
    chat.event_rx = rx;

    assert!(chat.toggle_all_details());
    tx.try_send(ChatEvent::ThoughtDelta("checking".into()))
        .unwrap();
    chat.poll_events();
    assert!(chat.toggle_details(0));

    tx.try_send(ChatEvent::ThoughtCompleted {
        text: "checking".into(),
        duration: Duration::from_secs(1),
    })
    .unwrap();
    chat.poll_events();

    assert!(
        matches!(
            chat.entries[0].kind,
            ChatEntryKind::Thought {
                duration: Some(_),
                expanded: false
            }
        ),
        "a manually collapsed stream must stay collapsed"
    );
}

#[test]
fn completing_a_streamed_thought_collapses_it_when_details_are_off() {
    let mut chat = ChatModel::new(Arc::new(NoopBackend), Vec::new(), ChatConfig::default());
    let (tx, rx) = mpsc::channel(CHAT_EVENT_CHANNEL_CAPACITY);
    chat.event_rx = rx;

    tx.try_send(ChatEvent::ThoughtDelta("checking".into()))
        .unwrap();
    chat.poll_events();
    assert!(matches!(
        chat.entries[0].kind,
        ChatEntryKind::Thought {
            duration: None,
            expanded: true
        }
    ));

    tx.try_send(ChatEvent::ThoughtCompleted {
        text: "checking".into(),
        duration: Duration::from_secs(1),
    })
    .unwrap();
    chat.poll_events();

    assert!(
        matches!(
            chat.entries[0].kind,
            ChatEntryKind::Thought {
                duration: Some(_),
                expanded: false
            }
        ),
        "a finished thought collapses when /details is off"
    );
}

#[tokio::test]
async fn a_launched_turn_always_has_a_conversation_to_cancel_by() {
    let mut unbound = ChatModel::new(Arc::new(NoopBackend), Vec::new(), ChatConfig::default());
    assert!(unbound.conversation_id().is_none());
    unbound.send("hello".into());
    unbound.poll_events();

    let mut bound = ChatModel::new(Arc::new(NoopBackend), Vec::new(), ChatConfig::default());
    let session_id = uuid::Uuid::now_v7();
    bound.bind_conversation(Some(session_id));
    bound.send("hello".into());
    bound.poll_events();

    assert!(
        unbound.conversation_id().is_some(),
        "an interrupt needs an id to cancel the daemon turn by"
    );
    assert_eq!(
        bound.conversation_id(),
        Some(session_id.to_string().as_str()),
        "a bound session keeps its own id"
    );
}

struct NoopBackend;

#[async_trait]
impl ChatBackend for NoopBackend {
    async fn chat(
        &self,
        _messages: &[ChatMessage],
        _system_prompt: Option<&str>,
        _tools: &[ToolDef],
    ) -> Result<ChatResponse, koteli_core::chat::ChatFailure> {
        Ok(ChatResponse {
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

struct ContextBackend {
    conversation_id: Arc<std::sync::Mutex<Option<String>>>,
}

#[async_trait]
impl ChatBackend for ContextBackend {
    async fn chat(
        &self,
        _messages: &[ChatMessage],
        _system_prompt: Option<&str>,
        _tools: &[ToolDef],
    ) -> Result<ChatResponse, koteli_core::chat::ChatFailure> {
        Ok(ChatResponse {
            content: "ok".into(),
            reasoning: String::new(),
            reasoning_signature: None,
            provider_state: None,
            tool_calls: Vec::new(),
            token_usage: 1,
            telemetry: None,
        })
    }

    async fn chat_with_context(
        &self,
        messages: &[ChatMessage],
        system_prompt: Option<&str>,
        tools: &[ToolDef],
        request_context: &LlmRequestContext,
    ) -> Result<ChatResponse, koteli_core::chat::ChatFailure> {
        *self.conversation_id.lock().unwrap() = request_context.conversation_id.clone();
        self.chat(messages, system_prompt, tools).await
    }
}

#[tokio::test]
async fn bound_persisted_session_reaches_daemon_request_context() {
    let seen = Arc::new(std::sync::Mutex::new(None));
    let mut chat = ChatModel::new(
        Arc::new(ContextBackend {
            conversation_id: seen.clone(),
        }),
        Vec::new(),
        ChatConfig::default(),
    );
    let session_id = uuid::Uuid::now_v7();
    chat.bind_conversation(Some(session_id));
    chat.send("question".into());
    chat.poll_events();

    for _ in 0..20 {
        tokio::task::yield_now().await;
        chat.poll_events();
        if !chat.agent_busy {
            break;
        }
    }

    let expected = session_id.to_string();
    assert_eq!(seen.lock().unwrap().as_deref(), Some(expected.as_str()));
}

#[tokio::test]
async fn remote_observation_updates_loaded_chat_without_rewriting_session() {
    let mut chat = ChatModel::new(Arc::new(NoopBackend), Vec::new(), ChatConfig::default());
    chat.messages.push(ChatMessage::user("question"));
    chat.mark_session_messages_synced();
    let (event_tx, event_rx) = mpsc::channel(CHAT_EVENT_CHANNEL_CAPACITY);
    let (result_tx, result_rx) = tokio::sync::oneshot::channel();
    let task = tokio::spawn(async {});
    chat.observe_remote_turn(
        vec![ChatMessage::user("question")],
        event_rx,
        result_rx,
        task,
    );

    event_tx
        .send(ChatEvent::Token("live answer".into()))
        .await
        .unwrap();
    let _ = result_tx.send(AgentTurnResult {
        session_id: None,
        messages: vec![
            ChatMessage::user("question"),
            ChatMessage::assistant("live answer"),
        ],
        failed_turn: None,
    });
    event_tx.send(ChatEvent::Done).await.unwrap();
    chat.poll_events();

    assert!(!chat.agent_busy);
    assert_eq!(chat.messages.len(), 2);
    assert_eq!(chat.messages[1].content, "live answer");
    assert!(chat.entries.iter().any(|entry| entry.text == "live answer"));
    assert!(chat.pending_session_messages().is_empty());
}

#[test]
fn short_elapsed_omits_empty_leading_units() {
    assert_eq!(
        ChatModel::format_elapsed_short(Duration::from_secs(4 * 60 + 5)),
        "04:05"
    );
    assert_eq!(
        ChatModel::format_elapsed_short(Duration::from_secs(3 * 3_600 + 4 * 60 + 5)),
        "3:04:05"
    );
    assert_eq!(
        ChatModel::format_elapsed_short(Duration::from_secs(2 * 86_400 + 3 * 3_600 + 4 * 60 + 5)),
        "2:03:04:05"
    );
}

#[test]
fn streaming_entries_follow_only_when_view_is_at_bottom() {
    let mut chat = ChatModel::new(Arc::new(NoopBackend), Vec::new(), ChatConfig::default());
    let (tx, rx) = mpsc::channel(CHAT_EVENT_CHANNEL_CAPACITY);
    chat.event_rx = rx;
    chat.agent_busy = true;
    chat.max_scroll = 12;
    chat.scroll = 4;
    chat.auto_scroll = false;
    assert!(!chat.poll_events());

    tx.try_send(ChatEvent::Token("first streamed row".into()))
        .unwrap();
    assert!(chat.poll_events());

    assert_eq!(chat.scroll, 4);
    assert!(!chat.auto_scroll);

    chat.scroll = chat.max_scroll;
    tx.try_send(ChatEvent::ThoughtDelta("next streamed row".into()))
        .unwrap();
    chat.poll_events();

    assert!(chat.auto_scroll);
}

#[test]
fn completed_thought_events_create_collapsed_rows_and_skip_empty_text() {
    let mut chat = ChatModel::new(Arc::new(NoopBackend), Vec::new(), ChatConfig::default());
    let (tx, rx) = mpsc::channel(CHAT_EVENT_CHANNEL_CAPACITY);
    chat.event_rx = rx;

    tx.try_send(ChatEvent::ThoughtCompleted {
        text: "   ".into(),
        duration: Duration::from_secs(1),
    })
    .unwrap();
    tx.try_send(ChatEvent::ThoughtDelta("**Checking** ".into()))
        .unwrap();
    chat.poll_events();
    chat.auto_scroll = false;
    assert!(chat.toggle_details(0));
    tx.try_send(ChatEvent::ThoughtDelta("the code".into()))
        .unwrap();
    chat.poll_events();
    assert!(!chat.auto_scroll);

    tx.try_send(ChatEvent::ThoughtCompleted {
        text: "**Checking** the code".into(),
        duration: Duration::from_secs(3),
    })
    .unwrap();
    tx.try_send(ChatEvent::Token("final answer".into()))
        .unwrap();
    chat.poll_events();

    assert_eq!(chat.entries.len(), 2);
    assert!(matches!(
        chat.entries[0].kind,
        ChatEntryKind::Thought {
            duration: Some(duration),
            expanded: false,
        } if duration == Duration::from_secs(3)
    ));
    assert_eq!(chat.entries[0].text, "**Checking** the code");
    assert_eq!(chat.entries[1].kind, ChatEntryKind::AssistantToken);
    assert_eq!(chat.entries[1].text, "final answer");
}

#[test]
fn retry_keeps_chat_busy_and_replaces_only_partial_stream_entries() {
    let mut chat = ChatModel::new(Arc::new(NoopBackend), Vec::new(), ChatConfig::default());
    let (tx, rx) = mpsc::channel(CHAT_EVENT_CHANNEL_CAPACITY);
    chat.event_rx = rx;
    chat.agent_busy = true;

    tx.try_send(ChatEvent::Token("discarded".into())).unwrap();
    chat.poll_events();
    tx.try_send(ChatEvent::Retry(ChatRetryStatus {
        attempt: 2,
        max_attempts: 6,
        delay_ms: 2_000,
        kind: ProviderErrorKind::Network,
        message: "network error".into(),
        reset_partial: true,
    }))
    .unwrap();
    chat.poll_events();

    assert!(chat.agent_busy);
    assert!(chat.entries.is_empty());
    assert_eq!(
        chat.retry_status_text().as_deref(),
        Some("retrying 2/6 in 2s · network error")
    );

    tx.try_send(ChatEvent::Token("replacement".into())).unwrap();
    chat.poll_events();
    assert!(chat.retry_status_text().is_none());
    assert_eq!(chat.entries.len(), 1);
    assert_eq!(chat.entries[0].text, "replacement");
}

/// T-523, live: "retrying 5/6 in 0s" stood for the two minutes in which the
/// fifth attempt waited for a slow server, and read as stuck.
#[test]
fn a_retry_that_has_started_says_that_it_waits_for_the_answer() {
    let mut chat = ChatModel::new(Arc::new(NoopBackend), Vec::new(), ChatConfig::default());
    let (tx, rx) = mpsc::channel(CHAT_EVENT_CHANNEL_CAPACITY);
    chat.event_rx = rx;
    chat.agent_busy = true;
    let retry = |delay_ms| {
        ChatEvent::Retry(ChatRetryStatus {
            attempt: 5,
            max_attempts: 6,
            delay_ms,
            kind: ProviderErrorKind::Timeout,
            message: "timeout".into(),
            reset_partial: false,
        })
    };

    tx.try_send(retry(60_000)).unwrap();
    chat.poll_events();
    assert_eq!(
        chat.retry_status_text().as_deref(),
        Some("retrying 5/6 in 60s · timeout")
    );

    tx.try_send(retry(0)).unwrap();
    chat.poll_events();
    assert_eq!(
        chat.retry_status_text().as_deref(),
        Some("waiting for the answer, attempt 5 of 6")
    );
}

#[test]
fn tool_actions_follow_events_and_cleanup_on_interrupt() {
    let mut chat = ChatModel::new(Arc::new(NoopBackend), Vec::new(), ChatConfig::default());
    let (tx, rx) = mpsc::channel(CHAT_EVENT_CHANNEL_CAPACITY);
    chat.event_rx = rx;

    for (id, name) in [("call-a", "run_command"), ("call-b", "read_file")] {
        tx.try_send(ChatEvent::ToolCallMade {
            id: id.into(),
            name: name.into(),
            args: serde_json::json!({}),
        })
        .unwrap();
    }
    chat.poll_events();

    for entry in &mut chat.entries {
        if let Some(ToolActionState::Running {
            started_at,
            animation,
            ..
        }) = &mut entry.action
        {
            assert_eq!(animation.current(), "⠋");
            *started_at = Instant::now() - Duration::from_secs(3);
        }
    }
    chat.advance_thinking(Duration::from_millis(100));
    assert!(chat.entries.iter().filter_map(|entry| entry.action.as_ref()).all(
            |action| matches!(action, ToolActionState::Running { animation, .. } if animation.current() == "⠙")
        ));
    tx.try_send(ChatEvent::ToolSuccess {
        id: "call-b".into(),
        output: "read".into(),
    })
    .unwrap();
    tx.try_send(ChatEvent::ToolError {
        id: "call-a".into(),
        name: "run_command".into(),
        error: "failed".into(),
    })
    .unwrap();
    chat.poll_events();

    let actions: Vec<_> = chat
        .entries
        .iter()
        .filter_map(|entry| entry.action.as_ref())
        .collect();
    assert!(matches!(
        actions[0],
        ToolActionState::Finished {
            duration: Some(duration),
            succeeded: false,
            output,
            ..
        } if *duration >= Duration::from_secs(3) && output == "failed"
    ));
    assert!(matches!(
        actions[1],
        ToolActionState::Finished {
            duration: Some(duration),
            succeeded: true,
            output,
            ..
        } if *duration >= Duration::from_secs(3) && output == "read"
    ));
    assert_eq!(
        chat.entries
            .iter()
            .filter(|entry| entry.kind == ChatEntryKind::ToolSuccess)
            .count(),
        0
    );
    assert_eq!(
        chat.entries
            .iter()
            .filter(|entry| entry.kind == ChatEntryKind::ToolError)
            .count(),
        0
    );

    tx.try_send(ChatEvent::ToolCallMade {
        id: "call-c".into(),
        name: "write_file".into(),
        args: serde_json::json!({}),
    })
    .unwrap();
    chat.poll_events();
    chat.agent_busy = true;
    chat.interrupt();

    assert!(matches!(
        chat.entries
            .iter()
            .filter_map(|entry| entry.action.as_ref())
            .next_back(),
        Some(ToolActionState::Finished {
            succeeded: false,
            ..
        })
    ));
    assert!(!chat.agent_busy);

    // Every call the turn ran, finished or cut off, is timed on the footer
    // that gets persisted, so a reopened session can show the durations.
    let footer = chat
        .pending_turn_footers
        .last()
        .expect("interrupt stages a footer");
    let timed: Vec<_> = footer
        .tool_durations_ms
        .keys()
        .map(String::as_str)
        .collect();
    assert_eq!(timed, ["call-a", "call-b", "call-c"]);
    assert!(footer.tool_durations_ms["call-b"] >= 3_000);
    assert!(chat.turn_tool_durations_ms.is_empty());
}

#[test]
fn interactive_bash_call_auto_focuses_the_composer() {
    let mut chat = ChatModel::new(Arc::new(NoopBackend), Vec::new(), ChatConfig::default());
    let (tx, rx) = mpsc::channel(CHAT_EVENT_CHANNEL_CAPACITY);
    chat.event_rx = rx;

    tx.try_send(ChatEvent::ToolCallMade {
        id: "call-1".into(),
        name: "bash".into(),
        args: serde_json::json!({ "command": "sudo -v", "interactive": true }),
    })
    .unwrap();
    chat.poll_events();

    // Auto-focused: any key types into the buffer, no Ctrl+X needed.
    assert_eq!(chat.interactive_call_id.as_deref(), Some("call-1"));

    // A non-interactive call does not steal the focus.
    tx.try_send(ChatEvent::ToolCallMade {
        id: "call-2".into(),
        name: "read_file".into(),
        args: serde_json::json!({}),
    })
    .unwrap();
    chat.poll_events();
    assert_eq!(chat.interactive_call_id.as_deref(), Some("call-1"));

    // Finishing the call clears the ephemeral input state.
    tx.try_send(ChatEvent::ToolSuccess {
        id: "call-1".into(),
        output: "exit code: 0\n".into(),
    })
    .unwrap();
    chat.poll_events();
    assert_eq!(chat.interactive_call_id, None);
}

#[test]
fn live_output_replaces_the_running_tail_and_settles_into_the_result() {
    let mut chat = ChatModel::new(Arc::new(NoopBackend), Vec::new(), ChatConfig::default());
    let (tx, rx) = mpsc::channel(CHAT_EVENT_CHANNEL_CAPACITY);
    chat.event_rx = rx;

    tx.try_send(ChatEvent::ToolCallMade {
        id: "call-1".into(),
        name: "bash".into(),
        args: serde_json::json!({ "command": "make" }),
    })
    .unwrap();
    chat.poll_events();

    tx.try_send(ChatEvent::ToolOutput {
        id: "call-1".into(),
        text: "one\ntwo\n".into(),
        total_lines: 2,
    })
    .unwrap();
    chat.poll_events();
    assert!(matches!(
        &chat.entries[0].action,
        Some(ToolActionState::Running {
            output,
            total_lines: 2,
            ..
        }) if output == "one\ntwo\n"
    ));

    // A snapshot replaces the previous tail rather than stacking frames.
    tx.try_send(ChatEvent::ToolOutput {
        id: "call-1".into(),
        text: "one\ntwo\nthree\n".into(),
        total_lines: 3,
    })
    .unwrap();
    chat.poll_events();
    assert!(matches!(
        &chat.entries[0].action,
        Some(ToolActionState::Running {
            output,
            total_lines: 3,
            ..
        }) if output == "one\ntwo\nthree\n"
    ));

    // A stale snapshot for another call does not touch this one.
    tx.try_send(ChatEvent::ToolOutput {
        id: "call-2".into(),
        text: "other\n".into(),
        total_lines: 1,
    })
    .unwrap();
    chat.poll_events();
    assert!(matches!(
        &chat.entries[0].action,
        Some(ToolActionState::Running { output, .. }) if output == "one\ntwo\nthree\n"
    ));

    tx.try_send(ChatEvent::ToolSuccess {
        id: "call-1".into(),
        output: "exit code: 0\nstdout:\none\ntwo\nthree".into(),
    })
    .unwrap();
    chat.poll_events();
    assert!(matches!(
        &chat.entries[0].action,
        Some(ToolActionState::Finished { output, .. })
            if output == "exit code: 0\nstdout:\none\ntwo\nthree"
    ));
}

#[test]
fn delegation_progress_attaches_to_the_running_tool_call() {
    use koteli_shared::id::TaskId;

    let mut chat = ChatModel::new(Arc::new(NoopBackend), Vec::new(), ChatConfig::default());
    let (tx, rx) = mpsc::channel(CHAT_EVENT_CHANNEL_CAPACITY);
    chat.event_rx = rx;

    tx.try_send(ChatEvent::ToolCallMade {
        id: "call-1".into(),
        name: "run_coding_task".into(),
        args: serde_json::json!({}),
    })
    .unwrap();
    chat.poll_events();
    assert_eq!(chat.entries.len(), 1);

    tx.try_send(ChatEvent::ToolProgress {
        task_id: TaskId::new(),
        text: "worker thinking".into(),
        call_id: None,
    })
    .unwrap();
    chat.poll_events();

    assert_eq!(chat.entries.len(), 1, "progress never opens its own entry");
    assert!(chat.entries[0].text.contains("worker thinking"));
    assert!(
        matches!(
            &chat.entries[0].action,
            Some(ToolActionState::Running { .. })
        ),
        "the call still runs"
    );

    tx.try_send(ChatEvent::ToolSuccess {
        id: "call-1".into(),
        output: "merged".into(),
    })
    .unwrap();
    chat.poll_events();

    assert!(
        chat.entries[0].text.contains("worker thinking"),
        "finishing keeps the streamed trace"
    );
}

#[test]
fn concurrent_delegations_each_get_their_own_progress() {
    use koteli_shared::id::TaskId;

    let mut chat = ChatModel::new(Arc::new(NoopBackend), Vec::new(), ChatConfig::default());
    let (tx, rx) = mpsc::channel(CHAT_EVENT_CHANNEL_CAPACITY);
    chat.event_rx = rx;
    for id in ["call-a", "call-b"] {
        tx.try_send(ChatEvent::ToolCallMade {
            id: id.into(),
            name: "run_coding_task".into(),
            args: serde_json::json!({}),
        })
        .unwrap();
    }
    tx.try_send(ChatEvent::ToolProgress {
        task_id: TaskId::new(),
        text: "first task".into(),
        call_id: Some("call-a".into()),
    })
    .unwrap();
    chat.poll_events();

    assert!(chat.entries[0].text.contains("first task"));
    assert!(!chat.entries[1].text.contains("first task"));
}

#[test]
fn a_question_outlives_what_other_delegations_report() {
    use koteli_shared::id::TaskId;

    let mut chat = ChatModel::new(Arc::new(NoopBackend), Vec::new(), ChatConfig::default());
    let (tx, rx) = mpsc::channel(CHAT_EVENT_CHANNEL_CAPACITY);
    chat.event_rx = rx;
    let (response, _answer) = tokio::sync::oneshot::channel();
    tx.try_send(ChatEvent::ConfirmRequest {
        id: "gate-1".into(),
        name: "completion_gate".into(),
        details: "commit?".into(),
        response,
    })
    .unwrap();
    tx.try_send(ChatEvent::ToolProgress {
        task_id: TaskId::new(),
        text: "other task".into(),
        call_id: Some("call-b".into()),
    })
    .unwrap();
    tx.try_send(ChatEvent::ToolSuccess {
        id: "call-b".into(),
        output: "merged".into(),
    })
    .unwrap();
    chat.poll_events();
    assert!(chat.pending_confirmation.is_some(), "still asking");

    tx.try_send(ChatEvent::Token("next".into())).unwrap();
    chat.poll_events();
    assert!(chat.pending_confirmation.is_none(), "the turn moved on");
}

/// A prompt settled in another client, by automation, or by its expiry
/// closes at once and says so; a resolution of some other prompt leaves
/// this one open (ADR-0015 Decision 5).
#[test]
fn a_prompt_settled_elsewhere_closes_and_says_how() {
    let allow = || Some(ConfirmationAction::AllowOnce);
    let deny = || Some(ConfirmationAction::Deny);
    let none = || None;
    /// How a prompt was settled: the answer, who gave it, what is told.
    type Case<'a> = (fn() -> Option<ConfirmationAction>, Option<&'a str>, &'a str);
    let cases: [Case; 5] = [
        (allow, Some("client-4"), "write_file allowed by client-4"),
        (deny, Some("client-4"), "write_file denied by client-4"),
        // A client token's name (ADR-0016 Decision 5).
        (allow, Some("laptop"), "write_file allowed by laptop"),
        (
            allow,
            Some(koteli_protocol::BY_AUTOMATION),
            "write_file allowed by automation",
        ),
        (
            none,
            None,
            "the write_file prompt expired unanswered; the call was denied",
        ),
    ];
    for (answer, by, told) in cases {
        let mut chat = ChatModel::new(Arc::new(NoopBackend), Vec::new(), ChatConfig::default());
        let (tx, rx) = mpsc::channel(CHAT_EVENT_CHANNEL_CAPACITY);
        chat.event_rx = rx;
        let (response, _answer) = tokio::sync::oneshot::channel();
        tx.try_send(ChatEvent::ConfirmRequest {
            id: "call-1".into(),
            name: "write_file".into(),
            details: "notes.txt".into(),
            response,
        })
        .unwrap();
        let resolved = |id: &str| ChatEvent::PromptResolved {
            id: id.into(),
            name: "write_file".into(),
            answer: answer(),
            by: by.map(str::to_owned),
        };
        tx.try_send(resolved("call-other")).unwrap();
        chat.poll_events();
        assert!(
            chat.pending_confirmation.is_some(),
            "another prompt's answer"
        );

        tx.try_send(resolved("call-1")).unwrap();
        chat.poll_events();

        assert!(chat.pending_confirmation.is_none(), "{told}");
        assert_eq!(
            chat.notifications.last().map(|n| n.text.as_str()),
            Some(told)
        );
    }
}

/// A followed turn names the client that sent it, and that leaves an
/// open prompt open (ADR-0016 Decision 5).
#[test]
fn a_followed_turn_says_which_client_sent_it() {
    let mut chat = ChatModel::new(Arc::new(NoopBackend), Vec::new(), ChatConfig::default());
    let (tx, rx) = mpsc::channel(CHAT_EVENT_CHANNEL_CAPACITY);
    chat.event_rx = rx;
    let (response, _answer) = tokio::sync::oneshot::channel();
    tx.try_send(ChatEvent::ConfirmRequest {
        id: "call-1".into(),
        name: "write_file".into(),
        details: "notes.txt".into(),
        response,
    })
    .unwrap();
    tx.try_send(ChatEvent::UserMessage {
        messages: vec![ChatMessage::user("hello")],
        by: "laptop".into(),
    })
    .unwrap();

    chat.poll_events();

    assert_eq!(
        chat.notifications.last().map(|n| n.text.as_str()),
        Some("Message from `laptop`")
    );
    assert!(chat.pending_confirmation.is_some(), "not an answer");
}

#[test]
fn orphaned_progress_is_dropped_not_shown() {
    use koteli_shared::id::TaskId;

    let mut chat = ChatModel::new(Arc::new(NoopBackend), Vec::new(), ChatConfig::default());
    let (tx, rx) = mpsc::channel(CHAT_EVENT_CHANNEL_CAPACITY);
    chat.event_rx = rx;

    tx.try_send(ChatEvent::ToolProgress {
        task_id: TaskId::new(),
        text: "nobody runs".into(),
        call_id: None,
    })
    .unwrap();
    chat.poll_events();

    assert!(
        chat.entries.is_empty(),
        "progress without a running call is dropped, not orphaned"
    );
}

#[test]
fn running_entries_keep_their_heading_and_newest_progress() {
    let mut text = "[run_coding_task] {}".to_owned();
    for line in 0..30 {
        text.push_str(&format!("\n  … line {line}"));
    }
    ChatModel::trim_progress_lines(&mut text);

    let lines: Vec<_> = text.lines().collect();
    assert_eq!(lines.len(), 21);
    assert!(lines[0].starts_with("[run_coding_task]"));
    assert!(lines.last().unwrap().ends_with("line 29"));

    let mut short = "[run_coding_task] {}".to_owned();
    ChatModel::trim_progress_lines(&mut short);
    assert_eq!(short, "[run_coding_task] {}");
}

/// A call's arguments are pretty JSON over several lines; a long run of
/// progress keeps all of them, so the view still reads its heading.
#[test]
fn trimming_progress_keeps_a_calls_arguments_whole() {
    let call = crate::model::chat::tool_call_entry_text(
        "agent",
        &serde_json::json!({"kind": "explore", "prompt": "where is the count kept?"}),
    );
    let mut text = call.clone();
    for line in 0..30 {
        text.push_str(&format!("\n  … step {line}"));
    }

    ChatModel::trim_progress_lines(&mut text);

    let (kept, progress) = crate::model::chat::split_progress(&text);
    assert_eq!(kept, call);
    let steps: Vec<_> = progress.lines().filter(|line| !line.is_empty()).collect();
    assert_eq!(steps.len(), 20, "{text}");
    assert_eq!(steps[0], "  … step 10");
    assert_eq!(steps[19], "  … step 29");
}

#[tokio::test]
async fn interrupt_detaches_remote_observation_and_pauses_reattach() {
    let mut chat = ChatModel::new(Arc::new(NoopBackend), Vec::new(), ChatConfig::default());
    let (_event_tx, event_rx) = mpsc::channel(CHAT_EVENT_CHANNEL_CAPACITY);
    let (_result_tx, result_rx) = tokio::sync::oneshot::channel();
    let task = tokio::task::spawn(async {});
    chat.observe_remote_turn(vec![], event_rx, result_rx, task);
    chat.agent_busy = true;

    chat.interrupt();

    assert!(chat.live_observation_stopped);
    assert!(!chat.remote_observation);
    assert!(
        chat.live_observation_suppressed_until
            .is_some_and(|deadline| deadline > Instant::now())
    );
}

#[tokio::test]
async fn arm_interrupt_on_remote_observation_arms_suppression_window() {
    let mut chat = ChatModel::new(Arc::new(NoopBackend), Vec::new(), ChatConfig::default());
    let (_event_tx, event_rx) = mpsc::channel(CHAT_EVENT_CHANNEL_CAPACITY);
    let (_result_tx, result_rx) = tokio::sync::oneshot::channel();
    let task = tokio::task::spawn(async {});
    chat.observe_remote_turn(vec![], event_rx, result_rx, task);
    chat.agent_busy = true;

    chat.arm_interrupt();

    assert!(
        chat.live_observation_suppressed_until
            .is_some_and(|deadline| deadline > Instant::now())
    );
}

/// T-515: a turn that ran on while the TUI was closed ended in "0s".
#[tokio::test]
async fn a_followed_turn_is_timed_from_its_start() {
    let footer = |running: bool, elapsed: Option<u64>| {
        let mut chat = ChatModel::new(Arc::new(NoopBackend), Vec::new(), ChatConfig::default());
        let (event_tx, event_rx) = mpsc::channel(CHAT_EVENT_CHANNEL_CAPACITY);
        let (result_tx, result_rx) = tokio::sync::oneshot::channel();
        let sent = vec![ChatMessage::user("hi")];
        chat.observe_remote_turn(sent.clone(), event_rx, result_rx, tokio::spawn(async {}));
        chat.time_observed_turn(running, elapsed.map(Duration::from_secs));
        event_tx.try_send(ChatEvent::Done).unwrap();
        let _ = result_tx.send(AgentTurnResult {
            session_id: None,
            messages: sent,
            failed_turn: None,
        });
        chat.poll_events();
        chat.poll_events();
        let footer = (chat.entries.iter())
            .find(|entry| entry.kind == ChatEntryKind::ResponseFooter)
            .expect("the turn ended");
        footer.text.split('|').nth(2).unwrap().to_owned()
    };

    assert_eq!(footer(true, Some(83)), "1m 23s");
    assert_eq!(footer(false, Some(83)), "1m 23s");
    // An older daemon does not say: no time rather than a wrong one.
    assert_eq!(footer(false, None), "");
    assert_eq!(footer(true, None), "0s");
}

#[tokio::test]
async fn new_observation_clears_previous_suppression_window() {
    let mut chat = ChatModel::new(Arc::new(NoopBackend), Vec::new(), ChatConfig::default());
    chat.live_observation_suppressed_until = Some(Instant::now() + Duration::from_secs(4));
    let (_event_tx, event_rx) = mpsc::channel(CHAT_EVENT_CHANNEL_CAPACITY);
    let (_result_tx, result_rx) = tokio::sync::oneshot::channel();
    let task = tokio::task::spawn(async {});
    chat.observe_remote_turn(vec![], event_rx, result_rx, task);

    assert_eq!(chat.live_observation_suppressed_until, None);
}

#[tokio::test]
async fn observe_remote_turn_preserves_persisted_footers() {
    let mut chat = ChatModel::new(Arc::new(NoopBackend), Vec::new(), ChatConfig::default());
    chat.messages.push(ChatMessage::user("q"));
    chat.messages.push(ChatMessage::assistant("a"));
    chat.entries.push(ChatEntry {
        kind: ChatEntryKind::UserMessage,
        text: "q".into(),
        action: None,
    });
    chat.entries.push(ChatEntry {
        kind: ChatEntryKind::AssistantToken,
        text: "a".into(),
        action: None,
    });
    push_footer(&mut chat, 2, "Plan|qwen-1|3s|interrupted");
    let (_event_tx, event_rx) = mpsc::channel(CHAT_EVENT_CHANNEL_CAPACITY);
    let (_result_tx, result_rx) = tokio::sync::oneshot::channel();
    let task = tokio::task::spawn(async {});

    // Attaching to a live session rebuilds the transcript: completed
    // turns must keep their footers instead of flashing footerless.
    chat.observe_remote_turn(
        vec![ChatMessage::user("q"), ChatMessage::assistant("a")],
        event_rx,
        result_rx,
        task,
    );

    let footers: Vec<&str> = chat
        .entries
        .iter()
        .filter(|entry| entry.kind == ChatEntryKind::ResponseFooter)
        .map(|entry| entry.text.as_str())
        .collect();
    assert_eq!(footers, vec!["Plan|qwen-1|3s|interrupted"]);
    assert!(chat.agent_busy);
    assert!(chat.remote_observation);
}

#[tokio::test]
async fn observe_remote_turn_with_prompt_already_observed_renders_each_once() {
    let mut chat = ChatModel::new(Arc::new(NoopBackend), Vec::new(), ChatConfig::default());
    // State as after a local provider error on a single "hello": prompt
    // visible, error marker after it, prepared retry staged behind it.
    chat.entries.push(ChatEntry {
        kind: ChatEntryKind::Separator,
        text: "12:00".into(),
        action: None,
    });
    chat.entries.push(ChatEntry {
        kind: ChatEntryKind::UserMessage,
        text: "hello".into(),
        action: None,
    });
    push_footer(&mut chat, 1, "Ask|big-pickle|0s|error: boom");
    chat.failed_turn = Some(koteli_core::chat::FailedTurn::prepared(
        vec![ChatMessage::user("hello")],
        0,
    ));
    let (_event_tx, event_rx) = mpsc::channel(CHAT_EVENT_CHANNEL_CAPACITY);
    let (_result_tx, result_rx) = tokio::sync::oneshot::channel();
    let task = tokio::task::spawn(async {});

    // The daemon already holds the prompt, so the rebuild renders it:
    // the moved-aside prompt must not come back a second time, and the
    // trailing error marker must survive exactly once.
    chat.observe_remote_turn(vec![ChatMessage::user("hello")], event_rx, result_rx, task);

    let kinds: Vec<String> = chat
        .entries
        .iter()
        .map(|entry| format!("{:?}|{}", entry.kind, entry.text))
        .collect();
    assert_eq!(
        kinds
            .iter()
            .filter(|line| *line == "UserMessage|hello")
            .count(),
        1,
        "prompt rendered twice: {kinds:?}"
    );
    assert_eq!(
        kinds
            .iter()
            .filter(|line| line.contains("error: boom"))
            .count(),
        1,
        "error marker rendered twice: {kinds:?}"
    );
    let prompt_pos = kinds
        .iter()
        .position(|line| line == "UserMessage|hello")
        .unwrap();
    let footer_pos = kinds
        .iter()
        .position(|line| line.contains("error: boom"))
        .unwrap();
    assert!(
        prompt_pos < footer_pos,
        "marker stays after its prompt: {kinds:?}"
    );
}

#[tokio::test]
async fn observe_remote_turn_keeps_retry_prompt_entry() {
    let mut chat = ChatModel::new(Arc::new(NoopBackend), Vec::new(), ChatConfig::default());
    // State as after reopen with a staged retry: prompt entry visible,
    // prepared failed turn behind it, footer above.
    chat.entries.push(ChatEntry {
        kind: ChatEntryKind::Separator,
        text: "12:00".into(),
        action: None,
    });
    chat.entries.push(ChatEntry {
        kind: ChatEntryKind::UserMessage,
        text: "retry me".into(),
        action: None,
    });
    push_footer(&mut chat, 0, "Plan|qwen-1|3s|interrupted");
    chat.failed_turn = Some(koteli_core::chat::FailedTurn::prepared(
        vec![ChatMessage::user("retry me")],
        0,
    ));
    let (_event_tx, event_rx) = mpsc::channel(CHAT_EVENT_CHANNEL_CAPACITY);
    let (_result_tx, result_rx) = tokio::sync::oneshot::channel();
    let task = tokio::task::spawn(async {});

    // The daemon view does not contain the prompt yet.
    chat.observe_remote_turn(vec![], event_rx, result_rx, task);

    let kinds: Vec<String> = chat
        .entries
        .iter()
        .map(|entry| format!("{:?}|{}", entry.kind, entry.text))
        .collect();
    // Rebuilt transcript keeps the footer, then the retryable prompt.
    let footer_pos = kinds
        .iter()
        .position(|line| line.contains("interrupted"))
        .unwrap();
    let prompt_pos = kinds
        .iter()
        .position(|line| line == "UserMessage|retry me")
        .unwrap();
    assert!(
        footer_pos < prompt_pos,
        "footer stays before the retryable prompt: {kinds:?}"
    );
}

#[tokio::test]
async fn observe_remote_turn_keeps_pending_footer_anchors() {
    let mut chat = ChatModel::new(Arc::new(NoopBackend), Vec::new(), ChatConfig::default());
    chat.messages.push(ChatMessage::user("q"));
    // A footer staged but not yet synced, anchored at local len 1.
    chat.pending_turn_footers.push(PendingTurnFooter {
        after_local_count: 1,
        agent: "Plan".into(),
        model: "qwen-1".into(),
        elapsed: "3s".into(),
        status: Some("interrupted".into()),
        log: Vec::new(),
        tool_durations_ms: Default::default(),
    });
    let (_event_tx, event_rx) = mpsc::channel(CHAT_EVENT_CHANNEL_CAPACITY);
    let (_result_tx, result_rx) = tokio::sync::oneshot::channel();
    let task = tokio::task::spawn(async {});

    // The daemon view carries 2 extra messages from another client's new
    // turn. The anchor counts persisted messages ("after q"), which the
    // in-memory view does not rewrite: shifting it would persist the
    // marker after the other turn's partial answer instead.
    chat.observe_remote_turn(
        vec![
            ChatMessage::user("q"),
            ChatMessage::user("new prompt"),
            ChatMessage::assistant("partial"),
        ],
        event_rx,
        result_rx,
        task,
    );

    assert_eq!(chat.messages.len(), 3);
    assert_eq!(chat.pending_turn_footers().len(), 1);
    assert_eq!(chat.pending_turn_footers()[0].after_local_count, 1);
}

#[tokio::test]
async fn observe_matching_prompt_continues_without_duplicating() {
    let mut chat = ChatModel::new(Arc::new(NoopBackend), Vec::new(), ChatConfig::default());
    chat.failed_turn = Some(koteli_core::chat::FailedTurn::prepared(
        vec![ChatMessage::user("retry me")],
        0,
    ));
    let (_event_tx, event_rx) = mpsc::channel(CHAT_EVENT_CHANNEL_CAPACITY);
    let (_result_tx, result_rx) = tokio::sync::oneshot::channel();
    let task = tokio::task::spawn(async {});

    // The observed transcript already ends with the prepared prompt.
    chat.observe_remote_turn(
        vec![ChatMessage::user("retry me")],
        event_rx,
        result_rx,
        task,
    );

    // End the observation first, as a user stopping the live view would.
    chat.interrupt();
    assert!(!chat.agent_busy);
    chat.retry_last_input();
    for _ in 0..100 {
        tokio::task::yield_now().await;
        chat.poll_events();
        if !chat.agent_busy {
            break;
        }
    }

    assert!(!chat.agent_busy);
    let prompts = chat
        .messages
        .iter()
        .filter(|message| message.content == "retry me")
        .count();
    assert_eq!(prompts, 1, "observed prompt must not be sent twice");
}

#[tokio::test]
async fn observe_missing_prompt_still_sends_it_once() {
    let mut chat = ChatModel::new(Arc::new(NoopBackend), Vec::new(), ChatConfig::default());
    chat.failed_turn = Some(koteli_core::chat::FailedTurn::prepared(
        vec![ChatMessage::user("retry me")],
        0,
    ));
    let (_event_tx, event_rx) = mpsc::channel(CHAT_EVENT_CHANNEL_CAPACITY);
    let (_result_tx, result_rx) = tokio::sync::oneshot::channel();
    let task = tokio::task::spawn(async {});

    // The observed transcript does not contain the prompt.
    chat.observe_remote_turn(
        vec![ChatMessage::assistant("other")],
        event_rx,
        result_rx,
        task,
    );

    // End the observation first, as a user stopping the live view would.
    chat.interrupt();
    assert!(!chat.agent_busy);
    chat.retry_last_input();
    for _ in 0..100 {
        tokio::task::yield_now().await;
        chat.poll_events();
        if !chat.agent_busy {
            break;
        }
    }

    assert!(!chat.agent_busy);
    let prompts = chat
        .messages
        .iter()
        .filter(|message| message.content == "retry me")
        .count();
    assert_eq!(prompts, 1, "missing prompt is sent exactly once");
}

#[tokio::test]
async fn observed_completion_preserves_locally_staged_retry() {
    let mut chat = ChatModel::new(Arc::new(NoopBackend), Vec::new(), ChatConfig::default());
    chat.messages.push(ChatMessage::assistant("prior"));
    // State as after reopen with a staged retry: prepared failed turn.
    chat.failed_turn = Some(koteli_core::chat::FailedTurn::prepared(
        vec![ChatMessage::user("retry me")],
        1,
    ));
    chat.set_pending_retry_turn(Some(vec![ChatMessage::user("retry me")]), true);
    chat.mark_retry_turn_synced();
    let (event_tx, event_rx) = mpsc::channel(CHAT_EVENT_CHANNEL_CAPACITY);
    let (result_tx, result_rx) = tokio::sync::oneshot::channel();
    let task = tokio::task::spawn(async {});
    chat.observe_remote_turn(
        vec![ChatMessage::assistant("prior")],
        event_rx,
        result_rx,
        task,
    );

    // The observed turn completes with no failure of its own.
    let _ = result_tx.send(AgentTurnResult {
        session_id: None,
        messages: vec![
            ChatMessage::assistant("prior"),
            ChatMessage::assistant("observed answer"),
        ],
        failed_turn: None,
    });
    event_tx.send(ChatEvent::Done).await.unwrap();
    assert!(chat.poll_events());
    for _ in 0..10 {
        tokio::task::yield_now().await;
        chat.poll_events();
        if !chat.agent_busy {
            break;
        }
    }

    // The local retry survives the replayed completion instead of being
    // wiped: still offered in-memory and still staged on disk.
    assert!(!chat.agent_busy);
    chat.retry_last_input();
    assert!(chat.has_queued_turn());
    assert_eq!(
        chat.pending_retry_turn(),
        Some([ChatMessage::user("retry me")].as_slice())
    );
}

#[test]
fn restore_retryable_turn_mirrors_staged_retry_without_dirtying_sync() {
    use crate::session::StagedRetry;

    // Prepared branch: the prompt is absent from history, renders once,
    // and mirrors to the in-memory sidecar as already-synced.
    let mut chat = ChatModel::new(Arc::new(NoopBackend), Vec::new(), ChatConfig::default());
    chat.restore_retryable_turn(StagedRetry {
        messages: vec![ChatMessage::user("hi")],
        retry_allowed: false,
    });
    assert_eq!(
        chat.pending_retry_turn(),
        Some([ChatMessage::user("hi")].as_slice())
    );
    assert!(!chat.pending_retry_allowed());
    assert!(!chat.retry_turn_needs_sync());
    assert_eq!(
        chat.entries
            .iter()
            .filter(|entry| entry.kind == ChatEntryKind::UserMessage)
            .count(),
        1
    );

    // Checkpoint branch: the prompt is already visible, renders nothing,
    // and still mirrors the staged tail as already-synced.
    let mut chat = ChatModel::new(Arc::new(NoopBackend), Vec::new(), ChatConfig::default());
    chat.messages.push(ChatMessage::user("hi"));
    chat.restore_retryable_turn(StagedRetry {
        messages: vec![ChatMessage::user("hi")],
        retry_allowed: true,
    });
    assert_eq!(
        chat.pending_retry_turn(),
        Some([ChatMessage::user("hi")].as_slice())
    );
    assert!(chat.pending_retry_allowed());
    assert!(!chat.retry_turn_needs_sync());
    assert!(chat.entries.is_empty());
}

/// A tool call's row reads the same live and restored: `[name]` and its
/// arguments as pretty JSON, the text the turn log stores and the view
/// parses back.
#[test]
fn a_tool_call_row_reads_the_same_live_and_restored() {
    use crate::session::StoredMessage;
    use koteli_core::tool::ToolCall;

    let args = serde_json::json!({ "path": "src/main.rs" });
    let mut live = ChatModel::new(Arc::new(NoopBackend), Vec::new(), ChatConfig::default());
    let (tx, rx) = mpsc::channel(CHAT_EVENT_CHANNEL_CAPACITY);
    live.event_rx = rx;
    tx.try_send(ChatEvent::ToolCallMade {
        id: "call-1".into(),
        name: "read_file".into(),
        args: args.clone(),
    })
    .unwrap();
    live.poll_events();

    let stored = |message: ChatMessage| StoredMessage {
        timestamp: chrono::Utc::now(),
        message,
        agent: "Ask".into(),
        model: "mock".into(),
        token_usage: 0,
    };
    let mut restored = ChatModel::new(Arc::new(NoopBackend), Vec::new(), ChatConfig::default());
    restored.restore_session(
        vec![
            stored(ChatMessage::user("read it")),
            stored(ChatMessage::assistant_with_tool_calls(
                String::new(),
                vec![ToolCall {
                    id: "call-1".into(),
                    name: "read_file".into(),
                    args,
                }],
            )),
        ],
        0,
        None,
        None,
        Vec::new(),
        0,
    );

    let row = |chat: &ChatModel| {
        chat.entries
            .iter()
            .find(|entry| entry.kind == ChatEntryKind::ToolCall)
            .map(|entry| entry.text.clone())
    };
    let expected = "[read_file] {\n  \"path\": \"src/main.rs\"\n}";
    assert_eq!(row(&live).as_deref(), Some(expected));
    assert_eq!(row(&restored).as_deref(), Some(expected));
}

#[test]
fn outputless_restore_renders_prompt_before_its_marker() {
    use crate::session::{StagedRetry, StoredMessage, StoredTurnFooter};

    // No persisted messages: the error marker belongs to the recovered
    // prompt and must read below it, not stranded above it.
    let mut chat = ChatModel::new(Arc::new(NoopBackend), Vec::new(), ChatConfig::default());
    chat.restore_session(
        Vec::new(),
        0,
        None,
        None,
        vec![StoredTurnFooter {
            after_message_count: 0,
            agent: "Ask".into(),
            model: "big-pickle".into(),
            elapsed: "0s".into(),
            status: Some("error: boom".into()),
            log: Vec::new(),
            tool_durations_ms: Default::default(),
        }],
        0,
    );
    chat.restore_retryable_turn(StagedRetry {
        messages: vec![ChatMessage::user("hi")],
        retry_allowed: true,
    });

    let kinds: Vec<String> = chat
        .entries
        .iter()
        .map(|entry| format!("{:?}|{}", entry.kind, entry.text))
        .collect();
    let prompt_pos = kinds
        .iter()
        .position(|line| line == "UserMessage|hi")
        .unwrap();
    let footer_pos = kinds
        .iter()
        .position(|line| line.contains("error: boom"))
        .unwrap();
    assert!(
        prompt_pos < footer_pos,
        "marker stranded above its prompt: {kinds:?}"
    );

    // With real history the recovered prompt is the newest turn and
    // still renders last, below the earlier marker.
    let mut chat = ChatModel::new(Arc::new(NoopBackend), Vec::new(), ChatConfig::default());
    chat.restore_session(
        vec![StoredMessage {
            timestamp: chrono::Utc::now(),
            message: ChatMessage::user("hi"),
            agent: "Ask".into(),
            model: "big-pickle".into(),
            token_usage: 0,
        }],
        0,
        None,
        None,
        vec![StoredTurnFooter {
            after_message_count: 1,
            agent: "Ask".into(),
            model: "big-pickle".into(),
            elapsed: "0s".into(),
            status: Some("error: boom".into()),
            log: Vec::new(),
            tool_durations_ms: Default::default(),
        }],
        0,
    );
    chat.restore_retryable_turn(StagedRetry {
        messages: vec![ChatMessage::user("bye")],
        retry_allowed: true,
    });

    let kinds: Vec<String> = chat
        .entries
        .iter()
        .map(|entry| format!("{:?}|{}", entry.kind, entry.text))
        .collect();
    assert_eq!(kinds.last().unwrap(), "UserMessage|bye");
    assert!(kinds.iter().any(|line| line.contains("error: boom")));
}

#[test]
fn legacy_error_footer_after_completed_turn_moves_below_recovered_prompt() {
    use crate::session::{StagedRetry, StoredMessage, StoredTurnFooter};

    // Sessions written before errors merged their prompt: the error
    // footer shares the completed turn's anchor, ahead of its prompt.
    let stored = |message: ChatMessage| StoredMessage {
        timestamp: chrono::Utc::now(),
        message,
        agent: "Ask".into(),
        model: "big-pickle".into(),
        token_usage: 0,
    };
    let footer = |status: Option<&str>| StoredTurnFooter {
        after_message_count: 2,
        agent: "Ask".into(),
        model: "big-pickle".into(),
        elapsed: "1s".into(),
        status: status.map(Into::into),
        log: Vec::new(),
        tool_durations_ms: Default::default(),
    };
    let mut chat = ChatModel::new(Arc::new(NoopBackend), Vec::new(), ChatConfig::default());
    chat.restore_session(
        vec![
            stored(ChatMessage::user("first")),
            stored(ChatMessage::assistant("answer")),
        ],
        0,
        None,
        None,
        vec![footer(None), footer(Some("error: boom"))],
        0,
    );
    chat.restore_retryable_turn(StagedRetry {
        messages: vec![ChatMessage::user("second")],
        retry_allowed: true,
    });

    let order: Vec<String> = chat
        .entries
        .iter()
        .filter(|entry| {
            matches!(
                entry.kind,
                ChatEntryKind::UserMessage | ChatEntryKind::ResponseFooter
            )
        })
        .map(|entry| entry.text.clone())
        .collect();
    assert_eq!(
        order,
        vec![
            "first".to_string(),
            "Ask|big-pickle|1s".into(),
            "second".into(),
            "Ask|big-pickle|1s|error: boom".into(),
        ]
    );
}

#[test]
fn legacy_interrupted_footer_moves_below_recovered_prompt_with_its_work_log() {
    use crate::session::{StagedRetry, StoredMessage, StoredTurnFooter, StoredTurnLogEntry};

    // An interrupted turn that did work persists its rows as the footer's
    // log, rendered just above it. The log must travel with its footer:
    // left behind, it splits the marker from the trailing scan and the
    // recovered prompt renders below the `interrupted` marker.
    let stored = |message: ChatMessage| StoredMessage {
        timestamp: chrono::Utc::now(),
        message,
        agent: "Build".into(),
        model: "big-pickle".into(),
        token_usage: 0,
    };
    let footer = |after_message_count, status: Option<&str>, log| StoredTurnFooter {
        after_message_count,
        agent: "Build".into(),
        model: "big-pickle".into(),
        elapsed: "1s".into(),
        status: status.map(Into::into),
        log,
        tool_durations_ms: Default::default(),
    };
    let log = || {
        vec![
            StoredTurnLogEntry::Thought {
                text: "planning".into(),
            },
            StoredTurnLogEntry::ToolCall {
                text: "read_file {}".into(),
                succeeded: false,
                output: String::new(),
                duration_ms: Some(5),
            },
        ]
    };
    let rows = |chat: &ChatModel| -> Vec<String> {
        chat.entries
            .iter()
            .filter(|entry| entry.kind != ChatEntryKind::Separator)
            .map(|entry| entry.text.clone())
            .collect()
    };
    let retry = || StagedRetry {
        messages: vec![ChatMessage::user("second")],
        retry_allowed: false,
    };

    let mut chat = ChatModel::new(Arc::new(NoopBackend), Vec::new(), ChatConfig::default());
    chat.restore_session(
        vec![
            stored(ChatMessage::user("first")),
            stored(ChatMessage::assistant("answer")),
        ],
        0,
        None,
        None,
        vec![
            footer(2, None, Vec::new()),
            footer(2, Some("interrupted"), log()),
        ],
        0,
    );
    chat.restore_retryable_turn(retry());
    assert_eq!(
        rows(&chat),
        vec![
            "first",
            "answer",
            "Build|big-pickle|1s",
            "second",
            "planning",
            "read_file {}",
            "Build|big-pickle|1s|interrupted",
        ]
    );
    // The moved anchor follows the prompt, so a rebuild keeps the order.
    assert_eq!(
        chat.turn_footers
            .iter()
            .map(|footer| footer.after_message_count)
            .collect::<Vec<_>>(),
        vec![2, 3]
    );

    // Outputless session: the logged marker is all there is, and it
    // still belongs below the recovered prompt.
    let mut chat = ChatModel::new(Arc::new(NoopBackend), Vec::new(), ChatConfig::default());
    chat.restore_session(
        Vec::new(),
        0,
        None,
        None,
        vec![footer(0, Some("interrupted"), log())],
        0,
    );
    chat.restore_retryable_turn(retry());
    assert_eq!(
        rows(&chat),
        vec![
            "second",
            "planning",
            "read_file {}",
            "Build|big-pickle|1s|interrupted",
        ]
    );
}

#[test]
fn logged_failure_marker_without_completed_turn_stays_above_recovered_prompt() {
    use crate::session::{StagedRetry, StoredMessage, StoredTurnFooter, StoredTurnLogEntry};

    // No success marker shares the anchor, so the logged failure may close
    // the merged prompt already in history: it must not move.
    let mut chat = ChatModel::new(Arc::new(NoopBackend), Vec::new(), ChatConfig::default());
    chat.restore_session(
        vec![StoredMessage {
            timestamp: chrono::Utc::now(),
            message: ChatMessage::user("first"),
            agent: "Build".into(),
            model: "big-pickle".into(),
            token_usage: 0,
        }],
        0,
        None,
        None,
        vec![StoredTurnFooter {
            after_message_count: 1,
            agent: "Build".into(),
            model: "big-pickle".into(),
            elapsed: "1s".into(),
            status: Some("interrupted".into()),
            log: vec![StoredTurnLogEntry::Thought {
                text: "planning".into(),
            }],
            tool_durations_ms: Default::default(),
        }],
        0,
    );
    chat.restore_retryable_turn(StagedRetry {
        messages: vec![ChatMessage::user("second")],
        retry_allowed: true,
    });

    let rows: Vec<String> = chat
        .entries
        .iter()
        .filter(|entry| entry.kind != ChatEntryKind::Separator)
        .map(|entry| entry.text.clone())
        .collect();
    assert_eq!(
        rows,
        vec![
            "first",
            "planning",
            "Build|big-pickle|1s|interrupted",
            "second",
        ]
    );
    assert_eq!(chat.turn_footers[0].after_message_count, 1);
}

#[tokio::test]
async fn detached_observation_terminal_is_adopted_quietly_not_recorded_twice() {
    let mut chat = ChatModel::new(Arc::new(NoopBackend), Vec::new(), ChatConfig::default());
    // State as after a local provider error on "hi": prompt visible,
    // error marker after it, prepared retry staged, footer pending sync.
    chat.entries.push(ChatEntry {
        kind: ChatEntryKind::Separator,
        text: "12:00".into(),
        action: None,
    });
    chat.entries.push(ChatEntry {
        kind: ChatEntryKind::UserMessage,
        text: "hi".into(),
        action: None,
    });
    push_footer(&mut chat, 1, "Ask|big-pickle|0s|error: boom");
    chat.failed_turn = Some(koteli_core::chat::FailedTurn::prepared(
        vec![ChatMessage::user("hi")],
        0,
    ));
    chat.set_pending_retry_turn(Some(vec![ChatMessage::user("hi")]), true);
    chat.pending_turn_footers.push(PendingTurnFooter {
        after_local_count: 0,
        agent: "Ask".into(),
        model: "big-pickle".into(),
        elapsed: "0s".into(),
        status: Some("error: boom".into()),
        log: Vec::new(),
        tool_durations_ms: Default::default(),
    });
    // A daemon observation of the same failed turn attaches...
    let (event_tx, event_rx) = mpsc::channel(CHAT_EVENT_CHANNEL_CAPACITY);
    let (result_tx, result_rx) = tokio::sync::oneshot::channel();
    let task = tokio::task::spawn(async {});
    chat.observe_remote_turn(vec![], event_rx, result_rx, task);
    // ...then the user detaches (esc) while the daemon failure is still
    // in flight, queued behind the abort.
    event_tx
        .try_send(ChatEvent::Error(koteli_core::chat::ChatFailure::invalid(
            "daemon chat error: boom",
        )))
        .unwrap();
    let _ = result_tx.send(AgentTurnResult {
        session_id: None,
        messages: vec![ChatMessage::user("hi")],
        failed_turn: None,
    });
    chat.interrupt();

    // Detach severs the stream: the queued daemon failure must not stack
    // a second marker under the recorded one...
    let markers = chat
        .entries
        .iter()
        .filter(|entry| entry.kind == ChatEntryKind::ResponseFooter && entry.text.contains("boom"))
        .count();
    assert_eq!(markers, 1, "detached failure recorded twice");
    assert_eq!(
        chat.pending_turn_footers.len(),
        1,
        "detached failure staged for persistence"
    );
    // ...but its messages are adopted so the prompt persists in order,
    // and the retry continues from the adopted tail instead of resending.
    assert_eq!(chat.messages, vec![ChatMessage::user("hi")]);
    let failed = chat.failed_turn.as_ref().expect("retry preserved");
    assert!(failed.prepared.is_empty());
    assert_eq!(failed.turn_start, 0);
    assert_eq!(failed.checkpoint_len, 1);
    assert!(failed.retry_allowed);
    // Polling surfaces nothing further from the severed channels.
    assert!(!chat.poll_events());
    assert_eq!(
        chat.entries
            .iter()
            .filter(|entry| {
                entry.kind == ChatEntryKind::ResponseFooter && entry.text.contains("boom")
            })
            .count(),
        1
    );
}

#[test]
fn stale_queued_retry_drops_instead_of_firing_empty_turn() {
    let mut chat = ChatModel::new(Arc::new(NoopBackend), Vec::new(), ChatConfig::default());
    // "/retry" queued, but the retryable turn was resolved elsewhere and
    // no prepared turn exists: there is nothing to run.
    chat.pending_input = Some("retry".into());
    chat.pending_turn = None;
    chat.failed_turn = None;

    chat.poll_events();

    assert!(!chat.agent_busy);
    assert!(chat.pending_input.is_none());
    assert!(
        chat.notifications
            .iter()
            .any(|notice| notice.text.contains("Nothing to retry"))
    );
}

/// Records what each turn asked for; the turn itself never answers.
#[derive(Default)]
struct RecordsTurnChoice(
    std::sync::Mutex<
        Vec<(
            Option<String>,
            Option<koteli_shared::reasoning::ReasoningEffort>,
        )>,
    >,
);

impl crate::model::chat::TurnLauncher for RecordsTurnChoice {
    fn launch(&self, request: crate::model::chat::TurnRequest) -> crate::model::chat::TurnStream {
        self.0
            .lock()
            .unwrap()
            .push((request.model_profile, request.config.reasoning_effort));
        let (_events_tx, events) = mpsc::channel(1);
        let (_result_tx, result) = tokio::sync::oneshot::channel();
        crate::model::chat::TurnStream {
            events,
            result,
            task: tokio::spawn(async {}),
            run: Default::default(),
        }
    }
}

/// Records each turn's unattended mode, as the daemon's launcher would
/// send it; turns it starts outlive the client.
#[derive(Default)]
struct RecordsUnattended(std::sync::Mutex<Vec<Option<koteli_protocol::UnattendedMode>>>);

impl crate::model::chat::TurnLauncher for RecordsUnattended {
    fn launch(&self, request: crate::model::chat::TurnRequest) -> crate::model::chat::TurnStream {
        self.0.lock().unwrap().push(request.unattended);
        let (_events_tx, events) = mpsc::channel(1);
        let (_result_tx, result) = tokio::sync::oneshot::channel();
        crate::model::chat::TurnStream {
            events,
            result,
            task: tokio::spawn(async {}),
            run: Default::default(),
        }
    }

    fn outlives_client(&self) -> bool {
        true
    }
}

/// Records each turn's skill, as the daemon's launcher would send it.
#[derive(Default)]
struct RecordsSkill(std::sync::Mutex<Vec<Option<String>>>);

impl crate::model::chat::TurnLauncher for RecordsSkill {
    fn launch(&self, request: crate::model::chat::TurnRequest) -> crate::model::chat::TurnStream {
        self.0.lock().unwrap().push(request.skill);
        let (_events_tx, events) = mpsc::channel(1);
        let (_result_tx, result) = tokio::sync::oneshot::channel();
        crate::model::chat::TurnStream {
            events,
            result,
            task: tokio::spawn(async {}),
            run: Default::default(),
        }
    }
}

/// A `/<name>` line's skill goes with its own turn, and the next turn has none.
#[tokio::test]
async fn a_skill_goes_with_its_own_turn_only() {
    let launcher = Arc::new(RecordsSkill::default());
    let mut chat = ChatModel::with_launcher(launcher.clone(), Vec::new(), ChatConfig::default());

    assert!(chat.send_prepared(
        PreparedChatTurn::text("/release 0.2.0".into()).with_skill("release".into())
    ));
    chat.poll_events();
    chat.agent_busy = false;
    assert!(chat.send_prepared(PreparedChatTurn::text("thanks".into())));
    chat.poll_events();

    assert_eq!(
        *launcher.0.lock().unwrap(),
        [Some("release".to_owned()), None]
    );
}

/// `/unattended automate` is sent with the next turn only, and shown;
/// an unknown mode and an in-process tab are refused.
#[tokio::test]
async fn unattended_is_sent_once_with_the_next_turn() {
    use koteli_protocol::UnattendedMode;
    let launcher = Arc::new(RecordsUnattended::default());
    let mut chat = ChatModel::with_launcher(launcher.clone(), Vec::new(), ChatConfig::default());
    assert_eq!(chat.unattended_label(), "the daemon's default");

    chat.unattended_command(" automate");
    assert_eq!(chat.unattended_label(), "automate from the next turn");
    assert!(chat.send_prepared(PreparedChatTurn::text("first".into())));
    chat.poll_events();
    chat.agent_busy = false;
    assert!(chat.send_prepared(PreparedChatTurn::text("second".into())));
    chat.poll_events();

    assert_eq!(
        *launcher.0.lock().unwrap(),
        [Some(UnattendedMode::Automate), None]
    );
    assert_eq!(chat.unattended_label(), "automate");

    chat.unattended_command("never");
    assert_eq!(chat.unattended, Some(UnattendedMode::Automate));
    assert!(
        chat.notifications
            .last()
            .is_some_and(|notice| notice.text.contains("Usage: /unattended"))
    );

    let mut local = ChatModel::new(Arc::new(NoopBackend), Vec::new(), ChatConfig::default());
    local.unattended_command("wait");
    assert_eq!(local.unattended_next, None);
    assert!(
        local
            .notifications
            .last()
            .is_some_and(|notice| notice.text.contains("needs the daemon"))
    );
}

#[tokio::test]
async fn a_turn_carries_the_chats_model_choice_across_an_agent_switch() {
    use crate::model::chat::ModelChoice;
    use koteli_shared::reasoning::ReasoningEffort;

    let launcher = Arc::new(RecordsTurnChoice::default());
    let mut chat = ChatModel::with_launcher(launcher.clone(), Vec::new(), ChatConfig::default());
    chat.model_choice = ModelChoice {
        profile: Some("powerful".into()),
        model: Some("large".into()),
        model_id: None,
        effort: Some(ReasoningEffort::High),
    };
    // An agent switch rebuilds the config; the choice must survive it.
    chat.switch_agent(
        launcher.clone(),
        Vec::new(),
        ChatConfig::default(),
        "small".into(),
    );

    assert!(chat.send_prepared(PreparedChatTurn::text("hello".into())));
    chat.poll_events();

    assert_eq!(
        *launcher.0.lock().unwrap(),
        [(Some("powerful".to_string()), Some(ReasoningEffort::High))]
    );
    assert_eq!(chat.model_display(), "large · high");
}

#[test]
fn sending_local_turn_resumes_stopped_observation() {
    let mut chat = ChatModel::new(Arc::new(NoopBackend), Vec::new(), ChatConfig::default());
    chat.live_observation_stopped = true;
    chat.live_observation_suppressed_until = Some(Instant::now() + Duration::from_secs(4));

    assert!(chat.send_prepared(PreparedChatTurn::text("resume".into())));

    assert!(!chat.live_observation_stopped);
    assert_eq!(chat.live_observation_suppressed_until, None);
}

#[test]
fn done_event_stages_durable_turn_footer() {
    let mut chat = ChatModel::new(Arc::new(NoopBackend), Vec::new(), ChatConfig::default());
    let (tx, rx) = mpsc::channel(CHAT_EVENT_CHANNEL_CAPACITY);
    chat.event_rx = rx;
    chat.model_name = "qwen-3".into();
    chat.current_agent = crate::model::chat::AgentType::Plan;
    chat.agent_busy = true;
    chat.thinking_started_at = Some(Instant::now());

    tx.try_send(ChatEvent::Done).unwrap();
    assert!(chat.poll_events());

    assert_eq!(
        chat.entries
            .iter()
            .filter(|entry| entry.kind == ChatEntryKind::ResponseFooter)
            .count(),
        1
    );
    assert_eq!(chat.pending_turn_footers().len(), 1);
    let footer = &chat.pending_turn_footers()[0];
    assert_eq!(footer.agent, "Plan");
    assert_eq!(footer.model, "qwen-3");
    assert!(footer.status.is_none());
    assert_eq!(footer.after_local_count, chat.messages.len());
    assert_eq!(footer.footer_text(), chat.entries.last().unwrap().text);
}

#[test]
fn error_event_stages_durable_turn_footer_with_status() {
    let mut chat = ChatModel::new(Arc::new(NoopBackend), Vec::new(), ChatConfig::default());
    let (tx, rx) = mpsc::channel(CHAT_EVENT_CHANNEL_CAPACITY);
    chat.event_rx = rx;
    chat.model_name = "qwen-3".into();
    chat.agent_busy = true;
    chat.thinking_started_at = Some(Instant::now());

    tx.try_send(ChatEvent::Error(koteli_core::chat::ChatFailure::invalid(
        "boom",
    )))
    .unwrap();
    assert!(chat.poll_events());

    assert_eq!(chat.pending_turn_footers().len(), 1);
    let footer = &chat.pending_turn_footers()[0];
    assert!(footer.status.as_deref().unwrap().starts_with("error:"));
    assert!(chat.entries.last().unwrap().text.contains("error:"));
}

#[test]
fn interrupted_error_maps_to_canonical_interrupted_status() {
    let mut chat = ChatModel::new(Arc::new(NoopBackend), Vec::new(), ChatConfig::default());
    let (tx, rx) = mpsc::channel(CHAT_EVENT_CHANNEL_CAPACITY);
    chat.event_rx = rx;
    chat.model_name = "qwen-3".into();
    chat.agent_busy = true;
    chat.thinking_started_at = Some(Instant::now());

    tx.try_send(ChatEvent::Error(koteli_core::chat::ChatFailure::invalid(
        "chat session interrupted",
    )))
    .unwrap();
    assert!(chat.poll_events());

    assert_eq!(chat.pending_turn_footers().len(), 1);
    let footer = &chat.pending_turn_footers()[0];
    assert_eq!(footer.status.as_deref(), Some("interrupted"));
    assert!(chat.entries.last().unwrap().text.ends_with("interrupted"));
}

#[test]
fn interrupt_stages_durable_turn_footer() {
    let mut chat = ChatModel::new(Arc::new(NoopBackend), Vec::new(), ChatConfig::default());
    chat.agent_busy = true;
    chat.model_name = "qwen-3".into();
    chat.thinking_started_at = Some(Instant::now());

    chat.interrupt();

    assert_eq!(chat.pending_turn_footers().len(), 1);
    let footer = &chat.pending_turn_footers()[0];
    assert_eq!(footer.status.as_deref(), Some("interrupted"));
    assert!(chat.entries.last().unwrap().text.ends_with("interrupted"));
    // Local-only turns never had a remote session: no suppression.
    assert!(!chat.live_observation_stopped);
    assert!(chat.live_observation_suppressed_until.is_none());
}

#[test]
fn remote_interrupt_pauses_auto_reobservation() {
    let mut chat = ChatModel::new(Arc::new(NoopBackend), Vec::new(), ChatConfig::default());
    chat.agent_busy = true;
    chat.remote_observation = true;
    chat.model_name = "qwen-3".into();
    chat.thinking_started_at = Some(Instant::now());

    chat.interrupt();

    // Pauses auto re-observation so the monitor doesn't re-attach to the
    // dying daemon session (transcript flash + replayed footer).
    assert!(chat.live_observation_stopped);
    assert!(chat.live_observation_suppressed_until.is_some());
}

#[test]
fn interrupt_merges_prompt_into_history_and_stages_retry() {
    let mut chat = ChatModel::new(Arc::new(NoopBackend), Vec::new(), ChatConfig::default());
    chat.messages.push(ChatMessage::assistant("prior answer"));
    chat.model_name = "qwen-3".into();
    chat.agent_busy = true;
    chat.active_turn_had_tool = false;
    chat.active_failed_turn = Some(koteli_core::chat::FailedTurn::prepared(
        vec![ChatMessage::user("interrupted prompt")],
        1,
    ));
    chat.thinking_started_at = Some(Instant::now());

    chat.interrupt();

    // The prompt joins history immediately so later turns complete
    // around it and reopen renders it; the sidecar still offers retry.
    assert_eq!(chat.messages.len(), 2);
    assert_eq!(chat.messages[1].content, "interrupted prompt");
    assert_eq!(
        chat.pending_retry_turn(),
        Some([ChatMessage::user("interrupted prompt")].as_slice())
    );
    assert!(chat.retry_turn_needs_sync());
    // The interruption footer anchors after the merged prompt.
    assert_eq!(chat.pending_turn_footers().len(), 1);
    assert_eq!(chat.pending_turn_footers()[0].after_local_count, 2);
    assert_eq!(
        chat.pending_turn_footers()[0].status.as_deref(),
        Some("interrupted")
    );
    // Retry stays available in-session, continuing from the tail.
    chat.retry_last_input();
    assert!(chat.has_queued_turn());
}

#[test]
fn second_interrupt_keeps_staged_retry_without_rewriting_it() {
    use koteli_core::chat::FailedTurn;

    let mut chat = ChatModel::new(Arc::new(NoopBackend), Vec::new(), ChatConfig::default());
    // State after a merged interrupt + sync: prompt in history,
    // checkpoint retry, sidecar already on disk.
    chat.messages.push(ChatMessage::user("first prompt"));
    chat.failed_turn = Some(FailedTurn {
        prepared: Vec::new(),
        turn_start: 0,
        checkpoint_len: 1,
        retry_allowed: false,
    });
    chat.set_pending_retry_turn(Some(vec![ChatMessage::user("first prompt")]), false);
    chat.mark_retry_turn_synced();
    // Its retry starts and is interrupted again before any output.
    chat.agent_busy = true;
    chat.active_failed_turn = Some(FailedTurn {
        prepared: Vec::new(),
        turn_start: 0,
        checkpoint_len: 1,
        retry_allowed: false,
    });
    chat.thinking_started_at = Some(Instant::now());

    chat.interrupt();

    // The staged retry (including its safety flag) survives instead of
    // being cleared, with no redundant rewrite queued.
    assert_eq!(
        chat.pending_retry_turn(),
        Some([ChatMessage::user("first prompt")].as_slice())
    );
    assert!(!chat.pending_retry_allowed());
    assert!(!chat.retry_turn_needs_sync());
    // A second interrupted marker is still recorded.
    assert_eq!(chat.pending_turn_footers().len(), 1);
    assert_eq!(
        chat.pending_turn_footers()[0].status.as_deref(),
        Some("interrupted")
    );
    // And the retry still works from the existing tail.
    chat.retry_last_input();
    assert!(chat.has_queued_turn());
}

#[test]
fn repeated_interrupts_keep_each_footer_after_its_prompt() {
    let mut chat = ChatModel::new(Arc::new(NoopBackend), Vec::new(), ChatConfig::default());
    chat.model_name = "qwen-3".into();
    // First interrupted turn merges its prompt; footer anchors after it.
    chat.agent_busy = true;
    chat.active_failed_turn = Some(koteli_core::chat::FailedTurn::prepared(
        vec![ChatMessage::user("h")],
        0,
    ));
    chat.thinking_started_at = Some(Instant::now());
    chat.interrupt();
    assert_eq!(chat.messages.len(), 1);
    assert_eq!(chat.pending_turn_footers()[0].after_local_count, 1);

    // Second interrupted turn: the earlier footer must NOT shift.
    chat.agent_busy = true;
    chat.active_failed_turn = Some(koteli_core::chat::FailedTurn::prepared(
        vec![ChatMessage::user("e")],
        1,
    ));
    chat.thinking_started_at = Some(Instant::now());
    chat.interrupt();

    assert_eq!(chat.messages.len(), 2);
    let anchors: Vec<usize> = chat
        .pending_turn_footers()
        .iter()
        .map(|footer| footer.after_local_count)
        .collect();
    assert_eq!(anchors, vec![1, 2]);
}

#[test]
fn interrupt_after_tool_merges_prompt_but_marks_retry_uncertain() {
    let mut chat = ChatModel::new(Arc::new(NoopBackend), Vec::new(), ChatConfig::default());
    chat.agent_busy = true;
    chat.active_turn_had_tool = true;
    chat.active_failed_turn = Some(koteli_core::chat::FailedTurn::prepared(
        vec![ChatMessage::user("risky prompt")],
        0,
    ));
    chat.thinking_started_at = Some(Instant::now());

    chat.interrupt();

    assert_eq!(chat.messages.len(), 1);
    assert_eq!(chat.messages[0].content, "risky prompt");
    assert_eq!(
        chat.pending_retry_turn(),
        Some([ChatMessage::user("risky prompt")].as_slice())
    );
    assert_eq!(
        chat.pending_turn_footers()[0].status.as_deref(),
        Some("interrupted")
    );
}

// Local copy of the shared failing backend: `update::chat::test_support`
// is not visible from this module.
struct FailBackend;

#[async_trait]
impl ChatBackend for FailBackend {
    async fn chat(
        &self,
        _messages: &[ChatMessage],
        _system_prompt: Option<&str>,
        _tools: &[ToolDef],
    ) -> Result<ChatResponse, koteli_core::chat::ChatFailure> {
        Err(koteli_core::chat::ChatFailure::invalid("boom"))
    }
}

#[tokio::test]
async fn error_truncated_turn_stages_retry_sidecar_for_reopen() {
    let mut chat = ChatModel::new(Arc::new(FailBackend), Vec::new(), ChatConfig::default());
    chat.model_name = "qwen-3".into();
    chat.send("failing prompt".into());

    for _ in 0..100 {
        tokio::task::yield_now().await;
        chat.poll_events();
        if !chat.agent_busy {
            break;
        }
    }

    assert!(!chat.agent_busy);
    // The agent truncated back to the turn start; the prompt then joins
    // history (as on interrupt) and is still staged for the sidecar.
    assert_eq!(chat.messages, vec![ChatMessage::user("failing prompt")]);
    assert_eq!(
        chat.pending_retry_turn(),
        Some([ChatMessage::user("failing prompt")].as_slice())
    );
    assert!(chat.retry_turn_needs_sync());
    assert_eq!(chat.pending_turn_footers().len(), 1);
    let footer = &chat.pending_turn_footers()[0];
    assert!(footer.status.as_deref().unwrap().starts_with("error:"));
    // The error footer anchors after its prompt, never before it.
    assert_eq!(footer.after_local_count, 1);
    // Retry stays available without duplicating the prompt.
    chat.retry_last_input();
    assert!(chat.has_queued_turn());
    for _ in 0..100 {
        tokio::task::yield_now().await;
        chat.poll_events();
        if !chat.agent_busy && !chat.has_queued_turn() {
            break;
        }
    }
    assert_eq!(
        chat.messages
            .iter()
            .filter(|message| message.content == "failing prompt")
            .count(),
        1,
        "retry must not resend the merged prompt"
    );
}

#[test]
fn send_stages_write_ahead_retry_before_worker_starts() {
    let mut chat = ChatModel::new(Arc::new(NoopBackend), Vec::new(), ChatConfig::default());

    // No poll: the worker never starts and no output exists, yet the
    // prompt is already staged for the sidecar.
    chat.send("queued prompt".into());

    assert!(chat.has_queued_turn());
    assert!(!chat.agent_busy);
    assert_eq!(
        chat.pending_retry_turn(),
        Some([ChatMessage::user("queued prompt")].as_slice())
    );
    assert!(chat.retry_turn_needs_sync());
}

#[test]
fn sending_new_turn_replaces_staged_retry_with_write_ahead() {
    let mut chat = ChatModel::new(Arc::new(NoopBackend), Vec::new(), ChatConfig::default());
    chat.agent_busy = true;
    chat.active_failed_turn = Some(koteli_core::chat::FailedTurn::prepared(
        vec![ChatMessage::user("old prompt")],
        0,
    ));
    chat.thinking_started_at = Some(Instant::now());

    chat.interrupt();
    assert_eq!(
        chat.pending_retry_turn(),
        Some([ChatMessage::user("old prompt")].as_slice())
    );

    // A fresh turn abandons the old retry and write-ahead stages the new
    // prompt, so even quitting before the worker starts reopens retryable.
    chat.send("new prompt".into());
    assert!(chat.has_queued_turn());
    assert_eq!(
        chat.pending_retry_turn(),
        Some([ChatMessage::user("new prompt")].as_slice())
    );
    assert!(chat.retry_turn_needs_sync());
}

#[test]
fn send_after_diverged_history_merges_abandoned_prompt() {
    let mut chat = ChatModel::new(Arc::new(NoopBackend), Vec::new(), ChatConfig::default());
    // Observation grew history past an abandoned prepared retry whose
    // prompt is absent: sending must still preserve it.
    chat.messages.push(ChatMessage::assistant("foreign answer"));
    chat.failed_turn = Some(koteli_core::chat::FailedTurn::prepared(
        vec![ChatMessage::user("lost prompt")],
        0,
    ));

    chat.send("next".into());

    assert_eq!(chat.messages.len(), 2);
    assert_eq!(chat.messages[1].content, "lost prompt");
}

#[test]
fn send_after_observed_prompt_drops_duplicate_abandon() {
    let mut chat = ChatModel::new(Arc::new(NoopBackend), Vec::new(), ChatConfig::default());
    // Observation already picked the prompt up: abandoning must not
    // append it a second time.
    chat.messages.push(ChatMessage::user("same prompt"));
    chat.failed_turn = Some(koteli_core::chat::FailedTurn::prepared(
        vec![ChatMessage::user("same prompt")],
        0,
    ));

    chat.send("next".into());

    assert_eq!(chat.messages.len(), 1);
    assert_eq!(chat.messages[0].content, "same prompt");
}

#[test]
fn interrupt_merges_prompt_before_any_new_send() {
    let mut chat = ChatModel::new(Arc::new(NoopBackend), Vec::new(), ChatConfig::default());
    chat.agent_busy = true;
    chat.active_failed_turn = Some(koteli_core::chat::FailedTurn::prepared(
        vec![ChatMessage::user("first prompt")],
        0,
    ));
    chat.thinking_started_at = Some(Instant::now());

    chat.interrupt();

    // The prompt joins history at interrupt time, and the interrupted
    // footer anchors after it — never stranded at position zero.
    assert_eq!(chat.messages.len(), 1);
    assert_eq!(chat.messages[0].content, "first prompt");
    assert_eq!(chat.pending_turn_footers()[0].after_local_count, 1);
    assert_eq!(
        chat.pending_turn_footers()[0].status.as_deref(),
        Some("interrupted")
    );

    // Sending a new turn instead of retrying keeps history intact and
    // stages only the new prompt for the sidecar.
    chat.send("second prompt".into());

    assert_eq!(chat.messages.len(), 1);
    assert_eq!(chat.messages[0].content, "first prompt");
    assert_eq!(chat.pending_turn_footers()[0].after_local_count, 1);
    assert_eq!(
        chat.pending_retry_turn(),
        Some([ChatMessage::user("second prompt")].as_slice())
    );
}

/// Drive one turn to completion through the event channel, as a worker
/// would: user entry, streamed events, then `Done` with its result.
fn close_scripted_turn(
    chat: &mut ChatModel,
    prompt: &str,
    events: Vec<ChatEvent>,
    messages: Vec<ChatMessage>,
) {
    chat.entries.push(ChatEntry {
        kind: ChatEntryKind::UserMessage,
        text: prompt.into(),
        action: None,
    });
    let (event_tx, event_rx) = mpsc::channel(CHAT_EVENT_CHANNEL_CAPACITY);
    let (result_tx, result_rx) = tokio::sync::oneshot::channel();
    chat.event_rx = event_rx;
    chat.result_rx = result_rx;
    chat.agent_busy = true;
    for event in events {
        event_tx.try_send(event).unwrap();
    }
    event_tx.try_send(ChatEvent::Done).unwrap();
    let _ = result_tx.send(AgentTurnResult {
        session_id: None,
        messages,
        failed_turn: None,
    });
    chat.poll_events();
    assert!(!chat.agent_busy, "scripted turn must close: {prompt}");
}

fn prompts_and_footers(chat: &ChatModel) -> Vec<String> {
    chat.entries
        .iter()
        .filter_map(|entry| match entry.kind {
            ChatEntryKind::UserMessage => Some(format!("user:{}", entry.text)),
            ChatEntryKind::ResponseFooter => Some("footer".to_string()),
            _ => None,
        })
        .collect()
}

fn footer_count(chat: &ChatModel) -> usize {
    chat.entries
        .iter()
        .filter(|entry| entry.kind == ChatEntryKind::ResponseFooter)
        .count()
}

#[test]
fn late_worker_terminal_after_interrupt_does_not_close_the_turn_twice() {
    let mut chat = ChatModel::new(Arc::new(NoopBackend), Vec::new(), ChatConfig::default());
    chat.model_name = "qwen-3".into();
    let (event_tx, event_rx) = mpsc::channel(CHAT_EVENT_CHANNEL_CAPACITY);
    let (result_tx, result_rx) = tokio::sync::oneshot::channel();
    chat.event_rx = event_rx;
    chat.result_rx = result_rx;
    chat.agent_busy = true;
    chat.active_failed_turn = Some(FailedTurn::prepared(vec![ChatMessage::user("q")], 0));
    chat.thinking_started_at = Some(Instant::now());
    // The worker finished (or streamed more) between the last poll and
    // the interrupt: its events are still queued behind the abort.
    event_tx.try_send(ChatEvent::Token("late".into())).unwrap();
    event_tx.try_send(ChatEvent::Done).unwrap();
    let _ = result_tx.send(AgentTurnResult {
        session_id: None,
        messages: vec![ChatMessage::user("q"), ChatMessage::assistant("late")],
        failed_turn: None,
    });

    chat.interrupt();
    chat.poll_events();

    assert_eq!(footer_count(&chat), 1, "{:?}", prompts_and_footers(&chat));
    assert_eq!(chat.pending_turn_footers().len(), 1);
    assert_eq!(
        chat.pending_turn_footers()[0].status.as_deref(),
        Some("interrupted")
    );
    assert!(
        chat.entries.iter().all(|entry| entry.text != "late"),
        "queued tokens must not land below the marker"
    );
    assert_eq!(
        chat.entries.last().unwrap().kind,
        ChatEntryKind::ResponseFooter
    );
}

#[test]
fn terminal_events_close_only_an_open_turn_and_only_once() {
    let mut chat = ChatModel::new(Arc::new(NoopBackend), Vec::new(), ChatConfig::default());
    let (event_tx, event_rx) = mpsc::channel(CHAT_EVENT_CHANNEL_CAPACITY);
    chat.event_rx = event_rx;
    // No open turn: nothing to close.
    event_tx.try_send(ChatEvent::Done).unwrap();
    chat.poll_events();
    assert_eq!(footer_count(&chat), 0);

    // Error and Done for the same turn (result not landed yet): the
    // first terminal wins, the second must not stack another footer.
    let (result_tx, result_rx) = tokio::sync::oneshot::channel();
    chat.result_rx = result_rx;
    chat.agent_busy = true;
    event_tx
        .try_send(ChatEvent::Error(koteli_core::chat::ChatFailure::invalid(
            "boom",
        )))
        .unwrap();
    event_tx.try_send(ChatEvent::Done).unwrap();
    chat.poll_events();
    assert!(chat.agent_busy, "waits for the worker result");
    let _ = result_tx.send(AgentTurnResult {
        session_id: None,
        messages: Vec::new(),
        failed_turn: None,
    });
    chat.poll_events();

    assert!(!chat.agent_busy);
    assert_eq!(footer_count(&chat), 1);
    let footer = &chat.entries.last().unwrap().text;
    assert!(
        footer.contains("|error: ") && footer.contains("boom"),
        "{footer}"
    );
}

#[test]
fn refused_continuation_after_remote_cancel_renders_interrupted() {
    let mut chat = ChatModel::new(Arc::new(NoopBackend), Vec::new(), ChatConfig::default());
    let (event_tx, event_rx) = mpsc::channel(CHAT_EVENT_CHANNEL_CAPACITY);
    let (result_tx, result_rx) = tokio::sync::oneshot::channel();
    chat.event_rx = event_rx;
    chat.result_rx = result_rx;
    chat.agent_busy = true;
    // Another client cancelled while this TUI ran tools: the tool loop's
    // next provider call is refused at the daemon session boundary.
    event_tx
        .try_send(ChatEvent::Error(koteli_core::chat::ChatFailure::invalid(
            "conversation interrupted",
        )))
        .unwrap();
    let _ = result_tx.send(AgentTurnResult {
        session_id: None,
        messages: Vec::new(),
        failed_turn: None,
    });
    chat.poll_events();

    assert_eq!(
        chat.pending_turn_footers()[0].status.as_deref(),
        Some("interrupted")
    );
}

#[tokio::test]
async fn attach_after_live_tool_turns_keeps_each_footer_after_its_turn() {
    use koteli_core::tool::ToolCall;

    let mut chat = ChatModel::new(Arc::new(NoopBackend), Vec::new(), ChatConfig::default());
    let mut with_tools = ChatMessage::assistant_with_tool_calls(
        "checking",
        vec![ToolCall {
            id: "call-1".into(),
            name: "read_file".into(),
            args: serde_json::json!({}),
        }],
    );
    with_tools.reasoning = "plan".into();
    let first_turn = vec![
        ChatMessage::user("first"),
        with_tools,
        ChatMessage::tool("call-1", "ok"),
        ChatMessage::assistant("answer one"),
    ];
    // Live rendering differs from a rebuild (streamed reasoning and
    // pre-tool content are separate rows live, one thought rebuilt), so
    // any entry-count placement drifts the footer into the next turn.
    close_scripted_turn(
        &mut chat,
        "first",
        vec![
            ChatEvent::ThoughtDelta("plan".into()),
            ChatEvent::Token("checking".into()),
            ChatEvent::ToolCallMade {
                id: "call-1".into(),
                name: "read_file".into(),
                args: serde_json::json!({}),
            },
            ChatEvent::ToolSuccess {
                id: "call-1".into(),
                output: "ok".into(),
            },
            ChatEvent::Token("answer one".into()),
        ],
        first_turn.clone(),
    );
    let mut both_turns = first_turn;
    both_turns.push(ChatMessage::user("second"));
    both_turns.push(ChatMessage::assistant("answer two"));
    close_scripted_turn(
        &mut chat,
        "second",
        vec![ChatEvent::Token("answer two".into())],
        both_turns.clone(),
    );

    // Another client starts a third turn on the same conversation.
    let mut observed = both_turns;
    observed.push(ChatMessage::user("third"));
    let (_event_tx, event_rx) = mpsc::channel(CHAT_EVENT_CHANNEL_CAPACITY);
    let (_result_tx, result_rx) = tokio::sync::oneshot::channel();
    chat.observe_remote_turn(observed, event_rx, result_rx, tokio::spawn(async {}));

    assert_eq!(
        prompts_and_footers(&chat),
        vec![
            "user:first".to_string(),
            "footer".into(),
            "user:second".into(),
            "footer".into(),
            "user:third".into(),
        ]
    );
}

#[tokio::test]
async fn observe_remote_turn_keeps_existing_footers_after_their_turns() {
    use crate::session::{StoredMessage, StoredTurnFooter};

    let timestamp = chrono::Utc::now();
    let stored_message = |message: ChatMessage| StoredMessage {
        timestamp,
        message,
        agent: "Ask".into(),
        model: "qwen-3".into(),
        token_usage: 0,
    };
    let stored_footer = |after_message_count: usize| StoredTurnFooter {
        after_message_count,
        agent: "Ask".into(),
        model: "qwen-3".into(),
        elapsed: "1s".into(),
        status: None,
        log: Vec::new(),
        tool_durations_ms: Default::default(),
    };
    let live_messages = vec![
        ChatMessage::user("first"),
        ChatMessage::assistant("answer one"),
        ChatMessage::user("second"),
        ChatMessage::assistant("answer two"),
    ];
    let mut chat = ChatModel::new(Arc::new(NoopBackend), Vec::new(), ChatConfig::default());
    chat.restore_session(
        live_messages
            .clone()
            .into_iter()
            .map(stored_message)
            .collect(),
        0,
        None,
        None,
        vec![stored_footer(2), stored_footer(4)],
        0,
    );
    let order_before: Vec<String> = chat
        .entries
        .iter()
        .filter_map(|entry| match entry.kind {
            ChatEntryKind::UserMessage => Some(format!("user:{}", entry.text)),
            ChatEntryKind::ResponseFooter => Some("footer".to_string()),
            _ => None,
        })
        .collect();
    assert_eq!(
        order_before,
        vec![
            "user:first".to_string(),
            "footer".to_string(),
            "user:second".to_string(),
            "footer".to_string(),
        ],
        "precondition: restored footers interleave"
    );

    // Attach to the same live transcript: the already-placed markers
    // must not be ripped out and stacked at the session bottom.
    let (_event_tx, event_rx) = mpsc::channel(CHAT_EVENT_CHANNEL_CAPACITY);
    let (_result_tx, result_rx) = tokio::sync::oneshot::channel();
    let task = tokio::spawn(async {});
    chat.observe_remote_turn(live_messages, event_rx, result_rx, task);

    let order_after: Vec<String> = chat
        .entries
        .iter()
        .filter_map(|entry| match entry.kind {
            ChatEntryKind::UserMessage => Some(format!("user:{}", entry.text)),
            ChatEntryKind::ResponseFooter => Some("footer".to_string()),
            _ => None,
        })
        .collect();
    assert_eq!(
        order_after, order_before,
        "attaching must preserve footer placement: {order_after:?}"
    );
}

#[tokio::test]
async fn retry_after_interrupt_sends_prompt_once() {
    let mut chat = ChatModel::new(Arc::new(NoopBackend), Vec::new(), ChatConfig::default());
    chat.agent_busy = true;
    chat.active_failed_turn = Some(koteli_core::chat::FailedTurn::prepared(
        vec![ChatMessage::user("retry me")],
        0,
    ));
    chat.thinking_started_at = Some(Instant::now());

    chat.interrupt();
    // Prompt merged into history at interrupt time, sidecar staged.
    assert_eq!(chat.messages.len(), 1);
    assert_eq!(
        chat.pending_retry_turn(),
        Some([ChatMessage::user("retry me")].as_slice())
    );

    chat.retry_last_input();
    for _ in 0..100 {
        tokio::task::yield_now().await;
        chat.poll_events();
        if !chat.agent_busy {
            break;
        }
    }

    assert!(!chat.agent_busy);
    let prompts = chat
        .messages
        .iter()
        .filter(|message| message.content == "retry me")
        .count();
    assert_eq!(prompts, 1, "retried prompt must not be duplicated");
    // The completed retry clears the staged sidecar.
    assert_eq!(chat.pending_retry_turn(), None);
    assert!(chat.retry_turn_needs_sync());
}

#[tokio::test]
async fn consecutive_completed_turns_keep_each_footer_after_its_own_turn() {
    let mut chat = ChatModel::new(Arc::new(NoopBackend), Vec::new(), ChatConfig::default());
    chat.model_name = "qwen-3".into();

    for prompt in ["first prompt", "second prompt"] {
        chat.send(prompt.into());
        for _ in 0..100 {
            tokio::task::yield_now().await;
            chat.poll_events();
            if !chat.agent_busy {
                break;
            }
        }
        assert!(!chat.agent_busy, "turn must complete: {prompt}");
    }

    let order: Vec<String> = chat
        .entries
        .iter()
        .filter_map(|entry| match entry.kind {
            ChatEntryKind::UserMessage => Some(format!("user:{}", entry.text)),
            ChatEntryKind::ResponseFooter => Some(format!("footer:{}", entry.text)),
            _ => None,
        })
        .collect();
    // Each agent end-turn marks exactly one meta footer, inline after
    // its own turn — never stacked at the session bottom.
    assert_eq!(order.len(), 4, "two prompts plus two footers: {order:?}");
    assert_eq!(order[0], "user:first prompt");
    assert!(
        order[1].starts_with("footer:"),
        "first footer follows its turn: {order:?}"
    );
    assert_eq!(order[2], "user:second prompt");
    assert!(
        order[3].starts_with("footer:"),
        "second footer follows its turn: {order:?}"
    );
    assert_eq!(chat.pending_turn_footers().len(), 2);
}

/// A pane animates only what happens live: a thought folding, calls
/// settling, a prompt opening, and the turn ending, in that order.
#[test]
fn live_events_record_the_moments_a_pane_animates() {
    let mut chat = ChatModel::new(Arc::new(NoopBackend), Vec::new(), ChatConfig::default());
    let (tx, rx) = mpsc::channel(CHAT_EVENT_CHANNEL_CAPACITY);
    chat.event_rx = rx;
    chat.agent_busy = true;

    tx.try_send(ChatEvent::ThoughtDelta("checking".into()))
        .unwrap();
    chat.poll_events();
    tx.try_send(ChatEvent::ThoughtCompleted {
        text: "checking".into(),
        duration: Duration::from_secs(1),
    })
    .unwrap();
    for (id, name) in [("call-a", "read_file"), ("call-b", "bash")] {
        tx.try_send(ChatEvent::ToolCallMade {
            id: id.into(),
            name: name.into(),
            args: serde_json::json!({}),
        })
        .unwrap();
    }
    chat.poll_events();
    tx.try_send(ChatEvent::ToolSuccess {
        id: "call-a".into(),
        output: "read".into(),
    })
    .unwrap();
    tx.try_send(ChatEvent::ToolError {
        id: "call-b".into(),
        name: "bash".into(),
        error: "exit 1".into(),
    })
    .unwrap();
    let (response, _answer) = tokio::sync::oneshot::channel();
    tx.try_send(ChatEvent::ConfirmRequest {
        id: "call-c".into(),
        name: "bash".into(),
        details: "rm -r build".into(),
        response,
    })
    .unwrap();
    chat.poll_events();
    assert_eq!(chat.unseen_turn, None, "not before the turn ends");
    tx.try_send(ChatEvent::Done).unwrap();
    chat.poll_events();

    let footer = chat.entries.len() - 1;
    assert_eq!(chat.entries[footer].kind, ChatEntryKind::ResponseFooter);
    assert_eq!(
        chat.moments.take(),
        vec![
            ChatMoment::EntryArrived { entry: 0 },
            ChatMoment::ThoughtFolded { entry: 0 },
            ChatMoment::EntryArrived { entry: 1 },
            ChatMoment::EntryArrived { entry: 2 },
            ChatMoment::CallSettled {
                entry: 1,
                succeeded: true
            },
            ChatMoment::CallSettled {
                entry: 2,
                succeeded: false
            },
            ChatMoment::PromptOpened,
            ChatMoment::TurnEnded {
                footer,
                mark: TurnMark::Completed
            },
        ]
    );
    assert_eq!(chat.unseen_turn, Some(TurnMark::Completed));
}

#[test]
fn a_failed_or_interrupted_turn_ends_with_a_failed_mark() {
    let mut chat = ChatModel::new(Arc::new(NoopBackend), Vec::new(), ChatConfig::default());
    let (tx, rx) = mpsc::channel(CHAT_EVENT_CHANNEL_CAPACITY);
    chat.event_rx = rx;
    chat.agent_busy = true;
    tx.try_send(ChatEvent::Error(koteli_core::chat::ChatFailure::invalid(
        "boom",
    )))
    .unwrap();
    chat.poll_events();
    assert!(matches!(
        chat.moments.take().as_slice(),
        [ChatMoment::TurnEnded {
            mark: TurnMark::Failed,
            ..
        }]
    ));
    assert_eq!(chat.unseen_turn, Some(TurnMark::Failed));

    // An interrupt cuts the running call off as failed, then ends the turn.
    let (tx, rx) = mpsc::channel(CHAT_EVENT_CHANNEL_CAPACITY);
    chat.event_rx = rx;
    tx.try_send(ChatEvent::ToolCallMade {
        id: "call-a".into(),
        name: "bash".into(),
        args: serde_json::json!({}),
    })
    .unwrap();
    chat.poll_events();
    let call = chat.entries.len() - 1;
    assert_eq!(
        chat.moments.take(),
        vec![ChatMoment::EntryArrived { entry: call }]
    );
    chat.agent_busy = true;
    chat.interrupt();
    let moments = chat.moments.take();
    assert_eq!(
        moments.first(),
        Some(&ChatMoment::CallSettled {
            entry: call,
            succeeded: false
        })
    );
    assert!(matches!(
        moments.last(),
        Some(ChatMoment::TurnEnded {
            mark: TurnMark::Failed,
            ..
        })
    ));
}

#[test]
fn a_thought_kept_open_by_details_records_no_fold() {
    let mut chat = ChatModel::new(Arc::new(NoopBackend), Vec::new(), ChatConfig::default());
    let (tx, rx) = mpsc::channel(CHAT_EVENT_CHANNEL_CAPACITY);
    chat.event_rx = rx;
    assert!(chat.toggle_all_details());
    tx.try_send(ChatEvent::ThoughtDelta("checking".into()))
        .unwrap();
    chat.poll_events();
    tx.try_send(ChatEvent::ThoughtCompleted {
        text: "checking".into(),
        duration: Duration::from_secs(1),
    })
    .unwrap();
    chat.poll_events();
    assert!(matches!(
        chat.entries[0].kind,
        ChatEntryKind::Thought { expanded: true, .. }
    ));
    assert_eq!(
        chat.moments.take(),
        vec![ChatMoment::EntryArrived { entry: 0 }],
        "it arrived, and never folded"
    );
}

/// A sent prompt and each new row arrive once, to fade in; a token added
/// to the answer already streaming is no new row.
#[tokio::test]
async fn live_rows_arrive_once_as_they_are_added() {
    let mut chat = ChatModel::new(Arc::new(NoopBackend), Vec::new(), ChatConfig::default());
    assert!(chat.send_prepared(PreparedChatTurn::text("hello".into())));
    let prompt = chat.entries.len() - 1;
    assert_eq!(chat.entries[prompt].kind, ChatEntryKind::UserMessage);
    assert_eq!(
        chat.moments.take(),
        vec![ChatMoment::EntryArrived { entry: prompt }]
    );

    let mut chat = ChatModel::new(Arc::new(NoopBackend), Vec::new(), ChatConfig::default());
    let (tx, rx) = mpsc::channel(CHAT_EVENT_CHANNEL_CAPACITY);
    chat.event_rx = rx;
    tx.try_send(ChatEvent::Token("first".into())).unwrap();
    tx.try_send(ChatEvent::Token(" and more".into())).unwrap();
    chat.poll_events();
    let answer = chat.entries.len() - 1;
    assert_eq!(chat.entries[answer].kind, ChatEntryKind::AssistantToken);
    assert_eq!(
        chat.moments.take(),
        vec![ChatMoment::EntryArrived { entry: answer }],
        "one arrival for the row, none per token"
    );
}

/// A stored session reads back settled calls and ended turns, which must
/// neither play a motion nor mark the tab.
#[test]
fn a_restored_session_records_no_moments() {
    use crate::session::{StoredMessage, StoredTurnFooter};
    use koteli_core::tool::ToolCall;

    let stored = |message: ChatMessage| StoredMessage {
        timestamp: chrono::Utc::now(),
        message,
        agent: "Ask".into(),
        model: "mock".into(),
        token_usage: 0,
    };
    let mut chat = ChatModel::new(Arc::new(NoopBackend), Vec::new(), ChatConfig::default());
    chat.restore_session(
        vec![
            stored(ChatMessage::user("read it")),
            stored(ChatMessage::assistant_with_tool_calls(
                String::new(),
                vec![ToolCall {
                    id: "call-1".into(),
                    name: "read_file".into(),
                    args: serde_json::json!({ "path": "notes.md" }),
                }],
            )),
            stored(ChatMessage::tool("call-1", "three notes")),
            stored(ChatMessage::assistant("done")),
        ],
        0,
        None,
        None,
        vec![StoredTurnFooter {
            after_message_count: 4,
            agent: "Ask".into(),
            model: "mock".into(),
            elapsed: "2s".into(),
            status: None,
            log: Vec::new(),
            tool_durations_ms: Default::default(),
        }],
        0,
    );
    assert!(
        chat.entries.iter().any(|entry| matches!(
            entry.action,
            Some(ToolActionState::Finished {
                succeeded: true,
                ..
            })
        )),
        "the restored call is settled"
    );
    assert!(
        chat.entries
            .iter()
            .any(|entry| entry.kind == ChatEntryKind::ResponseFooter)
    );
    assert!(chat.moments.take().is_empty());
    assert_eq!(chat.unseen_turn, None);
}
