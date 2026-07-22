mod index;
mod learnings;
mod messages;

use std::path::PathBuf;

use chrono::{DateTime, Utc};
use kxai_core::tool::ChatMessage;
use kxai_shared::context::LlmCallTelemetry;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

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

#[derive(Debug, Clone, Serialize, Deserialize)]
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
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StoredMessage {
    pub timestamp: DateTime<Utc>,
    pub message: ChatMessage,
    pub agent: String,
    pub model: String,
    pub token_usage: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LearningEntry {
    pub id: Uuid,
    pub tags: Vec<String>,
    pub content: String,
    pub ts: DateTime<Utc>,
    pub strength: u32,
}

pub struct SessionStore {
    kxai_dir: PathBuf,
    sessions_dir: PathBuf,
    sessions_file: PathBuf,
    pub sessions: Vec<SessionInfo>,
    pub current_id: Option<Uuid>,
    learnings_file: PathBuf,
}

#[cfg(test)]
mod tests {
    use super::*;
    use kxai_core::tool::{ChatRole, ToolCall};
    use serde_json::json;

    fn test_root() -> PathBuf {
        let root = std::env::temp_dir().join(format!("kxai-session-test-{}", Uuid::now_v7()));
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
        }
    }

    #[test]
    fn from_kxai_dir_anchors_sessions_and_learnings_to_that_dir() {
        let root = test_root();
        let kxai_dir = root.join("daemon-kxai");
        let store = SessionStore::from_kxai_dir(&kxai_dir);

        assert_eq!(store.kxai_dir(), kxai_dir.as_path());
        assert_eq!(store.sessions_dir(), kxai_dir.join("session").as_path());
        assert_eq!(
            store.sessions_file,
            kxai_dir.join("session").join("sessions.json")
        );
        assert_eq!(store.learnings_file, kxai_dir.join("learnings.jsonl"));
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
        let kxai_dir = root.join(".kxai");
        let sessions_dir = kxai_dir.join("session");
        std::fs::create_dir_all(&sessions_dir).unwrap();

        let placeholder_id = Uuid::now_v7();
        let message_file_id = Uuid::now_v7();
        let named_empty_id = Uuid::now_v7();
        let sessions = vec![
            session_info_for_test(placeholder_id, "", 0),
            session_info_for_test(message_file_id, "", 0),
            session_info_for_test(named_empty_id, "Saved shell notes", 0),
        ];
        std::fs::write(
            sessions_dir.join("sessions.json"),
            serde_json::to_string_pretty(&sessions).unwrap(),
        )
        .unwrap();
        std::fs::create_dir_all(sessions_dir.join(placeholder_id.to_string())).unwrap();
        std::fs::create_dir_all(sessions_dir.join(message_file_id.to_string())).unwrap();
        std::fs::create_dir_all(sessions_dir.join(named_empty_id.to_string())).unwrap();
        std::fs::write(
            sessions_dir
                .join(message_file_id.to_string())
                .join("messages.jsonl"),
            "not empty\n",
        )
        .unwrap();

        let store = SessionStore::from_kxai_dir(&kxai_dir);
        let ids: Vec<Uuid> = store.sessions.iter().map(|info| info.id).collect();

        assert_eq!(ids, vec![message_file_id, named_empty_id]);
        assert!(!sessions_dir.join(placeholder_id.to_string()).exists());
        assert!(sessions_dir.join(message_file_id.to_string()).exists());
        assert!(sessions_dir.join(named_empty_id.to_string()).exists());

        let saved = SessionStore::load_index(&sessions_dir.join("sessions.json"));
        assert_eq!(
            saved.iter().map(|info| info.id).collect::<Vec<_>>(),
            vec![message_file_id, named_empty_id]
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

        store
            .persist_compaction(
                sid,
                3,
                &removed,
                &replacement,
                "Ask",
                "test-model",
                88,
                None,
                record.clone(),
            )
            .unwrap();

        let info = store
            .sessions
            .iter()
            .find(|session| session.id == sid)
            .unwrap();
        assert_eq!(info.compact_head, 3);
        assert_eq!(info.token_usage, 88);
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
            kxai_shared::context::ContextTrust::UntrustedData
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
        store.sessions_file = root.join("missing").join("sessions.json");

        let error = store
            .append_chat_message(
                sid,
                ChatMessage::user("must remain dirty"),
                "Ask",
                "test-model",
                0,
            )
            .unwrap_err();

        assert_eq!(error.kind(), std::io::ErrorKind::NotFound);
        assert_eq!(store.current_info().unwrap().message_count, 0);
        assert!(store.load_all_messages(sid).is_empty());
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
}
