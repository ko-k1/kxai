use koteli_core::tool::{ChatMessage, ChatRole};

/// A rough token count of `messages`: four bytes per token of content and
/// tool calls.
pub fn estimate_messages_tokens(messages: &[ChatMessage]) -> u64 {
    messages.iter().map(estimate_message_tokens).sum()
}

fn estimate_message_tokens(message: &ChatMessage) -> u64 {
    let bytes = message.content.len()
        + serde_json::to_vec(&message.tool_calls)
            .map(|value| value.len())
            .unwrap_or_default();
    bytes.div_ceil(4) as u64
}

/// Returns a user-message boundary so assistant tool calls and their results
/// always stay in the same retained turn.
pub fn whole_turn_split(messages: &[ChatMessage], target_tokens: Option<u64>) -> Option<usize> {
    let user_starts: Vec<usize> = messages
        .iter()
        .enumerate()
        .filter_map(|(index, message)| message.is_direct_user_request().then_some(index))
        .collect();
    if user_starts.len() < 2 {
        return None;
    }

    if let Some(target) = target_tokens {
        let mut suffix_tokens = vec![0_u64; messages.len() + 1];
        for index in (0..messages.len()).rev() {
            suffix_tokens[index] =
                suffix_tokens[index + 1].saturating_add(estimate_message_tokens(&messages[index]));
        }
        if suffix_tokens[0] <= target {
            return None;
        }
        let mut keep_start = *user_starts.last()?;
        for &start in user_starts.iter().rev().skip(1) {
            if suffix_tokens[start] > target {
                break;
            }
            keep_start = start;
        }
        return (keep_start > 0).then_some(keep_start);
    }

    let candidate = messages.len().saturating_sub(5);
    user_starts
        .iter()
        .copied()
        .rfind(|start| *start > 0 && *start <= candidate)
        .or_else(|| user_starts.iter().copied().find(|start| *start > 0))
}

/// The summary's output limit: a tenth of the context window, 256 to 2000
/// tokens, or 1000 when the window is unknown.
pub fn summary_output_limit(context_window: Option<u64>) -> u64 {
    context_window
        .map(|window| (window / 10).clamp(256, 2_000))
        .unwrap_or(1_000)
}

/// Whether `summary` is worth keeping: not empty, and smaller than what it
/// replaces.
pub fn accepts_summary(summary: &str, removed_tokens: u64) -> bool {
    !summary.trim().is_empty() && (estimate_text_tokens(summary) as u64) < removed_tokens
}

/// A summary built without a model, from the messages themselves: the
/// fallback when the compactor fails or does not shrink the context.
pub fn local_structured_summary(messages: &[ChatMessage], max_tokens: u64) -> String {
    let latest_user = messages
        .iter()
        .enumerate()
        .rev()
        .find(|(_, message)| message.is_direct_user_request());
    let mut lines = vec!["## Compacted History".to_string()];
    if let Some((index, message)) = latest_user {
        lines.push(format!(
            "Latest removed user request ({}): {}",
            index + 1,
            snippet(&message.content, 320)
        ));
    }
    lines.push("Newest removed context:".into());
    for (index, message) in messages.iter().enumerate().rev() {
        let role = match message.role {
            ChatRole::User => "User",
            ChatRole::Assistant => "Assistant",
            ChatRole::Tool => "Tool",
        };
        let text = snippet(&message.content, 160);
        if !text.is_empty() {
            lines.push(format!("- {} {role}: {text}", index + 1));
        }
    }
    snippet(&lines.join("\n"), max_tokens.saturating_mul(4) as usize)
}

fn estimate_text_tokens(text: &str) -> usize {
    let symbol_chars = text
        .chars()
        .filter(|character| !character.is_alphanumeric() && !character.is_whitespace())
        .count();
    let total_chars = text.len();
    let symbol_ratio = if total_chars == 0 {
        0.0
    } else {
        symbol_chars as f64 / total_chars as f64
    };
    let characters_per_token = if symbol_ratio > 0.15 { 2.5 } else { 4.0 };
    (total_chars as f64 / characters_per_token) as usize
}

fn snippet(value: &str, max_chars: usize) -> String {
    value
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .chars()
        .take(max_chars)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn split_keeps_complete_tool_turns() {
        let messages = vec![
            ChatMessage::user("old".repeat(40)),
            ChatMessage::assistant("calling"),
            ChatMessage::tool("call", "result"),
            ChatMessage::assistant("done"),
            ChatMessage::user("new"),
            ChatMessage::assistant("answer"),
        ];

        assert_eq!(whole_turn_split(&messages, Some(10)), Some(4));
        assert_eq!(
            messages[whole_turn_split(&messages, Some(10)).unwrap()].content,
            "new"
        );
    }

    #[test]
    fn fallback_prioritizes_latest_removed_user_request() {
        let summary = local_structured_summary(
            &[
                ChatMessage::user("first"),
                ChatMessage::assistant("reply"),
                ChatMessage::user("latest instruction"),
            ],
            100,
        );
        assert!(summary.contains("Latest removed user request (3): latest instruction"));
    }

    #[test]
    fn attachments_and_delegation_stay_grouped_with_their_direct_request() {
        let messages = vec![
            ChatMessage::user("old".repeat(40)),
            ChatMessage::untrusted_user("large attachment", "repository_file:src/lib.rs"),
            ChatMessage::user_instruction("delegate", "generated_agent_delegation"),
            ChatMessage::assistant("done"),
            ChatMessage::user("new request"),
            ChatMessage::assistant("answer"),
        ];

        assert_eq!(whole_turn_split(&messages, Some(10)), Some(4));
        let summary = local_structured_summary(&messages[..4], 100);
        assert!(summary.contains("Latest removed user request (1): old"));
        assert!(!summary.contains("Latest removed user request (3)"));
    }

    #[test]
    fn summary_limit_and_acceptance_reject_empty_or_nonshrinking_output() {
        assert_eq!(summary_output_limit(None), 1_000);
        assert_eq!(summary_output_limit(Some(1_000)), 256);
        assert_eq!(summary_output_limit(Some(50_000)), 2_000);
        assert!(!accepts_summary("", 10));
        assert!(!accepts_summary(&"x".repeat(40), 10));
        assert!(accepts_summary("short", 10));
    }
}
