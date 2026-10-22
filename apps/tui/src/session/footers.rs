use std::io;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};
use uuid::Uuid;

use super::persistence::{Replacement, TransactionTarget, commit_transaction};
use super::{SessionStore, StoredTurnFooter};

const STORED_FOOTER_FORMAT_VERSION: u32 = 1;

#[derive(Debug, Serialize, Deserialize)]
struct StoredFooterDocument {
    version: u32,
    footer: StoredTurnFooter,
}

impl SessionStore {
    pub fn load_turn_footers(&self, session_id: Uuid) -> Vec<StoredTurnFooter> {
        match self.load_turn_footers_result(session_id) {
            Ok(footers) => footers,
            Err(error) => {
                tracing::warn!(%session_id, %error, "failed to load session footers");
                Vec::new()
            }
        }
    }

    fn load_turn_footers_result(&self, session_id: Uuid) -> io::Result<Vec<StoredTurnFooter>> {
        let path = self.get_footers_path(session_id);
        let contents = match std::fs::read_to_string(&path) {
            Ok(contents) => contents,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
            Err(error) => return Err(error),
        };
        // Skip bad lines with a warn: one corrupt line must not wipe the
        // whole footer history (previous `collect` failed the entire load).
        let mut footers = Vec::new();
        for (index, line) in contents.lines().enumerate() {
            if line.trim().is_empty() {
                continue;
            }
            match Self::parse_stored_footer(line) {
                Ok(footer) => footers.push(footer),
                Err(error) => tracing::warn!(
                    %session_id,
                    line = index + 1,
                    %error,
                    "skipping invalid footer line"
                ),
            }
        }
        Ok(footers)
    }

