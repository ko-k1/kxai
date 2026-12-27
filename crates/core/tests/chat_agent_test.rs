use std::sync::Arc;
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};

use async_trait::async_trait;
use koteli_core::chat::{
    CHAT_EVENT_CHANNEL_CAPACITY, ChatBackend, ChatConfig, ChatEvent, ChatResponse,
    ConfirmationAction, ConversationalAgent, KEPT_NOTE, STOPPED_REASON,
};
use koteli_core::chat::{ChatFailure, ChatRetryStatus, ChatStreamDelta, LlmRequestContext};
use koteli_core::tool::{
    AgentToolRuntime, ChatMessage, ChatRole, Tool, ToolCall, ToolDef, ToolResult, TurnTransaction,
};
use koteli_shared::error::ProviderErrorKind;
use serde_json::{Value, json};
use tokio::sync::mpsc;

struct TestBackend {
    tool_name: &'static str,
}

impl TestBackend {
    fn new() -> Self {
        Self { tool_name: "echo" }
    }
    fn with_tool(tool_name: &'static str) -> Self {
        Self { tool_name }
    }
}

#[async_trait]
impl ChatBackend for TestBackend {
    async fn chat(
        &self,
        messages: &[ChatMessage],
        _system_prompt: Option<&str>,
        _tools: &[ToolDef],
    ) -> Result<ChatResponse, ChatFailure> {
        let last = messages.last().map(|m| m.content.as_str()).unwrap_or("");
        if last.contains("tool") {
            let call_count = if last.contains("two tools") { 2 } else { 1 };
            Ok(ChatResponse {
                content: "The result was: ".into(),
                reasoning: String::new(),
                reasoning_signature: None,
                provider_state: None,
                tool_calls: (1..=call_count)
                    .map(|index| ToolCall {
                        id: format!("call_{index}"),
                        name: self.tool_name.into(),
                        args: json!({"text": "hello world"}),
                    })
                    .collect(),
                token_usage: 0,
                telemetry: None,
            })
        } else {
            Ok(ChatResponse {
                content: format!("response to: {last}"),
                reasoning: String::new(),
                reasoning_signature: None,
                provider_state: None,
                tool_calls: Vec::new(),
                token_usage: 0,
                telemetry: None,
            })
        }
    }
}

struct EchoTool;

#[async_trait]
impl Tool for EchoTool {
    fn def(&self) -> ToolDef {
        ToolDef {
            name: "echo".into(),
            description: "echoes text back".into(),
            input_schema: json!({
                "type": "object",
                "properties": {
                    "text": { "type": "string" }
                },
                "required": ["text"]
            }),
            is_destructive: false,
        }
    }

    async fn call(&self, args: Value) -> ToolResult {
        let text = args.get("text").and_then(|v| v.as_str()).unwrap_or("");
        ToolResult::Text(format!("echo: {text}"))
    }
}

struct DestructiveTool;

#[async_trait]
impl Tool for DestructiveTool {
    fn def(&self) -> ToolDef {
        ToolDef {
            name: "destroy".into(),
            description: "a destructive tool".into(),
            input_schema: json!({
                "type": "object",
                "properties": {
                    "target": { "type": "string" }
                },
                "required": ["target"]
            }),
            is_destructive: true,
        }
    }

    async fn call(&self, args: Value) -> ToolResult {
        let target = args.get("target").and_then(|v| v.as_str()).unwrap_or("");
        ToolResult::Text(format!("destroyed {target}"))
    }
}

struct AskAgentOrderingBackend {
    calls: AtomicUsize,
}

impl AskAgentOrderingBackend {
    fn new() -> Self {
        Self {
            calls: AtomicUsize::new(0),
        }
    }

    fn calls(&self) -> usize {
        self.calls.load(Ordering::SeqCst)
    }
}

#[async_trait]
impl ChatBackend for AskAgentOrderingBackend {
    async fn chat(
        &self,
        messages: &[ChatMessage],
        _system_prompt: Option<&str>,
        _tools: &[ToolDef],
    ) -> Result<ChatResponse, ChatFailure> {
        match self.calls.fetch_add(1, Ordering::SeqCst) {
            0 => Ok(ChatResponse {
                content: "I need to run destroy".into(),
                reasoning: String::new(),
                reasoning_signature: None,
                provider_state: None,
                tool_calls: vec![ToolCall {
                    id: "call_destroy".into(),
                    name: "destroy".into(),
                    args: json!({"target": "tmp"}),
                }],
                token_usage: 0,
                telemetry: None,
            }),
            1 => {
                assert_eq!(messages.len(), 4);
                assert_eq!(messages[0].role, ChatRole::User);
                assert_eq!(messages[1].role, ChatRole::Assistant);
                assert_eq!(messages[1].tool_calls.len(), 1);
                assert_eq!(messages[1].tool_calls[0].id, "call_destroy");
                assert_eq!(messages[2].role, ChatRole::Tool);
                assert_eq!(messages[2].tool_call_id.as_deref(), Some("call_destroy"));
                assert!(messages[2].content.contains("error: destroy was not run"));
                assert!(messages[2].content.contains("was not run"));
                assert!(
                    messages[2]
                        .content
                        .contains("please explain before running it")
                );
                assert_eq!(messages[3].role, ChatRole::User);
                assert_eq!(messages[3].content, "please explain before running it");

                Ok(ChatResponse {
                    content: "The destructive action was not run; here is why I requested it."
                        .into(),
                    reasoning: String::new(),
                    reasoning_signature: None,
                    provider_state: None,
                    tool_calls: Vec::new(),
                    token_usage: 0,
                    telemetry: None,
                })
            }
            call => panic!("unexpected backend call {call}"),
        }
    }
}

struct ContinuationBackend {
    calls: AtomicUsize,
}

impl ContinuationBackend {
    fn new() -> Self {
        Self {
            calls: AtomicUsize::new(0),
        }
    }

    fn calls(&self) -> usize {
        self.calls.load(Ordering::SeqCst)
    }
}

#[async_trait]
impl ChatBackend for ContinuationBackend {
    async fn chat(
        &self,
        messages: &[ChatMessage],
        _system_prompt: Option<&str>,
        _tools: &[ToolDef],
    ) -> Result<ChatResponse, ChatFailure> {
        match self.calls.fetch_add(1, Ordering::SeqCst) {
            0 => Ok(ChatResponse {
                content: "using a tool".into(),
                reasoning: String::new(),
                reasoning_signature: None,
                provider_state: None,
                tool_calls: vec![ToolCall {
                    id: "call_continue".into(),
                    name: "echo".into(),
                    args: json!({"text": "hello"}),
                }],
                token_usage: 0,
                telemetry: None,
            }),
            1 => {
                assert!(messages.iter().any(|message| {
                    message.role == ChatRole::Tool
                        && message.tool_call_id.as_deref() == Some("call_continue")
                        && message.content.contains("echo: hello")
                }));
                Ok(ChatResponse {
                    content: "finished after continuation".into(),
                    reasoning: String::new(),
                    reasoning_signature: None,
                    provider_state: None,
                    tool_calls: Vec::new(),
                    token_usage: 0,
                    telemetry: None,
                })
            }
            call => panic!("unexpected backend call {call}"),
        }
    }
}

