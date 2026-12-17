//! Files an agent handed to its children.
//!
//! Roadmap 4.1 inside the authority protocol (ADR-0013, AO4): an agent with
//! a `spawn:` grant may give some of its files to a child task. From then on
//! the child alone changes them — the parent may read them and sees the
//! child's committed result, but may not write them, so the two never race
//! on one file.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use async_trait::async_trait;
use koteli_shared::capability::{Action, Capability, ResourcePattern};
use koteli_shared::error::RepoError;
use koteli_shared::event::{
    ChangeProposal, ChangeType, DecidedBy, DecisionAction, DecisionOutcome, DecisionPoint,
    FileChange, RepoSnapshot, SecurityDecision,
};
use koteli_shared::id::{AgentId, CommitId, ProposalId, SnapshotId};
use tracing::warn;

use crate::audit::DecisionRecorder;
use crate::repository::Repository;

/// Why files cannot be handed to a child.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum HandoffError {
    #[error("{0} was already changed by this agent; finish it yourself")]
    Written(String),
    #[error("{0} was already handed to a sub-task")]
    HandedOff(String),
}

/// What one agent wrote and what it handed off.
#[derive(Debug, Default)]
pub struct HandoffLedger {
    state: Mutex<LedgerState>,
}

#[derive(Debug, Default)]
struct LedgerState {
    written: BTreeSet<String>,
    handed_off: BTreeSet<String>,
}

impl HandoffLedger {
    /// Hand `paths` to a child: all of them, or none when one was written
    /// or handed off before.
    pub fn hand_off(&self, paths: &[String]) -> Result<(), HandoffError> {
        let mut state = self.state();
        let paths: Vec<String> = paths.iter().map(|path| normalize(path)).collect();
        for path in &paths {
            if state.written.contains(path) {
                return Err(HandoffError::Written(path.clone()));
            }
            if state.handed_off.contains(path) {
                return Err(HandoffError::HandedOff(path.clone()));
            }
        }
        state.handed_off.extend(paths);
        Ok(())
    }

    /// Take back `paths` a child never received, because the runtime
    /// refused it.
    pub fn release(&self, paths: &[String]) {
        let mut state = self.state();
        for path in paths {
            state.handed_off.remove(&normalize(path));
        }
    }

    /// Every path handed off so far, in path order.
    pub fn handed_off(&self) -> Vec<String> {
        self.state().handed_off.iter().cloned().collect()
    }

    /// Record a write of `path`, unless it was handed off.
    ///
    /// WHY recorded before the write runs: a hand-off racing this write must
    /// see it, so a failed write still counts as one — that only keeps the
    /// path from being handed off.
    fn record_write(&self, path: &Path) -> Result<(), String> {
        let path = normalize(&path.to_string_lossy());
        let mut state = self.state();
        if state.handed_off.contains(&path) {
            return Err(path);
        }
        state.written.insert(path);
        Ok(())
    }

    /// WHY recover a poisoned lock: the two sets change by single inserts,
    /// so a panic elsewhere never leaves them half-written.
    fn state(&self) -> MutexGuard<'_, LedgerState> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

fn normalize(path: &str) -> String {
    let path = path.replace('\\', "/");
    path.strip_prefix("./").unwrap_or(&path).to_owned()
}

/// An agent's repository that refuses writes to the files it handed off.
pub struct HandoffRepository {
    inner: Arc<dyn Repository>,
    agent: AgentId,
    ledger: Arc<HandoffLedger>,
    /// Where refusals are recorded for the audit trail; none records nothing.
    recorder: Option<DecisionRecorder>,
}

impl HandoffRepository {
    pub fn new(inner: Arc<dyn Repository>, agent: AgentId, ledger: Arc<HandoffLedger>) -> Self {
        Self {
            inner,
            agent,
            ledger,
            recorder: None,
        }
    }

    /// Record each refused write through `recorder`.
    pub fn with_recorder(mut self, recorder: DecisionRecorder) -> Self {
        self.recorder = Some(recorder);
        self
    }