    fn parse_stored_footer(line: &str) -> io::Result<StoredTurnFooter> {
        let value: serde_json::Value = serde_json::from_str(line).map_err(io::Error::other)?;
        if value.get("version").is_some() {
            let document: StoredFooterDocument =
                serde_json::from_value(value).map_err(io::Error::other)?;
            if document.version != STORED_FOOTER_FORMAT_VERSION {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    format!(
                        "unsupported stored-footer format version {}",
                        document.version
                    ),
                ));
            }
            return Ok(document.footer);
        }

        serde_json::from_value::<StoredTurnFooter>(value).map_err(io::Error::other)
    }

    fn serialize_stored_footer(footer: &StoredTurnFooter) -> io::Result<Vec<u8>> {
        serde_json::to_vec(&StoredFooterDocument {
            version: STORED_FOOTER_FORMAT_VERSION,
            footer: footer.clone(),
        })
        .map_err(io::Error::other)
    }

    fn footers_file_with_appended(
        &self,
        session_id: Uuid,
        footers: &[StoredTurnFooter],
    ) -> io::Result<Vec<u8>> {
        let path = self.get_footers_path(session_id);
        let mut contents = match std::fs::read(&path) {
            Ok(contents) => contents,
            Err(error) if error.kind() == io::ErrorKind::NotFound => Vec::new(),
            Err(error) => return Err(error),
        };
        if !contents.is_empty() {
            // Strict UTF-8: never mask corruption with lossy decoding.
            std::str::from_utf8(&contents).map_err(|error| {
                io::Error::new(
                    io::ErrorKind::InvalidData,
                    format!("invalid existing footer log {}: {error}", path.display()),
                )
            })?;
            // Repair a missing trailing newline instead of bricking all
            // future appends with a permanent InvalidData error.
            if !contents.ends_with(b"\n") {
                contents.push(b'\n');
            }
        }
        // NOTE: intentionally no per-line re-parse here. Existing lines were
        // validated on write; re-parsing every line on every turn is O(n^2)
        // JSON work over long sessions. Corrupt lines surface on load with a
        // warning and never block appending new valid footers. Long-term the
        // log needs cap/compact; atomic `commit_transaction` requires a full
        // rewrite so byte copying stays O(n) per append by design.
        for footer in footers {
            contents.extend(Self::serialize_stored_footer(footer)?);
            contents.push(b'\n');
        }
        Ok(contents)
    }

    pub fn append_turn_footers(
        &mut self,
        session_id: Uuid,
        footers: &[StoredTurnFooter],
    ) -> io::Result<()> {
        if footers.is_empty() {
            return Ok(());
        }
        // Ensure the session exists before writing footers.
        self.session_index(session_id)?;
        let contents = self.footers_file_with_appended(session_id, footers)?;
        commit_transaction(
            &self.sessions_dir,
            vec![Replacement {
                target: TransactionTarget::Footers { session_id },
                contents,
            }],
        )?;
        Ok(())
    }

    pub(super) fn get_footers_path(&self, session_id: Uuid) -> PathBuf {
        self.sessions_dir
            .join(session_id.to_string())
            .join("footers.jsonl")
    }

    /// Re-anchor footers after an orphaned-turn recovery truncated the tail.
    ///
    /// Recovery archives the whole visible slice and advances `compact_head`
    /// to `new_head`, keeping `kept_len` replacement messages. Footers
    /// anchored at or below `prev_head` already belong to compacted history
    /// and stay dropped; footers inside the removed region belong to the
    /// recovered (interrupted) attempt and are moved to the end of the kept
    /// slice so the interruption marker survives the reopen that recovers
    /// its prompt.
    pub(super) fn remap_footers_for_recovered_turn(
        &mut self,
        session_id: Uuid,
        prev_head: usize,
        new_head: usize,
        kept_len: usize,
    ) -> io::Result<()> {
        let footers = self.load_turn_footers_result(session_id)?;
        if footers.is_empty() {
            return Ok(());
        }
        let mut changed = false;
        let remapped = footers
            .into_iter()
            .map(|mut footer| {
                if footer.after_message_count > prev_head && footer.after_message_count <= new_head
                {
                    let target = new_head.saturating_add(kept_len);
                    if footer.after_message_count != target {
                        footer.after_message_count = target;
                        changed = true;
                    }
                }
                footer
            })
            .collect::<Vec<_>>();
        if !changed {
            return Ok(());
        }
        let mut contents = Vec::new();
        for footer in &remapped {
            contents.extend(Self::serialize_stored_footer(footer)?);
            contents.push(b'\n');
        }
        commit_transaction(
            &self.sessions_dir,
            vec![Replacement {
                target: TransactionTarget::Footers { session_id },
                contents,
            }],
        )?;
        Ok(())
    }

    /// Re-anchor footers after `/undo` re-appended the first `kept_len`
    /// messages of the slice that began at `prev_head` as a new slice at
    /// `new_head`. Footers inside the kept prefix move with it; footers of
    /// the undone turn are dropped, so none renders at the new slice's start.
    pub(super) fn remap_footers_for_undo(
        &mut self,
        session_id: Uuid,
        prev_head: usize,
        new_head: usize,
        kept_len: usize,
    ) -> io::Result<()> {
        let footers = self.load_turn_footers_result(session_id)?;
        let kept_end = prev_head.saturating_add(kept_len);
        let mut changed = false;
        let remapped = footers
            .into_iter()
            .filter_map(|mut footer| {
                let at = footer.after_message_count;
                if at < prev_head {
                    return Some(footer);
                }
                changed = true;
                (at <= kept_end).then(|| {
                    footer.after_message_count = at - prev_head + new_head;
                    footer
                })
            })
            .collect::<Vec<_>>();
        if !changed {
            return Ok(());
        }
        let mut contents = Vec::new();
        for footer in &remapped {
            contents.extend(Self::serialize_stored_footer(footer)?);
            contents.push(b'\n');
        }
        commit_transaction(
            &self.sessions_dir,
            vec![Replacement {
                target: TransactionTarget::Footers { session_id },
                contents,
            }],
        )?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn test_root() -> PathBuf {
        let root = std::env::temp_dir().join(format!("koteli-footers-test-{}", Uuid::now_v7()));
        std::fs::create_dir_all(&root).unwrap();
        root
    }

    #[test]
    fn turn_footers_round_trip_and_survive_reload() {
        let root = test_root();
        let mut store = SessionStore::new(&root);
        let session_id = store
            .try_create_session_with_title("Plan", "qwen-1", "footer check")
            .unwrap();
        assert!(store.load_turn_footers(session_id).is_empty());

        let footers = vec![
            StoredTurnFooter {
                after_message_count: 2,
                agent: "Plan".into(),
                model: "qwen-1".into(),
                elapsed: "3s".into(),
                status: None,
                log: Vec::new(),
                tool_durations_ms: Default::default(),
            },
            StoredTurnFooter {
                after_message_count: 4,
                agent: "Plan".into(),
                model: "qwen-1".into(),
                elapsed: "5s".into(),
                status: Some("interrupted".into()),
                log: vec![crate::session::StoredTurnLogEntry::ToolCall {
                    text: "[bash] {}".into(),
                    succeeded: false,
                    output: String::new(),
                    duration_ms: Some(900),
                }],
                tool_durations_ms: [("call-1".to_string(), 1_250)].into(),
            },
        ];
        store.append_turn_footers(session_id, &footers).unwrap();
        assert_eq!(store.load_turn_footers(session_id), footers);

        let reloaded = SessionStore::new(&root);
        assert_eq!(reloaded.load_turn_footers(session_id), footers);
        assert_eq!(
            reloaded.load_turn_footers(session_id)[1].footer_text(),
            "Plan|qwen-1|5s|interrupted"
        );
    }

    #[test]
    fn orphan_recovery_reanchors_interrupted_footer_instead_of_dropping_it() {
        use koteli_core::tool::ChatMessage;

        let root = test_root();
        let mut store = SessionStore::new(&root);
        let session_id = store
            .try_create_session_with_title("Plan", "qwen-1", "recovery")
            .unwrap();
        for content in ["q1", "a1", "orphan prompt"] {
            let message = if content.starts_with('q') || content.starts_with("orphan") {
                ChatMessage::user(content)
            } else {
                ChatMessage::assistant(content)
            };
            store
                .append_chat_message(session_id, message, "Plan", "qwen-1", 0)
                .unwrap();
        }
        store
            .append_turn_footers(
                session_id,
                &[StoredTurnFooter {
                    after_message_count: 3,
                    agent: "Plan".into(),
                    model: "qwen-1".into(),
                    elapsed: "5s".into(),
                    status: Some("interrupted".into()),
                    log: Vec::new(),
                    tool_durations_ms: Default::default(),
                }],
            )
            .unwrap();

        let prepared = store
            .recover_legacy_orphaned_turn(session_id)
            .expect("recovery reads")
            .expect("orphan prompt is recoverable");
        assert!(prepared.iter().any(|m| m.content == "orphan prompt"));

        // The footer moved to the end of the kept slice instead of being
        // dropped by the advanced compact head.
        let footers = store.load_turn_footers(session_id);
        assert_eq!(footers.len(), 1);
        assert_eq!(footers[0].footer_text(), "Plan|qwen-1|5s|interrupted");
        let info = store
            .sessions
            .iter()
            .find(|session| session.id == session_id)
            .unwrap();
        assert_eq!(
            footers[0].after_message_count,
            info.compact_head + store.load_messages(session_id).len()
        );
    }

    #[test]
    fn appending_no_footers_is_a_no_op() {
        let root = test_root();
        let mut store = SessionStore::new(&root);
        let session_id = store
            .try_create_session_with_title("Plan", "qwen-1", "empty")
            .unwrap();

        store.append_turn_footers(session_id, &[]).unwrap();
        assert!(store.load_turn_footers(session_id).is_empty());
        assert!(!store.get_footers_path(session_id).exists());
    }

    #[test]
    fn appending_repairs_missing_trailing_newline() {
        let root = test_root();
        let mut store = SessionStore::new(&root);
        let session_id = store
            .try_create_session_with_title("Plan", "qwen-1", "repair")
            .unwrap();
        store
            .append_turn_footers(
                session_id,
                &[StoredTurnFooter {
                    after_message_count: 2,
                    agent: "Plan".into(),
                    model: "qwen-1".into(),
                    elapsed: "3s".into(),
                    status: None,
                    log: Vec::new(),
                    tool_durations_ms: Default::default(),
                }],
            )
            .unwrap();

        // Simulate a crash that truncated the trailing newline.
        let path = store.get_footers_path(session_id);
        let mut raw = std::fs::read(&path).unwrap();
        assert!(raw.ends_with(b"\n"));
        raw.pop();
        std::fs::write(&path, &raw).unwrap();

        // Next append must repair, not brick with InvalidData forever.
        store
            .append_turn_footers(
                session_id,
                &[StoredTurnFooter {
                    after_message_count: 4,
                    agent: "Plan".into(),
                    model: "qwen-1".into(),
                    elapsed: "5s".into(),
                    status: Some("interrupted".into()),
                    log: Vec::new(),
                    tool_durations_ms: Default::default(),
                }],
            )
            .unwrap();
        assert_eq!(store.load_turn_footers(session_id).len(), 2);
    }
}
