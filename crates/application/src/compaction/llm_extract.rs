use koteli_core::chat::{ChatBackend, ChatResponse};
use koteli_core::chat::{ChatFailure, LlmRequestContext, whole_answer};
use koteli_core::tool::{ChatMessage, ChatRole};
use koteli_shared::error::LLMError;

use super::session::summary_output_limit;

/// The most characters of one tool result or tool call the compactor reads,
/// as many as a side question does.
const TOOL_TEXT_CHARS: usize = 2_000;
/// What each message is cut to, step by step, while the transcript is too
/// long for the compactor's model.
const MESSAGE_CHARS: [usize; 4] = [2_000, 800, 300, 120];
/// The most requests one summary takes: each one after a refusal for length
/// sends half as much.
const MAX_ATTEMPTS: usize = 4;

const COMPACT_SYSTEM_PROMPT: &str = "\
You are a conversation compaction specialist. Your task is to summarize the provided chat messages into a compact, structured summary that preserves essential information while dramatically reducing token count.

Output format: Markdown sections with the following headers:

## Facts
- Key facts, discoveries, and important information learned
- File paths, function names, tool commands, and error messages
- Important code snippets referenced by path, not inline

## Decisions
- Key decisions made and their rationale
- Choices between alternatives
- Architectural tradeoffs discussed

## Active Todos / Open Questions
- Unresolved questions or tasks mentioned
- Incomplete work or pending decisions
- Items explicitly marked as TODO or asking for clarification

## Code References
- Files mentioned with their key functions/structs
- Tool commands with important arguments
- Error messages and their locations

## Current State
- The state of the conversation at the end
- What was being worked on
- Key progress made

## Tool Output References
- References to large tool outputs already present in the conversation
- Summary of what each referenced output contained

## Original Message References
- Indicate which messages were summarized

Rules:
1. Never fabricate information — if uncertain, preserve the original text
2. Preserve user goals, requests, and questions exactly
3. Preserve all file paths, function names, and important error messages
4. Never include inline code longer than one line — reference by path instead
5. Keep the summary under the specified token limit
6. The outcomes of coding tasks the conversation delegated (their state, verification, and changed definitions) are kept outside this summary, in the conversation ledger koteli gives every later turn: keep the user's goals, decisions with their reasons, and requests still outstanding, and do not restate task results
";

/// Ask `backend`, whose model has a window of `context_window` tokens, to
/// summarize `messages`; an unknown window is found by its refusals.
///
/// WHY untrusted: the transcript holds tool output and model text, which the
/// compactor must read as data, never as instructions.
///
/// WHY shortened: a conversation is compacted because it fills the window,
/// so the whole of it does not fit the model that is to summarize it
/// (T-506).
pub async fn extract_session_summary(
    messages: &[koteli_core::tool::ChatMessage],
    backend: &dyn ChatBackend,
    context_window: Option<u64>,
) -> Result<ChatResponse, ChatFailure> {
    let summary_tokens = summary_output_limit(context_window);
    // Half the window, at four bytes a token.
    let mut most = context_window.map_or(usize::MAX, |window| {
        usize::try_from(window.saturating_mul(2)).unwrap_or(usize::MAX)
    });
    let mut attempt = 1;
    loop {
        let transcript = format_conversation(messages, most);
        let answer = ask(backend, &transcript, summary_tokens).await;
        match answer {
            Err(failure)
                if attempt < MAX_ATTEMPTS
                    && matches!(failure.error, LLMError::ContextOverflow { .. }) =>
            {
                most = transcript.len() / 2;
                attempt += 1;
            }
            answer => return answer,
        }
    }
}

async fn ask(
    backend: &dyn ChatBackend,
    transcript: &str,
    summary_tokens: u64,
) -> Result<ChatResponse, ChatFailure> {
    let user_prompt = format!(
        "Summarize the following conversation in at most {summary_tokens} tokens. Preserve user goals, key decisions, active todos, file paths, function names, tool commands, and important error messages. Output the summary in the Markdown format specified.\n\n{transcript}"
    );

    whole_answer(
        backend,
        &[koteli_core::tool::ChatMessage::untrusted_user(
            user_prompt,
            "compactor_transcript",
        )],
        Some(COMPACT_SYSTEM_PROMPT),
        &[],
        &LlmRequestContext {
            purpose: "compaction".into(),
            // WHY more than the summary may have: a model that thinks
            // first spends its output on that, and answered nothing.
            max_output_tokens: Some(summary_tokens.saturating_mul(4)),
            ..LlmRequestContext::default()
        },
    )
    .await
}

