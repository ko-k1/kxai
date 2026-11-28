//! Resuming interrupted workers (ADR-0014 R3/R4, S7b): a retry of an
//! interrupted task continues from the worker's last checkpoint when the
//! files it edited are still as it found them.

use std::collections::HashMap;
use std::path::Path;
use std::sync::{Arc, Mutex};

use koteli_core::execution::{CheckpointStore, WorkerCheckpoint};
use koteli_core::repository::{Repository, content_hash};
use koteli_shared::error::RepoError;
use koteli_shared::id::TaskId;
use tracing::{info, warn};

/// Checkpoints waiting for the retry that resumes them. Empty, and never
/// resuming, without a store.
#[derive(Clone, Default)]
pub struct Resumes(Option<Arc<Inner>>);

struct Inner {
    store: Arc<dyn CheckpointStore>,
    /// The files the checkpoints were taken against.
    repository: Arc<dyn Repository>,
    /// Checkpoints keyed by the retry task that resumes them.
    pending: Mutex<HashMap<TaskId, WorkerCheckpoint>>,
}

/// What a retry will do with an interrupted attempt's checkpoint.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ResumePlan {
    /// No checkpoint: the retry starts over, as retries always did.
    None,
    /// The retry continues from the checkpoint.
    Resume { turns: u32, files: usize },
    /// A checkpoint exists, but the retry starts over, for `reason`.
    StartOver { reason: String },
}

impl ResumePlan {
    /// How a client tells the user, or `None` when there is nothing to say.
    pub fn note(&self) -> Option<String> {
        match self {
            Self::None => None,
            Self::Resume { turns, files } => Some(format!(
                "resuming from turn {turns} with {files} restored file{}",
                if *files == 1 { "" } else { "s" }
            )),
            Self::StartOver { reason } => Some(format!("starting over: {reason}")),
        }
    }
}

impl Resumes {
    /// Resume from checkpoints in `store`, taken against `repository`.
    pub fn new(store: Arc<dyn CheckpointStore>, repository: Arc<dyn Repository>) -> Self {
        Self(Some(Arc::new(Inner {
            store,
            repository,
            pending: Mutex::new(HashMap::new()),
        })))
    }

    /// The store workers save their checkpoints in, when there is one.
    pub fn store(&self) -> Option<Arc<dyn CheckpointStore>> {
        self.0.as_ref().map(|inner| inner.store.clone())
    }

    /// Decide whether `retry` resumes `original`'s checkpoint, and hold the
    /// checkpoint for it when it does. `fresh` always starts over.
    ///
    /// INVARIANT: called before `retry` is submitted, so its worker finds
    /// the checkpoint however soon it is dispatched; the caller then calls
    /// [`Self::submitted`] or [`Self::abandoned`].
    pub async fn prepare(&self, original: TaskId, retry: TaskId, fresh: bool) -> ResumePlan {
        let Some(inner) = &self.0 else {
            return ResumePlan::None;
        };
        let checkpoint = match inner.store.load(original).await {
            Ok(Some(checkpoint)) => checkpoint,
            Ok(None) => return ResumePlan::None,
            Err(error) => {
                warn!(task = %original, %error, "an interrupted attempt's checkpoint cannot be used");
                self.discard(original).await;
                return ResumePlan::StartOver {
                    reason: "its checkpoint could not be read".into(),
                };
            }
        };
        if fresh {
            self.discard(original).await;
            return ResumePlan::StartOver {
                reason: "asked to (--fresh)".into(),
            };
        }
        if let Some(path) = changed_since(inner.repository.as_ref(), &checkpoint).await {
            info!(task = %original, path, "a restored file changed since the interruption");
            self.discard(original).await;
            return ResumePlan::StartOver {
                reason: format!("{path} changed since the interruption"),
            };
        }
        let plan = ResumePlan::Resume {
            turns: checkpoint.turns,
            files: checkpoint.files.len(),
        };
        // WHY now: the original's checkpoint, and its kept asks with it, are
        // removed once the retry is submitted, before its worker is built.
        untaken_asks(inner.store.as_ref(), &checkpoint, retry).await;
        carry_control(inner.store.as_ref(), original, retry).await;
        inner
            .pending
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .insert(retry, checkpoint);
        plan
    }

    /// `retry` was submitted: the original's checkpoint now lives on in it.
    pub async fn submitted(&self, original: TaskId) {
        self.discard(original).await;
    }

    /// `retry` was refused: keep the original's checkpoint for a later try.
    pub fn abandoned(&self, retry: TaskId) {
        if let Some(inner) = &self.0 {
            inner
                .pending
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .remove(&retry);
        }
    }

