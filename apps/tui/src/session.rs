use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use chrono::{DateTime, Utc};
use kxai_core::tool::{ChatMessage, ChatRole, ToolCall};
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

#[derive(Debug, Deserialize)]
struct LegacyStoredMessage {
    timestamp: Option<DateTime<Utc>>,
    role: String,
    content: String,
    #[serde(default)]
    tool_call_id: Option<String>,
    #[serde(default)]
    tool_calls: Vec<ToolCall>,
    #[serde(default)]
    agent: Option<String>,
    #[serde(default)]
    model: Option<String>,
    #[serde(default)]
    token_usage: Option<u64>,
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

impl SessionStore {
    pub fn new(project_root: &Path) -> Self {
        Self::from_kxai_dir(&project_root.join(".kxai"))
    }

    pub fn from_kxai_dir(kxai_dir: &Path) -> Self {
        let kxai_dir = kxai_dir.to_path_buf();
        let sessions_dir = kxai_dir.join("session");
        let sessions_file = sessions_dir.join("sessions.json");
        let learnings_file = kxai_dir.join("learnings.jsonl");

        let sessions = Self::load_index(&sessions_file);

        Self {
            kxai_dir,
            sessions_dir,
            sessions_file,
            sessions,
            current_id: None,
            learnings_file,
        }
    }

    pub fn kxai_dir(&self) -> &Path {
        &self.kxai_dir
    }

    pub fn sessions_dir(&self) -> &Path {
        &self.sessions_dir
    }

    fn load_index(path: &Path) -> Vec<SessionInfo> {
        std::fs::read_to_string(path)
            .ok()
            .and_then(|s| serde_json::from_str(&s).ok())
            .unwrap_or_default()
    }

    fn save_index(&self) {
        let contents = serde_json::to_string_pretty(&self.sessions).unwrap_or_default();
        let tmp = self.sessions_file.with_extension("json.tmp");
        if std::fs::write(&tmp, &contents).is_ok() {
            let _ = std::fs::rename(&tmp, &self.sessions_file);
        }
    }

    pub fn create_session(&mut self, agent: &str, model: &str) -> Uuid {
        let id = Uuid::now_v7();
        let now = Utc::now();
        let info = SessionInfo {
            id,
            title: String::new(),
            created_at: now,
            updated_at: now,
            compact_head: 0,
            token_usage: 0,
            message_count: 0,
            agent: agent.to_string(),
            model: model.to_string(),
        };
        let _ = std::fs::create_dir_all(self.sessions_dir.join(id.to_string()));
        self.sessions.push(info);
        self.current_id = Some(id);
        self.save_index();
        id
    }

    pub fn resume_latest(&mut self) -> Option<Uuid> {
        let id = self
            .sessions
            .iter()
            .max_by_key(|s| s.updated_at)
            .map(|s| s.id)?;
        self.current_id = Some(id);
        Some(id)
    }

    pub fn ensure_current_session(&mut self, agent: &str, model: &str) -> Uuid {
        self.current_id
            .unwrap_or_else(|| self.create_session(agent, model))
    }

    pub fn current_info(&self) -> Option<&SessionInfo> {
        let id = self.current_id?;
        self.sessions.iter().find(|s| s.id == id)
    }

    pub fn update_agent_model(&mut self, session_id: Uuid, agent: &str, model: &str) {
        if let Some(s) = self.sessions.iter_mut().find(|s| s.id == session_id) {
            s.agent = agent.to_string();
            s.model = model.to_string();
            s.updated_at = Utc::now();
            self.save_index();
        }
    }

    pub fn append_chat_message(
        &mut self,
        session_id: Uuid,
        message: ChatMessage,
        agent: &str,
        model: &str,
        token_usage: u64,
    ) {
        let title_candidate = if message.role == ChatRole::User {
            Some(message.content.chars().take(60).collect::<String>())
        } else {
            None
        };
        let msg = StoredMessage {
            timestamp: Self::now_ts(),
            message,
            agent: agent.to_string(),
            model: model.to_string(),
            token_usage,
        };
        self.append_message(session_id, &msg);
        if let Some(s) = self.sessions.iter_mut().find(|s| s.id == session_id) {
            s.message_count = s.message_count.saturating_add(1);
            s.agent = agent.to_string();
            s.model = model.to_string();
            s.updated_at = Utc::now();
            if s.title.is_empty()
                && let Some(title) = title_candidate
                && !title.trim().is_empty()
            {
                s.title = title;
            }
        }
        self.save_index();
    }

    pub fn append_message(&self, session_id: Uuid, msg: &StoredMessage) {
        let dir = self.sessions_dir.join(session_id.to_string());
        let _ = std::fs::create_dir_all(&dir);
        let path = dir.join("messages.jsonl");
        if let Ok(line) = serde_json::to_string(msg) {
            let _ = std::fs::OpenOptions::new()
                .create(true)
                .append(true)
                .open(&path)
                .and_then(|mut f| {
                    use std::io::Write;
                    writeln!(&mut f, "{line}")
                });
        }
    }

