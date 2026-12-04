mod footers;
mod index;
mod messages;
mod persistence;
mod retry;

use std::collections::BTreeMap;
use std::path::PathBuf;

use chrono::{DateTime, Utc};
use koteli_core::tool::ChatMessage;
use koteli_shared::context::LlmCallTelemetry;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

pub const MAX_SESSION_TITLE_CHARS: usize = 60;

pub fn normalize_session_title(title: &str) -> String {
    title
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .chars()
        .take(MAX_SESSION_TITLE_CHARS)
        .collect()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct AutoCompactOverride {
    pub enabled: bool,
    pub threshold: u8,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CompactionRecord {
    pub timestamp: DateTime<Utc>,
    pub removed_messages: usize,
    pub before_tokens: u64,
    pub after_tokens: u64,
    pub method: String,
}

pub struct CompactionWrite<'a> {
    pub session_id: Uuid,
    pub raw_message_count: usize,
    pub removed: &'a [ChatMessage],
    pub replacement: &'a [ChatMessage],
    pub agent: &'a str,
    pub model: &'a str,
    pub cumulative_token_usage: u64,
    pub telemetry: Option<LlmCallTelemetry>,
    pub record: CompactionRecord,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SessionInfo {
    pub id: Uuid,
    pub title: String,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
    pub compact_head: usize,
    pub token_usage: u64,
    pub message_count: usize,
    pub agent: String,
    pub model: String,
    #[serde(default)]
    pub last_telemetry: Option<LlmCallTelemetry>,
    #[serde(default)]
    pub auto_compact_override: Option<AutoCompactOverride>,
    #[serde(default)]
    pub last_compaction: Option<CompactionRecord>,
    /// Profile whose model answers this session's turns (`/models`); absent
    /// for the agent role's own. Added without a format bump: older files
    /// load with none, and an older TUI ignores it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model_profile: Option<String>,
    /// `provider/model` answering this session's turns (`/models`, I-082
    /// S8); wins over `model_profile`. Added without a format bump, as
    /// `model_profile` was.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model_id: Option<String>,
    /// Thinking level sent with this session's turns (`/models`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reasoning_effort: Option<koteli_shared::reasoning::ReasoningEffort>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StoredMessage {
    pub timestamp: DateTime<Utc>,
    pub message: ChatMessage,
    pub agent: String,
    pub model: String,
    pub token_usage: u64,
}

/// Durable record of one agent turn-end meta footer (`Agent · model · elapsed[ · status]`).
///
/// `after_message_count` is the raw (pre-compaction) message count in
/// `messages.jsonl` after the turn's messages were appended. On load, footers
/// with `after_message_count <= compact_head` are compacted away, and the
/// remainder is converted to a post-compaction slice index via
/// `after_message_count - compact_head`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StoredTurnFooter {
    pub after_message_count: usize,
    pub agent: String,
    pub model: String,
    pub elapsed: String,
    #[serde(default)]
    pub status: Option<String>,
    /// Visible work of a turn that never reached `messages.jsonl`
    /// (interrupted, failed, rolled back): rendered before the footer so a
    /// reopened session shows what the agent did. Display-only, never sent
    /// to the model — the turn's effects were discarded with it.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub log: Vec<StoredTurnLogEntry>,
    /// Milliseconds each tool call of the turn ran, keyed by call id, so a
    /// reopened session still shows how long its tools took.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub tool_durations_ms: BTreeMap<String, u64>,
}

/// One transcript row of an unpersisted turn's work log.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum StoredTurnLogEntry {
    Thought {
        text: String,
    },
    Assistant {
        text: String,
    },
    ToolCall {
        text: String,
        succeeded: bool,
        output: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        duration_ms: Option<u64>,
    },
    ToolResult {
        succeeded: bool,
        text: String,
    },
}

/// Single construction site for turn-end footer text
/// (`agent|model|elapsed[|status]`). An empty status renders nothing, so
/// success markers stay tripartite. Status text is flattened to one line
/// with `|` replaced: provider errors carry newlines and JSON, which would
/// otherwise split into bogus footer fields or break the footer row.
///
/// WHY: it lives here, not in `model::chat`, so the benchmark library
/// (`lib.rs`), which compiles `session` without `model`, still builds.
pub(crate) fn format_turn_footer(
    agent: &str,
    model: &str,
    elapsed: &str,
    status: Option<&str>,
) -> String {
    let mut text = format!("{agent}|{model}|{elapsed}");
    let status = status
        .map(|status| status.split_whitespace().collect::<Vec<_>>().join(" "))
        .filter(|status| !status.is_empty());
    if let Some(status) = status {
        text.push('|');
        text.push_str(&status.replace('|', "/"));
    }
    text
}

impl StoredTurnFooter {
    pub fn footer_text(&self) -> String {
        format_turn_footer(
            &self.agent,
            &self.model,
            &self.elapsed,
            self.status.as_deref(),
        )
    }
}

/// A retryable interrupted/failed turn: prepared messages plus whether a
/// retry is safe (`false` when tools may already have run).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct StagedRetry {
    pub messages: Vec<ChatMessage>,
    #[serde(default = "default_retry_allowed")]
    pub retry_allowed: bool,
}

fn default_retry_allowed() -> bool {
    true
}

/// What opening a session reads from its log ([`SessionStore::open_log`]).
#[derive(Debug)]
pub struct OpenedLog {
    /// The messages after the compaction head, as `load_messages` gives them.
    pub messages: Vec<StoredMessage>,
    /// The turn to offer for retry, as `load_recoverable_turn` gives it.
    pub recovered_turn: Option<StagedRetry>,
    pub recovery_error: Option<String>,
}

pub struct SessionStore {
    koteli_dir: PathBuf,
    sessions_dir: PathBuf,
    sessions_file: PathBuf,
    pub sessions: Vec<SessionInfo>,
    pub current_id: Option<Uuid>,
}

#[cfg(test)]
mod tests {
    use super::*;
    use koteli_core::tool::{ChatMessage, ChatRole, ToolCall};
    use serde_json::json;

    fn test_root() -> PathBuf {
        let root = std::env::temp_dir().join(format!("koteli-session-test-{}", Uuid::now_v7()));
        std::fs::create_dir_all(&root).unwrap();
        root
    }

    fn session_info_for_test(id: Uuid, title: &str, message_count: usize) -> SessionInfo {
        let now = Utc::now();
        SessionInfo {
            id,
            title: title.to_string(),
            created_at: now,
            updated_at: now,
            compact_head: 0,
            token_usage: 0,
            message_count,
            agent: "Ask".to_string(),
            model: "test-model".to_string(),
            last_telemetry: None,
            auto_compact_override: None,
            last_compaction: None,
            model_profile: None,
            model_id: None,
            reasoning_effort: None,
        }
    }

    #[test]
    fn the_model_choice_is_optional_in_the_index_both_ways() {
        use koteli_shared::reasoning::ReasoningEffort;

        let mut info = session_info_for_test(Uuid::now_v7(), "t", 0);
        let plain = serde_json::to_value(&info).unwrap();
        assert!(plain.get("model_profile").is_none(), "{plain}");
        assert!(plain.get("reasoning_effort").is_none(), "{plain}");
        // An entry written before I-043 loads with no choice.
        let older: SessionInfo = serde_json::from_value(plain).unwrap();
        assert_eq!(older.model_profile, None);
        assert_eq!(older.reasoning_effort, None);

        info.model_profile = Some("powerful".into());
        info.reasoning_effort = Some(ReasoningEffort::High);
        let chosen = serde_json::to_value(&info).unwrap();
        assert_eq!(chosen["model_profile"], "powerful");
        assert_eq!(chosen["reasoning_effort"], "high");
        let back: SessionInfo = serde_json::from_value(chosen).unwrap();
        assert_eq!(back.model_profile.as_deref(), Some("powerful"));
        assert_eq!(back.reasoning_effort, Some(ReasoningEffort::High));
    }