    /// The checkpoint `task` resumes, taken so only its first attempt does.
    pub(crate) fn take(&self, task: TaskId) -> Option<WorkerCheckpoint> {
        self.0.as_ref().and_then(|inner| {
            inner
                .pending
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .remove(&task)
        })
    }

    /// `task`'s own checkpoint, for an attempt that continues its last one,
    /// when the files it restores are still as that attempt found them;
    /// otherwise the checkpoint is dropped and the attempt starts over.
    pub(crate) async fn own(&self, task: TaskId) -> Option<WorkerCheckpoint> {
        let inner = self.0.as_ref()?;
        let checkpoint = match inner.store.load(task).await {
            Ok(checkpoint) => checkpoint?,
            Err(error) => {
                warn!(task = %task, %error, "the last attempt's checkpoint cannot be used");
                self.discard(task).await;
                return None;
            }
        };
        if let Some(path) = changed_since(inner.repository.as_ref(), &checkpoint).await {
            info!(task = %task, path, "a file the last attempt edited changed; starting over");
            self.discard(task).await;
            return None;
        }
        Some(checkpoint)
    }

    async fn discard(&self, task: TaskId) {
        if let Some(inner) = &self.0
            && let Err(error) = inner.store.remove(task).await
        {
            warn!(task = %task, %error, "could not remove a worker checkpoint");
        }
    }
}

/// The first restored file whose committed bytes are no longer the ones
/// the interrupted attempt started from.
async fn changed_since(
    repository: &dyn Repository,
    checkpoint: &WorkerCheckpoint,
) -> Option<String> {
    for file in &checkpoint.files {
        let current = match repository.read_file(Path::new(&file.path)).await {
            Ok(bytes) => Some(content_hash(&bytes)),
            Err(RepoError::FileNotFound(_)) => None,
            Err(_) => return Some(file.path.clone()),
        };
        if current != file.old_hash {
            return Some(file.path.clone());
        }
    }
    None
}

/// The asks sent to `checkpoint`'s attempt that it had not taken into its
/// conversation (I-059 S4b), kept again under `task` so that a resume of
/// this attempt still has them. Unreadable asks are logged and skipped:
/// the resumed worker must still start.
pub(crate) async fn untaken_asks(
    store: &dyn CheckpointStore,
    checkpoint: &WorkerCheckpoint,
    task: TaskId,
) -> Vec<String> {
    let asks: Vec<String> = match store.asks(checkpoint.task_id).await {
        Ok(asks) => asks
            .into_iter()
            .skip(checkpoint.asks_taken as usize)
            .collect(),
        Err(error) => {
            tracing::warn!(task = %task, %error, "the interrupted attempt's asks could not be read; the resumed worker starts without them");
            return Vec::new();
        }
    };
    if task != checkpoint.task_id {
        for ask in &asks {
            if let Err(error) = store.append_ask(task, ask).await {
                tracing::warn!(task = %task, %error, "an ask was not kept for the resumed attempt; another restart would lose it");
            }
        }
    }
    asks
}

/// Keep `original`'s control request under `retry` too (I-072 S3), so the
/// retry's worker starts paused or under control, as a restart of the
/// original's would. Failures are logged: the worker must still start.
pub(crate) async fn carry_control(store: &dyn CheckpointStore, original: TaskId, retry: TaskId) {
    match store.control(original).await {
        Ok(Some(control)) => {
            if let Err(error) = store.set_control(retry, Some(control)).await {
                tracing::warn!(task = %retry, %error, "a control request was not carried to the retry; it starts running alone");
            }
        }
        Ok(None) => {}
        Err(error) => {
            tracing::warn!(task = %original, %error, "the interrupted attempt's control request could not be read; the retry starts running alone");
        }
    }
}

/// The control request a resumed worker of `task` starts under.
pub(crate) async fn control_for_attempt(
    store: &dyn CheckpointStore,
    task: TaskId,
) -> Option<koteli_core::execution::ControlRequest> {
    match store.control(task).await {
        Ok(control) => control,
        Err(error) => {
            tracing::warn!(task = %task, %error, "the kept control request could not be read; the resumed worker runs alone");
            None
        }
    }
}