    pub fn load_messages(&self, session_id: Uuid) -> Vec<StoredMessage> {
        let compact_head = self
            .sessions
            .iter()
            .find(|s| s.id == session_id)
            .map(|s| s.compact_head)
            .unwrap_or(0);

        self.load_message_lines(session_id)
            .into_iter()
            .skip(compact_head)
            .filter_map(|line| Self::parse_stored_message(&line))
            .collect()
    }

    pub fn load_all_messages(&self, session_id: Uuid) -> Vec<StoredMessage> {
        self.load_message_lines(session_id)
            .into_iter()
            .filter_map(|line| Self::parse_stored_message(&line))
            .collect()
    }

    fn load_message_lines(&self, session_id: Uuid) -> Vec<String> {
        let path = self.get_messages_path(session_id);
        let contents = match std::fs::read_to_string(&path) {
            Ok(c) => c,
            Err(_) => return Vec::new(),
        };
        contents.lines().map(ToOwned::to_owned).collect()
    }

    fn parse_stored_message(line: &str) -> Option<StoredMessage> {
        serde_json::from_str::<StoredMessage>(line)
            .ok()
            .or_else(|| Self::parse_legacy_stored_message(line))
    }

    fn parse_legacy_stored_message(line: &str) -> Option<StoredMessage> {
        let legacy: LegacyStoredMessage = serde_json::from_str(line).ok()?;
        let role = match legacy.role.to_ascii_lowercase().as_str() {
            "user" => ChatRole::User,
            "assistant" => ChatRole::Assistant,
            "tool" => ChatRole::Tool,
            _ => return None,
        };
        Some(StoredMessage {
            timestamp: legacy.timestamp.unwrap_or_else(Self::now_ts),
            message: ChatMessage {
                role,
                content: legacy.content,
                tool_call_id: legacy.tool_call_id,
                tool_calls: legacy.tool_calls,
            },
            agent: legacy.agent.unwrap_or_default(),
            model: legacy.model.unwrap_or_default(),
            token_usage: legacy.token_usage.unwrap_or(0),
        })
    }

    pub fn raw_message_count(&self, session_id: Uuid) -> usize {
        self.load_message_lines(session_id).len()
    }

    pub fn archive_compacted_messages(&self, session_id: Uuid, messages: &[ChatMessage]) {
        if messages.is_empty() {
            return;
        }
        let dir = self
            .sessions_dir
            .join(session_id.to_string())
            .join("compactions");
        let _ = std::fs::create_dir_all(&dir);
        let path = dir.join(format!(
            "{}-raw.jsonl",
            Self::now_ts().timestamp_nanos_opt().unwrap_or_default()
        ));
        let lines: Vec<String> = messages
            .iter()
            .filter_map(|m| serde_json::to_string(m).ok())
            .collect();
        let _ = std::fs::write(path, lines.join("\n"));
    }

    pub fn set_compact_head(&mut self, session_id: Uuid, new_head: usize) {
        if let Some(s) = self.sessions.iter_mut().find(|s| s.id == session_id) {
            s.compact_head = new_head;
            s.updated_at = Utc::now();
            self.save_index();
        }
    }

    pub fn update_token_usage(&mut self, session_id: Uuid, usage: u64) {
        if let Some(s) = self.sessions.iter_mut().find(|s| s.id == session_id) {
            s.token_usage = usage;
            s.updated_at = Utc::now();
            self.save_index();
        }
    }

    pub fn set_title(&mut self, session_id: Uuid, title: &str) {
        if let Some(s) = self.sessions.iter_mut().find(|s| s.id == session_id) {
            s.title = title.to_string();
            s.updated_at = Utc::now();
            self.save_index();
        }
    }

    pub fn delete_session(&mut self, session_id: Uuid) {
        let dir = self.sessions_dir.join(session_id.to_string());
        let _ = std::fs::remove_dir_all(&dir);
        self.sessions.retain(|s| s.id != session_id);
        if self.current_id == Some(session_id) {
            self.current_id = self.sessions.last().map(|s| s.id);
        }
        self.save_index();
    }

    pub fn handle(&mut self, action: SessionAction, session_id: Option<Uuid>) {
        let sid = match session_id.or(self.current_id) {
            Some(id) => id,
            None => return,
        };
        match action {
            SessionAction::SaveMessage {
                message,
                agent,
                model,
                token_usage,
            } => {
                self.append_chat_message(sid, message, &agent, &model, token_usage);
            }
            SessionAction::CompactHeadDelta(delta) => {
                if let Some(s) = self.sessions.iter_mut().find(|s| s.id == sid) {
                    let new_head = s.compact_head.saturating_add(delta);
                    s.compact_head = new_head;
                    s.updated_at = Utc::now();
                    self.save_index();
                }
            }
            SessionAction::UpdateTokenUsage(usage) => {
                self.update_token_usage(sid, usage);
            }
        }
    }

