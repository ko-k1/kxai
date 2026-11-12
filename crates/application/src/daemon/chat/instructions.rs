//! The project's instruction file, given to every daemon turn as guidance.
//!
//! WHY a file in the repository: other agent harnesses read an `AGENTS.md`
//! at the project root, so a project written for them guides koteli too, and
//! `/init` writes a starting one. WHY untrusted: it arrives with a cloned
//! repository, so it is reference data for the model, never an instruction
//! that changes what a turn may do. Permissions stay with the profile and
//! the confirmation policy.

use std::path::Path;
use std::sync::Arc;

use async_trait::async_trait;
use koteli_core::chat::{
    ChatBackend, ChatFailure, ChatResponse, ChatStreamDelta, LlmRequestContext,
};
use koteli_core::tool::{ChatMessage, ToolDef};
use koteli_infrastructure::project_path::ProjectPathResolver;
use tokio::sync::mpsc;

/// The instruction file's name at the project root.
pub(crate) const INSTRUCTIONS_FILE: &str = "AGENTS.md";
/// The most of the file a turn receives.
///
/// WHY bounded: the file is sent with every model call of every turn, so a
/// large one would crowd out the conversation it is meant to guide.
pub(crate) const MAX_INSTRUCTION_BYTES: usize = 32 * 1024;
/// The source label the model sees on the guidance.
pub(crate) const INSTRUCTIONS_SOURCE: &str = "project_instructions:AGENTS.md";

/// The guidance message for turns in `project_root`, or `None` when the
/// project has no readable `AGENTS.md`.
///
/// A file reached through a link is refused, as the repository refuses one,
/// so the guidance cannot be read from outside the project.
pub(crate) fn project_instructions(project_root: &Path) -> Option<ChatMessage> {
    let path = match ProjectPathResolver::new(project_root)
        .and_then(|resolver| resolver.resolve_without_links(INSTRUCTIONS_FILE))
    {
        Ok(path) => path,
        Err(error) => {
            tracing::warn!(%error, "project instructions skipped");
            return None;
        }
    };
    let bytes = match std::fs::read(&path) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return None,
        Err(error) => {
            tracing::warn!(path = %path.display(), %error, "project instructions unreadable");
            return None;
        }
    };
    let total = bytes.len();
    let mut text = String::from_utf8_lossy(&bytes[..total.min(MAX_INSTRUCTION_BYTES)]).into_owned();
    if total > MAX_INSTRUCTION_BYTES {
        // WHY trimmed: the cut may fall inside a character, which the lossy
        // decode turned into a replacement character.
        while text.ends_with('\u{FFFD}') {
            text.pop();
        }
        text.push_str(&format!(
            "\n\n[{INSTRUCTIONS_FILE} is {total} bytes; only the first {MAX_INSTRUCTION_BYTES} are shown]"
        ));
    }
    if text.trim().is_empty() {
        return None;
    }
    tracing::debug!(bytes = total, "project instructions loaded");
    Some(ChatMessage::untrusted_user(text, INSTRUCTIONS_SOURCE))
}

/// A chat backend that sends `guidance` ahead of the conversation on every
/// call.
///
/// WHY outside the conversation: the conversation is the transcript a client
/// stores and sends back next turn. Kept there, the guidance would repeat
/// once per turn and outlive an edit of the file.
pub(crate) struct GuidedChatBackend {
    inner: Arc<dyn ChatBackend>,
    guidance: ChatMessage,
}

impl GuidedChatBackend {
    pub(crate) fn new(inner: Arc<dyn ChatBackend>, guidance: ChatMessage) -> Self {
        Self { inner, guidance }
    }

    fn with_guidance(&self, messages: &[ChatMessage]) -> Vec<ChatMessage> {
        std::iter::once(self.guidance.clone())
            .chain(messages.iter().cloned())
            .collect()
    }
}

#[async_trait]
impl ChatBackend for GuidedChatBackend {
    async fn chat(
        &self,
        messages: &[ChatMessage],
        system_prompt: Option<&str>,
        tools: &[ToolDef],
    ) -> Result<ChatResponse, ChatFailure> {
        self.inner
            .chat(&self.with_guidance(messages), system_prompt, tools)
            .await
    }

    async fn chat_with_context(
        &self,
        messages: &[ChatMessage],
        system_prompt: Option<&str>,
        tools: &[ToolDef],
        request_context: &LlmRequestContext,
    ) -> Result<ChatResponse, ChatFailure> {
        self.inner
            .chat_with_context(
                &self.with_guidance(messages),
                system_prompt,
                tools,
                request_context,
            )
            .await
    }

