mod index;
mod learnings;
mod messages;

use std::path::PathBuf;

use chrono::{DateTime, Utc};
use kxai_core::tool::ChatMessage;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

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

#[derive(Debug)]
pub enum SessionAction {
    SaveMessage {
        message: ChatMessage,
        agent: String,
        model: String,
        token_usage: u64,
    },
    CompactHeadDelta(usize),
    UpdateTokenUsage(u64),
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

        store.append_chat_message(sid, assistant.clone(), "Build", "test-model", 12);
        store.append_chat_message(sid, tool.clone(), "Build", "test-model", 12);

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
    fn delete_session_removes_index_dir_and_current_id() {
        let root = test_root();
        let mut store = SessionStore::new(&root);
        let sid = store.create_session("Ask", "delete-model");
        store.append_chat_message(
            sid,
            ChatMessage::user("remove me"),
            "Ask",
            "delete-model",
            4,
        );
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
