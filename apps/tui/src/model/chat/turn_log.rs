//! Work logs of turns whose messages never reached history.
//!
//! An interrupted or failed turn is rolled back: the tool transaction
//! discards its effects and the agent drops its assistant/tool messages.
//! Rebuilding the transcript from `messages` alone (reopen, compaction,
//! live attach) then erased everything the user watched the agent do. The
//! log keeps those rows with the turn's footer — display-only, so the model
//! never sees work that did not happen.

use std::time::Duration;

use koteli_core::tool::{ChatMessage, ChatRole};
use koteli_shared::context::truncate_chars;

use crate::session::StoredTurnLogEntry;

use super::{ChatEntry, ChatEntryKind, ChatModel, ToolActionState};

/// Per-row cap: footers.jsonl is rewritten on every append, so a log must
/// not carry whole file dumps.
const MAX_LOG_TEXT_CHARS: usize = 8_000;

impl ChatModel {
    /// Log of the turn being closed, when its work is absent from history.
    /// Completed turns and kept tool checkpoints render from `messages`.
    pub(super) fn discarded_turn_log(&self) -> Vec<StoredTurnLogEntry> {
        match &self.failed_turn {
            Some(failed) if turn_work_discarded(&self.messages, failed.turn_start) => {
                capture_turn_log(&self.entries)
            }
            _ => Vec::new(),
        }
    }
}

/// Whether nothing the turn produced (assistant or tool output) survives
/// in history past its start.
fn turn_work_discarded(messages: &[ChatMessage], turn_start: usize) -> bool {
    messages
        .get(turn_start..)
        .unwrap_or_default()
        .iter()
        .all(|message| !matches!(message.role, ChatRole::Assistant | ChatRole::Tool))
}

/// The rows the current turn rendered: everything after its prompt, or
/// after the previous footer for a `/retry` (which renders no prompt).
fn capture_turn_log(entries: &[ChatEntry]) -> Vec<StoredTurnLogEntry> {
    let start = entries
        .iter()
        .rposition(|entry| {
            matches!(
                entry.kind,
                ChatEntryKind::UserMessage
                    | ChatEntryKind::ResponseFooter
                    | ChatEntryKind::Separator
            )
        })
        .map_or(0, |index| index + 1);
    entries[start..].iter().filter_map(log_entry).collect()
}

fn log_entry(entry: &ChatEntry) -> Option<StoredTurnLogEntry> {
    let text = truncate_chars(&entry.text, MAX_LOG_TEXT_CHARS);
    match entry.kind {
        ChatEntryKind::Thought { .. } if !text.trim().is_empty() => {
            Some(StoredTurnLogEntry::Thought { text })
        }
        ChatEntryKind::AssistantToken if !text.trim().is_empty() => {
            Some(StoredTurnLogEntry::Assistant { text })
        }
        ChatEntryKind::ToolCall => {
            let (succeeded, output, duration_ms) = match &entry.action {
                Some(ToolActionState::Finished {
                    succeeded,
                    output,
                    duration,
                    ..
                }) => (
                    *succeeded,
                    truncate_chars(output, MAX_LOG_TEXT_CHARS),
                    duration.map(super::duration_to_millis),
                ),
                _ => (false, String::new(), None),
            };
            Some(StoredTurnLogEntry::ToolCall {
                text,
                succeeded,
                output,
                duration_ms,
            })
        }
        ChatEntryKind::ToolSuccess => Some(StoredTurnLogEntry::ToolResult {
            succeeded: true,
            text,
        }),
        ChatEntryKind::ToolError => Some(StoredTurnLogEntry::ToolResult {
            succeeded: false,
            text,
        }),
        ChatEntryKind::Thought { .. }
        | ChatEntryKind::AssistantToken
        | ChatEntryKind::UserMessage
        | ChatEntryKind::ResponseFooter
        | ChatEntryKind::Separator => None,
    }
}

