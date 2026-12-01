//! A routed `new_task` turn under `[router] mode = "decide"` (I-066): the
//! turn delegates the user's message to a coding task with the routed
//! targets, without a chat model call, through the turn's own tool loop.

use koteli_core::model::{Conversation, MessageRole, Response, SamplingBackend, ToolCall};
use koteli_shared::error::LLMError;

/// The tool the routed turn calls.
const DELEGATE_TOOL: &str = "run_coding_task";

/// Answers a routed turn's two model calls: first one `run_coding_task`
/// with the message and the routed targets, then the tool's result as the
/// turn's reply. It spends no tokens.
pub(crate) struct RoutedDelegation {
    description: String,
    targets: Vec<String>,
    /// This turn's call id, so a result left in the history by an earlier
    /// turn is never taken for this one's.
    call_id: String,
}

impl RoutedDelegation {
    pub(crate) fn new(description: &str, targets: Vec<String>) -> Self {
        Self {
            description: description.trim().to_owned(),
            targets,
            call_id: format!(
                "{}{}",
                koteli_protocol::ROUTED_CALL_ID_PREFIX,
                uuid::Uuid::now_v7()
            ),
        }
    }
}

fn response(content: String, tool_calls: Vec<ToolCall>) -> Response {
    Response {
        content,
        reasoning: String::new(),
        reasoning_signature: None,
        provider_state: None,
        token_usage: 0,
        usage: Default::default(),
        tool_calls,
    }
}

/// A tool result's text without the untrusted-data wrapper it reaches a
/// model in (`serialize_untrusted_data`), or as it is.
fn unwrapped(content: &str) -> String {
    serde_json::from_str::<serde_json::Value>(content)
        .ok()
        .and_then(|value| {
            value
                .get("koteli_untrusted_data")?
                .get("content")?
                .as_str()
                .map(str::to_owned)
        })
        .unwrap_or_else(|| content.to_owned())
}

/// The routed turn's reply to the tool's `result`: a task's report as it
/// is, whether it merged, failed, or was cancelled; a refusal (the task
/// never ran) said to the user with what to do about that refusal.
///
/// WHY each case its own advice: one line asking for acceptance criteria
/// after every non-merge told a user who refused, cancelled, or watched a
/// task fail to fix something unrelated (I-082 F20).
fn reply(result: &str) -> String {
    // WHY by its opening: every delegation report starts so, a failed or
    // cancelled one behind the tool error's `error: `.
    let result = result.strip_prefix("error: ").unwrap_or(result);
    if result.starts_with("Coding task ") {
        return result.to_owned();
    }
    let routed = "This turn delegated your message directly (`[router] mode = \"decide\"`)";
    if result.ends_with(koteli_core::chat::NOT_ALLOWED) {
        return format!(
            "The routed task did not run: you did not allow it. {routed}; allow it when asked \
             (`koteli-cli ask --yes` allows it up front), or ask without a change verb to talk it through."
        );
    }
    let fix = if result.contains("acceptance_criteria") {
        "send it again with what must hold when it is done (acceptance criteria)"
    } else {
        "send it again rephrased"
    };
    format!(
        "The routed task did not run: {result}\n\n{routed}; {fix}, or ask without a change verb to talk it through."
    )
}

#[async_trait::async_trait]
impl SamplingBackend for RoutedDelegation {
    async fn think(&self, conversation: Conversation) -> Result<Response, LLMError> {
        let result = conversation.messages.iter().rev().find(|message| {
            message.role == MessageRole::Tool
                && message.tool_call_id.as_deref() == Some(self.call_id.as_str())
        });
        Ok(match result {
            // WHY the result as the reply: it is the task's report, which a
            // model-made delegation's reply restates anyway.
            Some(result) => response(reply(&unwrapped(&result.content)), Vec::new()),
            None => response(
                String::new(),
                vec![ToolCall {
                    id: self.call_id.clone(),
                    name: DELEGATE_TOOL.into(),
                    args: serde_json::json!({
                        "description": self.description,
                        "targets": self.targets,
                    }),
                }],
            ),
        })
    }
}

#[cfg(test)]
mod tests {
    use koteli_core::model::Message;

    use super::*;

    #[test]
    fn a_report_is_the_reply_and_a_refusal_is_said_to_the_user() {
        assert_eq!(
            reply("Coding task task-1 merged"),
            "Coding task task-1 merged"
        );
        let refused = reply(
            "this is a high-risk task (security-sensitive: src/auth/session.rs), so it needs `acceptance_criteria`",
        );
        assert!(
            refused.starts_with("The routed task did not run: this is a high-risk task"),
            "{refused}"
        );
        assert!(refused.contains("acceptance criteria"));
    }

    /// F20: a task that ran and failed or was cancelled is its report,
    /// not "did not run"; a refusal by the user says how to allow it; no
    /// reply asks for acceptance criteria a refusal did not ask for.
    #[test]
    fn each_way_a_routed_task_ends_gets_its_own_reply() {
        let failed = "error: Coding task task-1 failed after its retries: no file was written";
        assert_eq!(
            reply(failed),
            "Coding task task-1 failed after its retries: no file was written"
        );
        let cancelled = reply("error: Coding task task-2 was cancelled");
        assert!(cancelled.starts_with("Coding task task-2"), "{cancelled}");

        let denied = reply(&format!(
            "error: run_coding_task was not run: {}",
            koteli_core::chat::NOT_ALLOWED
        ));
        assert!(denied.contains("you did not allow it"), "{denied}");
        assert!(denied.contains("--yes"), "{denied}");
        assert!(!denied.contains("acceptance criteria"), "{denied}");

        let other = reply("the targets do not exist");
        assert!(other.contains("send it again rephrased"), "{other}");
        assert!(!other.contains("acceptance criteria"), "{other}");
    }

    fn conversation(messages: Vec<Message>) -> Conversation {
        Conversation::new(None, messages, 1024)
    }

    #[tokio::test]
    async fn the_routed_turn_delegates_once_then_replies_with_the_report_and_spends_nothing() {
        let routed = RoutedDelegation::new(" fix add in src/lib.rs ", vec!["src/lib.rs".into()]);
        let earlier = Message::tool("routed-earlier", "an earlier turn's report");

        let first = routed
            .think(conversation(vec![
                earlier.clone(),
                Message::user("fix add in src/lib.rs"),
            ]))
            .await
            .unwrap();

        assert_eq!(first.token_usage, 0);
        assert_eq!(
            first.tool_calls.len(),
            1,
            "an earlier turn's result is not this one's"
        );
        let call = &first.tool_calls[0];
        assert_eq!(call.name, "run_coding_task");
        assert_eq!(call.args["description"], "fix add in src/lib.rs");
        assert_eq!(call.args["targets"], serde_json::json!(["src/lib.rs"]));

        let report = Message::tool(
            call.id.clone(),
            koteli_shared::context::serialize_untrusted_data(
                "tool_result",
                "Coding task task-1 merged",
            ),
        );
        let second = routed
            .think(conversation(vec![
                earlier,
                Message::user("fix add in src/lib.rs"),
                report,
            ]))
            .await
            .unwrap();
        assert!(second.tool_calls.is_empty());
        assert_eq!(second.content, "Coding task task-1 merged");
        assert_eq!(second.token_usage, 0);
    }
}