    pub fn get_messages_path(&self, session_id: Uuid) -> PathBuf {
        self.sessions_dir
            .join(session_id.to_string())
            .join("messages.jsonl")
    }

    fn now_ts() -> DateTime<Utc> {
        let d = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default();
        DateTime::from_timestamp(d.as_secs() as i64, d.subsec_nanos()).unwrap_or_default()
    }

    // --- Learnings ---

    pub fn load_learnings(&self) -> Vec<LearningEntry> {
        let contents = match std::fs::read_to_string(&self.learnings_file) {
            Ok(c) => c,
            Err(_) => return Vec::new(),
        };
        contents
            .lines()
            .filter_map(|line| serde_json::from_str::<LearningEntry>(line).ok())
            .collect()
    }

    pub fn add_learning(&self, content: &str, tags: &[String]) -> Result<Uuid, String> {
        let entries = self.load_learnings();
        if entries.len() >= 100 {
            return Err("Learnings at capacity (100). Run consolidate to make room.".into());
        }
        let total_chars: usize = entries.iter().map(|e| e.content.len()).sum();
        if total_chars + content.len() > 2000 {
            return Err(
                "Learnings content at capacity (~2000 chars). Run consolidate to make room.".into(),
            );
        }

        let id = Uuid::now_v7();
        let entry = LearningEntry {
            id,
            tags: tags.to_vec(),
            content: content.to_string(),
            ts: Self::now_ts(),
            strength: 1,
        };

        if let Ok(line) = serde_json::to_string(&entry) {
            if let Some(parent) = self.learnings_file.parent() {
                let _ = std::fs::create_dir_all(parent);
            }
            let _ = std::fs::OpenOptions::new()
                .create(true)
                .append(true)
                .open(&self.learnings_file)
                .and_then(|mut f| {
                    use std::io::Write;
                    writeln!(&mut f, "{line}")
                });
        }
        Ok(id)
    }

    pub fn search_learnings(&self, query: &str) -> Vec<LearningEntry> {
        let entries = self.load_learnings();
        if entries.is_empty() {
            return Vec::new();
        }
        let query_lower = query.to_lowercase();
        let keywords: Vec<&str> = query_lower.split_whitespace().collect();

        let mut scored: Vec<(i64, &LearningEntry)> = entries
            .iter()
            .map(|e| {
                let content_lower = e.content.to_lowercase();
                let tags_lower: Vec<String> = e.tags.iter().map(|t| t.to_lowercase()).collect();

                let match_count = keywords
                    .iter()
                    .filter(|kw| {
                        content_lower.contains(*kw) || tags_lower.iter().any(|t| t.contains(*kw))
                    })
                    .count();

                let score = match_count as i64 + std::cmp::min(e.strength as i64, 5);
                (score, e)
            })
            .collect();

        scored.sort_by_key(|entry| std::cmp::Reverse(entry.0));
        scored
            .into_iter()
            .filter(|(s, _)| *s > 0)
            .take(5)
            .map(|(_, e)| e.clone())
            .collect()
    }

    pub fn get_topic_summary(&self) -> String {
        let entries = self.load_learnings();
        if entries.is_empty() {
            return String::new();
        }
        let mut all_tags: Vec<String> = entries.iter().flat_map(|e| e.tags.clone()).collect();
        all_tags.sort();
        all_tags.dedup();

        let tag_summary = if all_tags.len() > 12 {
            format!(
                "{} topics including: {}",
                all_tags.len(),
                all_tags[..12].join(", ")
            )
        } else if !all_tags.is_empty() {
            all_tags.join(", ")
        } else {
            String::new()
        };

        format!(
            "You have {} learnings across {}{}",
            entries.len(),
            if tag_summary.is_empty() {
                "your experience".into()
            } else {
                tag_summary
            },
            if entries.len() >= 90 {
                ". Consider consolidating soon."
            } else {
                "."
            }
        )
    }

    pub fn consolidate_learnings(&self) -> usize {
        let entries = self.load_learnings();
        if entries.is_empty() {
            return 0;
        }

        let survived: Vec<LearningEntry> = entries
            .into_iter()
            .filter_map(|e| {
                let new_strength = e.strength.saturating_sub(1);
                if new_strength == 0 {
                    None
                } else {
                    Some(LearningEntry {
                        strength: new_strength,
                        ..e
                    })
                }
            })
            .collect();

        let lines: Vec<String> = survived
            .iter()
            .filter_map(|e| serde_json::to_string(e).ok())
            .collect();
        let _ = std::fs::write(&self.learnings_file, lines.join("\n"));

        survived.len()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn test_root() -> PathBuf {
        let root = std::env::temp_dir().join(format!("kxai-session-test-{}", Uuid::now_v7()));
        std::fs::create_dir_all(&root).unwrap();
        root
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
}
