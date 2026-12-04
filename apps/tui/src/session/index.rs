use std::collections::HashSet;
use std::io;
use std::path::{Path, PathBuf};

use chrono::Utc;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use super::persistence::{atomic_write, recover_transactions};
use super::{SessionInfo, SessionStore, normalize_session_title};

const SESSION_INDEX_FORMAT_VERSION: u32 = 1;
const PLACEHOLDER_GRACE_MINUTES: i64 = 15;

#[derive(Debug, Serialize, Deserialize)]
struct SessionIndexDocument {
    version: u32,
    sessions: Vec<SessionInfo>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum IndexEncoding {
    Current,
    Legacy,
    Missing,
}

impl SessionStore {
    #[cfg(test)]
    pub fn new(project_root: &Path) -> Self {
        Self::from_koteli_dir(&project_root.join(".koteli"))
    }

    pub fn from_koteli_dir(koteli_dir: &Path) -> Self {
        match Self::try_from_koteli_dir(koteli_dir) {
            Ok(store) => store,
            Err(error) => {
                tracing::error!(
                    path = %koteli_dir.display(),
                    %error,
                    "failed to load chat sessions"
                );
                Self::empty(koteli_dir)
            }
        }
    }

    /// Where a store opened on `koteli_dir` keeps its sessions.
    pub fn sessions_dir_in(koteli_dir: &Path) -> PathBuf {
        koteli_dir.join("session")
    }

    pub fn try_from_koteli_dir(koteli_dir: &Path) -> io::Result<Self> {
        let koteli_dir = koteli_dir.to_path_buf();
        let sessions_dir = Self::sessions_dir_in(&koteli_dir);
        let sessions_file = sessions_dir.join("sessions.json");
        recover_transactions(&sessions_dir)?;
        Self::recover_legacy_index_tmp(&sessions_file)?;
        let (sessions, encoding) = Self::load_index_result(&sessions_file)?;

        let mut store = Self {
            koteli_dir,
            sessions_dir,
            sessions_file,
            sessions,
            current_id: None,
        };
        if encoding == IndexEncoding::Legacy {
            store.save_index_result()?;
        }
        for session_id in store
            .sessions
            .iter()
            .map(|session| session.id)
            .collect::<Vec<_>>()
        {
            // WHY: one unreadable log must not empty the whole catalog; that
            // session still reports its error when opened, the rest migrate.
            if let Err(error) = store.migrate_legacy_message_file(session_id) {
                tracing::warn!(%session_id, %error, "left a session message log unmigrated");
            }
        }
        store.prune_placeholder_sessions()?;
        Ok(store)
    }

    fn empty(koteli_dir: &Path) -> Self {
        let koteli_dir = koteli_dir.to_path_buf();
        let sessions_dir = Self::sessions_dir_in(&koteli_dir);
        Self {
            sessions_file: sessions_dir.join("sessions.json"),
            koteli_dir,
            sessions_dir,
            sessions: Vec::new(),
            current_id: None,
        }
    }

    pub fn koteli_dir(&self) -> &Path {
        &self.koteli_dir
    }

    #[cfg(test)]
    pub fn sessions_dir(&self) -> &Path {
        &self.sessions_dir
    }

    /// Reload the shared session catalog so another TUI instance's newly
    /// created or updated sessions become visible without restarting.
    pub fn refresh_index(&mut self) -> io::Result<bool> {
        recover_transactions(&self.sessions_dir)?;
        let (sessions, _) = Self::load_index_result(&self.sessions_file)?;
        let changed = sessions.len() != self.sessions.len()
            || sessions.iter().zip(&self.sessions).any(|(new, old)| {
                new.id != old.id
                    || new.title != old.title
                    || new.updated_at != old.updated_at
                    || new.message_count != old.message_count
            });
        self.sessions = sessions;
        if self
            .current_id
            .is_some_and(|id| !self.sessions.iter().any(|session| session.id == id))
        {
            self.current_id = None;
        }
        Ok(changed)
    }

    #[cfg(test)]
    #[cfg(test)]
    pub(super) fn load_index(path: &Path) -> Vec<SessionInfo> {
        match Self::load_index_result(path) {
            Ok((sessions, _)) => sessions,
            Err(error) => {
                tracing::warn!(path = %path.display(), %error, "failed to read session index");
                Vec::new()
            }
        }
    }

    pub(super) fn save_index_result(&self) -> std::io::Result<()> {
        self.write_sessions(&self.sessions)
    }

    pub(super) fn serialize_index(sessions: &[SessionInfo]) -> io::Result<Vec<u8>> {
        serde_json::to_vec_pretty(&SessionIndexDocument {
            version: SESSION_INDEX_FORMAT_VERSION,
            sessions: sessions.to_vec(),
        })
        .map_err(io::Error::other)
    }