    #[test]
    fn session_titles_normalize_whitespace_and_truncate_unicode_safely() {
        assert_eq!(
            normalize_session_title(" \n  first\t prompt   title \r\n"),
            "first prompt title"
        );
        let long = "界".repeat(MAX_SESSION_TITLE_CHARS + 5);
        let normalized = normalize_session_title(&long);
        assert_eq!(normalized.chars().count(), MAX_SESSION_TITLE_CHARS);
        assert_eq!(normalized, "界".repeat(MAX_SESSION_TITLE_CHARS));
        assert!(normalize_session_title(" \n\t ").is_empty());
    }

    #[test]
    fn titled_creation_and_manual_rename_persist_without_message_overwrite() {
        let root = test_root();
        let mut store = SessionStore::new(&root);
        let sid = store
            .try_create_session_with_title("Ask", "test-model", "  first\n queued\tprompt  ")
            .unwrap();
        assert_eq!(store.current_info().unwrap().title, "first queued prompt");

        let renamed = store
            .rename_session(sid, "  My   durable\n title  ")
            .unwrap();
        assert_eq!(renamed, "My durable title");
        store
            .append_chat_message(
                sid,
                ChatMessage::user("later prompt"),
                "Ask",
                "test-model",
                0,
            )
            .unwrap();

        let reloaded = SessionStore::new(&root);
        assert_eq!(reloaded.sessions[0].title, "My durable title");
    }

    #[test]
    fn blank_or_failed_rename_leaves_title_unchanged() {
        let root = test_root();
        let mut store = SessionStore::new(&root);
        let sid = store
            .try_create_session_with_title("Ask", "test-model", "Original")
            .unwrap();
        let sessions_file = store.sessions_file.clone();

        let blank = store.rename_session(sid, " \n\t ").unwrap_err();
        assert_eq!(blank.kind(), std::io::ErrorKind::InvalidInput);
        assert_eq!(store.current_info().unwrap().title, "Original");

        let blocked_index = root.join("blocked-index");
        std::fs::create_dir_all(&blocked_index).unwrap();
        store.sessions_file = blocked_index;
        assert!(store.rename_session(sid, "Lost update").is_err());
        assert_eq!(store.current_info().unwrap().title, "Original");
        assert_eq!(
            SessionStore::load_index(&sessions_file)[0].title,
            "Original"
        );
    }

    #[test]
    fn from_koteli_dir_anchors_sessions_to_that_dir() {
        let root = test_root();
        let koteli_dir = root.join("daemon-koteli");
        let store = SessionStore::from_koteli_dir(&koteli_dir);

        assert_eq!(store.koteli_dir(), koteli_dir.as_path());
        assert_eq!(store.sessions_dir(), koteli_dir.join("session").as_path());
        assert_eq!(
            store.sessions_file,
            koteli_dir.join("session").join("sessions.json")
        );
    }

    #[test]
    fn session_round_trips_tool_metadata() {
        let root = test_root();
        let mut store = SessionStore::new(&root);
        let sid = store.create_session("Build", "test-model");
        let assistant = ChatMessage::assistant_with_tool_calls(
            "running tool",
            vec![ToolCall {
                id: "call_1".into(),
                name: "grep".into(),
                args: json!({"pattern": "ChatModel"}),
            }],
        );
        let tool = ChatMessage::tool("call_1", "found matches");

        store
            .append_chat_message(sid, assistant.clone(), "Build", "test-model", 12)
            .unwrap();
        store
            .append_chat_message(sid, tool.clone(), "Build", "test-model", 12)
            .unwrap();

        let loaded: Vec<ChatMessage> = store
            .load_messages(sid)
            .into_iter()
            .map(|m| m.message)
            .collect();
        assert_eq!(loaded.len(), 2);
        assert_eq!(loaded[0].tool_calls, assistant.tool_calls);
        assert_eq!(loaded[1].tool_call_id, tool.tool_call_id);
        assert_eq!(loaded[1].role, ChatRole::Tool);
    }

    #[test]
    fn attachment_messages_do_not_generate_session_titles() {
        let root = test_root();
        let mut store = SessionStore::new(&root);
        let sid = store.create_session("Ask", "test-model");
        store
            .append_chat_message(
                sid,
                ChatMessage::untrusted_user("file contents", "repository_file:README.md"),
                "Ask",
                "test-model",
                0,
            )
            .unwrap();
        assert!(store.current_info().unwrap().title.is_empty());

        store
            .append_chat_message(
                sid,
                ChatMessage::user("real request"),
                "Ask",
                "test-model",
                0,
            )
            .unwrap();
        assert_eq!(store.current_info().unwrap().title, "real request");
    }

    #[test]
    fn prunes_only_empty_untitled_placeholder_sessions_on_load() {
        let root = test_root();
        let koteli_dir = root.join(".koteli");
        let sessions_dir = koteli_dir.join("session");
        std::fs::create_dir_all(&sessions_dir).unwrap();

        let placeholder_id = Uuid::now_v7();
        let active_placeholder_id = Uuid::now_v7();
        let message_file_id = Uuid::now_v7();
        let named_empty_id = Uuid::now_v7();
        let mut sessions = vec![
            session_info_for_test(placeholder_id, "", 0),
            session_info_for_test(active_placeholder_id, "", 0),
            session_info_for_test(message_file_id, "", 0),
            session_info_for_test(named_empty_id, "Saved shell notes", 0),
        ];
        sessions[0].created_at = Utc::now() - chrono::Duration::minutes(16);
        std::fs::write(
            sessions_dir.join("sessions.json"),
            serde_json::to_string_pretty(&sessions).unwrap(),
        )
        .unwrap();
        std::fs::create_dir_all(sessions_dir.join(placeholder_id.to_string())).unwrap();
        std::fs::create_dir_all(sessions_dir.join(active_placeholder_id.to_string())).unwrap();
        std::fs::create_dir_all(sessions_dir.join(message_file_id.to_string())).unwrap();
        std::fs::create_dir_all(sessions_dir.join(named_empty_id.to_string())).unwrap();
        std::fs::write(
            sessions_dir
                .join(message_file_id.to_string())
                .join("messages.jsonl"),
            r#"{"role":"user","content":"saved"}
"#,
        )
        .unwrap();

        let store = SessionStore::from_koteli_dir(&koteli_dir);
        let ids: Vec<Uuid> = store.sessions.iter().map(|info| info.id).collect();

        assert_eq!(
            ids,
            vec![active_placeholder_id, message_file_id, named_empty_id]
        );
        assert!(!sessions_dir.join(placeholder_id.to_string()).exists());
        assert!(
            sessions_dir
                .join(active_placeholder_id.to_string())
                .exists()
        );
        assert!(sessions_dir.join(message_file_id.to_string()).exists());
        assert!(sessions_dir.join(named_empty_id.to_string()).exists());

        let saved = SessionStore::load_index(&sessions_dir.join("sessions.json"));
        assert_eq!(
            saved.iter().map(|info| info.id).collect::<Vec<_>>(),
            vec![active_placeholder_id, message_file_id, named_empty_id]
        );
    }