#[tokio::test]
async fn test_text_only_response() {
    let backend = Arc::new(TestBackend::new());
    let tools: Vec<Arc<dyn Tool>> = vec![Arc::new(EchoTool)];
    let config = ChatConfig::default();
    let mut agent = ConversationalAgent::new(backend, tools, config);
    let (tx, mut rx) = mpsc::channel(CHAT_EVENT_CHANNEL_CAPACITY);

    agent.process_turn("hello".into(), tx).await.unwrap();

    let mut tokens = Vec::new();
    let mut done = false;
    while let Some(event) = rx.recv().await {
        match event {
            ChatEvent::Token(t) => tokens.push(t),
            ChatEvent::Done => {
                done = true;
            }
            _ => {}
        }
    }
    let text: String = tokens.into_iter().collect();
    assert!(text.contains("response to: hello"));
    assert!(done);
}

#[tokio::test]
async fn tool_call_turn_emits_one_thought_before_multiple_calls() {
    let backend = Arc::new(TestBackend::new());
    let tools: Vec<Arc<dyn Tool>> = vec![Arc::new(EchoTool)];
    let config = ChatConfig {
        allow_destructive: true,
        max_turns: 10,
        ..ChatConfig::default()
    };
    let mut agent = ConversationalAgent::new(backend, tools.clone(), config);
    let (tx, mut rx) = mpsc::channel(CHAT_EVENT_CHANNEL_CAPACITY);

    agent
        .process_turn("use two tools".into(), tx)
        .await
        .unwrap();

    let mut events = Vec::new();
    while let Some(event) = rx.recv().await {
        events.push(event);
    }

    let thoughts = events
        .iter()
        .filter_map(|event| match event {
            ChatEvent::ThoughtCompleted { text, duration } => Some((text, duration)),
            _ => None,
        })
        .collect::<Vec<_>>();
    assert_eq!(thoughts.len(), 1);
    assert_eq!(thoughts[0].0, "The result was: ");
    assert_eq!(
        events
            .iter()
            .filter(|event| matches!(event, ChatEvent::ToolCallMade { name, .. } if name == "echo"))
            .count(),
        2
    );
    let thought_index = events
        .iter()
        .position(|event| matches!(event, ChatEvent::ThoughtCompleted { .. }))
        .unwrap();
    let first_tool_index = events
        .iter()
        .position(|event| matches!(event, ChatEvent::ToolCallMade { .. }))
        .unwrap();
    assert!(thought_index < first_tool_index);
    let final_text = events
        .iter()
        .filter_map(|event| match event {
            ChatEvent::Token(text) => Some(text.as_str()),
            _ => None,
        })
        .collect::<String>();
    assert!(final_text.contains("response to: echo: hello world"));
    assert!(!final_text.contains("The result was:"));
    assert!(agent.conversation.messages.iter().any(|message| {
        message.role == ChatRole::Assistant
            && message.content == "The result was: "
            && message.tool_calls.len() == 2
    }));
    assert!(
        events
            .iter()
            .any(|e| matches!(e, ChatEvent::ToolSuccess { .. }))
    );
    assert!(events.iter().any(|e| matches!(e, ChatEvent::Done)));
}

#[tokio::test]
async fn chat_completes_after_turn_limit_continuation() {
    let backend = Arc::new(ContinuationBackend::new());
    let agent_backend: Arc<dyn ChatBackend> = backend.clone();
    let tools: Vec<Arc<dyn Tool>> = vec![Arc::new(EchoTool)];
    // WHY two continuations: the answer comes in the second chunk, before
    // the last allowed call, which asks for text (I-100 S1).
    let config = ChatConfig {
        allow_destructive: true,
        max_turns: 1,
        max_turn_continuations: 2,
        ..ChatConfig::default()
    };
    let mut agent = ConversationalAgent::new(agent_backend, tools, config);
    let (tx, mut rx) = mpsc::channel(CHAT_EVENT_CHANNEL_CAPACITY);

    agent.process_turn("use a tool".into(), tx).await.unwrap();

    let mut tokens = Vec::new();
    let mut done = false;
    while let Some(event) = rx.recv().await {
        match event {
            ChatEvent::Token(token) => tokens.push(token),
            ChatEvent::Done => done = true,
            _ => {}
        }
    }

    let text: String = tokens.into_iter().collect();
    assert_eq!(backend.calls(), 2);
    assert!(text.contains("finished after continuation"));
    assert!(!text.contains("reached its limit"));
    assert!(done);
}

#[tokio::test]
async fn ask_agent_user_message_follows_tool_result() {
    let backend = Arc::new(AskAgentOrderingBackend::new());
    let agent_backend: Arc<dyn ChatBackend> = backend.clone();
    let tools: Vec<Arc<dyn Tool>> = vec![Arc::new(DestructiveTool)];
    let config = ChatConfig {
        allow_destructive: false,
        max_turns: 10,
        ..ChatConfig::default()
    };
    let mut agent = ConversationalAgent::new(agent_backend, tools, config);
    let (tx, mut rx) = mpsc::channel(CHAT_EVENT_CHANNEL_CAPACITY);

    let handle = tokio::spawn(async move { agent.process_turn("use the tool".into(), tx).await });

    let mut saw_confirm = false;
    while let Some(event) = rx.recv().await {
        if let ChatEvent::ConfirmRequest {
            response,
            name,
            details,
            ..
        } = event
        {
            saw_confirm = true;
            // What the call does before what the tool is for (T-499).
            assert_eq!(name, "destroy");
            assert_eq!(details, "target: tmp\n\nAbout destroy: a destructive tool");
            let _ = response.send(ConfirmationAction::AskAgent(
                "please explain before running it".into(),
            ));
        }
    }

    handle.await.unwrap().unwrap();
    assert!(saw_confirm);
    assert_eq!(backend.calls(), 2);
}

#[tokio::test]
async fn test_destructive_tool_blocked() {
    let backend = Arc::new(TestBackend::with_tool("destroy"));
    let tools: Vec<Arc<dyn Tool>> = vec![Arc::new(DestructiveTool)];
    let config = ChatConfig {
        allow_destructive: false,
        max_turns: 10,
        ..ChatConfig::default()
    };
    let mut agent = ConversationalAgent::new(backend, tools, config);
    let (tx, mut rx) = mpsc::channel(CHAT_EVENT_CHANNEL_CAPACITY);

    let handle = tokio::spawn(async move {
        agent.process_turn("use the tool".into(), tx).await.unwrap();
    });

    let mut events = Vec::new();
    while let Some(event) = rx.recv().await {
        match event {
            ChatEvent::ConfirmRequest { response, .. } => {
                let _ = response.send(ConfirmationAction::Deny);
            }
            e => events.push(e),
        }
    }

    handle.await.unwrap();

    assert!(
        events
            .iter()
            .any(|e| matches!(e, ChatEvent::ToolError { .. }))
    );
}

#[tokio::test]
async fn test_destructive_tool_allowed() {
    let backend = Arc::new(TestBackend::with_tool("destroy"));
    let tools: Vec<Arc<dyn Tool>> = vec![Arc::new(DestructiveTool)];
    let config = ChatConfig {
        allow_destructive: true,
        ..ChatConfig::default()
    };
    let mut agent = ConversationalAgent::new(backend, tools, config);
    let (tx, mut rx) = mpsc::channel(CHAT_EVENT_CHANNEL_CAPACITY);

    agent.process_turn("use the tool".into(), tx).await.unwrap();

    let mut events = Vec::new();
    while let Some(event) = rx.recv().await {
        events.push(event);
    }

    assert!(
        !events
            .iter()
            .any(|e| matches!(e, ChatEvent::ToolError { .. }))
    );
    assert!(
        events
            .iter()
            .any(|e| matches!(e, ChatEvent::ToolSuccess { .. }))
    );
}

