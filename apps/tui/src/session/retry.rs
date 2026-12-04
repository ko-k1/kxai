use std::io;
use std::path::PathBuf;

use koteli_core::tool::ChatMessage;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use super::StagedRetry;
use super::persistence::{Replacement, TransactionTarget, commit_transaction};
use super::{OpenedLog, SessionStore};

const PENDING_RETRY_FORMAT_VERSION: u32 = 1;

/// Durable record of an interrupted/failed turn's prepared messages.
///
/// Unlike `StoredTurnFooter` (append-only history), this is a single-slot
/// sidecar: it always reflects the latest retryable turn. It survives any
/// number of close/reopen cycles until a later turn completes or a new turn
/// abandons it, at which point it is cleared back to `None`.
#[derive(Debug, Serialize, Deserialize)]
struct PendingRetryDocument {
    version: u32,
    retry: Option<StagedRetry>,
}

impl SessionStore {
    /// Load the retryable prepared turn, if one was staged.
    ///
    /// Missing files, explicit `None` documents, and corrupt files (warned)
    /// all yield `None` so a damaged sidecar can never block session load.
    pub fn load_pending_retry(&self, session_id: Uuid) -> Option<StagedRetry> {
        match self.load_pending_retry_result(session_id) {
            Ok(retry) => retry,
            Err(error) => {
                tracing::warn!(%session_id, %error, "failed to load pending retry turn");
                None
            }
        }
    }