    /// The catalog to write: the current file with only this instance's
    /// change from `previous` to `next` applied on top.
    ///
    /// WHY: several TUIs share one `sessions.json`, and each holds the
    /// catalog it last read. Writing that copy back whole dropped sessions
    /// another instance created since — still on disk, but listed nowhere.
    /// Sessions this instance removed stay removed; ones it added or changed
    /// replace the file's; every other entry is the file's own. A missing or
    /// unreadable file falls back to `previous`, the old whole-copy behavior.
    pub(super) fn reconciled_index(
        &self,
        previous: &[SessionInfo],
        next: &[SessionInfo],
    ) -> Vec<SessionInfo> {
        // WHY `==`: every field serializes in full and none is a float, so
        // it agrees with comparing the JSON each side writes, without
        // building that JSON for every pair on every index write.
        let removed: HashSet<Uuid> = previous
            .iter()
            .filter(|old| !next.iter().any(|new| new.id == old.id))
            .map(|old| old.id)
            .collect();
        let changed: Vec<&SessionInfo> =
            next.iter().filter(|new| !previous.contains(new)).collect();
        // A missing file means no instance has written one, so nothing on
        // disk can be lost and `previous` is the catalog.
        let on_disk = self
            .sessions_file
            .exists()
            .then(|| Self::load_index_result(&self.sessions_file).ok())
            .flatten();
        let mut merged = match on_disk {
            Some((sessions, _)) => sessions,
            None => previous.to_vec(),
        };
        merged.retain(|session| !removed.contains(&session.id));
        for session in changed {
            match merged.iter_mut().find(|existing| existing.id == session.id) {
                Some(existing) => *existing = session.clone(),
                None => merged.push(session.clone()),
            }
        }
        merged
    }

    /// Persist an in-place edit of `self.sessions` made from `previous`.
    pub(super) fn save_index_change(&mut self, previous: &[SessionInfo]) -> io::Result<()> {
        let merged = self.reconciled_index(previous, &self.sessions);
        self.write_sessions(&merged)?;
        self.sessions = merged;
        Ok(())
    }

    fn write_sessions(&self, sessions: &[SessionInfo]) -> io::Result<()> {
        atomic_write(&self.sessions_file, &Self::serialize_index(sessions)?)
    }

    pub(super) fn load_index_result(path: &Path) -> io::Result<(Vec<SessionInfo>, IndexEncoding)> {
        let contents = match std::fs::read(path) {
            Ok(contents) => contents,
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                return Ok((Vec::new(), IndexEncoding::Missing));
            }
            Err(error) => return Err(error),
        };
        // WHY typed first: the index is read before every index write, and a
        // typed parse skips building a `Value` of the whole catalog. A file
        // it refuses takes the old path unchanged, so each reads as it did.
        if let Ok(document) = serde_json::from_slice::<SessionIndexDocument>(&contents) {
            return Self::current_index(document, path)
                .map(|sessions| (sessions, IndexEncoding::Current));
        }
        let value: serde_json::Value = serde_json::from_slice(&contents).map_err(|error| {
            io::Error::new(
                io::ErrorKind::InvalidData,
                format!("invalid session index {}: {error}", path.display()),
            )
        })?;
        if value.is_array() {
            let sessions = serde_json::from_value(value).map_err(|error| {
                io::Error::new(
                    io::ErrorKind::InvalidData,
                    format!("invalid legacy session index {}: {error}", path.display()),
                )
            })?;
            return Ok((sessions, IndexEncoding::Legacy));
        }

        let document: SessionIndexDocument = serde_json::from_value(value).map_err(|error| {
            io::Error::new(
                io::ErrorKind::InvalidData,
                format!("invalid session index {}: {error}", path.display()),
            )
        })?;
        Self::current_index(document, path).map(|sessions| (sessions, IndexEncoding::Current))
    }