/// Render a stored log as the collapsed rows a restored turn shows.
pub(super) fn push_turn_log(entries: &mut Vec<ChatEntry>, log: &[StoredTurnLogEntry]) {
    entries.extend(log.iter().map(|entry| match entry {
        StoredTurnLogEntry::Thought { text } => ChatEntry {
            kind: ChatEntryKind::Thought {
                duration: None,
                expanded: false,
            },
            text: text.clone(),
            action: None,
        },
        StoredTurnLogEntry::Assistant { text } => ChatEntry {
            kind: ChatEntryKind::AssistantToken,
            text: text.clone(),
            action: None,
        },
        StoredTurnLogEntry::ToolCall {
            text,
            succeeded,
            output,
            duration_ms,
        } => ChatEntry {
            kind: ChatEntryKind::ToolCall,
            text: text.clone(),
            action: Some(ToolActionState::Finished {
                duration: duration_ms.map(Duration::from_millis),
                succeeded: *succeeded,
                output: output.clone(),
                expanded: super::tool_expanded_by_default(text),
            }),
        },
        StoredTurnLogEntry::ToolResult { succeeded, text } => ChatEntry {
            kind: if *succeeded {
                ChatEntryKind::ToolSuccess
            } else {
                ChatEntryKind::ToolError
            },
            text: text.clone(),
            action: None,
        },
    }));
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};

    use async_trait::async_trait;
    use chrono::Utc;
    use koteli_core::chat::{ChatBackend, ChatConfig, ChatFailure, ChatResponse};
    use koteli_core::tool::{
        AgentToolRuntime, Tool, ToolCall, ToolDef, ToolResult, TurnTransaction,
    };
    use serde_json::{Value, json};

    use super::*;
    use crate::session::{StoredMessage, StoredTurnFooter};

    /// How the scripted backend answers once its tool call has run.
    #[derive(Clone, Copy)]
    enum AfterTool {
        Hang,
        Fail,
        Answer,
    }

    /// First call: reasoning plus one `probe` call. Later calls follow `after`.
    struct ToolTurnBackend {
        calls: AtomicUsize,
        after: AfterTool,
    }

    impl ToolTurnBackend {
        fn new(after: AfterTool) -> Arc<Self> {
            Arc::new(Self {
                calls: AtomicUsize::new(0),
                after,
            })
        }
    }

    fn response(content: &str, tool_calls: Vec<ToolCall>) -> ChatResponse {
        ChatResponse {
            content: content.into(),
            reasoning: if tool_calls.is_empty() {
                String::new()
            } else {
                "planning the probe".into()
            },
            reasoning_signature: None,
            provider_state: None,
            tool_calls,
            token_usage: 0,
            telemetry: None,
        }
    }

    #[async_trait]
    impl ChatBackend for ToolTurnBackend {
        async fn chat(
            &self,
            _messages: &[ChatMessage],
            _system_prompt: Option<&str>,
            _tools: &[ToolDef],
        ) -> Result<ChatResponse, ChatFailure> {
            if self.calls.fetch_add(1, Ordering::SeqCst) == 0 {
                return Ok(response(
                    "",
                    vec![ToolCall {
                        id: "call-probe".into(),
                        name: "probe".into(),
                        args: json!({"path": "src/lib.rs"}),
                    }],
                ));
            }
            match self.after {
                AfterTool::Hang => std::future::pending().await,
                AfterTool::Fail => Err(ChatFailure::invalid("provider dropped")),
                AfterTool::Answer => Ok(response("all done", Vec::new())),
            }
        }
    }

    struct ProbeTool;

    #[async_trait]
    impl Tool for ProbeTool {
        fn def(&self) -> ToolDef {
            ToolDef {
                name: "probe".into(),
                description: "probe".into(),
                input_schema: json!({"type": "object"}),
                is_destructive: false,
            }
        }

        async fn call(&self, _args: Value) -> ToolResult {
            ToolResult::Text("probe output".into())
        }
    }

    /// The TUI's chat runtime is transactional: failures roll back.
    struct NoopTransaction;

    #[async_trait]
    impl TurnTransaction for NoopTransaction {
        async fn begin(&self) -> Result<(), String> {
            Ok(())
        }
        async fn commit(&self) -> Result<(), String> {
            Ok(())
        }
        async fn rollback(&self) -> Result<(), String> {
            Ok(())
        }
    }

    fn chat_with(backend: Arc<ToolTurnBackend>, transactional: bool) -> ChatModel {
        let tools: Vec<Arc<dyn Tool>> = vec![Arc::new(ProbeTool)];
        let transaction: Option<Arc<dyn TurnTransaction>> =
            transactional.then(|| Arc::new(NoopTransaction) as Arc<dyn TurnTransaction>);
        let mut chat = ChatModel::new(
            backend,
            AgentToolRuntime::new(tools, transaction),
            ChatConfig::default(),
        );
        chat.model_name = "qwen-3".into();
        chat
    }

    async fn drive(chat: &mut ChatModel, until: impl Fn(&ChatModel) -> bool) {
        for _ in 0..200 {
            tokio::task::yield_now().await;
            chat.poll_events();
            if until(chat) {
                return;
            }
        }
        panic!("chat never reached the expected state");
    }

    fn tool_finished(chat: &ChatModel) -> bool {
        chat.entries
            .iter()
            .any(|entry| matches!(entry.action, Some(ToolActionState::Finished { .. })))
    }

    /// Reopen the session the way the app does: persisted messages plus
    /// the synced footers.
    fn reopen(chat: &ChatModel) -> ChatModel {
        let stored = chat
            .messages
            .iter()
            .cloned()
            .map(|message| StoredMessage {
                timestamp: Utc::now(),
                message,
                agent: "Ask".into(),
                model: "qwen-3".into(),
                token_usage: 0,
            })
            .collect();
        let footers = chat
            .pending_turn_footers()
            .iter()
            .map(|footer| StoredTurnFooter {
                after_message_count: footer.after_local_count,
                agent: footer.agent.clone(),
                model: footer.model.clone(),
                elapsed: footer.elapsed.clone(),
                status: footer.status.clone(),
                log: footer.log.clone(),
                tool_durations_ms: Default::default(),
            })
            .collect();
        let mut reopened = chat_with(ToolTurnBackend::new(AfterTool::Answer), false);
        reopened.restore_session(stored, 0, None, None, footers, 0);
        reopened
    }

    fn transcript(chat: &ChatModel) -> Vec<String> {
        chat.entries
            .iter()
            .filter_map(|entry| match (&entry.kind, &entry.action) {
                (ChatEntryKind::UserMessage, _) => Some(format!("user:{}", entry.text)),
                (ChatEntryKind::Thought { .. }, _) => Some(format!("thought:{}", entry.text)),
                (ChatEntryKind::AssistantToken, _) => Some(format!("assistant:{}", entry.text)),
                (
                    ChatEntryKind::ToolCall,
                    Some(ToolActionState::Finished {
                        succeeded, output, ..
                    }),
                ) => Some(format!("tool:{succeeded}:{output}")),
                (ChatEntryKind::ResponseFooter, _) => {
                    Some(format!("footer:{}", entry.text.rsplit('|').next().unwrap()))
                }
                _ => None,
            })
            .collect()
    }

    #[tokio::test]
    async fn interrupted_tool_turn_keeps_its_work_log_across_reopen() {
        let mut chat = chat_with(ToolTurnBackend::new(AfterTool::Hang), true);
        chat.send("inspect the crate".into());
        drive(&mut chat, tool_finished).await;

        chat.interrupt();

        let live = transcript(&chat);
        assert_eq!(
            live,
            vec![
                "user:inspect the crate",
                "thought:planning the probe",
                "tool:true:probe output",
                "footer:interrupted",
            ]
        );
        // History (model context) keeps only the prompt: the rolled-back
        // tool work is display-only.
        assert_eq!(chat.messages, vec![ChatMessage::user("inspect the crate")]);

        let reopened = reopen(&chat);
        assert_eq!(transcript(&reopened), live);
        assert_eq!(reopened.messages, chat.messages);
    }

    #[tokio::test]
    async fn a_transactional_failure_after_a_tool_keeps_its_work_in_history() {
        // WHY: since I-092 S2 (D33) a turn that fails after a completed tool
        // call commits it and keeps it in history, as a non-transactional
        // one always did, so its work renders once, from history, and no
        // log is kept beside it.
        let mut chat = chat_with(ToolTurnBackend::new(AfterTool::Fail), true);
        chat.send("inspect the crate".into());
        drive(&mut chat, |chat| !chat.agent_busy).await;

        let roles: Vec<_> = chat.messages.iter().map(|message| message.role).collect();
        assert_eq!(roles, [ChatRole::User, ChatRole::Assistant, ChatRole::Tool]);
        assert!(chat.pending_turn_footers()[0].log.is_empty());
        let reopened = transcript(&reopen(&chat));
        assert_eq!(
            reopened
                .iter()
                .filter(|row| row.starts_with("tool:"))
                .count(),
            1,
            "{reopened:?}"
        );
        let footer = reopened.last().expect("a footer");
        assert!(
            footer.starts_with("footer:error:") && footer.contains("provider dropped"),
            "unexpected footer: {footer}"
        );
    }

    #[tokio::test]
    async fn turns_whose_work_reached_history_record_no_log() {
        // Completed turn: its messages render the work on reopen.
        let mut done = chat_with(ToolTurnBackend::new(AfterTool::Answer), true);
        done.send("inspect".into());
        drive(&mut done, |chat| !chat.agent_busy).await;
        assert!(done.pending_turn_footers()[0].log.is_empty());
        assert_eq!(transcript(&reopen(&done)), transcript(&done));

        // Non-transactional failure keeps the completed tool batch as a
        // checkpoint in history: a log would render it twice.
        let mut kept = chat_with(ToolTurnBackend::new(AfterTool::Fail), false);
        kept.send("inspect".into());
        drive(&mut kept, |chat| !chat.agent_busy).await;
        assert!(kept.messages.len() > 1);
        assert!(kept.pending_turn_footers()[0].log.is_empty());
        let reopened = transcript(&reopen(&kept));
        assert_eq!(
            reopened
                .iter()
                .filter(|row| row.starts_with("tool:"))
                .count(),
            1
        );
    }

    #[test]
    fn log_rows_are_capped_and_empty_logs_stay_off_disk() {
        let long = "x".repeat(MAX_LOG_TEXT_CHARS + 50);
        let log = capture_turn_log(&[
            ChatEntry {
                kind: ChatEntryKind::UserMessage,
                text: "prompt".into(),
                action: None,
            },
            ChatEntry {
                kind: ChatEntryKind::AssistantToken,
                text: long,
                action: None,
            },
            ChatEntry {
                kind: ChatEntryKind::AssistantToken,
                text: "  ".into(),
                action: None,
            },
        ]);
        let [StoredTurnLogEntry::Assistant { text }] = log.as_slice() else {
            panic!("expected one capped assistant row: {log:?}");
        };
        assert_eq!(text.chars().count(), MAX_LOG_TEXT_CHARS + 3);

        let footer = StoredTurnFooter {
            after_message_count: 1,
            agent: "Ask".into(),
            model: "qwen-3".into(),
            elapsed: "1s".into(),
            status: None,
            log: Vec::new(),
            tool_durations_ms: Default::default(),
        };
        let encoded = serde_json::to_string(&footer).unwrap();
        assert!(!encoded.contains("log"));
        // Footers written before logs existed still load.
        let legacy: StoredTurnFooter = serde_json::from_str(
            r#"{"after_message_count":1,"agent":"Ask","model":"m","elapsed":"1s"}"#,
        )
        .unwrap();
        assert!(legacy.log.is_empty());
    }
}