    #[test]
    fn prune_keeps_sessions_holding_only_footers_or_staged_retry() {
        use super::{StagedRetry, StoredTurnFooter};

        let root = test_root();
        let mut store = SessionStore::new(&root);
        let footer_only = store
            .try_create_session_with_title("Plan", "qwen-1", "")
            .unwrap();
        let retry_only = store
            .try_create_session_with_title("Plan", "qwen-1", "")
            .unwrap();
        let empty = store
            .try_create_session_with_title("Plan", "qwen-1", "")
            .unwrap();
        // An outputless first turn: error marker persisted, messages empty,
        // retry staged — the exact shape the old check deleted.
        store
            .append_turn_footers(
                footer_only,
                &[StoredTurnFooter {
                    after_message_count: 0,
                    agent: "Plan".into(),
                    model: "qwen-1".into(),
                    elapsed: "1s".into(),
                    status: Some("error: boom".into()),
                    log: Vec::new(),
                    tool_durations_ms: Default::default(),
                }],
            )
            .unwrap();
        store
            .write_pending_retry(
                retry_only,
                Some(&[ChatMessage::user("staged prompt")][..]),
                true,
            )
            .unwrap();

        // Age every session past the placeholder grace window.
        let raw = std::fs::read_to_string(&store.sessions_file).unwrap();
        let mut document: serde_json::Value = serde_json::from_str(&raw).unwrap();
        let sessions = document
            .get_mut("sessions")
            .and_then(|sessions| sessions.as_array_mut())
            .unwrap();
        assert_eq!(sessions.len(), 3);
        for info in sessions.iter_mut() {
            info["created_at"] = serde_json::Value::String(
                (Utc::now() - chrono::Duration::minutes(16)).to_rfc3339(),
            );
        }
        std::fs::write(
            &store.sessions_file,
            serde_json::to_vec_pretty(&document).unwrap(),
        )
        .unwrap();

        let reloaded = SessionStore::new(&root);
        let ids: Vec<Uuid> = reloaded.sessions.iter().map(|info| info.id).collect();
        assert!(
            ids.contains(&footer_only),
            "session with only a turn marker must survive pruning"
        );
        assert!(
            ids.contains(&retry_only),
            "session with only a staged retry must survive pruning"
        );
        assert!(
            !ids.contains(&empty),
            "a genuinely untouched session is still pruned"
        );
        assert_eq!(reloaded.load_turn_footers(footer_only).len(), 1);
        assert_eq!(
            reloaded.load_pending_retry(retry_only),
            Some(StagedRetry {
                messages: vec![ChatMessage::user("staged prompt")],
                retry_allowed: true,
            })
        );
    }

    #[test]
    fn loads_legacy_role_content_jsonl() {
        let root = test_root();
        let mut store = SessionStore::new(&root);
        let sid = store.create_session("Ask", "legacy-model");
        let path = store.get_messages_path(sid);
        std::fs::write(
            path,
            r#"{"role":"user","content":"old question"}
{"role":"assistant","content":"old answer","token_usage":9}
"#,
        )
        .unwrap();

        let loaded = store.load_messages(sid);
        assert_eq!(loaded.len(), 2);
        assert_eq!(loaded[0].message.role, ChatRole::User);
        assert_eq!(loaded[0].message.content, "old question");
        assert_eq!(loaded[1].message.role, ChatRole::Assistant);
        assert_eq!(loaded[1].token_usage, 9);
    }

    #[test]
    fn startup_migrates_legacy_index_and_messages_to_versioned_documents() {
        let root = test_root();
        let koteli_dir = root.join(".koteli");
        let sessions_dir = koteli_dir.join("session");
        let session_id = Uuid::parse_str("018f0000-0000-7000-8000-000000000001").unwrap();
        let session_dir = sessions_dir.join(session_id.to_string());
        std::fs::create_dir_all(&session_dir).unwrap();
        std::fs::write(
            sessions_dir.join("sessions.json"),
            include_str!("fixtures/legacy-index.json"),
        )
        .unwrap();
        std::fs::write(
            session_dir.join("messages.jsonl"),
            include_str!("fixtures/legacy-messages.jsonl"),
        )
        .unwrap();

        let store = SessionStore::try_from_koteli_dir(&koteli_dir).unwrap();

        assert_eq!(store.sessions.len(), 1);
        assert_eq!(store.sessions[0].token_usage, 9);
        assert_eq!(store.sessions[0].message_count, 2);
        let messages = store.load_messages_result(session_id).unwrap();
        assert_eq!(messages.len(), 2);
        assert_eq!(messages[0].message.content, "old question");
        assert_eq!(messages[1].message.content, "old answer");
        assert_eq!(messages[1].token_usage, 9);

        let index: serde_json::Value =
            serde_json::from_slice(&std::fs::read(sessions_dir.join("sessions.json")).unwrap())
                .unwrap();
        assert_eq!(index["version"], 1);
        assert!(index["sessions"].is_array());
        for line in std::fs::read_to_string(session_dir.join("messages.jsonl"))
            .unwrap()
            .lines()
        {
            let value: serde_json::Value = serde_json::from_str(line).unwrap();
            assert_eq!(value["version"], 1);
            assert!(value["stored"].is_object());
        }
    }

    #[test]
    fn startup_migrates_a_legacy_log_with_a_torn_tail_and_backs_the_tail_up() {
        let root = test_root();
        let koteli_dir = root.join(".koteli");
        let sessions_dir = koteli_dir.join("session");
        let session_id = Uuid::parse_str("018f0000-0000-7000-8000-000000000001").unwrap();
        let session_dir = sessions_dir.join(session_id.to_string());
        std::fs::create_dir_all(&session_dir).unwrap();
        std::fs::write(
            sessions_dir.join("sessions.json"),
            include_str!("fixtures/legacy-index.json"),
        )
        .unwrap();
        let torn = br#"{"role":"user","content":"cut of"#;
        let mut log = include_bytes!("fixtures/legacy-messages.jsonl").to_vec();
        log.extend_from_slice(torn);
        std::fs::write(session_dir.join("messages.jsonl"), &log).unwrap();

        let store = SessionStore::try_from_koteli_dir(&koteli_dir).unwrap();

        assert_eq!(store.sessions.len(), 1);
        let messages = store.load_messages_result(session_id).unwrap();
        assert_eq!(messages.len(), 2);
        let migrated = std::fs::read_to_string(session_dir.join("messages.jsonl")).unwrap();
        assert!(migrated.ends_with('\n'), "{migrated:?}");
        for line in migrated.lines() {
            let value: serde_json::Value = serde_json::from_str(line).unwrap();
            assert_eq!(value["version"], 1);
        }
        let backups: Vec<_> = std::fs::read_dir(&session_dir)
            .unwrap()
            .map(|entry| entry.unwrap().path())
            .filter(|path| {
                path.file_name()
                    .and_then(|name| name.to_str())
                    .is_some_and(|name| name.starts_with("messages.jsonl.torn-"))
            })
            .collect();
        assert_eq!(backups.len(), 1, "the torn bytes are kept beside the log");
        assert_eq!(std::fs::read(&backups[0]).unwrap(), torn);
    }

    #[test]
    fn startup_recovers_a_valid_legacy_index_temporary_file() {
        let root = test_root();
        let koteli_dir = root.join(".koteli");
        let sessions_dir = koteli_dir.join("session");
        std::fs::create_dir_all(&sessions_dir).unwrap();
        let temporary = sessions_dir.join("sessions.json.tmp");
        std::fs::write(&temporary, include_str!("fixtures/legacy-index.json")).unwrap();

        let store = SessionStore::try_from_koteli_dir(&koteli_dir).unwrap();

        assert_eq!(store.sessions.len(), 1);
        assert!(!temporary.exists());
        let value: serde_json::Value =
            serde_json::from_slice(&std::fs::read(sessions_dir.join("sessions.json")).unwrap())
                .unwrap();
        assert_eq!(value["version"], 1);
    }

    #[test]
    fn malformed_index_is_reported_without_overwriting_it() {
        let root = test_root();
        let koteli_dir = root.join(".koteli");
        let sessions_dir = koteli_dir.join("session");
        std::fs::create_dir_all(&sessions_dir).unwrap();
        let index = sessions_dir.join("sessions.json");
        std::fs::write(&index, b"{not-json").unwrap();

        let error = SessionStore::try_from_koteli_dir(&koteli_dir)
            .err()
            .expect("malformed index must be visible");

        assert_eq!(error.kind(), std::io::ErrorKind::InvalidData);
        assert_eq!(std::fs::read(&index).unwrap(), b"{not-json");
    }