    async fn chat_with_context_stream(
        &self,
        messages: &[ChatMessage],
        system_prompt: Option<&str>,
        tools: &[ToolDef],
        request_context: &LlmRequestContext,
        stream_tx: mpsc::Sender<ChatStreamDelta>,
    ) -> Result<ChatResponse, ChatFailure> {
        self.inner
            .chat_with_context_stream(
                &self.with_guidance(messages),
                system_prompt,
                tools,
                request_context,
                stream_tx,
            )
            .await
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;

    use koteli_shared::context::ContextTrust;

    use super::*;

    #[test]
    fn a_project_without_the_file_has_no_guidance() {
        let root = tempfile::tempdir().unwrap();
        assert!(project_instructions(root.path()).is_none());
    }

    #[test]
    fn the_file_becomes_untrusted_guidance_with_its_source() {
        let root = tempfile::tempdir().unwrap();
        std::fs::write(
            root.path().join(INSTRUCTIONS_FILE),
            "Run `make check` before done.\n",
        )
        .unwrap();

        let guidance = project_instructions(root.path()).expect("guidance");

        assert_eq!(guidance.content, "Run `make check` before done.\n");
        assert_eq!(guidance.trust, ContextTrust::UntrustedData);
        assert_eq!(guidance.source.as_deref(), Some(INSTRUCTIONS_SOURCE));
    }

    #[test]
    fn an_oversized_file_is_cut_and_says_so() {
        let root = tempfile::tempdir().unwrap();
        // A two-byte character straddles the limit.
        let mut text = "a".repeat(MAX_INSTRUCTION_BYTES - 1);
        text.push('é');
        text.push_str(&"b".repeat(100));
        std::fs::write(root.path().join(INSTRUCTIONS_FILE), &text).unwrap();

        let guidance = project_instructions(root.path()).expect("guidance");

        assert!(
            guidance
                .content
                .starts_with(&"a".repeat(MAX_INSTRUCTION_BYTES - 1))
        );
        assert!(!guidance.content.contains('\u{FFFD}'), "no half character");
        assert!(!guidance.content.contains("bb"), "nothing past the limit");
        assert!(
            guidance.content.ends_with(&format!(
                "only the first {MAX_INSTRUCTION_BYTES} are shown]"
            )),
            "{}",
            &guidance.content[guidance.content.len() - 80..]
        );
    }

    #[cfg(unix)]
    #[test]
    fn a_file_reached_through_a_link_is_refused() {
        let outside = tempfile::tempdir().unwrap();
        let root = tempfile::tempdir().unwrap();
        std::fs::write(outside.path().join("notes.md"), "read me from outside").unwrap();
        std::os::unix::fs::symlink(
            outside.path().join("notes.md"),
            root.path().join(INSTRUCTIONS_FILE),
        )
        .unwrap();

        assert!(project_instructions(root.path()).is_none());
    }

    #[test]
    fn an_empty_file_gives_no_guidance() {
        let root = tempfile::tempdir().unwrap();
        std::fs::write(root.path().join(INSTRUCTIONS_FILE), " \n\n").unwrap();
        assert!(project_instructions(root.path()).is_none());
    }

    struct Recording(Mutex<Vec<Vec<ChatMessage>>>);

    #[async_trait]
    impl ChatBackend for Recording {
        async fn chat(
            &self,
            messages: &[ChatMessage],
            _system_prompt: Option<&str>,
            _tools: &[ToolDef],
        ) -> Result<ChatResponse, ChatFailure> {
            self.0.lock().unwrap().push(messages.to_vec());
            Ok(ChatResponse {
                content: "ok".into(),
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
    async fn every_call_sends_the_guidance_first_and_leaves_the_conversation_alone() {
        let inner = Arc::new(Recording(Mutex::new(Vec::new())));
        let guided = GuidedChatBackend::new(
            inner.clone(),
            ChatMessage::untrusted_user("conventions", INSTRUCTIONS_SOURCE),
        );
        let conversation = vec![ChatMessage::user("hello")];
        let (stream_tx, _stream_rx) = mpsc::channel(4);

        guided.chat(&conversation, None, &[]).await.unwrap();
        guided
            .chat_with_context_stream(
                &conversation,
                None,
                &[],
                &LlmRequestContext::default(),
                stream_tx,
            )
            .await
            .unwrap();

        let calls = inner.0.lock().unwrap();
        assert_eq!(calls.len(), 2);
        for call in calls.iter() {
            assert_eq!(call.len(), 2);
            assert_eq!(call[0].content, "conventions");
            assert_eq!(call[1].content, "hello");
        }
        assert_eq!(conversation.len(), 1);
    }
}