#[tokio::test]
async fn test_unknown_tool_error() {
    let backend = Arc::new(TestBackend::new());
    let tools: Vec<Arc<dyn Tool>> = vec![]; // no tools registered
    let config = ChatConfig::default();
    let mut agent = ConversationalAgent::new(backend, tools, config);
    let (tx, mut rx) = mpsc::channel(CHAT_EVENT_CHANNEL_CAPACITY);

    let handle = tokio::spawn(async move { agent.process_turn("use the tool".into(), tx).await });

    let mut events = Vec::new();
    while let Some(event) = rx.recv().await {
        events.push(event);
    }
    handle.await.unwrap().unwrap();

    assert!(
        events
            .iter()
            .any(|e| matches!(e, ChatEvent::ToolError { name, .. } if name == "echo"))
    );
}

struct StreamingReasoningBackend;

#[async_trait]
impl ChatBackend for StreamingReasoningBackend {
    async fn chat(
        &self,
        _messages: &[ChatMessage],
        _system_prompt: Option<&str>,
        _tools: &[ToolDef],
    ) -> Result<ChatResponse, ChatFailure> {
        unreachable!("streaming path should be used")
    }

    async fn chat_with_context_stream(
        &self,
        _messages: &[ChatMessage],
        _system_prompt: Option<&str>,
        _tools: &[ToolDef],
        _request_context: &LlmRequestContext,
        stream_tx: mpsc::Sender<ChatStreamDelta>,
    ) -> Result<ChatResponse, ChatFailure> {
        stream_tx
            .send(ChatStreamDelta::reasoning("checking "))
            .await
            .unwrap();
        tokio::task::yield_now().await;
        stream_tx
            .send(ChatStreamDelta::reasoning("the code"))
            .await
            .unwrap();
        stream_tx
            .send(ChatStreamDelta::content("do"))
            .await
            .unwrap();
        stream_tx
            .send(ChatStreamDelta::reasoning(" late"))
            .await
            .unwrap();
        stream_tx
            .send(ChatStreamDelta::content("ne"))
            .await
            .unwrap();
        Ok(ChatResponse {
            content: "done".into(),
            reasoning: "checking the code late".into(),
            reasoning_signature: None,
            provider_state: None,
            tool_calls: Vec::new(),
            token_usage: 2,
            telemetry: None,
        })
    }
}

#[tokio::test]
async fn streams_reasoning_and_content_without_replaying_the_answer() {
    let mut agent = ConversationalAgent::new(
        Arc::new(StreamingReasoningBackend),
        Vec::new(),
        ChatConfig::default(),
    );
    let (tx, mut rx) = mpsc::channel(CHAT_EVENT_CHANNEL_CAPACITY);

    agent.process_turn("inspect".into(), tx).await.unwrap();
    let mut events = Vec::new();
    while let Some(event) = rx.recv().await {
        events.push(event);
    }

    assert_eq!(
        events
            .iter()
            .filter(|event| matches!(event, ChatEvent::ThoughtCompleted { .. }))
            .count(),
        1
    );
    let deltas = events
        .iter()
        .filter_map(|event| match event {
            ChatEvent::ThoughtDelta(delta) => Some(delta.as_str()),
            _ => None,
        })
        .collect::<String>();
    assert_eq!(deltas, "checking the code");
    assert!(events.iter().any(|event| {
        matches!(event, ChatEvent::ThoughtCompleted { text, .. } if text == "checking the code")
    }));
    let completed = events
        .iter()
        .position(|event| matches!(event, ChatEvent::ThoughtCompleted { .. }))
        .unwrap();
    let answer = events
        .iter()
        .filter_map(|event| match event {
            ChatEvent::Token(text) => Some(text.as_str()),
            _ => None,
        })
        .collect::<String>();
    assert_eq!(answer, "done");
    let first_answer = events
        .iter()
        .position(|event| matches!(event, ChatEvent::Token(_)))
        .unwrap();
    assert!(completed < first_answer);
}

struct RetryReplacementBackend;

#[async_trait]
impl ChatBackend for RetryReplacementBackend {
    async fn chat(
        &self,
        _messages: &[ChatMessage],
        _system_prompt: Option<&str>,
        _tools: &[ToolDef],
    ) -> Result<ChatResponse, ChatFailure> {
        unreachable!("streaming path should be used")
    }

    async fn chat_with_context_stream(
        &self,
        _messages: &[ChatMessage],
        _system_prompt: Option<&str>,
        _tools: &[ToolDef],
        _request_context: &LlmRequestContext,
        stream_tx: mpsc::Sender<ChatStreamDelta>,
    ) -> Result<ChatResponse, ChatFailure> {
        stream_tx
            .send(ChatStreamDelta::content("discarded"))
            .await
            .unwrap();
        stream_tx
            .send(ChatStreamDelta::retry(ChatRetryStatus {
                attempt: 2,
                max_attempts: 6,
                delay_ms: 2_000,
                kind: ProviderErrorKind::Network,
                message: "network error".into(),
                reset_partial: true,
            }))
            .await
            .unwrap();
        stream_tx
            .send(ChatStreamDelta::content("replacement"))
            .await
            .unwrap();
        Ok(ChatResponse {
            content: "replacement".into(),
            reasoning: String::new(),
            reasoning_signature: None,
            provider_state: None,
            tool_calls: Vec::new(),
            token_usage: 1,
            telemetry: None,
        })
    }
}

#[tokio::test]
async fn retry_event_replaces_partial_output_without_replaying_success() {
    let mut agent = ConversationalAgent::new(
        Arc::new(RetryReplacementBackend),
        Vec::new(),
        ChatConfig::default(),
    );
    let (tx, mut rx) = mpsc::channel(CHAT_EVENT_CHANNEL_CAPACITY);

    agent.process_turn("retry".into(), tx).await.unwrap();
    let mut visible = String::new();
    let mut retries = 0;
    while let Some(event) = rx.recv().await {
        match event {
            ChatEvent::Token(text) => visible.push_str(&text),
            ChatEvent::Retry(status) => {
                retries += 1;
                assert!(status.reset_partial);
                visible.clear();
            }
            _ => {}
        }
    }

    assert_eq!(retries, 1);
    assert_eq!(visible, "replacement");
}

struct FailThenSuccessBackend {
    calls: AtomicUsize,
    requests: Mutex<Vec<Vec<ChatMessage>>>,
}

#[async_trait]
impl ChatBackend for FailThenSuccessBackend {
    async fn chat(
        &self,
        messages: &[ChatMessage],
        _system_prompt: Option<&str>,
        _tools: &[ToolDef],
    ) -> Result<ChatResponse, ChatFailure> {
        self.requests.lock().unwrap().push(messages.to_vec());
        if self.calls.fetch_add(1, Ordering::SeqCst) == 0 {
            return Err(ChatFailure::invalid("temporary failure"));
        }
        Ok(ChatResponse {
            content: "recovered".into(),
            reasoning: String::new(),
            reasoning_signature: None,
            provider_state: None,
            tool_calls: Vec::new(),
            token_usage: 0,
            telemetry: None,
        })
    }
}