    #[test]
    fn startup_rolls_forward_an_interrupted_append_transaction_once() {
        let root = test_root();
        let koteli_dir = root.join(".koteli");
        let mut store = SessionStore::new(&root);
        let session_id = store.create_session("Ask", "test-model");
        let before = store.sessions.clone();
        store
            .append_chat_message(
                session_id,
                ChatMessage::user("recover me"),
                "Ask",
                "test-model",
                17,
            )
            .unwrap();
        let desired_index = SessionStore::serialize_index(&store.sessions).unwrap();
        std::fs::write(
            store.sessions_dir.join("sessions.json"),
            SessionStore::serialize_index(&before).unwrap(),
        )
        .unwrap();

        let transaction_id = Uuid::now_v7();
        let transaction_dir = store
            .sessions_dir
            .join(".transactions")
            .join(transaction_id.to_string());
        std::fs::create_dir_all(&transaction_dir).unwrap();
        std::fs::write(transaction_dir.join("1.stage"), desired_index).unwrap();
        std::fs::write(
            transaction_dir.join("manifest.json"),
            serde_json::to_vec_pretty(&json!({
                "version": 1,
                "id": transaction_id,
                "replacements": [
                    {
                        "stage": "0.stage",
                        "target": {
                            "kind": "messages",
                            "session_id": session_id
                        }
                    },
                    {
                        "stage": "1.stage",
                        "target": {
                            "kind": "index"
                        }
                    }
                ]
            }))
            .unwrap(),
        )
        .unwrap();

        let recovered = SessionStore::try_from_koteli_dir(&koteli_dir).unwrap();
        assert_eq!(recovered.sessions[0].message_count, 1);
        assert_eq!(
            recovered.load_messages(session_id)[0].message.content,
            "recover me"
        );
        assert!(!transaction_dir.exists());

        let recovered_again = SessionStore::try_from_koteli_dir(&koteli_dir).unwrap();
        assert_eq!(recovered_again.sessions[0].message_count, 1);
        assert_eq!(recovered_again.load_messages(session_id).len(), 1);
    }

    #[test]
    fn legacy_session_index_defaults_new_context_fields() {
        let id = Uuid::now_v7();
        let now = Utc::now();
        let value = json!({
            "id": id,
            "title": "legacy",
            "created_at": now,
            "updated_at": now,
            "compact_head": 0,
            "token_usage": 7,
            "message_count": 1,
            "agent": "Ask",
            "model": "legacy-model"
        });

        let session: SessionInfo = serde_json::from_value(value).unwrap();
        assert!(session.last_telemetry.is_none());
        assert!(session.auto_compact_override.is_none());
        assert!(session.last_compaction.is_none());
    }

    #[test]
    fn legacy_fixture_migrates_without_losing_session_or_archive_metadata() {
        let root = test_root();
        let koteli_dir = root.join(".koteli");
        let sessions_dir = koteli_dir.join("session");
        let session_id = Uuid::now_v7();
        let session_dir = sessions_dir.join(session_id.to_string());
        let compactions_dir = session_dir.join("compactions");
        std::fs::create_dir_all(&compactions_dir).unwrap();
        let compaction = CompactionRecord {
            timestamp: Utc::now(),
            removed_messages: 1,
            before_tokens: 90,
            after_tokens: 30,
            method: "legacy".into(),
        };
        let legacy_session = SessionInfo {
            id: session_id,
            title: "Migrated".into(),
            created_at: Utc::now(),
            updated_at: Utc::now(),
            compact_head: 1,
            token_usage: 77,
            message_count: 2,
            agent: "Ask".into(),
            model: "legacy-model".into(),
            last_telemetry: Some(LlmCallTelemetry::default()),
            auto_compact_override: Some(AutoCompactOverride {
                enabled: true,
                threshold: 72,
            }),
            last_compaction: Some(compaction.clone()),
            model_profile: None,
            model_id: None,
            reasoning_effort: None,
        };
        std::fs::write(
            sessions_dir.join("sessions.json"),
            serde_json::to_vec_pretty(&vec![legacy_session]).unwrap(),
        )
        .unwrap();
        std::fs::write(
            session_dir.join("messages.jsonl"),
            format!(
                "{}\n{}\n",
                serde_json::to_string(&StoredMessage {
                    timestamp: Utc::now(),
                    message: ChatMessage::assistant("compacted history"),
                    agent: "Ask".into(),
                    model: "legacy-model".into(),
                    token_usage: 70,
                })
                .unwrap(),
                r#"{"role":"user","content":"preserved current turn","token_usage":77}"#
            ),
        )
        .unwrap();
        let legacy_archive = b"{\"role\":\"user\",\"content\":\"raw history\"}\n";
        let archive_path = compactions_dir.join("legacy-raw.jsonl");
        std::fs::write(&archive_path, legacy_archive).unwrap();

        let store = SessionStore::try_from_koteli_dir(&koteli_dir).unwrap();

        let info = &store.sessions[0];
        assert_eq!(info.compact_head, 1);
        assert_eq!(info.token_usage, 77);
        assert!(info.last_telemetry.is_some());
        assert_eq!(
            info.auto_compact_override,
            Some(AutoCompactOverride {
                enabled: true,
                threshold: 72,
            })
        );
        assert_eq!(info.last_compaction.as_ref(), Some(&compaction));
        let visible = store.load_messages_result(session_id).unwrap();
        assert_eq!(visible.len(), 1);
        assert_eq!(visible[0].message.content, "preserved current turn");
        assert_eq!(visible[0].token_usage, 77);
        let index: serde_json::Value =
            serde_json::from_slice(&std::fs::read(sessions_dir.join("sessions.json")).unwrap())
                .unwrap();
        assert_eq!(index["version"], 1);
        let message_lines = std::fs::read_to_string(session_dir.join("messages.jsonl")).unwrap();
        assert!(
            message_lines
                .lines()
                .all(
                    |line| serde_json::from_str::<serde_json::Value>(line).unwrap()["version"] == 1
                )
        );
        assert_eq!(std::fs::read(archive_path).unwrap(), legacy_archive);
    }

    #[test]
    fn persisted_compaction_archives_raw_history_before_advancing_head() {
        let root = test_root();
        let mut store = SessionStore::new(&root);
        let sid = store.create_session("Ask", "test-model");
        let removed = vec![
            ChatMessage::user("old request"),
            ChatMessage::assistant("old answer"),
        ];
        let kept = ChatMessage::user("current request");
        for message in removed.iter().cloned().chain([kept.clone()]) {
            store
                .append_chat_message(sid, message, "Ask", "test-model", 80)
                .unwrap();
        }
        let replacement = vec![ChatMessage::compacted("summary"), kept];
        let record = CompactionRecord {
            timestamp: Utc::now(),
            removed_messages: removed.len(),
            before_tokens: 20,
            after_tokens: 5,
            method: "llm".into(),
        };
        let telemetry = Some(LlmCallTelemetry::default());

        store
            .persist_compaction(CompactionWrite {
                session_id: sid,
                raw_message_count: 3,
                removed: &removed,
                replacement: &replacement,
                agent: "Ask",
                model: "test-model",
                cumulative_token_usage: 88,
                telemetry: telemetry.clone(),
                record: record.clone(),
            })
            .unwrap();

        let info = store
            .sessions
            .iter()
            .find(|session| session.id == sid)
            .unwrap();
        assert_eq!(info.compact_head, 3);
        assert_eq!(info.token_usage, 88);
        assert_eq!(info.last_telemetry, telemetry);
        assert_eq!(info.last_compaction.as_ref(), Some(&record));
        let visible: Vec<_> = store
            .load_messages(sid)
            .into_iter()
            .map(|stored| stored.message)
            .collect();
        assert_eq!(visible.len(), 2);
        assert_eq!(visible[0].content, "summary");
        assert_eq!(
            visible[0].trust,
            koteli_shared::context::ContextTrust::UntrustedData
        );

        let archive_dir = store
            .sessions_dir()
            .join(sid.to_string())
            .join("compactions");
        let archives: Vec<_> = std::fs::read_dir(archive_dir).unwrap().collect();
        assert_eq!(archives.len(), 1);
        let archived = std::fs::read_to_string(archives[0].as_ref().unwrap().path()).unwrap();
        assert!(archived.contains("old request"));
        assert!(archived.contains("old answer"));
        let archive =
            SessionStore::load_compaction_archive(&archives[0].as_ref().unwrap().path()).unwrap();
        assert_eq!(archive.session_id, sid);
        assert_eq!(archive.raw_message_count, 3);
        assert_eq!(archive.replacement_count, 2);
        assert_eq!(archive.cumulative_token_usage, 88);
        assert_eq!(archive.telemetry, telemetry);
        assert_eq!(archive.compaction, record);
        assert_eq!(archive.messages, removed);
    }