    async fn check_write(&self, path: &Path, action: Action) -> Result<(), RepoError> {
        let Err(handed_off) = self.ledger.record_write(path) else {
            return Ok(());
        };
        warn!(agent = %self.agent, path = %handed_off, "write to a handed-off file refused");
        if let Some(recorder) = &self.recorder {
            let recorded = match action {
                Action::Delete => DecisionAction::Delete,
                _ => DecisionAction::Write,
            };
            let decision = SecurityDecision::new(
                DecisionOutcome::Denied,
                DecisionPoint::Handoff,
                DecidedBy::Policy,
                path.to_string_lossy(),
                recorded,
            )
            .with_agent(self.agent)
            .with_reason(format!("{handed_off} was handed off to a child task"));
            recorder.record(decision).await;
        }
        Err(RepoError::WriteDenied {
            path: path.to_path_buf(),
            agent: self.agent,
            capability: Capability {
                resource: ResourcePattern(handed_off),
                actions: vec![action],
            },
        })
    }
}

#[async_trait]
impl Repository for HandoffRepository {
    async fn read_file(&self, path: &Path) -> Result<Vec<u8>, RepoError> {
        self.inner.read_file(path).await
    }
    async fn file_len(&self, path: &Path) -> Result<Option<u64>, RepoError> {
        self.inner.file_len(path).await
    }

    async fn write_file(&self, path: &Path, content: &[u8]) -> Result<(), RepoError> {
        self.check_write(path, Action::Write).await?;
        self.inner.write_file(path, content).await
    }

    async fn snapshot(&self, scope: &[PathBuf]) -> Result<RepoSnapshot, RepoError> {
        self.inner.snapshot(scope).await
    }

    async fn propose_change(&self, proposal: ChangeProposal) -> Result<(), RepoError> {
        for change in &proposal.changes {
            let action = match change.change_type {
                ChangeType::Delete => Action::Delete,
                _ => Action::Write,
            };
            self.check_write(Path::new(&change.path), action).await?;
        }
        self.inner.propose_change(proposal).await
    }

    async fn commit(&self, proposal_id: ProposalId) -> Result<CommitId, RepoError> {
        self.inner.commit(proposal_id).await
    }

    async fn rollback(&self, snapshot: RepoSnapshot) -> Result<(), RepoError> {
        self.inner.rollback(snapshot).await
    }

    async fn exists(&self, path: &Path) -> Result<bool, RepoError> {
        self.inner.exists(path).await
    }

    async fn glob(&self, pattern: &str) -> Result<Vec<PathBuf>, RepoError> {
        self.inner.glob(pattern).await
    }