    /// The sessions of an index document in the format this build writes.
    fn current_index(document: SessionIndexDocument, path: &Path) -> io::Result<Vec<SessionInfo>> {
        if document.version != SESSION_INDEX_FORMAT_VERSION {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!(
                    "unsupported session index format version {} in {}",
                    document.version,
                    path.display()
                ),
            ));
        }
        Ok(document.sessions)
    }

    fn recover_legacy_index_tmp(path: &Path) -> io::Result<()> {
        let temporary = path.with_extension("json.tmp");
        if !temporary.exists() {
            return Ok(());
        }

        let temporary_valid = Self::load_index_result(&temporary).is_ok();
        let destination = Self::load_index_result(path);
        match (destination, temporary_valid) {
            (Ok((_, IndexEncoding::Missing)), true) | (Err(_), true) => {
                let contents = std::fs::read(&temporary)?;
                atomic_write(path, &contents)?;
                std::fs::remove_file(temporary)
            }
            (Ok(_), _) => std::fs::remove_file(temporary),
            (Err(destination_error), false) => Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!(
                    "{destination_error}; legacy temporary index {} is also invalid",
                    temporary.display()
                ),
            )),
        }
    }

    fn prune_placeholder_sessions(&mut self) -> io::Result<()> {
        let placeholder_ids: Vec<Uuid> = self
            .sessions
            .iter()
            .filter(|info| self.is_placeholder_session(info))
            .map(|info| info.id)
            .collect();
        if placeholder_ids.is_empty() {
            return Ok(());
        }

        let previous = self.sessions.clone();
        for id in &placeholder_ids {
            let path = self.sessions_dir.join(id.to_string());
            match std::fs::remove_dir_all(&path) {
                Ok(()) => {}
                Err(error) if error.kind() == io::ErrorKind::NotFound => {}
                Err(error) => return Err(error),
            }
        }
        self.sessions
            .retain(|info| !placeholder_ids.contains(&info.id));
        if self
            .current_id
            .is_some_and(|id| placeholder_ids.contains(&id))
        {
            self.current_id = None;
        }
        self.save_index_change(&previous)
    }

    fn is_placeholder_session(&self, info: &SessionInfo) -> bool {
        Utc::now().signed_duration_since(info.created_at)
            >= chrono::Duration::minutes(PLACEHOLDER_GRACE_MINUTES)
            && info.title.trim().is_empty()
            && info.message_count == 0
            && info.auto_compact_override.is_none()
            && info.last_telemetry.is_none()
            && info.last_compaction.is_none()
            && std::fs::read_to_string(self.get_messages_path(info.id))
                .map(|contents| contents.trim().is_empty())
                .unwrap_or(true)
            // A turn marker or a staged retry is user-meaningful state even
            // when no message persisted yet (e.g. an errored first turn):
            // such a session was used and must never be pruned as untouched.
            && std::fs::read_to_string(self.get_footers_path(info.id))
                .map(|contents| contents.trim().is_empty())
                .unwrap_or(true)
            && self.pending_retry_sidecar_is_empty(info.id)
    }

    /// Empty means: missing, blank, or an explicit `None`/empty-messages
    /// document. A corrupt non-empty sidecar counts as *kept*: the session
    /// holds user-meaningful retry state that failed to parse, and GC must
    /// not silently delete it (`load_pending_retry` warns and yields `None`,
    /// which must not imply prunable).
    fn pending_retry_sidecar_is_empty(&self, id: Uuid) -> bool {
        if self.load_pending_retry(id).is_some() {
            return false;
        }
        match std::fs::read_to_string(self.get_pending_retry_path(id)) {
            Err(error) if error.kind() == io::ErrorKind::NotFound => true,
            // Unreadable but present: keep rather than GC a damaged session.
            Err(_) => false,
            Ok(contents) if contents.trim().is_empty() => true,
            Ok(contents) => match serde_json::from_str::<serde_json::Value>(&contents) {
                // Corrupt JSON -> keep.
                Err(_) => false,
                Ok(value) => {
                    // Unknown future format version -> keep, never GC blindly.
                    if value
                        .get("version")
                        .and_then(|v| v.as_u64())
                        .is_some_and(|v| v != 1)
                    {
                        return false;
                    }
                    // Non-empty bare array that failed ChatMessage parse (schema
                    // drift) still holds data -> keep.
                    if value.as_array().is_some_and(|a| !a.is_empty()) {
                        return false;
                    }
                    true
                }
            },
        }
    }

    pub fn create_session(&mut self, agent: &str, model: &str) -> Uuid {
        self.try_create_session(agent, model)
            .expect("failed to create chat session")
    }

    pub fn try_create_session(&mut self, agent: &str, model: &str) -> std::io::Result<Uuid> {
        self.try_create_session_with_title(agent, model, "")
    }

    pub fn try_create_session_with_title(
        &mut self,
        agent: &str,
        model: &str,
        title: &str,
    ) -> std::io::Result<Uuid> {
        self.try_create_session_with_id(Uuid::now_v7(), agent, model, title)
    }

    /// Create a session under `id`: a conversation the daemon keeps and this
    /// TUI opens for the first time keeps its id, which is how both name it
    /// (ADR-0015). Refused when a session already has `id`.
    pub fn try_create_session_with_id(
        &mut self,
        id: Uuid,
        agent: &str,
        model: &str,
        title: &str,
    ) -> std::io::Result<Uuid> {
        if self.sessions.iter().any(|session| session.id == id) {
            return Err(std::io::Error::new(
                std::io::ErrorKind::AlreadyExists,
                format!("a session {id} already exists"),
            ));
        }
        let now = Utc::now();
        let info = SessionInfo {
            id,
            title: normalize_session_title(title),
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
            model_profile: None,
            model_id: None,
            reasoning_effort: None,
        };
        std::fs::create_dir_all(self.sessions_dir.join(id.to_string()))?;
        let previous_current = self.current_id;
        let previous = self.sessions.clone();
        self.sessions.push(info);
        self.current_id = Some(id);
        if let Err(error) = self.save_index_change(&previous) {
            self.sessions.pop();
            self.current_id = previous_current;
            let _ = std::fs::remove_dir(self.sessions_dir.join(id.to_string()));
            return Err(error);
        }
        Ok(id)
    }

    pub fn rename_session(&mut self, session_id: Uuid, title: &str) -> io::Result<String> {
        let title = normalize_session_title(title);
        if title.is_empty() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "session title cannot be blank",
            ));
        }
        let persisted_title = title.clone();
        self.update_session(session_id, move |session| {
            session.title = persisted_title;
        })?;
        Ok(title)
    }

    pub fn current_info(&self) -> Option<&SessionInfo> {
        let id = self.current_id?;
        self.sessions.iter().find(|s| s.id == id)
    }

    pub fn update_agent_model(
        &mut self,
        session_id: Uuid,
        agent: &str,
        model: &str,
    ) -> io::Result<()> {
        if self
            .sessions
            .iter()
            .find(|session| session.id == session_id)
            .is_some_and(|session| session.agent == agent && session.model == model)
        {
            return Ok(());
        }
        let agent = agent.to_string();
        let model = model.to_string();
        self.update_session(session_id, move |session| {
            session.agent = agent;
            session.model = model;
        })
    }

    /// Record the session's `/models` choice; writes nothing when it is
    /// already recorded.
    pub fn update_model_choice(
        &mut self,
        session_id: Uuid,
        model_profile: Option<&str>,
        model_id: Option<&str>,
        reasoning_effort: Option<koteli_shared::reasoning::ReasoningEffort>,
    ) -> io::Result<()> {
        if self
            .sessions
            .iter()
            .find(|session| session.id == session_id)
            .is_none_or(|session| {
                session.model_profile.as_deref() == model_profile
                    && session.model_id.as_deref() == model_id
                    && session.reasoning_effort == reasoning_effort
            })
        {
            return Ok(());
        }
        let model_profile = model_profile.map(str::to_owned);
        let model_id = model_id.map(str::to_owned);
        self.update_session(session_id, move |session| {
            session.model_profile = model_profile;
            session.model_id = model_id;
            session.reasoning_effort = reasoning_effort;
        })
    }

    pub fn update_token_usage(&mut self, session_id: Uuid, usage: u64) -> std::io::Result<()> {
        self.update_session(session_id, |session| session.token_usage = usage)
    }

    pub fn update_telemetry(
        &mut self,
        session_id: Uuid,
        telemetry: Option<koteli_shared::context::LlmCallTelemetry>,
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
        let mut sessions = self.sessions.clone();
        update(&mut sessions[index]);
        sessions[index].updated_at = Utc::now();
        let sessions = self.reconciled_index(&self.sessions, &sessions);
        self.write_sessions(&sessions)?;
        self.sessions = sessions;
        Ok(())
    }

    pub fn update_auto_compact_override(
        &mut self,
        session_id: Uuid,
        setting: Option<super::AutoCompactOverride>,
    ) -> io::Result<()> {
        self.update_session(session_id, move |session| {
            session.auto_compact_override = setting;
        })
    }

    pub fn delete_session(&mut self, session_id: Uuid) -> bool {
        let mut sessions = self.sessions.clone();
        let before = sessions.len();
        sessions.retain(|session| session.id != session_id);
        if sessions.len() == before {
            return false;
        }

        let sessions = self.reconciled_index(&self.sessions, &sessions);
        if let Err(error) = self.write_sessions(&sessions) {
            tracing::error!(
                %session_id,
                %error,
                "failed to remove session from index"
            );
            return false;
        }
        self.sessions = sessions;
        if self.current_id == Some(session_id) {
            self.current_id = None;
        }
        let dir = self.sessions_dir.join(session_id.to_string());
        if let Err(error) = std::fs::remove_dir_all(&dir)
            && error.kind() != io::ErrorKind::NotFound
        {
            tracing::warn!(
                %session_id,
                path = %dir.display(),
                %error,
                "session was removed from the index but its directory could not be deleted"
            );
        }
        true
    }
}