    #[test]
    fn undo_archives_the_turn_and_keeps_earlier_footers() {
        let root = test_root();
        let mut store = SessionStore::new(&root);
        let sid = store.create_session("Ask", "test-model");
        let messages = [
            ChatMessage::user("first request"),
            ChatMessage::assistant("first answer"),
            ChatMessage::user("second request"),
            ChatMessage::assistant("second answer"),
        ];
        for message in messages.clone() {
            store
                .append_chat_message(sid, message, "Ask", "test-model", 0)
                .unwrap();
        }
        let footer = |after_message_count: usize, elapsed: &str| StoredTurnFooter {
            after_message_count,
            agent: "Ask".into(),
            model: "test-model".into(),
            elapsed: elapsed.into(),
            status: None,
            log: Vec::new(),
            tool_durations_ms: BTreeMap::new(),
        };
        store
            .append_turn_footers(sid, &[footer(2, "1s"), footer(4, "2s")])
            .unwrap();

        store
            .persist_undo(sid, &messages, 2, "Ask", "test-model", 0, None)
            .unwrap();

        let reopened = SessionStore::new(&root);
        let visible = reopened.load_messages(sid);
        assert_eq!(visible.len(), 2);
        assert_eq!(visible[1].message.content, "first answer");
        let info = reopened.sessions.iter().find(|s| s.id == sid).unwrap();
        assert_eq!(info.compact_head, 4);
        assert_eq!(info.last_compaction.as_ref().unwrap().method, "undo");
        let footers = reopened.load_turn_footers(sid);
        assert_eq!(footers.len(), 1, "the undone turn's footer is gone");
        assert_eq!(footers[0].elapsed, "1s");
        assert_eq!(footers[0].after_message_count, 4 + 2);

        assert!(
            store
                .persist_undo(sid, &messages[..2], 2, "Ask", "test-model", 0, None)
                .is_err(),
            "nothing after the prefix"
        );
    }

    #[test]
    fn legacy_orphaned_users_are_archived_and_latest_group_is_retryable() {
        let root = test_root();
        let mut store = SessionStore::new(&root);
        let sid = store.create_session("Ask", "test-model");
        for message in [
            ChatMessage::user("completed request"),
            ChatMessage::assistant("completed answer"),
            ChatMessage::user("first failed request"),
            ChatMessage::untrusted_user("first attachment", "repository_file:first"),
            ChatMessage::user("latest failed request"),
            ChatMessage::untrusted_user("latest attachment", "repository_file:latest"),
        ] {
            store
                .append_chat_message(sid, message, "Ask", "test-model", 0)
                .unwrap();
        }

        let prepared = store.recover_legacy_orphaned_turn(sid).unwrap().unwrap();
        assert_eq!(prepared.len(), 2);
        assert_eq!(prepared[0].content, "latest failed request");
        assert_eq!(prepared[1].content, "latest attachment");
        let visible = store.load_messages(sid);
        assert_eq!(visible.len(), 2);
        assert_eq!(visible[1].message.content, "completed answer");

        let archive_dir = store
            .sessions_dir()
            .join(sid.to_string())
            .join("compactions");
        let archive = std::fs::read_to_string(
            std::fs::read_dir(archive_dir)
                .unwrap()
                .next()
                .unwrap()
                .unwrap()
                .path(),
        )
        .unwrap();
        assert!(archive.contains("first failed request"));
        assert!(archive.contains("latest failed request"));
    }

    #[test]
    fn failed_message_write_does_not_advance_session_index() {
        let root = test_root();
        let mut store = SessionStore::new(&root);
        let sid = store.create_session("Ask", "test-model");
        let blocked_sessions_path = root.join("sessions-is-a-file");
        std::fs::write(&blocked_sessions_path, "blocked").unwrap();
        store.sessions_dir = blocked_sessions_path;

        let error = store
            .append_chat_message(
                sid,
                ChatMessage::user("must remain dirty"),
                "Ask",
                "test-model",
                0,
            )
            .unwrap_err();

        assert!(!error.to_string().is_empty());
        assert_eq!(store.current_info().unwrap().message_count, 0);
        assert!(store.load_messages(sid).is_empty());
    }

    #[test]
    fn delete_session_removes_index_dir_and_current_id() {
        let root = test_root();
        let mut store = SessionStore::new(&root);
        let sid = store.create_session("Ask", "delete-model");
        store
            .append_chat_message(
                sid,
                ChatMessage::user("remove me"),
                "Ask",
                "delete-model",
                4,
            )
            .unwrap();
        let session_dir = store.sessions_dir().join(sid.to_string());

        assert!(session_dir.exists());
        assert_eq!(store.current_id, Some(sid));
        assert!(store.delete_session(sid));

        assert!(!session_dir.exists());
        assert_eq!(store.current_id, None);
        assert!(store.sessions.is_empty());
        assert!(SessionStore::load_index(&store.sessions_file).is_empty());
        assert!(!store.delete_session(sid));
    }

    #[test]
    fn running_instance_refreshes_sessions_created_by_another_instance() {
        let root = test_root();
        let mut observer = SessionStore::new(&root);
        let mut origin = SessionStore::new(&root);
        assert!(observer.sessions.is_empty());

        let session_id = origin.create_session("Ask", "shared-model");

        assert!(observer.sessions.is_empty());
        assert!(observer.refresh_index().unwrap());
        assert_eq!(observer.sessions.len(), 1);
        assert_eq!(observer.sessions[0].id, session_id);
    }

    #[test]
    fn writes_keep_sessions_another_instance_created_since() {
        let root = test_root();
        let mut first = SessionStore::new(&root);
        let mut second = SessionStore::new(&root);
        let first_id = first.create_session("Ask", "m");
        let second_id = second.create_session("Ask", "m");
        second
            .append_chat_message(second_id, ChatMessage::user("from second"), "Ask", "m", 0)
            .unwrap();

        // The first instance writes without refreshing its catalog first.
        first
            .append_chat_message(first_id, ChatMessage::user("from first"), "Ask", "m", 0)
            .unwrap();
        first.update_token_usage(first_id, 7).unwrap();

        let reopened = SessionStore::new(&root);
        let listed = |store: &SessionStore, id| store.sessions.iter().any(|s| s.id == id);
        assert!(listed(&reopened, first_id) && listed(&reopened, second_id));
        assert!(
            listed(&first, second_id),
            "the writer adopts the merged catalog"
        );
        let second_info = reopened
            .sessions
            .iter()
            .find(|s| s.id == second_id)
            .unwrap();
        assert_eq!(second_info.message_count, 1);
        let first_info = reopened.sessions.iter().find(|s| s.id == first_id).unwrap();
        assert_eq!((first_info.message_count, first_info.token_usage), (1, 7));
    }

    #[test]
    fn deletes_and_renames_apply_without_touching_other_instances_sessions() {
        let root = test_root();
        let mut first = SessionStore::new(&root);
        let doomed = first.create_session("Ask", "m");
        let kept = first.create_session("Ask", "m");
        let mut second = SessionStore::new(&root);
        let other = second.create_session("Ask", "m");
        second.rename_session(other, "Other instance").unwrap();

        assert!(first.delete_session(doomed));
        first.rename_session(kept, "Kept").unwrap();

        let reopened = SessionStore::new(&root);
        let titles: Vec<(Uuid, String)> = reopened
            .sessions
            .iter()
            .map(|s| (s.id, s.title.clone()))
            .collect();
        assert!(!titles.iter().any(|(id, _)| *id == doomed), "{titles:?}");
        assert!(titles.contains(&(kept, "Kept".to_string())), "{titles:?}");
        assert!(
            titles.contains(&(other, "Other instance".to_string())),
            "{titles:?}"
        );
    }