#[tokio::test]
async fn failed_turn_rolls_back_and_retry_sends_prepared_messages_once() {
    let backend = Arc::new(FailThenSuccessBackend {
        calls: AtomicUsize::new(0),
        requests: Mutex::new(Vec::new()),
    });
    let mut agent = ConversationalAgent::new(backend.clone(), Vec::new(), ChatConfig::default());

    let (tx, _rx) = mpsc::channel(CHAT_EVENT_CHANNEL_CAPACITY);
    assert!(agent.process_turn("hello".into(), tx).await.is_err());
    assert!(agent.conversation.messages.is_empty());

    let (tx, _rx) = mpsc::channel(CHAT_EVENT_CHANNEL_CAPACITY);
    agent.retry_failed_turn(tx).await.unwrap();
    let requests = backend.requests.lock().unwrap();
    assert_eq!(requests.len(), 2);
    assert_eq!(requests[1].len(), 1);
    assert_eq!(requests[1][0].content, "hello");
    assert_eq!(agent.conversation.messages.len(), 2);
}

struct ToolCheckpointBackend(AtomicUsize);

#[async_trait]
impl ChatBackend for ToolCheckpointBackend {
    async fn chat(
        &self,
        messages: &[ChatMessage],
        _system_prompt: Option<&str>,
        _tools: &[ToolDef],
    ) -> Result<ChatResponse, ChatFailure> {
        match self.0.fetch_add(1, Ordering::SeqCst) {
            0 => Ok(ChatResponse {
                content: String::new(),
                reasoning: String::new(),
                reasoning_signature: None,
                provider_state: None,
                tool_calls: vec![ToolCall {
                    id: "once".into(),
                    name: "count".into(),
                    args: json!({}),
                }],
                token_usage: 0,
                telemetry: None,
            }),
            1 => Err(ChatFailure::invalid("failed after tool")),
            2 => {
                assert_eq!(
                    messages
                        .iter()
                        .filter(|message| message.role == ChatRole::Tool)
                        .count(),
                    1
                );
                Ok(ChatResponse {
                    content: "done".into(),
                    reasoning: String::new(),
                    reasoning_signature: None,
                    provider_state: None,
                    tool_calls: Vec::new(),
                    token_usage: 0,
                    telemetry: None,
                })
            }
            call => panic!("unexpected backend call {call}"),
        }
    }
}

struct CountingTool(Arc<AtomicUsize>);

#[async_trait]
impl Tool for CountingTool {
    fn def(&self) -> ToolDef {
        ToolDef {
            name: "count".into(),
            description: "counts executions".into(),
            input_schema: json!({"type":"object"}),
            is_destructive: false,
        }
    }

    async fn call(&self, _args: Value) -> ToolResult {
        self.0.fetch_add(1, Ordering::SeqCst);
        ToolResult::Text("counted".into())
    }
}

#[tokio::test]
async fn retry_after_completed_tool_does_not_execute_tool_twice() {
    let executions = Arc::new(AtomicUsize::new(0));
    let mut agent = ConversationalAgent::new(
        Arc::new(ToolCheckpointBackend(AtomicUsize::new(0))),
        vec![Arc::new(CountingTool(executions.clone()))],
        ChatConfig::default(),
    );

    let (tx, _rx) = mpsc::channel(CHAT_EVENT_CHANNEL_CAPACITY);
    assert!(agent.process_turn("run it".into(), tx).await.is_err());
    assert_eq!(executions.load(Ordering::SeqCst), 1);
    assert_eq!(agent.conversation.messages.len(), 3);

    let (tx, _rx) = mpsc::channel(CHAT_EVENT_CHANNEL_CAPACITY);
    agent.retry_failed_turn(tx).await.unwrap();
    assert_eq!(executions.load(Ordering::SeqCst), 1);
}

struct AlwaysFailBackend;

#[async_trait]
impl ChatBackend for AlwaysFailBackend {
    async fn chat(
        &self,
        _messages: &[ChatMessage],
        _system_prompt: Option<&str>,
        _tools: &[ToolDef],
    ) -> Result<ChatResponse, ChatFailure> {
        Err(ChatFailure::invalid("still failing"))
    }
}

#[tokio::test]
async fn failed_checkpoint_retry_keeps_its_prompt_retryable() {
    // A prompt already in history (merged after an interrupt/error) is
    // retried from the tail; failing again must not drop it for good.
    let mut agent = ConversationalAgent::new(
        Arc::new(AlwaysFailBackend),
        Vec::new(),
        ChatConfig::default(),
    );
    agent.conversation.messages = vec![
        ChatMessage::user("earlier"),
        ChatMessage::assistant("answer"),
        ChatMessage::user("merged prompt"),
    ];
    agent.restore_failed_turn(koteli_core::chat::FailedTurn::checkpoint(2, 3));

    let (tx, _rx) = mpsc::channel(CHAT_EVENT_CHANNEL_CAPACITY);
    assert!(agent.retry_failed_turn(tx).await.is_err());

    let failed = agent.failed_turn().expect("retry still offered");
    let mut recovered = agent.conversation.messages[..failed.turn_start].to_vec();
    if failed.checkpoint_len == failed.turn_start {
        recovered.extend(failed.prepared.iter().cloned());
    } else {
        recovered = agent.conversation.messages[..failed.checkpoint_len].to_vec();
    }
    assert_eq!(
        recovered.last().map(|message| message.content.as_str()),
        Some("merged prompt")
    );
}

#[tokio::test]
async fn uncertain_interruption_disables_retry() {
    let backend = Arc::new(TestBackend::new());
    let mut agent = ConversationalAgent::new(backend, Vec::new(), ChatConfig::default());
    agent.restore_failed_turn(koteli_core::chat::FailedTurn::prepared(
        vec![ChatMessage::user("possibly ran a tool")],
        0,
    ));
    agent.mark_retry_uncertain();

    let (tx, _rx) = mpsc::channel(CHAT_EVENT_CHANNEL_CAPACITY);
    let error = agent.retry_failed_turn(tx).await.unwrap_err();
    assert!(error.to_string().contains("side effects"));
    assert!(agent.conversation.messages.is_empty());
}

#[derive(Default)]
struct RecordingTransaction {
    begins: AtomicUsize,
    commits: AtomicUsize,
    rollbacks: AtomicUsize,
}

#[async_trait]
impl TurnTransaction for RecordingTransaction {
    async fn begin(&self) -> Result<(), String> {
        self.begins.fetch_add(1, Ordering::SeqCst);
        Ok(())
    }

    async fn commit(&self) -> Result<(), String> {
        self.commits.fetch_add(1, Ordering::SeqCst);
        Ok(())
    }

    async fn rollback(&self) -> Result<(), String> {
        self.rollbacks.fetch_add(1, Ordering::SeqCst);
        Ok(())
    }
}

#[tokio::test]
async fn successful_turn_commits_transaction_before_done() {
    let transaction = Arc::new(RecordingTransaction::default());
    let runtime = AgentToolRuntime::new(Vec::new(), Some(transaction.clone()));
    let mut agent = ConversationalAgent::with_runtime(
        Arc::new(TestBackend::new()),
        runtime,
        ChatConfig::default(),
    );
    let (tx, mut rx) = mpsc::channel(CHAT_EVENT_CHANNEL_CAPACITY);

    agent.process_turn("hello".into(), tx).await.unwrap();

    assert_eq!(transaction.begins.load(Ordering::SeqCst), 1);
    assert_eq!(transaction.commits.load(Ordering::SeqCst), 1);
    assert_eq!(transaction.rollbacks.load(Ordering::SeqCst), 0);
    while let Some(event) = rx.recv().await {
        if matches!(event, ChatEvent::Done) {
            assert_eq!(transaction.commits.load(Ordering::SeqCst), 1);
            break;
        }
    }
}

