use std::io;
use std::path::PathBuf;

use koteli_core::tool::ChatMessage;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use super::SessionStore;
use super::StagedRetry;
use super::persistence::{Replacement, TransactionTarget, commit_transaction};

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
    pub fn load_recoverable_turn(
        &mut self,
        session_id: Uuid,
    ) -> (Option<StagedRetry>, Option<String>) {
        if let Some(staged) = self.load_pending_retry(session_id) {
            return (Some(staged), None);
        }
        match self.recover_legacy_orphaned_turn(session_id) {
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