/// The asks an attempt of `task` resumed from `checkpoint` gets: its own
/// untaken ones when it continues its own checkpoint, else all the retry's,
/// which [`Resumes::prepare`] copied there.
pub(crate) async fn asks_for_attempt(
    store: &dyn CheckpointStore,
    checkpoint: &WorkerCheckpoint,
    task: TaskId,
) -> Vec<String> {
    let taken = if checkpoint.task_id == task {
        checkpoint.asks_taken as usize
    } else {
        0
    };
    match store.asks(task).await {
        Ok(asks) => asks.into_iter().skip(taken).collect(),
        Err(error) => {
            tracing::warn!(task = %task, %error, "the kept asks could not be read; the resumed worker starts without them");
            Vec::new()
        }
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use chrono::Utc;
    use koteli_core::execution::{CHECKPOINT_VERSION, CheckpointFile, CheckpointStoreError};
    use koteli_core::model::Message;
    use koteli_infrastructure::repository::InMemoryRepository;

    use super::*;

    #[tokio::test]
    async fn a_prepared_retry_keeps_the_asks_once_the_original_s_checkpoint_is_gone() {
        let directory = tempfile::TempDir::new().unwrap();
        let store = Arc::new(
            koteli_infrastructure::checkpoint_store::FileCheckpointStore::new(
                directory.path().join("checkpoints"),
            ),
        );
        let resumes = Resumes::new(store.clone(), Arc::new(InMemoryRepository::new()));
        let (original, retry) = (TaskId::new(), TaskId::new());
        let checkpoint = WorkerCheckpoint {
            checkpoint_version: CHECKPOINT_VERSION,
            asks_taken: 0,
            task_id: original,
            saved_at: Utc::now(),
            turns: 1,
            tokens_spent: 0,
            messages: Vec::new(),
            files: Vec::new(),
            handed_off: Vec::new(),
            disputes: None,
        };
        store.save(&checkpoint).await.unwrap();
        store
            .append_ask(original, "use saturating_add")
            .await
            .unwrap();
        store
            .set_control(
                original,
                Some(koteli_core::execution::ControlRequest::Interrupt),
            )
            .await
            .unwrap();

        let plan = resumes.prepare(original, retry, false).await;
        resumes.submitted(original).await;
        assert_eq!(
            control_for_attempt(store.as_ref(), retry).await,
            Some(koteli_core::execution::ControlRequest::Interrupt),
            "the retry stays paused"
        );
        assert_eq!(
            store.control(original).await.unwrap(),
            None,
            "the original's went with it"
        );

        assert!(matches!(plan, ResumePlan::Resume { .. }), "{plan:?}");
        assert!(
            store.asks(original).await.unwrap().is_empty(),
            "the original's asks went with it"
        );
        let taken = resumes.take(retry).unwrap();
        assert_eq!(
            asks_for_attempt(store.as_ref(), &taken, retry).await,
            ["use saturating_add"]
        );
    }

    #[tokio::test]
    async fn a_resume_gets_the_asks_after_those_taken_and_keeps_them_for_the_next() {
        let directory = tempfile::TempDir::new().unwrap();
        let store = koteli_infrastructure::checkpoint_store::FileCheckpointStore::new(
            directory.path().join("checkpoints"),
        );
        let (original, retry) = (TaskId::new(), TaskId::new());
        for ask in ["taken", "read after the checkpoint", "never read"] {
            store.append_ask(original, ask).await.unwrap();
        }
        let mut checkpoint = WorkerCheckpoint {
            checkpoint_version: CHECKPOINT_VERSION,
            asks_taken: 0,
            task_id: original,
            saved_at: Utc::now(),
            turns: 1,
            tokens_spent: 0,
            messages: Vec::new(),
            files: Vec::new(),
            handed_off: Vec::new(),
            disputes: None,
        };
        checkpoint.asks_taken = 1;

        let asks = untaken_asks(&store, &checkpoint, retry).await;
        // What submitting the retry does to the original's files.
        store.remove(original).await.unwrap();

        assert_eq!(asks, ["read after the checkpoint", "never read"]);
        assert_eq!(
            asks_for_attempt(&store, &checkpoint, retry).await,
            asks,
            "the retry's worker gets them after the original is gone"
        );
        store.append_ask(original, "own").await.unwrap();
        checkpoint.asks_taken = 0;
        assert_eq!(
            asks_for_attempt(&store, &checkpoint, original).await,
            ["own"],
            "a continuation of its own checkpoint reads its own"
        );
    }

    #[derive(Default)]
    pub(crate) struct MemoryStore(pub(crate) Mutex<HashMap<TaskId, WorkerCheckpoint>>);

    #[async_trait::async_trait]
    impl CheckpointStore for MemoryStore {
        async fn save(&self, checkpoint: &WorkerCheckpoint) -> Result<(), CheckpointStoreError> {
            self.0
                .lock()
                .unwrap()
                .insert(checkpoint.task_id, checkpoint.clone());
            Ok(())
        }
        async fn load(
            &self,
            task_id: TaskId,
        ) -> Result<Option<WorkerCheckpoint>, CheckpointStoreError> {
            Ok(self.0.lock().unwrap().get(&task_id).cloned())
        }
        async fn task_ids(&self) -> Result<Vec<TaskId>, CheckpointStoreError> {
            Ok(self.0.lock().unwrap().keys().copied().collect())
        }
        async fn remove(&self, task_id: TaskId) -> Result<(), CheckpointStoreError> {
            self.0.lock().unwrap().remove(&task_id);
            Ok(())
        }
    }

    /// A checkpoint of `original` that restores `src/lib.rs` (held `old`)
    /// and creates `src/new.rs`, against a project where `src/lib.rs` is `old`.
    pub(crate) async fn setup() -> (Resumes, Arc<MemoryStore>, Arc<InMemoryRepository>, TaskId) {
        let repository = Arc::new(InMemoryRepository::new());
        repository
            .write_file(Path::new("src/lib.rs"), b"old")
            .await
            .unwrap();
        let store = Arc::new(MemoryStore::default());
        let original = TaskId::new();
        store
            .save(&WorkerCheckpoint {
                checkpoint_version: CHECKPOINT_VERSION,
                asks_taken: 0,
                task_id: original,
                saved_at: Utc::now(),
                turns: 4,
                tokens_spent: 500,
                messages: vec![Message::user("fix it")],
                files: vec![
                    CheckpointFile {
                        path: "src/lib.rs".into(),
                        old_hash: Some(content_hash(b"old")),
                        content: "new".into(),
                    },
                    CheckpointFile {
                        path: "src/new.rs".into(),
                        old_hash: None,
                        content: "created".into(),
                    },
                ],
                handed_off: Vec::new(),
                disputes: None,
            })
            .await
            .unwrap();
        (
            Resumes::new(store.clone(), repository.clone()),
            store,
            repository,
            original,
        )
    }

    #[tokio::test]
    async fn an_unchanged_checkpoint_is_held_for_its_retry() {
        let (resumes, store, _, original) = setup().await;
        let retry = TaskId::new();

        let plan = resumes.prepare(original, retry, false).await;
        resumes.submitted(original).await;

        assert_eq!(plan, ResumePlan::Resume { turns: 4, files: 2 });
        assert_eq!(
            plan.note().as_deref(),
            Some("resuming from turn 4 with 2 restored files")
        );
        assert_eq!(resumes.take(retry).unwrap().turns, 4);
        assert!(
            resumes.take(retry).is_none(),
            "only the first attempt resumes"
        );
        assert!(store.0.lock().unwrap().is_empty());
    }

    #[tokio::test]
    async fn a_changed_or_since_created_file_starts_over() {
        for (path, content) in [
            ("src/lib.rs", &b"moved on"[..]),
            ("src/new.rs", b"someone else"),
        ] {
            let (resumes, store, repository, original) = setup().await;
            repository
                .write_file(Path::new(path), content)
                .await
                .unwrap();
            let retry = TaskId::new();

            let plan = resumes.prepare(original, retry, false).await;

            assert_eq!(
                plan,
                ResumePlan::StartOver {
                    reason: format!("{path} changed since the interruption")
                }
            );
            assert!(resumes.take(retry).is_none());
            assert!(
                store.0.lock().unwrap().is_empty(),
                "a stale checkpoint is dropped"
            );
        }
    }

    #[tokio::test]
    async fn fresh_starts_over_and_a_refused_retry_keeps_the_checkpoint() {
        let (resumes, store, _, original) = setup().await;
        let retry = TaskId::new();
        assert!(matches!(
            resumes.prepare(original, retry, false).await,
            ResumePlan::Resume { .. }
        ));
        resumes.abandoned(retry);
        assert!(resumes.take(retry).is_none());
        assert_eq!(store.0.lock().unwrap().len(), 1, "kept for a later try");

        let plan = resumes.prepare(original, TaskId::new(), true).await;
        assert_eq!(
            plan.note().as_deref(),
            Some("starting over: asked to (--fresh)")
        );
        assert!(store.0.lock().unwrap().is_empty());

        assert_eq!(
            Resumes::default()
                .prepare(original, TaskId::new(), false)
                .await,
            ResumePlan::None
        );
    }
}