#[tokio::test]
async fn provider_failure_rolls_back_transaction() {
    let transaction = Arc::new(RecordingTransaction::default());
    let runtime = AgentToolRuntime::new(Vec::new(), Some(transaction.clone()));
    let backend = Arc::new(FailThenSuccessBackend {
        calls: AtomicUsize::new(0),
        requests: Mutex::new(Vec::new()),
    });
    let mut agent = ConversationalAgent::with_runtime(backend, runtime, ChatConfig::default());
    let (tx, _rx) = mpsc::channel(CHAT_EVENT_CHANNEL_CAPACITY);

    assert!(agent.process_turn("hello".into(), tx).await.is_err());

    assert_eq!(transaction.begins.load(Ordering::SeqCst), 1);
    assert_eq!(transaction.commits.load(Ordering::SeqCst), 0);
    assert_eq!(transaction.rollbacks.load(Ordering::SeqCst), 1);
}

/// Answers from a script: `Ok` responses, or `None` for a 429.
struct OutageBackend {
    script: Mutex<std::collections::VecDeque<Option<ChatResponse>>>,
    /// Whether each request was marked an automatic continuation.
    continuations: Mutex<Vec<bool>>,
    /// The kind and status each `None` fails with.
    outage: (ProviderErrorKind, Option<u16>),
}

impl OutageBackend {
    fn new(script: Vec<Option<ChatResponse>>) -> Self {
        Self {
            script: Mutex::new(script.into()),
            continuations: Mutex::new(Vec::new()),
            outage: (ProviderErrorKind::RateLimit, Some(429)),
        }
    }

    fn unreachable(script: Vec<Option<ChatResponse>>) -> Self {
        Self {
            outage: (ProviderErrorKind::Network, None),
            ..Self::new(script)
        }
    }
}

fn reply(content: &str, tool_calls: Vec<ToolCall>) -> Option<ChatResponse> {
    Some(ChatResponse {
        content: content.into(),
        reasoning: String::new(),
        reasoning_signature: None,
        provider_state: None,
        tool_calls,
        token_usage: 5,
        telemetry: None,
    })
}

fn echo_call(id: &str) -> Vec<ToolCall> {
    vec![ToolCall {
        id: id.into(),
        name: "echo".into(),
        args: json!({"text": "hi"}),
    }]
}

#[async_trait]
impl ChatBackend for OutageBackend {
    async fn chat(
        &self,
        _messages: &[ChatMessage],
        _system_prompt: Option<&str>,
        _tools: &[ToolDef],
    ) -> Result<ChatResponse, ChatFailure> {
        unreachable!("the tool loop asks with context")
    }

    async fn chat_with_context(
        &self,
        _messages: &[ChatMessage],
        _system_prompt: Option<&str>,
        _tools: &[ToolDef],
        context: &LlmRequestContext,
    ) -> Result<ChatResponse, ChatFailure> {
        self.continuations
            .lock()
            .unwrap()
            .push(context.automatic_continuation);
        match self.script.lock().unwrap().pop_front() {
            Some(Some(response)) => Ok(response),
            Some(None) => Err(ChatFailure::from(
                koteli_shared::error::LLMError::provider_error(
                    "inferx",
                    self.outage.0,
                    self.outage.1,
                    None,
                    "all replicas at capacity",
                ),
            )),
            None => panic!("unexpected backend call"),
        }
    }
}

struct CountingEcho(AtomicUsize);

#[async_trait]
impl Tool for CountingEcho {
    fn def(&self) -> ToolDef {
        EchoTool.def()
    }

    async fn call(&self, _args: Value) -> ToolResult {
        self.0.fetch_add(1, Ordering::SeqCst);
        ToolResult::Text("echo: hi".into())
    }
}

#[tokio::test]
async fn a_provider_outage_resumes_the_turn_without_repeating_its_tools() {
    let backend = Arc::new(OutageBackend::new(vec![
        reply("checking", echo_call("call_1")),
        None,
        reply("checking again", echo_call("call_2")),
        None,
        reply("done", vec![]),
    ]));
    let echo = Arc::new(CountingEcho(AtomicUsize::new(0)));
    let tools: Vec<Arc<dyn Tool>> = vec![echo.clone()];
    // One cooldown: only a reset after the second call's progress lets the
    // second outage resume too.
    let mut agent = ConversationalAgent::new(backend.clone(), tools, ChatConfig::default())
        .with_provider_cooldowns(vec![std::time::Duration::ZERO]);
    let (tx, mut rx) = mpsc::channel(CHAT_EVENT_CHANNEL_CAPACITY);

    agent.process_turn("use a tool".into(), tx).await.unwrap();

    let mut retries = 0;
    while let Some(event) = rx.recv().await {
        if matches!(event, ChatEvent::Retry(_)) {
            retries += 1;
        }
    }
    assert_eq!(retries, 2);
    assert_eq!(echo.0.load(Ordering::SeqCst), 2, "each tool ran once");
    assert_eq!(
        *backend.continuations.lock().unwrap(),
        [false, true, true, true, true],
        "a resumed request is a continuation, so an interrupt refuses it"
    );
    assert_eq!(agent.token_usage, 15, "the resumed runs' tokens all count");
    assert!(agent.failed_turn().is_none());
}

/// I-105 S2: a model server that is not running kept a first question
/// waiting for 5½ minutes, with no work to lose by failing.
#[tokio::test]
async fn an_unreachable_server_fails_at_once_a_turn_that_has_done_nothing() {
    let backend = Arc::new(OutageBackend::unreachable(vec![None]));
    let mut agent = ConversationalAgent::new(backend.clone(), vec![], ChatConfig::default())
        .with_provider_cooldowns(vec![std::time::Duration::ZERO; 3]);
    let (tx, mut rx) = mpsc::channel(CHAT_EVENT_CHANNEL_CAPACITY);

    let failure = agent.process_turn("hello".into(), tx).await.unwrap_err();

    assert_eq!(failure.error.provider_kind(), ProviderErrorKind::Network);
    assert_eq!(backend.continuations.lock().unwrap().len(), 1);
    while let Some(event) = rx.recv().await {
        assert!(!matches!(event, ChatEvent::Retry(_)), "{event:?}");
    }
    assert!(
        agent.failed_turn().is_some(),
        "the message can be sent again"
    );
}

#[tokio::test]
async fn an_unreachable_server_is_waited_for_by_a_turn_with_work_to_keep() {
    let backend = Arc::new(OutageBackend::unreachable(vec![
        reply("checking", echo_call("call_1")),
        None,
        reply("done", vec![]),
    ]));
    let tools: Vec<Arc<dyn Tool>> = vec![Arc::new(EchoTool)];
    let mut agent = ConversationalAgent::new(backend.clone(), tools, ChatConfig::default())
        .with_provider_cooldowns(vec![std::time::Duration::ZERO]);
    let (tx, _rx) = mpsc::channel(CHAT_EVENT_CHANNEL_CAPACITY);

    agent.process_turn("use a tool".into(), tx).await.unwrap();

    assert_eq!(backend.continuations.lock().unwrap().len(), 3);
}

#[tokio::test]
async fn an_outage_that_outlasts_the_cooldowns_fails_the_turn() {
    let backend = Arc::new(OutageBackend::new(vec![None, None]));
    let tools: Vec<Arc<dyn Tool>> = vec![Arc::new(EchoTool)];
    let mut agent = ConversationalAgent::new(backend.clone(), tools, ChatConfig::default())
        .with_provider_cooldowns(vec![std::time::Duration::ZERO]);
    let (tx, _rx) = mpsc::channel(CHAT_EVENT_CHANNEL_CAPACITY);

    let failure = agent.process_turn("hello".into(), tx).await.unwrap_err();

    assert!(failure.error.is_provider_unavailable(), "{failure:?}");
    assert_eq!(backend.continuations.lock().unwrap().len(), 2);
    assert!(agent.failed_turn().is_some());
}

