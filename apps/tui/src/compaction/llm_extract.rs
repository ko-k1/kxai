use kxai_core::chat::{ChatBackend, ChatResponse};
use kxai_shared::protocol::ChatFailure;
use kxai_shared::protocol::LlmRequestContext;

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

## Tool Output Offloads
- References to large tool outputs using [<<ccr:HASH>>] format
- Summary of what each offloaded output contained

## Original Message References
- Indicate which messages were summarized

Rules:
1. Never fabricate information — if uncertain, keep the original text or CCR marker
2. Preserve user goals, requests, and questions exactly
3. Preserve all file paths, function names, and important error messages
4. Never include inline code longer than one line — reference by path instead
5. Use [<<ccr:HASH>>] markers for any content that is offloaded
6. Keep the summary under the specified token limit
";

pub async fn extract_session_summary(
    messages: &[kxai_core::tool::ChatMessage],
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
            &[kxai_core::tool::ChatMessage::untrusted_user(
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

fn format_conversation(messages: &[kxai_core::tool::ChatMessage]) -> String {
    let mut result = String::new();
    for (i, msg) in messages.iter().enumerate() {
        let role = match msg.role {
            kxai_core::tool::ChatRole::User => "User",
            kxai_core::tool::ChatRole::Assistant => "Assistant",
            kxai_core::tool::ChatRole::Tool => "Tool",
        };
        result.push_str(&format!("{}. {}: {}\n\n", i + 1, role, msg.content));
    }
    result
}

pub fn extract_ccr_markers(content: &str) -> Vec<String> {
    let mut markers = Vec::new();
    let re = regex::Regex::new(r"<<ccr:([a-f0-9]+)>>").unwrap();
    for cap in re.captures_iter(content) {
        if let Some(hash) = cap.get(1) {
            markers.push(hash.as_str().to_string());
        }
    }
    markers
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_extract_ccr_markers() {
        let input = "Some text <<ccr:abc123>> more text <<ccr:def456>>";
        let markers = extract_ccr_markers(input);
        assert_eq!(markers, vec!["abc123", "def456"]);
    }

    #[test]
    fn test_extract_ccr_markers_empty() {
        let markers = extract_ccr_markers("no markers here");
        assert!(markers.is_empty());
    }
}