    fn load_pending_retry_result(&self, session_id: Uuid) -> io::Result<Option<StagedRetry>> {
        let path = self.get_pending_retry_path(session_id);
        let contents = match std::fs::read_to_string(&path) {
            Ok(contents) => contents,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(error),
        };
        if contents.trim().is_empty() {
            return Ok(None);
        }
        let value: serde_json::Value = serde_json::from_str(&contents).map_err(io::Error::other)?;
        if value.get("version").is_some() {
            let document: PendingRetryDocument =
                serde_json::from_value(value).map_err(io::Error::other)?;
            if document.version != PENDING_RETRY_FORMAT_VERSION {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    format!(
                        "unsupported pending-retry format version {}",
                        document.version
                    ),
                ));
            }
            return Ok(document.retry.filter(|retry| !retry.messages.is_empty()));
        }
        // Tolerate a bare message list written by older builds (retry was
        // always allowed there, matching the legacy restore behavior).
        let retry: Vec<ChatMessage> = serde_json::from_value(value).map_err(io::Error::other)?;
        Ok((!retry.is_empty()).then_some(StagedRetry {
            messages: retry,
            retry_allowed: true,
        }))
    }

    /// Persist (or clear, with `None`) the retryable prepared turn.
    pub fn write_pending_retry(
        &mut self,
        session_id: Uuid,
        retry: Option<&[ChatMessage]>,
        retry_allowed: bool,
    ) -> io::Result<()> {
        // Ensure the session exists before writing its sidecar.
        self.session_index(session_id)?;
        let document = PendingRetryDocument {
            version: PENDING_RETRY_FORMAT_VERSION,
            retry: retry
                .filter(|retry| !retry.is_empty())
                .map(|retry| StagedRetry {
                    messages: retry.to_vec(),
                    retry_allowed,
                }),
        };
        let contents = serde_json::to_vec_pretty(&document).map_err(io::Error::other)?;
        commit_transaction(
            &self.sessions_dir,
            vec![Replacement {
                target: TransactionTarget::PendingRetry { session_id },
                contents,
            }],
        )?;
        Ok(())
    }

    /// Authoritative retryable turn for session load: the staged sidecar
    /// wins; the legacy orphan scan only runs when no sidecar is staged.
    /// Returns the staged retry plus an optional recovery error string.
    /// Legacy orphans retry open, matching the historical restore behavior.
    ///
    /// Test-only: the open path uses [`Self::open_log`], which must give
    /// what this and `load_messages` give in turn.
    #[cfg(test)]
    pub fn load_recoverable_turn(
        &mut self,
        session_id: Uuid,
    ) -> (Option<StagedRetry>, Option<String>) {
        if let Some(staged) = self.load_pending_retry(session_id) {
            return (Some(staged), None);
        }
        Self::staged_recovery(self.recover_legacy_orphaned_turn(session_id))
    }

    /// `load_recoverable_turn` then `load_messages`, reading the log once
    /// unless a recovered turn rewrote it.
    pub fn open_log(&mut self, session_id: Uuid) -> OpenedLog {
        if let Some(staged) = self.load_pending_retry(session_id) {
            return OpenedLog {
                messages: self.load_messages(session_id),
                recovered_turn: Some(staged),
                recovery_error: None,
            };
        }
        let stored = match self.load_messages_result(session_id) {
            Ok(stored) => stored,
            Err(error) => {
                tracing::warn!(%session_id, %error, "failed to load session messages");
                return OpenedLog {
                    messages: Vec::new(),
                    recovered_turn: None,
                    recovery_error: Some(error.to_string()),
                };
            }
        };
        match self.recover_orphaned_turn_in(session_id, &stored) {
            Ok(None) => OpenedLog {
                messages: stored,
                recovered_turn: None,
                recovery_error: None,
            },
            // A recovery rewrote the log, or failed partway: read it again.
            outcome => {
                let (recovered_turn, recovery_error) = Self::staged_recovery(outcome);
                OpenedLog {
                    messages: self.load_messages(session_id),
                    recovered_turn,
                    recovery_error,
                }
            }
        }
    }

    /// A legacy orphan scan's outcome as a staged retry, or its error.
    fn staged_recovery(
        outcome: io::Result<Option<Vec<ChatMessage>>>,
    ) -> (Option<StagedRetry>, Option<String>) {
        match outcome {
            Ok(turn) => (
                turn.filter(|prepared| !prepared.is_empty())
                    .map(|prepared| StagedRetry {
                        messages: prepared,
                        retry_allowed: true,
                    }),
                None,
            ),
            Err(error) => (None, Some(error.to_string())),
        }
    }

    pub(super) fn get_pending_retry_path(&self, session_id: Uuid) -> PathBuf {
        self.sessions_dir
            .join(session_id.to_string())
            .join("pending_retry.json")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_root() -> PathBuf {
        let root = std::env::temp_dir().join(format!("koteli-retry-test-{}", Uuid::now_v7()));
        std::fs::create_dir_all(&root).unwrap();
        root
    }

    /// A session of one answered question and, when `orphan`, a prompt an
    /// older build left unanswered (a legacy orphaned turn).
    fn session_with(root: &std::path::Path, orphan: bool) -> (SessionStore, Uuid) {
        let mut store = SessionStore::new(root);
        let session_id = store
            .try_create_session_with_title("Ask", "m", "q")
            .unwrap();
        let mut messages = vec![ChatMessage::user("q"), ChatMessage::assistant("a")];
        if orphan {
            messages.push(ChatMessage::user("orphan prompt"));
        }
        for message in messages {
            store
                .append_chat_message(session_id, message, "Ask", "m", 0)
                .unwrap();
        }
        (store, session_id)
    }

    fn contents(messages: &[crate::session::StoredMessage]) -> Vec<String> {
        messages
            .iter()
            .map(|stored| format!("{:?}: {}", stored.message.role, stored.message.content))
            .collect()
    }

    /// Opening a session gives what recovering its turn and then loading
    /// its messages gave, in each case the open path meets.
    #[test]
    fn opening_a_log_gives_what_the_two_loads_gave() {
        // These read without writing, so both ways run on one store.
        for case in ["answered", "staged retry", "unreadable"] {
            let root = test_root();
            let (mut store, session_id) = session_with(&root, case == "staged retry");
            match case {
                "staged retry" => {
                    let staged = vec![ChatMessage::user("staged")];
                    store
                        .write_pending_retry(session_id, Some(&staged), false)
                        .unwrap();
                }
                "unreadable" => {
                    let log = store.get_messages_path(session_id);
                    let mut bytes = b"not json\n".to_vec();
                    bytes.extend(std::fs::read(&log).unwrap());
                    std::fs::write(&log, bytes).unwrap();
                }
                _ => {}
            }

            let opened = store.open_log(session_id);
            let (recovered, error) = store.load_recoverable_turn(session_id);
            let loaded = store.load_messages(session_id);

            assert_eq!(contents(&opened.messages), contents(&loaded), "{case}");
            assert_eq!(opened.recovered_turn, recovered, "{case}");
            assert_eq!(opened.recovery_error, error, "{case}");
            assert_eq!(error.is_some(), case == "unreadable", "{case}: {error:?}");
            let _ = std::fs::remove_dir_all(root);
        }

        // Recovering an orphan rewrites the log, so each way gets its own.
        let (old_root, new_root) = (test_root(), test_root());
        let (mut old, old_id) = session_with(&old_root, true);
        let (mut new, new_id) = session_with(&new_root, true);
        let (recovered, error) = old.load_recoverable_turn(old_id);
        let loaded = old.load_messages(old_id);
        let opened = new.open_log(new_id);

        assert_eq!(
            recovered.as_ref().unwrap().messages[0].content,
            "orphan prompt"
        );
        assert_eq!(opened.recovered_turn, recovered);
        assert_eq!(opened.recovery_error, error);
        assert_eq!(contents(&opened.messages), contents(&loaded));
        assert_eq!(contents(&loaded), ["User: q", "Assistant: a"]);
        let _ = std::fs::remove_dir_all(old_root);
        let _ = std::fs::remove_dir_all(new_root);
    }

    #[test]
    fn pending_retry_round_trip_set_and_clear() {
        let root = test_root();
        let mut store = SessionStore::new(&root);
        let session_id = store
            .try_create_session_with_title("Plan", "qwen-1", "retry")
            .unwrap();
        assert_eq!(store.load_pending_retry(session_id), None);

        let prepared = vec![ChatMessage::user("retry me")];
        store
            .write_pending_retry(session_id, Some(&prepared), false)
            .unwrap();
        assert_eq!(
            store.load_pending_retry(session_id),
            Some(StagedRetry {
                messages: prepared,
                retry_allowed: false,
            })
        );

        let reloaded = SessionStore::new(&root);
        assert_eq!(
            reloaded.load_pending_retry(session_id),
            Some(StagedRetry {
                messages: vec![ChatMessage::user("retry me")],
                retry_allowed: false,
            })
        );

        store.write_pending_retry(session_id, None, true).unwrap();
        assert_eq!(store.load_pending_retry(session_id), None);
        assert_eq!(
            SessionStore::new(&root).load_pending_retry(session_id),
            None
        );
    }

    #[test]
    fn legacy_sidecar_without_flag_defaults_retry_allowed() {
        let root = test_root();
        let mut store = SessionStore::new(&root);
        let session_id = store
            .try_create_session_with_title("Plan", "qwen-1", "legacy")
            .unwrap();
        // A versioned document from before the flag existed.
        let mut value = serde_json::to_value(&PendingRetryDocument {
            version: PENDING_RETRY_FORMAT_VERSION,
            retry: Some(StagedRetry {
                messages: vec![ChatMessage::user("old")],
                retry_allowed: false,
            }),
        })
        .unwrap();
        value
            .get_mut("retry")
            .and_then(|retry| retry.as_object_mut())
            .unwrap()
            .remove("retry_allowed");
        std::fs::write(
            store.get_pending_retry_path(session_id),
            serde_json::to_vec(&value).unwrap(),
        )
        .unwrap();

        let staged = store.load_pending_retry(session_id).expect("staged");
        assert!(staged.retry_allowed);
        assert_eq!(staged.messages.len(), 1);
    }

    #[test]
    fn corrupt_sidecar_yields_none_instead_of_failing_load() {
        let root = test_root();
        let mut store = SessionStore::new(&root);
        let session_id = store
            .try_create_session_with_title("Plan", "qwen-1", "corrupt")
            .unwrap();
        std::fs::write(store.get_pending_retry_path(session_id), b"{ not json").unwrap();

        assert_eq!(store.load_pending_retry(session_id), None);
    }

    #[test]
    fn recoverable_turn_prefers_sidecar_over_legacy_orphan_scan() {
        let root = test_root();
        let mut store = SessionStore::new(&root);
        let session_id = store
            .try_create_session_with_title("Plan", "qwen-1", "prefer")
            .unwrap();
        // A legacy-style orphan sitting in the message file...
        store
            .append_chat_message(session_id, ChatMessage::user("orphan"), "Plan", "qwen-1", 0)
            .unwrap();
        // ...loses to an explicitly staged sidecar, without archiving.
        let staged = StagedRetry {
            messages: vec![ChatMessage::user("staged")],
            retry_allowed: true,
        };
        store
            .write_pending_retry(session_id, Some(&staged.messages), staged.retry_allowed)
            .unwrap();

        let (recovered, error) = store.load_recoverable_turn(session_id);
        assert_eq!(error, None);
        assert_eq!(recovered, Some(staged));
        // No compaction happened: the orphan is still plain history.
        assert_eq!(store.load_messages(session_id).len(), 1);
    }
}
