//! Test models shared by this crate's tests.

use async_trait::async_trait;
use koteli_core::model::{Conversation, MessageRole, Response, SamplingBackend, ToolCall};
use koteli_shared::context::LlmUsage;
use koteli_shared::error::LLMError;
use serde_json::json;

/// What the code worker's push-back starts with (I-025).
const PUSH_BACK: &str = "You have not written any file";

/// A model that first describes its change in prose, as a small model may,
/// and writes every target the worker's push-back names once pushed back.
///
/// WHY: the offline model writes nothing, and a worker that writes nothing
/// is refused (`files_written`), so a test that needs a merge through the
/// real worker needs a model that writes; this one also takes the
/// push-back's path.
pub(crate) struct WritesWhenPushedBack;

impl WritesWhenPushedBack {
    /// What it writes to each target.
    pub(crate) const CONTENT: &'static str = "written after the push-back\n";

    fn answer(content: &str, tool_calls: Vec<ToolCall>) -> Response {
        Response {
            content: content.into(),
            reasoning: String::new(),
            reasoning_signature: None,
            provider_state: None,
            token_usage: 10,
            usage: LlmUsage::default(),
            tool_calls,
        }
    }
}

#[async_trait]
impl SamplingBackend for WritesWhenPushedBack {
    async fn think(&self, conversation: Conversation) -> Result<Response, LLMError> {
        let Some(last) = conversation.messages.last() else {
            return Ok(Self::answer("the change is described here", Vec::new()));
        };
        if last.role == MessageRole::Tool {
            return Ok(Self::answer("written", Vec::new()));
        }
        let Some(targets) = last
            .content
            .strip_prefix(PUSH_BACK)
            .and_then(|rest| rest.split_once("targets ("))
            .and_then(|(_, rest)| rest.split_once(')'))
            .map(|(targets, _)| targets)
        else {
            return Ok(Self::answer("the change is described here", Vec::new()));
        };
        let calls = targets
            .split(", ")
            .enumerate()
            .map(|(index, path)| ToolCall {
                id: format!("call_{index}"),
                name: "write_file".into(),
                args: json!({"path": path, "content": Self::CONTENT}),
            })
            .collect();
        Ok(Self::answer("", calls))
    }
}