    async fn diff(&self, from: &SnapshotId, to: &SnapshotId) -> Result<Vec<FileChange>, RepoError> {
        self.inner.diff(from, to).await
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;

    use super::*;

    /// Keeps written files in memory; every other operation is refused.
    #[derive(Default)]
    struct FilesInMemory(Mutex<HashMap<PathBuf, Vec<u8>>>);

    fn unsupported() -> RepoError {
        RepoError::InvalidPath {
            path: PathBuf::new(),
            reason: "not supported by this fake".into(),
        }
    }

    #[async_trait]
    impl Repository for FilesInMemory {
        async fn read_file(&self, path: &Path) -> Result<Vec<u8>, RepoError> {
            self.0
                .lock()
                .unwrap()
                .get(path)
                .cloned()
                .ok_or_else(|| RepoError::FileNotFound(path.to_path_buf()))
        }
        async fn file_len(&self, path: &Path) -> Result<Option<u64>, RepoError> {
            Ok(self.0.lock().unwrap().get(path).map(|c| c.len() as u64))
        }
        async fn write_file(&self, path: &Path, content: &[u8]) -> Result<(), RepoError> {
            self.0
                .lock()
                .unwrap()
                .insert(path.to_path_buf(), content.to_vec());
            Ok(())
        }
        async fn snapshot(&self, _: &[PathBuf]) -> Result<RepoSnapshot, RepoError> {
            Err(unsupported())
        }
        async fn propose_change(&self, _: ChangeProposal) -> Result<(), RepoError> {
            Err(unsupported())
        }
        async fn commit(&self, _: ProposalId) -> Result<CommitId, RepoError> {
            Err(unsupported())
        }
        async fn rollback(&self, _: RepoSnapshot) -> Result<(), RepoError> {
            Err(unsupported())
        }
        async fn exists(&self, path: &Path) -> Result<bool, RepoError> {
            Ok(self.0.lock().unwrap().contains_key(path))
        }
        async fn glob(&self, _: &str) -> Result<Vec<PathBuf>, RepoError> {
            Err(unsupported())
        }
        async fn diff(&self, _: &SnapshotId, _: &SnapshotId) -> Result<Vec<FileChange>, RepoError> {
            Err(unsupported())
        }
    }

    fn repository() -> (HandoffRepository, Arc<HandoffLedger>) {
        let ledger = Arc::new(HandoffLedger::default());
        (
            HandoffRepository::new(
                Arc::new(FilesInMemory::default()),
                AgentId::new(),
                ledger.clone(),
            ),
            ledger,
        )
    }

    /// I-099 S3: a size passes through, as a read does.
    #[tokio::test]
    async fn a_size_is_told_through_the_handoff_repository() {
        let (repository, _ledger) = repository();
        let path = Path::new("src/a.rs");
        repository.inner.write_file(path, b"abc").await.unwrap();

        assert_eq!(repository.file_len(path).await.unwrap(), Some(3));
    }

    #[tokio::test]
    async fn a_handed_off_file_is_read_but_not_written() {
        let (repository, ledger) = repository();
        let path = Path::new("src/a.rs");
        repository.inner.write_file(path, b"child's").await.unwrap();

        ledger.hand_off(&["src/a.rs".into()]).unwrap();

        assert!(matches!(
            repository.write_file(path, b"parent's").await,
            Err(RepoError::WriteDenied { .. })
        ));
        assert_eq!(repository.read_file(path).await.unwrap(), b"child's");
        repository
            .write_file(Path::new("src/b.rs"), b"b")
            .await
            .unwrap();
        assert_eq!(ledger.handed_off(), vec!["src/a.rs"]);
    }

    #[tokio::test]
    async fn a_written_or_handed_off_file_is_not_handed_off_again() {
        let (repository, ledger) = repository();
        repository
            .write_file(Path::new("src\\a.rs"), b"a")
            .await
            .unwrap();
        ledger.hand_off(&["src/b.rs".into()]).unwrap();

        assert_eq!(
            ledger.hand_off(&["src/c.rs".into(), "./src/a.rs".into()]),
            Err(HandoffError::Written("src/a.rs".into()))
        );
        assert_eq!(
            ledger.hand_off(&["src/b.rs".into()]),
            Err(HandoffError::HandedOff("src/b.rs".into()))
        );
        // All or nothing: the refused call handed off nothing.
        assert_eq!(ledger.handed_off(), vec!["src/b.rs"]);

        ledger.release(&["src/b.rs".into()]);
        assert!(ledger.handed_off().is_empty());
        repository
            .write_file(Path::new("src/b.rs"), b"b")
            .await
            .unwrap();
    }

    #[tokio::test]
    async fn a_refused_handed_off_write_is_recorded() {
        let bus = Arc::new(crate::event::EventBus::new());
        let task = koteli_shared::id::TaskId::new();
        let ledger = Arc::new(HandoffLedger::default());
        let repository = HandoffRepository::new(
            Arc::new(FilesInMemory::default()),
            AgentId::new(),
            ledger.clone(),
        )
        .with_recorder(DecisionRecorder::new(bus.clone()).for_task(task));
        ledger.hand_off(&["src/a.rs".into()]).unwrap();

        assert!(
            repository
                .write_file(Path::new("src/a.rs"), b"x")
                .await
                .is_err()
        );
        repository
            .write_file(Path::new("src/b.rs"), b"b")
            .await
            .unwrap();

        let recorded: Vec<_> = bus
            .events_for_task(task)
            .await
            .into_iter()
            .filter_map(|record| match record.event {
                koteli_shared::event::Event::SecurityDecision(decision) => Some(decision),
                _ => None,
            })
            .collect();
        assert_eq!(recorded.len(), 1, "only the refused write: {recorded:?}");
        assert_eq!(recorded[0].point, DecisionPoint::Handoff);
        assert_eq!(recorded[0].action, DecisionAction::Write);
        assert_eq!(recorded[0].subject, "src/a.rs");
    }
}