/// Counts model calls, always calling a tool that does not exist.
struct RefusedCallsBackend {
    calls: AtomicUsize,
}

#[async_trait]
impl ChatBackend for RefusedCallsBackend {
    async fn chat(
        &self,
        _messages: &[ChatMessage],
        _system_prompt: Option<&str>,
        _tools: &[ToolDef],
    ) -> Result<ChatResponse, ChatFailure> {
        let call = self.calls.fetch_add(1, Ordering::SeqCst);
        Ok(ChatResponse {
            content: String::new(),
            reasoning: String::new(),
            reasoning_signature: None,
            provider_state: None,
            tool_calls: vec![ToolCall {
                id: format!("call_{call}"),
                name: "missing".into(),
                args: json!({}),
            }],
            token_usage: 0,
            telemetry: None,
        })
    }
}

/// I-098 A5: a turn whose calls all fail runs on to its turn limit and
/// answers with it, as the reference harnesses' turns do; the stop after
/// five failed rounds (I-083 F28) ended three parity runs with no answer.
#[tokio::test]
async fn a_chat_turn_whose_calls_keep_failing_runs_to_its_turn_limit() {
    let backend = Arc::new(RefusedCallsBackend {
        calls: AtomicUsize::new(0),
    });
    let agent_backend: Arc<dyn ChatBackend> = backend.clone();
    let tools: Vec<Arc<dyn Tool>> = vec![Arc::new(EchoTool)];
    let mut agent = ConversationalAgent::new(agent_backend, tools, ChatConfig::default());
    let (tx, mut rx) = mpsc::channel(CHAT_EVENT_CHANNEL_CAPACITY);

    // WHY a reader beside the turn: a turn that never stops fills the
    // bounded event channel, which would hang the test instead of failing it.
    let reader = tokio::spawn(async move {
        let mut text = String::new();
        while let Some(event) = rx.recv().await {
            if let ChatEvent::Token(token) = event {
                text.push_str(&token);
            }
        }
        text
    });
    let outcome = agent.process_turn("go".into(), tx).await;
    let text = reader.await.unwrap();
    let config = ChatConfig::default();
    // WHY 250: `max_turns` 50 for the first chunk and each of 4 continuations.
    let limit = config.max_turns * (config.max_turn_continuations + 1);
    assert_eq!(backend.calls.load(Ordering::SeqCst), limit as usize);
    assert!(outcome.is_ok(), "{outcome:?}");
    assert!(
        text.contains(&format!("reached its limit of {limit} model turns")),
        "{text}"
    );
    assert!(!text.contains("every tool call failed"), "{text}");
}

/// Calls `count` on every request: with arguments that differ each time,
/// or always the same ones. Asked for text, as a turn's last allowed call
/// asks (I-100 S1), it answers [`ENDLESS_ANSWER`] and keeps what it was told.
struct EndlessCallsBackend {
    requests: Arc<AtomicUsize>,
    same_arguments: bool,
    told: Arc<Mutex<Option<String>>>,
}

/// What [`EndlessCallsBackend`] answers when asked for text.
const ENDLESS_ANSWER: &str = "counted three times; the count is not done";

impl EndlessCallsBackend {
    fn new(same_arguments: bool) -> Self {
        Self {
            requests: Arc::new(AtomicUsize::new(0)),
            same_arguments,
            told: Arc::new(Mutex::new(None)),
        }
    }

    /// How many requests the backend answers, read after the turn.
    fn requests_seen(&self) -> Arc<AtomicUsize> {
        self.requests.clone()
    }
}

#[async_trait]
impl ChatBackend for EndlessCallsBackend {
    async fn chat_with_context(
        &self,
        messages: &[ChatMessage],
        system_prompt: Option<&str>,
        tools: &[ToolDef],
        request_context: &LlmRequestContext,
    ) -> Result<ChatResponse, ChatFailure> {
        if !request_context.text_only {
            return self.chat(messages, system_prompt, tools).await;
        }
        self.requests.fetch_add(1, Ordering::SeqCst);
        *self.told.lock().unwrap() = messages.last().map(|m| m.content.clone());
        Ok(ChatResponse {
            content: ENDLESS_ANSWER.into(),
            reasoning: String::new(),
            reasoning_signature: None,
            provider_state: None,
            tool_calls: Vec::new(),
            token_usage: 0,
            telemetry: None,
        })
    }

    async fn chat(
        &self,
        _messages: &[ChatMessage],
        _system_prompt: Option<&str>,
        _tools: &[ToolDef],
    ) -> Result<ChatResponse, ChatFailure> {
        let request = self.requests.fetch_add(1, Ordering::SeqCst);
        let args = match self.same_arguments {
            true => json!({}),
            false => json!({"n": request}),
        };
        Ok(ChatResponse {
            content: String::new(),
            reasoning: String::new(),
            reasoning_signature: None,
            provider_state: None,
            tool_calls: vec![ToolCall {
                id: format!("call-{request}"),
                name: "count".into(),
                args,
            }],
            token_usage: 0,
            telemetry: None,
        })
    }
}

/// How one turn of [`EndlessCallsBackend`] ended.
struct EndlessTurn {
    ended_ok: bool,
    ran: usize,
    transaction: Arc<RecordingTransaction>,
    text: String,
    done: bool,
}

/// Runs one turn of `backend` with a recording transaction.
async fn endless_turn(backend: EndlessCallsBackend, config: ChatConfig) -> EndlessTurn {
    let transaction = Arc::new(RecordingTransaction::default());
    let executions = Arc::new(AtomicUsize::new(0));
    let runtime = AgentToolRuntime::new(
        vec![Arc::new(CountingTool(executions.clone()))],
        Some(transaction.clone()),
    );
    let mut agent = ConversationalAgent::with_runtime(Arc::new(backend), runtime, config);
    let (tx, mut rx) = mpsc::channel(CHAT_EVENT_CHANNEL_CAPACITY);
    // WHY a reader beside the turn: a long turn fills the bounded channel.
    let reader = tokio::spawn(async move {
        let (mut text, mut done) = (String::new(), false);
        while let Some(event) = rx.recv().await {
            match event {
                ChatEvent::Token(token) => text.push_str(&token),
                ChatEvent::Done => done = true,
                _ => {}
            }
        }
        (text, done)
    });
    let ended_ok = agent.process_turn("go".into(), tx).await.is_ok();
    let (text, done) = reader.await.unwrap();
    EndlessTurn {
        ended_ok,
        ran: executions.load(Ordering::SeqCst),
        transaction,
        text,
        done,
    }
}

/// I-087 S5 (F2, D10): live, a turn made and checked a fix, then reached
/// the turn limit and was rolled back, so nothing was applied.
#[tokio::test]
async fn a_turn_at_the_turn_limit_keeps_its_work_and_ends_naming_the_limit() {
    let config = ChatConfig {
        allow_destructive: true,
        max_turns: 2,
        max_turn_continuations: 1,
        ..ChatConfig::default()
    };

    let turn = endless_turn(EndlessCallsBackend::new(false), config).await;

    assert!(turn.ended_ok, "{}", turn.text);
    assert!(turn.done);
    // WHY 3 of 4: the last allowed call asks for text (I-100 S1).
    assert_eq!(turn.ran, 3);
    assert_eq!(turn.transaction.commits.load(Ordering::SeqCst), 1);
    assert_eq!(turn.transaction.rollbacks.load(Ordering::SeqCst), 0);
    assert!(
        turn.text.contains("limit of 4 model turns") && turn.text.contains("go on"),
        "{}",
        turn.text
    );
}