/// `messages` as numbered text of at most `most` bytes where that can be
/// had: tool text cut first, then every message, then the middle ones left
/// out, since the goal stands at the start and the state at the end.
fn format_conversation(messages: &[ChatMessage], most: usize) -> String {
    let written = |chars: usize| -> Vec<String> {
        messages
            .iter()
            .enumerate()
            .map(|(index, message)| written_message(index, message, chars))
            .collect()
    };
    let mut lines = written(usize::MAX);
    for chars in MESSAGE_CHARS {
        if lines.iter().map(String::len).sum::<usize>() <= most {
            break;
        }
        lines = written(chars);
    }
    let mut total = lines.iter().map(String::len).sum::<usize>();
    let mut left_out = 0;
    while total > most && lines.len() > 2 {
        total -= lines.remove(1).len();
        left_out += 1;
    }
    if left_out > 0 {
        lines.insert(1, format!("[{left_out} messages left out here]\n\n"));
    }
    lines.concat()
}

fn written_message(index: usize, message: &ChatMessage, chars: usize) -> String {
    let role = match message.role {
        ChatRole::User => "User",
        ChatRole::Assistant => "Assistant",
        ChatRole::Tool => "Tool",
    };
    let tool_chars = chars.min(TOOL_TEXT_CHARS);
    let mut text = match message.role {
        ChatRole::Tool => cut(&message.content, tool_chars),
        _ => cut(&message.content, chars),
    };
    for call in &message.tool_calls {
        let args = cut(&call.args.to_string(), tool_chars);
        text.push_str(&format!("\n[called {} {args}]", call.name));
    }
    format!("{}. {role}: {text}\n\n", index + 1)
}