    #[test]
    fn running_instance_refreshes_titles_renamed_by_another_instance() {
        let root = test_root();
        let mut origin = SessionStore::new(&root);
        let session_id = origin
            .try_create_session_with_title("Ask", "shared-model", "Before")
            .unwrap();
        let mut observer = SessionStore::new(&root);

        origin.rename_session(session_id, "After").unwrap();

        assert_eq!(observer.sessions[0].title, "Before");
        assert!(observer.refresh_index().unwrap());
        assert_eq!(observer.sessions[0].title, "After");
    }

    fn appended_session(root: &std::path::Path, count: usize) -> (SessionStore, Uuid) {
        let mut store = SessionStore::new(root);
        let sid = store
            .try_create_session_with_title("Ask", "test-model", "append")
            .unwrap();
        for index in 0..count {
            store
                .append_chat_message(
                    sid,
                    ChatMessage::user(format!("message {index}")),
                    "Ask",
                    "test-model",
                    0,
                )
                .unwrap();
        }
        (store, sid)
    }

    fn info(store: &SessionStore, sid: Uuid) -> &SessionInfo {
        store
            .sessions
            .iter()
            .find(|session| session.id == sid)
            .unwrap()
    }

    #[test]
    fn append_keeps_earlier_bytes_and_counts_messages() {
        let root = test_root();
        let (mut store, sid) = appended_session(&root, 2);
        let path = store.get_messages_path(sid);
        let before = std::fs::read(&path).unwrap();
        store
            .append_chat_message(sid, ChatMessage::user("third"), "Ask", "test-model", 0)
            .unwrap();

        let after = std::fs::read(&path).unwrap();
        assert!(after.starts_with(&before));
        assert!(after.len() > before.len());
        assert_eq!(info(&store, sid).message_count, 3);
        assert_eq!(SessionStore::new(&root).sessions[0].message_count, 3);
        assert_eq!(store.load_messages_result(sid).unwrap().len(), 3);
    }

    #[test]
    fn torn_final_line_is_skipped_on_load_then_backed_up_and_cut_on_append() {
        let root = test_root();
        let (mut store, sid) = appended_session(&root, 1);
        let path = store.get_messages_path(sid);
        let torn = br#"{"version":1,"stored":{"timest"#;
        let mut contents = std::fs::read(&path).unwrap();
        contents.extend_from_slice(torn);
        std::fs::write(&path, &contents).unwrap();

        assert_eq!(store.load_messages_result(sid).unwrap().len(), 1);

        store
            .append_chat_message(
                sid,
                ChatMessage::user("after crash"),
                "Ask",
                "test-model",
                0,
            )
            .unwrap();
        let messages = store.load_messages_result(sid).unwrap();
        assert_eq!(messages.len(), 2);
        assert_eq!(messages[1].message.content, "after crash");
        assert_eq!(info(&store, sid).message_count, 2);
        let backups = std::fs::read_dir(path.parent().unwrap())
            .unwrap()
            .map(|entry| entry.unwrap().path())
            .filter(|path| {
                path.file_name()
                    .and_then(|name| name.to_str())
                    .is_some_and(|name| name.starts_with("messages.jsonl.torn-"))
            })
            .collect::<Vec<_>>();
        assert_eq!(backups.len(), 1);
        assert_eq!(std::fs::read(&backups[0]).unwrap(), torn);
    }

    #[test]
    fn torn_final_line_cut_inside_a_utf8_sequence_still_loads() {
        let root = test_root();
        let (mut store, sid) = appended_session(&root, 1);
        let path = store.get_messages_path(sid);
        let mut contents = std::fs::read(&path).unwrap();
        contents.extend_from_slice(b"{\"version\":1,\"stored\":{\"content\":\"\xe7\x95");
        std::fs::write(&path, &contents).unwrap();

        assert_eq!(store.load_messages_result(sid).unwrap().len(), 1);
        store
            .append_chat_message(sid, ChatMessage::user("界"), "Ask", "test-model", 0)
            .unwrap();
        let messages = store.load_messages_result(sid).unwrap();
        assert_eq!(messages.len(), 2);
        assert_eq!(messages[1].message.content, "界");
    }

    #[test]
    fn a_torn_final_line_keeps_every_session_listed_after_a_restart() {
        let root = test_root();
        let (mut store, sid) = appended_session(&root, 2);
        let other = store
            .try_create_session_with_title("Ask", "test-model", "other")
            .unwrap();
        store
            .append_chat_message(other, ChatMessage::user("kept"), "Ask", "test-model", 0)
            .unwrap();
        for torn in [
            br#"{"version":1,"stored":{"timest"#.as_slice(),
            b"{\"version\":1,\"stored\":{\"content\":\"\xe7\x95".as_slice(),
        ] {
            let path = store.get_messages_path(sid);
            let mut contents = std::fs::read(&path).unwrap();
            contents.extend_from_slice(torn);
            std::fs::write(&path, &contents).unwrap();

            let reopened = SessionStore::try_from_koteli_dir(&root.join(".koteli"))
                .expect("a torn final line does not fail startup");
            let listed: Vec<Uuid> = reopened.sessions.iter().map(|info| info.id).collect();
            assert!(
                listed.contains(&sid) && listed.contains(&other),
                "{listed:?}"
            );
            assert_eq!(reopened.load_messages_result(sid).unwrap().len(), 2);
            assert_eq!(
                std::fs::read(&path).unwrap(),
                contents,
                "startup leaves the torn line for the next write to back up"
            );
            std::fs::write(&path, &contents[..contents.len() - torn.len()]).unwrap();
        }
    }

    #[test]
    fn a_corrupt_session_log_does_not_hide_the_other_sessions() {
        let root = test_root();
        let (mut store, sid) = appended_session(&root, 1);
        let other = store
            .try_create_session_with_title("Ask", "test-model", "other")
            .unwrap();
        store
            .append_chat_message(other, ChatMessage::user("kept"), "Ask", "test-model", 0)
            .unwrap();
        let path = store.get_messages_path(sid);
        let mut contents = b"not json\n".to_vec();
        contents.extend(std::fs::read(&path).unwrap());
        std::fs::write(&path, &contents).unwrap();

        let reopened = SessionStore::try_from_koteli_dir(&root.join(".koteli"))
            .expect("one corrupt log does not fail startup");
        let listed: Vec<Uuid> = reopened.sessions.iter().map(|info| info.id).collect();
        assert!(
            listed.contains(&sid) && listed.contains(&other),
            "{listed:?}"
        );
        assert_eq!(reopened.load_messages_result(other).unwrap().len(), 1);
        assert!(
            reopened.load_messages_result(sid).is_err(),
            "the corrupt log still fails to load, as before"
        );
        assert_eq!(std::fs::read(&path).unwrap(), contents, "left untouched");
    }

    /// The session's log and the index as written, with clock readings and
    /// the session's id masked so two stores compare byte for byte.
    fn masked_files(root: &std::path::Path, session_id: Uuid) -> String {
        let sessions = root.join(".koteli").join("session");
        let log = sessions.join(session_id.to_string()).join("messages.jsonl");
        let mut text = std::fs::read_to_string(log).unwrap();
        text.push_str(&std::fs::read_to_string(sessions.join("sessions.json")).unwrap());
        let mut text = text.replace(&session_id.to_string(), "<id>");
        for key in ["\"timestamp\":", "\"created_at\":", "\"updated_at\":"] {
            let mut from = 0;
            while let Some(at) = text[from..].find(key) {
                let start = from + at + key.len();
                let start = start + text[start..].find('"').unwrap() + 1;
                let end = start + text[start..].find('"').unwrap();
                text.replace_range(start..end, "<time>");
                from = start;
            }
        }
        text
    }