/// I-100 S1: live, a model that repeated one refused call 243 times ended
/// its turn with the limit's message alone. The last allowed call asks for
/// text and tells the model why, and the turn answers with what the model
/// said, then the limit's message.
#[tokio::test]
async fn a_turn_at_its_limit_answers_with_what_it_found() {
    let config = ChatConfig {
        allow_destructive: true,
        max_turns: 2,
        max_turn_continuations: 1,
        ..ChatConfig::default()
    };
    let backend = EndlessCallsBackend::new(false);
    let told = backend.told.clone();

    let turn = endless_turn(backend, config).await;

    assert!(turn.ended_ok, "{}", turn.text);
    assert_eq!(turn.ran, 3);
    assert!(
        turn.text.ends_with(&format!(
            "{ENDLESS_ANSWER}\n\nStopped: this turn reached its limit of 4 model turns. \
             What it changed is kept; say \"go on\" to continue."
        )),
        "{}",
        turn.text
    );
    let told = told.lock().unwrap().clone().unwrap_or_default();
    assert!(
        told.contains("limit of 4 model calls") && told.contains("no tool will run"),
        "{told}"
    );
}

/// I-087 S5 (F1, D9): a chat turn refuses a third identical call and every
/// later one, and keeps its work. I-100 S2: live, a model asked for one
/// refused call 241 more times before the turn limit stopped it; after
/// three refusals in a row the turn's next call is its last, asking for
/// text, and the turn answers with it.
#[tokio::test]
async fn a_chat_turn_refuses_a_repeated_call_and_keeps_its_work() {
    let config = ChatConfig {
        allow_destructive: true,
        ..ChatConfig::default()
    };
    let backend = EndlessCallsBackend::new(true);
    let (requests, told) = (backend.requests_seen(), backend.told.clone());

    let turn = endless_turn(backend, config).await;

    assert!(turn.ended_ok, "{}", turn.text);
    assert!(turn.done);
    // WHY 2 ran of 6 requests: two identical calls run, three are refused,
    // and the sixth request asks for text.
    assert_eq!(turn.ran, 2);
    assert_eq!(requests.load(Ordering::SeqCst), 6);
    assert_eq!(turn.transaction.commits.load(Ordering::SeqCst), 1);
    assert_eq!(turn.transaction.rollbacks.load(Ordering::SeqCst), 0);
    assert!(
        turn.text.ends_with(&format!(
            "{ENDLESS_ANSWER}\n\nStopped: this turn kept repeating tool calls, refused 3 \
             times in a row. What it changed is kept; say \"go on\" to continue."
        )),
        "{}",
        turn.text
    );
    let told = told.lock().unwrap().clone().unwrap_or_default();
    // WHY its start: the stop comes at the third refusal, before any call
    // after it, which the prompt once said the model had made (I-100 S4).
    assert!(
        told.starts_with("This turn's tool calls were refused 3 times in a row as repeats")
            && told.contains("no tool will run"),
        "{told}"
    );
}

/// Calls a tool named by `script` on each model call, in order (`count` or
/// `hang`), then waits for ever once the script is spent, telling `waiting`
/// as it starts to (I-092 S2).
struct StallingBackend {
    script: Vec<&'static str>,
    calls: AtomicUsize,
    waiting: Arc<tokio::sync::Notify>,
}

#[async_trait]
impl ChatBackend for StallingBackend {
    async fn chat(
        &self,
        _messages: &[ChatMessage],
        _system_prompt: Option<&str>,
        _tools: &[ToolDef],
    ) -> Result<ChatResponse, ChatFailure> {
        let call = self.calls.fetch_add(1, Ordering::SeqCst);
        let Some(tool) = self.script.get(call) else {
            self.waiting.notify_one();
            return std::future::pending().await;
        };
        Ok(ChatResponse {
            content: String::new(),
            reasoning: String::new(),
            reasoning_signature: None,
            provider_state: None,
            tool_calls: vec![ToolCall {
                id: format!("call-{call}"),
                name: (*tool).into(),
                args: json!({}),
            }],
            token_usage: 0,
            telemetry: None,
        })
    }
}

/// A tool that never returns, telling `waiting` once it is called.
struct HangingTool(Arc<tokio::sync::Notify>);

#[async_trait]
impl Tool for HangingTool {
    fn def(&self) -> ToolDef {
        ToolDef {
            name: "hang".into(),
            description: "never returns".into(),
            input_schema: json!({"type":"object"}),
            is_destructive: false,
        }
    }

    async fn call(&self, _args: Value) -> ToolResult {
        self.0.notify_one();
        std::future::pending().await
    }
}

/// A tool that never returns, telling `waiting` once it is called, whose
/// stopped call left staged work, as an `agent` call whose agents wrote
/// does (ADR-0024 Decision 4).
struct HangingWorkTool(Arc<tokio::sync::Notify>);

#[async_trait]
impl Tool for HangingWorkTool {
    fn def(&self) -> ToolDef {
        ToolDef {
            name: "work".into(),
            description: "writes, then never returns".into(),
            input_schema: json!({"type":"object"}),
            is_destructive: false,
        }
    }

    async fn call(&self, _args: Value) -> ToolResult {
        self.0.notify_one();
        std::future::pending().await
    }

    async fn stopped_result(&self, _call: &ToolCall) -> Option<ToolResult> {
        Some(ToolResult::Text("agent 1 changed a.md".into()))
    }
}

struct StoppedTurn {
    agent: ConversationalAgent,
    failure: ChatFailure,
    transaction: Arc<RecordingTransaction>,
    executions: Arc<AtomicUsize>,
}

/// Run a turn on a [`StallingBackend`] with `script`, stop it once it
/// waits, and return what it left.
async fn stop_a_turn(script: Vec<&'static str>) -> StoppedTurn {
    let waiting = Arc::new(tokio::sync::Notify::new());
    let executions = Arc::new(AtomicUsize::new(0));
    let transaction = Arc::new(RecordingTransaction::default());
    let tools: Vec<Arc<dyn Tool>> = vec![
        Arc::new(CountingTool(executions.clone())),
        Arc::new(HangingTool(waiting.clone())),
        Arc::new(HangingWorkTool(waiting.clone())),
    ];
    let backend = Arc::new(StallingBackend {
        script,
        calls: AtomicUsize::new(0),
        waiting: waiting.clone(),
    });
    let mut agent = ConversationalAgent::with_runtime(
        backend,
        AgentToolRuntime::new(tools, Some(transaction.clone())),
        ChatConfig::default(),
    );
    let stop = agent.stop_handle();
    let (tx, mut rx) = mpsc::channel(CHAT_EVENT_CHANNEL_CAPACITY);
    tokio::spawn(async move { while rx.recv().await.is_some() {} });
    let turn = tokio::spawn(async move {
        let result = agent.process_turn("make it".into(), tx).await;
        (agent, result)
    });
    tokio::time::timeout(std::time::Duration::from_secs(5), waiting.notified())
        .await
        .expect("the turn reaches its wait");
    stop.request();
    let (agent, result) = tokio::time::timeout(std::time::Duration::from_secs(5), turn)
        .await
        .expect("a stopped turn ends at once")
        .unwrap();
    StoppedTurn {
        agent,
        failure: result.expect_err("a stopped turn fails"),
        transaction,
        executions,
    }
}

