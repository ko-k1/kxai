use std::path::Path;

use chrono::Utc;
use uuid::Uuid;

use super::{SessionInfo, SessionStore};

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

        let mut store = Self {
            kxai_dir,
            sessions_dir,
            sessions_file,
            sessions,
            current_id: None,
            learnings_file,
        };
        store.prune_placeholder_sessions();
        store
    }

    pub fn kxai_dir(&self) -> &Path {
        &self.kxai_dir
    }

    pub fn sessions_dir(&self) -> &Path {
        &self.sessions_dir
    }

    pub(super) fn load_index(path: &Path) -> Vec<SessionInfo> {
        std::fs::read_to_string(path)
            .ok()
            .and_then(|s| serde_json::from_str(&s).ok())
            .unwrap_or_default()
    }

    pub(super) fn save_index(&self) {
        let _ = self.save_index_result();
    }

    pub(super) fn save_index_result(&self) -> std::io::Result<()> {
        let contents = serde_json::to_string_pretty(&self.sessions).unwrap_or_default();
        let tmp = self.sessions_file.with_extension("json.tmp");
        std::fs::write(&tmp, &contents)?;
        std::fs::rename(&tmp, &self.sessions_file)
    }

    fn prune_placeholder_sessions(&mut self) {
        let placeholder_ids: Vec<Uuid> = self
            .sessions
            .iter()
            .filter(|info| self.is_placeholder_session(info))
            .map(|info| info.id)
            .collect();
        if placeholder_ids.is_empty() {
            return;
        }

        for id in &placeholder_ids {
            let _ = std::fs::remove_dir_all(self.sessions_dir.join(id.to_string()));
        }
        self.sessions
            .retain(|info| !placeholder_ids.contains(&info.id));
        if self
            .current_id
            .is_some_and(|id| placeholder_ids.contains(&id))
        {
            self.current_id = None;
        }
        self.save_index();
    }

    fn is_placeholder_session(&self, info: &SessionInfo) -> bool {
        info.title.trim().is_empty()
            && info.message_count == 0
            && info.auto_compact_override.is_none()
            && info.last_telemetry.is_none()
            && info.last_compaction.is_none()
            && std::fs::read_to_string(self.get_messages_path(info.id))
                .map(|contents| contents.trim().is_empty())
                .unwrap_or(true)
    }

    pub fn create_session(&mut self, agent: &str, model: &str) -> Uuid {
        self.try_create_session(agent, model)
            .expect("failed to create chat session")
    }

    pub fn try_create_session(&mut self, agent: &str, model: &str) -> std::io::Result<Uuid> {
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
            last_telemetry: None,
            auto_compact_override: None,
            last_compaction: None,
        };
        std::fs::create_dir_all(self.sessions_dir.join(id.to_string()))?;
        self.sessions.push(info);
        self.current_id = Some(id);
        if let Err(error) = self.save_index_result() {
            self.sessions.pop();
            self.current_id = None;
            return Err(error);
        }
        Ok(id)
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

    pub fn set_compact_head(&mut self, session_id: Uuid, new_head: usize) {
        if let Some(s) = self.sessions.iter_mut().find(|s| s.id == session_id) {
            s.compact_head = new_head;
            s.updated_at = Utc::now();
            self.save_index();
        }
    }

    pub fn update_token_usage(&mut self, session_id: Uuid, usage: u64) -> std::io::Result<()> {
        self.update_session(session_id, |session| session.token_usage = usage)
    }

    pub fn update_telemetry(
        &mut self,
        session_id: Uuid,
        telemetry: Option<kxai_shared::context::LlmCallTelemetry>,
    ) -> std::io::Result<()> {
        self.update_session(session_id, |session| session.last_telemetry = telemetry)
    }

    fn update_session(
        &mut self,
        session_id: Uuid,
        update: impl FnOnce(&mut SessionInfo),
    ) -> std::io::Result<()> {
        let index = self
            .sessions
            .iter()
            .position(|session| session.id == session_id)
            .ok_or_else(|| {
                std::io::Error::new(std::io::ErrorKind::NotFound, "session not found")
            })?;
        let previous = self.sessions[index].clone();
        update(&mut self.sessions[index]);
        self.sessions[index].updated_at = Utc::now();
        if let Err(error) = self.save_index_result() {
            self.sessions[index] = previous;
            return Err(error);
        }
        Ok(())
    }

    pub fn update_auto_compact_override(
        &mut self,
        session_id: Uuid,
        setting: Option<super::AutoCompactOverride>,
    ) {
        if let Some(session) = self
            .sessions
            .iter_mut()
            .find(|session| session.id == session_id)
        {
            session.auto_compact_override = setting;
            session.updated_at = Utc::now();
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

    pub fn delete_session(&mut self, session_id: Uuid) -> bool {
        let before = self.sessions.len();
        self.sessions.retain(|s| s.id != session_id);
        if self.sessions.len() == before {
            return false;
        }

        let dir = self.sessions_dir.join(session_id.to_string());
        let _ = std::fs::remove_dir_all(&dir);
        if self.current_id == Some(session_id) {
            self.current_id = None;
        }
        self.save_index();
        true
    }
}
