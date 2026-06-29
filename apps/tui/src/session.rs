use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use chrono::{DateTime, Utc};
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

#[derive(Debug, Serialize, Deserialize)]
pub struct StoredMessage {
    pub timestamp: DateTime<Utc>,
    pub role: String,
    pub content: String,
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
    SaveUserMessage {
        content: String,
        agent: String,
        model: String,
    },
    SaveAssistantMessage {
        content: String,
        agent: String,
        model: String,
    },
    SaveCompactedSummary {
        content: String,
        agent: String,
        model: String,
    },
    CompactHeadDelta(usize),
    UpdateTokenUsage(u64),
}

pub struct SessionStore {
    sessions_dir: PathBuf,
    sessions_file: PathBuf,
    pub sessions: Vec<SessionInfo>,
    pub current_id: Option<Uuid>,
    learnings_file: PathBuf,
}

impl SessionStore {
    pub fn new(project_root: &Path) -> Self {
        let sessions_dir = project_root.join(".kxai").join("session");
        let sessions_file = sessions_dir.join("sessions.json");
        let learnings_file = project_root.join(".kxai").join("learnings.jsonl");

        let _ = std::fs::create_dir_all(&sessions_dir);

        let sessions = Self::load_index(&sessions_file);

        Self {
            sessions_dir,
            sessions_file,
            sessions,
            current_id: None,
            learnings_file,
        }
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

    pub fn append_message(&self, session_id: Uuid, msg: &StoredMessage) {
        let path = self.sessions_dir.join(session_id.to_string()).join("messages.jsonl");
        if let Ok(line) = serde_json::to_string(msg) {
            let _ = std::fs::OpenOptions::new()
                .create(true)
                .append(true)
                .open(&path)
                .and_then(|f| {
                    use std::io::Write;
                    writeln!(&f, "{line}")
                });
        }
    }

    pub fn load_messages(&self, session_id: Uuid) -> Vec<StoredMessage> {
        let path = self.sessions_dir.join(session_id.to_string()).join("messages.jsonl");
        let contents = match std::fs::read_to_string(&path) {
            Ok(c) => c,
            Err(_) => return Vec::new(),
        };
        let compact_head = self.sessions.iter()
            .find(|s| s.id == session_id)
            .map(|s| s.compact_head)
            .unwrap_or(0);

        contents
            .lines()
            .skip(compact_head)
            .filter_map(|line| serde_json::from_str::<StoredMessage>(line).ok())
            .collect()
    }

    pub fn load_all_messages(&self, session_id: Uuid) -> Vec<StoredMessage> {
        let path = self.sessions_dir.join(session_id.to_string()).join("messages.jsonl");
        let contents = match std::fs::read_to_string(&path) {
            Ok(c) => c,
            Err(_) => return Vec::new(),
        };

        contents
            .lines()
            .filter_map(|line| serde_json::from_str::<StoredMessage>(line).ok())
            .collect()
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
            SessionAction::SaveUserMessage { content, agent, model } => {
                let title_candidate = content.chars().take(60).collect::<String>();
                let msg = StoredMessage {
                    timestamp: Self::now_ts(),
                    role: "user".into(),
                    content,
                    agent,
                    model,
                    token_usage: 0,
                };
                self.append_message(sid, &msg);
                if let Some(s) = self.sessions.iter_mut().find(|s| s.id == sid) {
                    s.message_count = s.message_count.saturating_add(1);
                    if s.message_count <= 2 && s.title.is_empty() {
                        s.title = title_candidate;
                    }
                }
            }
            SessionAction::SaveAssistantMessage { content, agent, model } => {
                let title_candidate = content.chars().take(60).collect::<String>();
                let info_token_usage = self.sessions.iter()
                    .find(|s| s.id == sid)
                    .map(|s| s.token_usage)
                    .unwrap_or(0);
                let msg = StoredMessage {
                    timestamp: Self::now_ts(),
                    role: "assistant".into(),
                    content,
                    agent,
                    model,
                    token_usage: info_token_usage,
                };
                self.append_message(sid, &msg);
                if let Some(s) = self.sessions.iter_mut().find(|s| s.id == sid) {
                    s.message_count = s.message_count.saturating_add(1);
                    if s.message_count <= 2 && s.title.is_empty() {
                        s.title = title_candidate;
                    }
                }
            }
            SessionAction::SaveCompactedSummary { content, agent, model } => {
                let msg = StoredMessage {
                    timestamp: Self::now_ts(),
                    role: "assistant".into(),
                    content,
                    agent,
                    model,
                    token_usage: 0,
                };
                self.append_message(sid, &msg);
                if let Some(s) = self.sessions.iter_mut().find(|s| s.id == sid) {
                    s.message_count = s.message_count.saturating_add(1);
                }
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
        self.sessions_dir.join(session_id.to_string()).join("messages.jsonl")
    }

    fn now_ts() -> DateTime<Utc> {
        let d = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default();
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
            return Err("Learnings content at capacity (~2000 chars). Run consolidate to make room.".into());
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
            let _ = std::fs::OpenOptions::new()
                .create(true)
                .append(true)
                .open(&self.learnings_file)
                .and_then(|f| {
                    use std::io::Write;
                    writeln!(&f, "{line}")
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

                let match_count = keywords.iter().filter(|kw| {
                    content_lower.contains(*kw) || tags_lower.iter().any(|t| t.contains(*kw))
                }).count();

                let score = match_count as i64 + std::cmp::min(e.strength as i64, 5);
                (score, e)
            })
            .collect();

        scored.sort_by(|a, b| b.0.cmp(&a.0));
        scored.into_iter()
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
        let mut all_tags: Vec<String> = entries.iter()
            .flat_map(|e| e.tags.clone())
            .collect();
        all_tags.sort();
        all_tags.dedup();

        let tag_summary = if all_tags.len() > 12 {
            format!("{} topics including: {}", all_tags.len(), all_tags[..12].join(", "))
        } else if !all_tags.is_empty() {
            all_tags.join(", ")
        } else {
            String::new()
        };

        format!(
            "You have {} learnings across {}{}",
            entries.len(),
            if tag_summary.is_empty() { "your experience".into() } else { tag_summary },
            if entries.len() >= 90 { ". Consider consolidating soon." } else { "." }
        )
    }

    pub fn consolidate_learnings(&self) -> usize {
        let entries = self.load_learnings();
        if entries.is_empty() {
            return 0;
        }

        // Decrement strength, remove entries where strength reaches 0
        let survived: Vec<LearningEntry> = entries
            .into_iter()
            .filter_map(|e| {
                let new_strength = e.strength.saturating_sub(1);
                if new_strength == 0 { None } else { Some(LearningEntry { strength: new_strength, ..e }) }
            })
            .collect();

        // Rewrite file with survivors
        let lines: Vec<String> = survived.iter()
            .filter_map(|e| serde_json::to_string(e).ok())
            .collect();
        let _ = std::fs::write(&self.learnings_file, lines.join("\n"));

        survived.len()
    }
}