#[tokio::test]
async fn a_stopped_turn_commits_and_keeps_its_completed_tool_calls() {
    let stopped = stop_a_turn(vec!["count"]).await;

    assert!(stopped.agent.was_stopped());
    let text = stopped.failure.to_string();
    assert!(text.contains(STOPPED_REASON), "{text}");
    assert!(text.contains(KEPT_NOTE), "{text}");
    assert_eq!(stopped.transaction.commits.load(Ordering::SeqCst), 1);
    assert_eq!(stopped.transaction.rollbacks.load(Ordering::SeqCst), 0);
    assert_eq!(stopped.executions.load(Ordering::SeqCst), 1);
    let roles: Vec<ChatRole> = stopped
        .agent
        .conversation
        .messages
        .iter()
        .map(|m| m.role)
        .collect();
    assert_eq!(
        roles,
        [ChatRole::User, ChatRole::Assistant, ChatRole::Tool],
        "the prompt and its completed call"
    );
    let failed = stopped.agent.failed_turn().expect("a checkpoint");
    assert_eq!((failed.turn_start, failed.checkpoint_len), (0, 3));
}

#[tokio::test]
async fn a_turn_stopped_mid_batch_keeps_only_its_completed_calls() {
    let stopped = stop_a_turn(vec!["count", "hang"]).await;

    assert_eq!(stopped.transaction.commits.load(Ordering::SeqCst), 1);
    let messages = &stopped.agent.conversation.messages;
    assert_eq!(
        messages.len(),
        3,
        "the call with no result is trimmed: {messages:?}"
    );
    assert_eq!(messages[1].tool_calls[0].name, "count");
}

/// I-091 S5: a turn stopped in a call that finished work inside it, as an
/// `agent` call whose agents wrote, commits that work and keeps the call
/// with the result its tool gives.
#[tokio::test]
async fn a_turn_stopped_in_a_call_that_left_work_commits_it_and_keeps_the_call() {
    let stopped = stop_a_turn(vec!["work"]).await;

    assert!(stopped.failure.to_string().contains(KEPT_NOTE));
    assert_eq!(stopped.transaction.commits.load(Ordering::SeqCst), 1);
    assert_eq!(stopped.transaction.rollbacks.load(Ordering::SeqCst), 0);
    let messages = &stopped.agent.conversation.messages;
    let roles: Vec<ChatRole> = messages.iter().map(|m| m.role).collect();
    assert_eq!(roles, [ChatRole::User, ChatRole::Assistant, ChatRole::Tool]);
    assert!(
        messages[2].content.contains("agent 1 changed a.md"),
        "{messages:?}"
    );
    let failed = stopped.agent.failed_turn().expect("a checkpoint");
    assert_eq!((failed.turn_start, failed.checkpoint_len), (0, 3));
}

/// A turn stopped in a call that left nothing still rolls back.
#[tokio::test]
async fn a_turn_stopped_in_a_call_that_left_nothing_rolls_back() {
    let stopped = stop_a_turn(vec!["hang"]).await;

    assert_eq!(stopped.transaction.commits.load(Ordering::SeqCst), 0);
    assert_eq!(stopped.transaction.rollbacks.load(Ordering::SeqCst), 1);
    assert!(stopped.agent.conversation.messages.is_empty());
}

#[tokio::test]
async fn a_turn_stopped_before_any_tool_call_rolls_back_and_offers_its_retry() {
    let stopped = stop_a_turn(Vec::new()).await;

    assert!(stopped.agent.was_stopped());
    assert!(!stopped.failure.to_string().contains(KEPT_NOTE));
    assert_eq!(stopped.transaction.commits.load(Ordering::SeqCst), 0);
    assert_eq!(stopped.transaction.rollbacks.load(Ordering::SeqCst), 1);
    assert!(stopped.agent.conversation.messages.is_empty());
    let failed = stopped.agent.failed_turn().expect("its retry");
    assert_eq!(failed.prepared[0].content, "make it");
}

#[tokio::test]
async fn a_turn_that_fails_after_a_tool_call_commits_and_says_so() {
    let transaction = Arc::new(RecordingTransaction::default());
    let executions = Arc::new(AtomicUsize::new(0));
    let runtime = AgentToolRuntime::new(
        vec![Arc::new(CountingTool(executions.clone()))],
        Some(transaction.clone()),
    );
    let mut agent = ConversationalAgent::with_runtime(
        Arc::new(ToolCheckpointBackend(AtomicUsize::new(0))),
        runtime,
        ChatConfig::default(),
    );
    let (tx, _rx) = mpsc::channel(CHAT_EVENT_CHANNEL_CAPACITY);

    let failure = agent.process_turn("run it".into(), tx).await.unwrap_err();

    assert!(!agent.was_stopped());
    let text = failure.to_string();
    assert!(
        text.contains("failed after tool") && text.contains(KEPT_NOTE),
        "{text}"
    );
    assert_eq!(transaction.commits.load(Ordering::SeqCst), 1);
    assert_eq!(transaction.rollbacks.load(Ordering::SeqCst), 0);
    assert_eq!(agent.conversation.messages.len(), 3);
}

#[tokio::test]
async fn a_stop_during_a_provider_cooldown_ends_the_turn_at_once() {
    let backend = Arc::new(OutageBackend::new(vec![None]));
    let tools: Vec<Arc<dyn Tool>> = vec![Arc::new(EchoTool)];
    let mut agent = ConversationalAgent::new(backend, tools, ChatConfig::default())
        .with_provider_cooldowns(vec![std::time::Duration::from_secs(60)]);
    let stop = agent.stop_handle();
    let (tx, mut rx) = mpsc::channel(CHAT_EVENT_CHANNEL_CAPACITY);
    let started = std::time::Instant::now();
    let turn = tokio::spawn(async move {
        let result = agent.process_turn("hello".into(), tx).await;
        (agent, result)
    });
    // The retry event says the turn is in its cooldown.
    while let Some(event) = rx.recv().await {
        if matches!(event, ChatEvent::Retry(_)) {
            break;
        }
    }
    stop.request();
    tokio::spawn(async move { while rx.recv().await.is_some() {} });
    let (agent, result) = tokio::time::timeout(std::time::Duration::from_secs(5), turn)
        .await
        .expect("not the cooldown's 60 s")
        .unwrap();
    assert!(started.elapsed() < std::time::Duration::from_secs(10));
    assert!(agent.was_stopped());
    assert!(result.unwrap_err().to_string().contains(STOPPED_REASON));
}

#[tokio::test]
async fn a_stop_asked_before_the_turn_starts_stops_it_and_not_the_next() {
    let mut agent = ConversationalAgent::new(
        Arc::new(TestBackend::new()),
        Vec::new(),
        ChatConfig::default(),
    );
    // WHY: an interrupt may land while the daemon still prepares the turn.
    agent.stop_handle().request();
    let (tx, mut rx) = mpsc::channel(CHAT_EVENT_CHANNEL_CAPACITY);
    tokio::spawn(async move { while rx.recv().await.is_some() {} });

    let first = agent.process_turn("first".into(), tx).await;

    assert!(agent.was_stopped());
    assert!(first.unwrap_err().to_string().contains(STOPPED_REASON));
    let (tx, mut rx) = mpsc::channel(CHAT_EVENT_CHANNEL_CAPACITY);
    tokio::spawn(async move { while rx.recv().await.is_some() {} });
    agent.process_turn("second".into(), tx).await.unwrap();
    assert!(!agent.was_stopped(), "a stop never outlives its turn");
}