    /// A turn as sync saves it: two prompts (the first names the session),
    /// a tool call and its result, and the answer.
    fn a_turn() -> Vec<ChatMessage> {
        let mut call = ChatMessage::assistant("");
        call.tool_calls.push(ToolCall {
            id: "call-1".into(),
            name: "read".into(),
            args: json!({"path": "a.rs"}),
        });
        vec![
            ChatMessage::user("Fix the parser"),
            call,
            ChatMessage::tool("call-1", "fn main() {}"),
            ChatMessage::user("and the lexer"),
            ChatMessage::assistant("Both fixed."),
        ]
    }

    /// A batch writes the bytes appending its messages one by one writes,
    /// for a session with earlier lines and for one the batch must name.
    #[test]
    fn a_batch_writes_what_one_by_one_appends_write() {
        for earlier in [true, false] {
            let (one_root, batch_root) = (test_root(), test_root());
            let mut one = SessionStore::new(&one_root);
            let mut batch = SessionStore::new(&batch_root);
            let one_id = one.try_create_session_with_title("Ask", "m", "").unwrap();
            let batch_id = batch.try_create_session_with_title("Ask", "m", "").unwrap();
            if earlier {
                for (store, id) in [(&mut one, one_id), (&mut batch, batch_id)] {
                    store
                        .append_chat_message(id, ChatMessage::user("earlier"), "Ask", "m", 0)
                        .unwrap();
                }
            }

            for message in a_turn() {
                one.append_chat_message(one_id, message, "Build", "m2", 7)
                    .unwrap();
            }
            let (written, error) = batch.append_chat_messages(batch_id, a_turn(), "Build", "m2", 7);

            assert_eq!(written, 5);
            assert!(error.is_none(), "{error:?}");
            assert_eq!(
                masked_files(&batch_root, batch_id),
                masked_files(&one_root, one_id),
                "earlier lines: {earlier}"
            );
            let info = |store: &SessionStore, id: Uuid| {
                let session = store.sessions.iter().find(|session| session.id == id);
                let session = session.unwrap();
                (session.title.clone(), session.message_count)
            };
            let expected = match earlier {
                true => ("earlier".to_string(), 6),
                false => ("Fix the parser".to_string(), 5),
            };
            assert_eq!(info(&batch, batch_id), expected);
            assert_eq!(info(&one, one_id), expected);
            let _ = std::fs::remove_dir_all(one_root);
            let _ = std::fs::remove_dir_all(batch_root);
        }
    }

    /// A batch that stops early counts, and indexes, exactly the messages
    /// that reached the log; one that writes nothing leaves the index alone.
    #[test]
    fn a_batch_cut_short_counts_only_the_messages_on_disk() {
        let root = test_root();
        let mut store = SessionStore::new(&root);
        let session_id = store.try_create_session_with_title("Ask", "m", "").unwrap();
        store
            .append_chat_message(session_id, ChatMessage::user("earlier"), "Ask", "m", 0)
            .unwrap();
        let log = store.get_messages_path(session_id);
        let index_file = root.join(".koteli").join("session").join("sessions.json");
        let stored_count = || {
            let index: serde_json::Value =
                serde_json::from_slice(&std::fs::read(&index_file).unwrap()).unwrap();
            index["sessions"][0]["message_count"].as_u64().unwrap()
        };

        // Nothing to write: no log read, no index write.
        let before = std::fs::read(&index_file).unwrap();
        let (written, error) = store.append_chat_messages(session_id, Vec::new(), "Build", "m2", 0);
        assert_eq!((written, error.is_none()), (0, true));
        assert_eq!(std::fs::read(&index_file).unwrap(), before);

        // WHY an iterator: the log turns into a directory between the second
        // and third appends, so every append from there on fails.
        let aside = log.with_file_name("messages.jsonl.aside");
        let messages = (0..4).map(|n| {
            if n == 2 {
                std::fs::rename(&log, &aside).unwrap();
                std::fs::create_dir(&log).unwrap();
            }
            ChatMessage::assistant(format!("part {n}"))
        });
        let (written, error) = store.append_chat_messages(session_id, messages, "Build", "m2", 0);

        assert_eq!(written, 2);
        assert!(error.is_some());
        let on_disk = std::fs::read_to_string(&aside).unwrap();
        assert_eq!(on_disk.lines().count(), 3, "{on_disk}");
        assert!(on_disk.ends_with("part 1\",\"trust\":\"assistant_output\",\"source\":\"assistant_response\"},\"agent\":\"Build\",\"model\":\"m2\",\"token_usage\":0}}\n"));
        assert_eq!(store.sessions[0].message_count, 3);
        assert_eq!(stored_count(), 3);

        // The first append fails: nothing is counted or indexed.
        let before = std::fs::read(&index_file).unwrap();
        let (written, error) =
            store.append_chat_messages(session_id, [ChatMessage::user("lost")], "Plan", "m3", 0);
        assert_eq!((written, error.is_some()), (0, true));
        assert_eq!(std::fs::read(&index_file).unwrap(), before);
        assert_eq!(store.sessions[0].agent, "Build");
        let _ = std::fs::remove_dir_all(root);
    }

    /// Every index file shape reads to what it always did, by whichever
    /// path reads it.
    #[test]
    fn each_index_file_shape_reads_as_before() {
        use index::IndexEncoding;
        let root = test_root();
        let mut store = SessionStore::new(&root);
        store
            .try_create_session_with_title("Ask", "m", "kept")
            .unwrap();
        let written = std::fs::read_to_string(&store.sessions_file).unwrap();
        let document: serde_json::Value = serde_json::from_str(&written).unwrap();
        let entry = document["sessions"][0].clone();
        let shapes = [
            ("current", written.clone()),
            ("compact", serde_json::to_string(&document).unwrap()),
            (
                "legacy array",
                serde_json::to_string(&json!([entry])).unwrap(),
            ),
            (
                "duplicate key",
                written.replacen("\"version\": 1,", "\"version\": 1, \"version\": 1,", 1),
            ),
            (
                "unknown field",
                written.replacen("\"version\": 1,", "\"version\": 1, \"later\": true,", 1),
            ),
            (
                "newer version",
                written.replacen("\"version\": 1,", "\"version\": 2,", 1),
            ),
            ("not json", "{\"version\": 1,".to_string()),
            ("bad legacy entry", "[{\"id\": 3}]".to_string()),
            (
                "bad entry",
                "{\"version\": 1, \"sessions\": [{\"id\": 3}]}".to_string(),
            ),
        ];
        let path = root.join("index-shape.json");
        let outcome = |text: &str| {
            std::fs::write(&path, text).unwrap();
            match SessionStore::load_index_result(&path) {
                Ok((sessions, encoding)) => Ok((
                    sessions
                        .iter()
                        .map(|session| session.title.clone())
                        .collect::<Vec<_>>(),
                    encoding,
                )),
                Err(error) => Err(error
                    .to_string()
                    .replace(&path.display().to_string(), "<path>")),
            }
        };
        let kept = || vec!["kept".to_string()];
        let expected = [
            Ok((kept(), IndexEncoding::Current)),
            Ok((kept(), IndexEncoding::Current)),
            Ok((kept(), IndexEncoding::Legacy)),
            Ok((kept(), IndexEncoding::Current)),
            Ok((kept(), IndexEncoding::Current)),
            Err("unsupported session index format version 2 in <path>".to_string()),
            Err("invalid session index <path>: EOF while parsing a value at line 1 column 14".to_string()),
            Err("invalid legacy session index <path>: invalid type: integer `3`, expected a formatted UUID string".to_string()),
            Err("invalid session index <path>: invalid type: integer `3`, expected a formatted UUID string".to_string()),
        ];
        for ((shape, text), expected) in shapes.iter().zip(expected) {
            assert_eq!(outcome(text), expected, "{shape}");
        }
        std::fs::remove_file(&path).unwrap();
        assert_eq!(
            SessionStore::load_index_result(&path).unwrap().1,
            IndexEncoding::Missing
        );
        let _ = std::fs::remove_dir_all(root);
    }