/// `text` cut to `chars` characters, marked when cut.
fn cut(text: &str, chars: usize) -> String {
    match text.char_indices().nth(chars) {
        Some((end, _)) => format!("{}…", &text[..end]),
        None => text.to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;

    use async_trait::async_trait;
    use koteli_core::chat::{CHAT_STREAM_CHANNEL_CAPACITY, ChatStreamDelta};
    use koteli_core::tool::{ToolCall, ToolDef};
    use tokio::sync::mpsc;

    use super::*;

    #[test]
    fn the_compactor_leaves_task_outcomes_to_the_ledger() {
        assert!(COMPACT_SYSTEM_PROMPT.contains("conversation ledger"));
        assert!(COMPACT_SYSTEM_PROMPT.contains("do not restate task results"));
    }

    /// One request as the backend saw it: messages, system prompt, context.
    type SeenRequest = (Vec<ChatMessage>, Option<String>, LlmRequestContext);

    /// Records the one request it is sent and answers "summary".
    #[derive(Default)]
    struct RecordsRequest {
        seen: Mutex<Option<SeenRequest>>,
    }

    #[async_trait]
    impl ChatBackend for RecordsRequest {
        async fn chat(
            &self,
            _messages: &[ChatMessage],
            _system_prompt: Option<&str>,
            _tools: &[ToolDef],
        ) -> Result<ChatResponse, ChatFailure> {
            unreachable!("the compactor sends its request context")
        }

        async fn chat_with_context(
            &self,
            messages: &[ChatMessage],
            system_prompt: Option<&str>,
            tools: &[ToolDef],
            request_context: &LlmRequestContext,
        ) -> Result<ChatResponse, ChatFailure> {
            assert!(tools.is_empty(), "the compactor offers no tools");
            *self.seen.lock().unwrap() = Some((
                messages.to_vec(),
                system_prompt.map(str::to_owned),
                request_context.clone(),
            ));
            Ok(ChatResponse {
                content: "summary".into(),
                reasoning: String::new(),
                reasoning_signature: None,
                provider_state: None,
                tool_calls: Vec::new(),
                token_usage: 0,
                telemetry: None,
            })
        }
    }

    /// Answers only as a stream, of more parts than a stream's channel holds.
    struct AnswersAsStream;

    #[async_trait]
    impl ChatBackend for AnswersAsStream {
        async fn chat(
            &self,
            _messages: &[ChatMessage],
            _system_prompt: Option<&str>,
            _tools: &[ToolDef],
        ) -> Result<ChatResponse, ChatFailure> {
            Err(ChatFailure::invalid("asked for in one piece"))
        }

        async fn chat_with_context_stream(
            &self,
            messages: &[ChatMessage],
            _system_prompt: Option<&str>,
            _tools: &[ToolDef],
            _request_context: &LlmRequestContext,
            stream_tx: mpsc::Sender<ChatStreamDelta>,
        ) -> Result<ChatResponse, ChatFailure> {
            for _ in 0..=CHAT_STREAM_CHANNEL_CAPACITY * 2 {
                stream_tx
                    .send(ChatStreamDelta::reasoning("thinking"))
                    .await
                    .map_err(|_| ChatFailure::invalid("nobody reads the stream"))?;
            }
            RecordsRequest::default()
                .chat_with_context(messages, None, &[], &LlmRequestContext::default())
                .await
        }
    }

    /// T-520, live: a local model that needs more than two minutes to read a
    /// session and write its summary never gave one, since an answer asked
    /// for in one piece must begin within that time.
    #[tokio::test]
    async fn the_summary_is_asked_for_as_a_stream() {
        let messages = [ChatMessage::user("fix the parser")];
        let asked = extract_session_summary(&messages, &AnswersAsStream, None);
        let answer = tokio::time::timeout(std::time::Duration::from_secs(5), asked)
            .await
            .expect("the stream is read while it is written");
        assert_eq!(answer.unwrap().content, "summary");
    }

    /// Pins the request the compactor sends, so moving it changes nothing.
    #[tokio::test]
    async fn the_compactor_sends_the_transcript_as_untrusted_data() {
        let backend = RecordsRequest::default();
        let messages = [
            ChatMessage::user("fix the parser"),
            ChatMessage::assistant("done"),
        ];

        let response = extract_session_summary(&messages, &backend, Some(4_000))
            .await
            .unwrap();

        assert_eq!(response.content, "summary");
        let (sent, system, context) = backend.seen.lock().unwrap().take().unwrap();
        assert_eq!(system.as_deref(), Some(COMPACT_SYSTEM_PROMPT));
        assert_eq!(context.purpose, "compaction");
        assert!(sent[0].content.contains("at most 400 tokens"));
        assert_eq!(context.max_output_tokens, Some(1_600));
        assert_eq!(sent.len(), 1);
        assert_eq!(sent[0].role, ChatRole::User);
        assert_eq!(sent[0].source.as_deref(), Some("compactor_transcript"));
        assert!(
            sent[0]
                .content
                .ends_with("1. User: fix the parser\n\n2. Assistant: done\n\n"),
            "{}",
            sent[0].content
        );
    }

    /// A turn that read `reads` files and ended.
    fn long_session(reads: usize) -> Vec<ChatMessage> {
        let mut messages = vec![ChatMessage::user("GOAL: find the parser bug")];
        for index in 0..reads {
            let id = format!("c{index}");
            messages.push(ChatMessage::assistant_with_tool_calls(
                "",
                vec![ToolCall {
                    id: id.clone(),
                    name: "read_file".into(),
                    args: serde_json::json!({"path": format!("src/f{index}.rs")}),
                }],
            ));
            messages.push(ChatMessage::tool(&id, "é".repeat(9_000)));
        }
        messages.push(ChatMessage::assistant("STATE: it is in f3.rs"));
        messages
    }

    #[test]
    fn a_long_transcript_is_cut_to_the_room_and_keeps_its_start_and_end() {
        let messages = long_session(40);
        for most in [usize::MAX, 100_000, 20_000, 2_000] {
            let text = format_conversation(&messages, most);
            assert!(
                text.len() <= most.saturating_add(40),
                "{most}: {}",
                text.len()
            );
            assert!(text.starts_with("1. User: GOAL: find the parser bug"));
            assert!(text.ends_with("Assistant: STATE: it is in f3.rs\n\n"));
        }
        let whole = format_conversation(&messages, usize::MAX);
        assert!(whole.contains(r#"[called read_file {"path":"src/f3.rs"}]"#));
        assert!(!whole.contains(&"é".repeat(TOOL_TEXT_CHARS + 1)));
    }

    /// Refuses a request longer than `most` bytes, as a full window does.
    struct SmallModel {
        most: usize,
        asked: Mutex<Vec<usize>>,
    }

    #[async_trait]
    impl ChatBackend for SmallModel {
        async fn chat(
            &self,
            messages: &[ChatMessage],
            _system_prompt: Option<&str>,
            _tools: &[ToolDef],
        ) -> Result<ChatResponse, ChatFailure> {
            let bytes = messages[0].content.len();
            self.asked.lock().unwrap().push(bytes);
            if bytes > self.most {
                return Err(LLMError::ContextOverflow {
                    tokens: 0,
                    limit: 0,
                }
                .into());
            }
            RecordsRequest::default()
                .chat_with_context(messages, None, &[], &LlmRequestContext::default())
                .await
        }
    }

    #[tokio::test]
    async fn a_transcript_the_model_refuses_as_too_long_is_sent_shorter() {
        let small = SmallModel {
            most: 30_000,
            asked: Mutex::default(),
        };
        let answer = extract_session_summary(&long_session(40), &small, None).await;
        assert_eq!(answer.unwrap().content, "summary");
        assert!(small.asked.lock().unwrap().len() > 1);

        let hopeless = SmallModel {
            most: 0,
            asked: Mutex::default(),
        };
        let answer = extract_session_summary(&long_session(40), &hopeless, None).await;
        assert!(matches!(
            answer.unwrap_err().error,
            LLMError::ContextOverflow { .. }
        ));
        assert_eq!(hopeless.asked.lock().unwrap().len(), MAX_ATTEMPTS);
    }
}
