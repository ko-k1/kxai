use koteli_core::chat::{ChatBackend, ChatResponse};
use koteli_core::chat::{ChatFailure, LlmRequestContext};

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

/// Ask `backend` to summarize `messages` in at most `max_output_tokens`.
///
/// WHY untrusted: the transcript holds tool output and model text, which the
/// compactor must read as data, never as instructions.
pub async fn extract_session_summary(
    messages: &[koteli_core::tool::ChatMessage],
    backend: &dyn ChatBackend,
    max_output_tokens: u64,
) -> Result<ChatResponse, ChatFailure> {
    let conversation_text = format_conversation(messages);

    let user_prompt = format!(
        "Summarize the following conversation. Preserve user goals, key decisions, active todos, file paths, function names, tool commands, and important error messages. Output the summary in the Markdown format specified.\n\n{}",
        conversation_text
    );

    let response = backend
        .chat_with_context(
            &[koteli_core::tool::ChatMessage::untrusted_user(
                user_prompt,
                "compactor_transcript",
            )],
            Some(COMPACT_SYSTEM_PROMPT),
            &[],
            &LlmRequestContext {
                purpose: "compaction".into(),
                max_output_tokens: Some(max_output_tokens),
                ..LlmRequestContext::default()
            },
        )
        .await?;

    Ok(response)
}

fn format_conversation(messages: &[koteli_core::tool::ChatMessage]) -> String {
    let mut result = String::new();
    for (i, msg) in messages.iter().enumerate() {
        let role = match msg.role {
            koteli_core::tool::ChatRole::User => "User",
            koteli_core::tool::ChatRole::Assistant => "Assistant",
            koteli_core::tool::ChatRole::Tool => "Tool",
        };
        result.push_str(&format!("{}. {}: {}\n\n", i + 1, role, msg.content));
    }
    result
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;

    use async_trait::async_trait;
    use koteli_core::tool::{ChatMessage, ChatRole, ToolDef};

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

    /// Pins the request the compactor sends, so moving it changes nothing.
    #[tokio::test]
    async fn the_compactor_sends_the_transcript_as_untrusted_data() {
        let backend = RecordsRequest::default();
        let messages = [
            ChatMessage::user("fix the parser"),
            ChatMessage::assistant("done"),
        ];

        let response = extract_session_summary(&messages, &backend, 1_234)
            .await
            .unwrap();

        assert_eq!(response.content, "summary");
        let (sent, system, context) = backend.seen.lock().unwrap().take().unwrap();
        assert_eq!(system.as_deref(), Some(COMPACT_SYSTEM_PROMPT));
        assert_eq!(context.purpose, "compaction");
        assert_eq!(context.max_output_tokens, Some(1_234));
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
}