    /// A session whose log holds one canonical line, and that line.
    fn store_with_one_line(root: &std::path::Path) -> (SessionStore, Uuid, String) {
        let mut store = SessionStore::new(root);
        let session_id = store
            .try_create_session_with_title("Ask", "m", "t")
            .unwrap();
        let mut answer = ChatMessage::assistant("an answer");
        answer.tool_calls.push(ToolCall {
            id: "call-1".into(),
            name: "read".into(),
            args: json!({"path": "a.rs"}),
        });
        store
            .append_chat_message(session_id, answer, "Ask", "m", 3)
            .unwrap();
        let log = store.get_messages_path(session_id);
        let line = std::fs::read_to_string(log).unwrap().trim_end().to_string();
        (store, session_id, line)
    }

    /// Every line shape the log has held parses to what it always did, by
    /// whichever path reads it.
    #[test]
    fn each_stored_line_shape_parses_to_the_same_message() {
        let root = test_root();
        let (_, _, canonical) = store_with_one_line(&root);
        let expected =
            serde_json::to_value(SessionStore::parse_stored_message(&canonical).unwrap()).unwrap();
        let document: serde_json::Value = serde_json::from_str(&canonical).unwrap();
        let stored = document["stored"].clone();
        let reordered = serde_json::to_string(&json!({"stored": stored, "version": 1})).unwrap();
        let duplicate_key =
            canonical.replacen(r#"{"version":1,"#, r#"{"version":1,"version":1,"#, 1);
        let extra_field =
            canonical.replacen(r#"{"version":1,"#, r#"{"version":1,"later":true,"#, 1);
        let bare = serde_json::to_string(&stored).unwrap();
        for (shape, line) in [
            ("canonical", canonical.as_str()),
            ("reordered keys", reordered.as_str()),
            ("duplicate key", duplicate_key.as_str()),
            ("unknown field", extra_field.as_str()),
            ("unversioned stored message", bare.as_str()),
        ] {
            let parsed = SessionStore::parse_stored_message(line)
                .unwrap_or_else(|error| panic!("{shape}: {error}"));
            assert_eq!(serde_json::to_value(parsed).unwrap(), expected, "{shape}");
        }

        let legacy = SessionStore::parse_stored_message(
            r#"{"timestamp":"2024-04-24T12:02:00Z","role":"Assistant","content":"old answer","token_usage":9}"#,
        )
        .unwrap();
        assert_eq!(legacy.message.role, ChatRole::Assistant);
        assert_eq!(legacy.message.content, "old answer");
        assert_eq!(legacy.token_usage, 9);
        assert_eq!(legacy.timestamp.to_rfc3339(), "2024-04-24T12:02:00+00:00");

        let newer = canonical.replacen(r#"{"version":1,"#, r#"{"version":2,"#, 1);
        for (shape, line, error) in [
            (
                "newer version",
                newer.as_str(),
                "unsupported stored-message format version 2",
            ),
            (
                "unknown legacy role",
                r#"{"role":"system","content":"x"}"#,
                "unknown legacy chat role: system",
            ),
            ("not json", "{not json", "key must be a string"),
            (
                "versioned but malformed",
                r#"{"version":1,"stored":{"role":"user"}}"#,
                "missing field",
            ),
        ] {
            let error_text = SessionStore::parse_stored_message(line)
                .map(|_| String::new())
                .unwrap_or_else(|error| error.to_string());
            assert!(error_text.contains(error), "{shape}: {error_text:?}");
        }
        let _ = std::fs::remove_dir_all(root);
    }

    /// The startup check rewrites a log only when a line predates the
    /// versioned format: versioned lines it parses another way stay as
    /// written, and one legacy line among them migrates the file.
    #[test]
    fn startup_rewrites_a_log_only_for_a_legacy_line() {
        let root = test_root();
        let (_, session_id, canonical) = store_with_one_line(&root);
        let document: serde_json::Value = serde_json::from_str(&canonical).unwrap();
        let reordered =
            serde_json::to_string(&json!({"stored": document["stored"], "version": 1})).unwrap();
        let duplicate_key =
            canonical.replacen(r#"{"version":1,"#, r#"{"version":1,"version":1,"#, 1);
        let koteli_dir = root.join(".koteli");
        let log = koteli_dir
            .join("session")
            .join(session_id.to_string())
            .join("messages.jsonl");
        let versioned = format!("{canonical}\n{reordered}\n{duplicate_key}\n");
        std::fs::write(&log, &versioned).unwrap();

        let store = SessionStore::try_from_koteli_dir(&koteli_dir).unwrap();
        assert_eq!(store.sessions.len(), 1);
        assert_eq!(std::fs::read_to_string(&log).unwrap(), versioned);

        let legacy = r#"{"timestamp":"2024-04-24T12:02:00Z","role":"user","content":"old"}"#;
        std::fs::write(&log, format!("{versioned}{legacy}\n")).unwrap();
        let store = SessionStore::try_from_koteli_dir(&koteli_dir).unwrap();
        let migrated = std::fs::read_to_string(&log).unwrap();
        assert_eq!(migrated.lines().count(), 4);
        assert!(
            migrated
                .lines()
                .all(|line| line.starts_with(r#"{"version":1,"stored":"#))
        );
        assert_eq!(
            store.load_messages_result(session_id).unwrap()[3]
                .message
                .content,
            "old"
        );
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn unterminated_but_valid_final_line_is_kept() {
        let root = test_root();
        let (mut store, sid) = appended_session(&root, 1);
        let path = store.get_messages_path(sid);
        let mut contents = std::fs::read(&path).unwrap();
        assert_eq!(contents.pop(), Some(b'\n'));
        std::fs::write(&path, &contents).unwrap();

        store
            .append_chat_message(sid, ChatMessage::user("second"), "Ask", "test-model", 0)
            .unwrap();
        let messages = store.load_messages_result(sid).unwrap();
        assert_eq!(messages.len(), 2);
        assert_eq!(messages[0].message.content, "message 0");
    }

    #[test]
    fn invalid_line_before_the_end_still_fails_the_load() {
        let root = test_root();
        let (store, sid) = appended_session(&root, 1);
        let path = store.get_messages_path(sid);
        let mut contents = b"not json\n".to_vec();
        contents.extend(std::fs::read(&path).unwrap());
        std::fs::write(&path, &contents).unwrap();

        let error = store.load_messages_result(sid).unwrap_err();
        assert_eq!(error.kind(), std::io::ErrorKind::InvalidData);
    }

    #[test]
    fn append_recounts_messages_the_index_missed() {
        let root = test_root();
        let (store, sid) = appended_session(&root, 2);
        // Simulate a crash after a durable append but before the index write.
        let path = store.get_messages_path(sid);
        let mut contents = std::fs::read(&path).unwrap();
        let first_line_end = contents.iter().position(|byte| *byte == b'\n').unwrap();
        contents.extend(contents[..=first_line_end].to_vec());
        std::fs::write(&path, &contents).unwrap();

        let mut store = SessionStore::new(&root);
        assert_eq!(info(&store, sid).message_count, 2);
        store
            .append_chat_message(sid, ChatMessage::user("next"), "Ask", "test-model", 0)
            .unwrap();
        assert_eq!(info(&store, sid).message_count, 4);
        assert_eq!(SessionStore::new(&root).sessions[0].message_count, 4);
    }

    #[test]
    fn index_write_failure_after_a_durable_append_still_reports_success() {
        let root = test_root();
        let (mut store, sid) = appended_session(&root, 1);
        let sessions_file = store.sessions_file.clone();
        std::fs::remove_file(&sessions_file).unwrap();
        std::fs::create_dir(&sessions_file).unwrap();

        store
            .append_chat_message(sid, ChatMessage::user("durable"), "Ask", "test-model", 0)
            .unwrap();
        assert_eq!(info(&store, sid).message_count, 2);
        assert_eq!(store.load_messages_result(sid).unwrap().len(), 2);

        std::fs::remove_dir(&sessions_file).unwrap();
        store
            .append_chat_message(sid, ChatMessage::user("healed"), "Ask", "test-model", 0)
            .unwrap();
        assert_eq!(SessionStore::new(&root).sessions[0].message_count, 3);
    }
}
