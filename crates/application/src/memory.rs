//! Recording the project memory from finished task records, and reading it
//! back with each item's staleness (I-054 S2).

use std::collections::HashMap;
use std::path::Path;
use std::sync::Arc;

use async_trait::async_trait;
use koteli_core::execution::{
    StoredTaskRecords, TaskRecord, TaskRecordStore, TaskRecordStoreError,
};
use koteli_core::memory::{MemoryItem, MemoryStore, items_from};
use koteli_core::repository::{Repository, content_hash};
use koteli_shared::id::TaskId;
use tracing::warn;

/// A task record store that also records what each finished task teaches
/// into the project memory.
///
/// WHY at the record store: every path that ends a task saves its record
/// there with its checks, timing, and committed files, so no ending escapes.
pub struct MemoryKeepingStore {
    inner: Arc<dyn TaskRecordStore>,
    memory: Arc<dyn MemoryStore>,
    repository: Arc<dyn Repository>,
    /// Where supersessions are recorded as causal edges (I-055 S3).
    world: Option<crate::world::WorldService>,
}

impl MemoryKeepingStore {
    pub fn new(
        inner: Arc<dyn TaskRecordStore>,
        memory: Arc<dyn MemoryStore>,
        repository: Arc<dyn Repository>,
    ) -> Self {
        Self {
            inner,
            memory,
            repository,
            world: None,
        }
    }

    /// Record each supersession as a causal edge in `world`.
    pub fn with_world(mut self, world: crate::world::WorldService) -> Self {
        self.world = Some(world);
        self
    }
}

/// Each of `paths`' content hash now, `None` for a file that is not there.
pub(crate) async fn hashes_of(
    repository: &dyn Repository,
    paths: impl IntoIterator<Item = String>,
) -> HashMap<String, Option<String>> {
    let mut hashes = HashMap::new();
    for path in paths {
        let hash = repository
            .read_file(Path::new(&path))
            .await
            .ok()
            .map(|bytes| content_hash(&bytes));
        hashes.insert(path, hash);
    }
    hashes
}

impl MemoryKeepingStore {
    /// Name the definitions each of `items` is about (I-055 S5): a
    /// decision's are those its commit changed; a failure's, the definition
    /// at each source location its statement names, in the file as it is now.
    ///
    /// WHY as it is now: the attempt's own content is not kept, so a line
    /// can be a few lines off; the definition around it is still the likely
    /// one, and a line in test code names none.
    async fn link_entities(&self, record: &TaskRecord, items: &mut [MemoryItem]) {
        use koteli_core::memory::{MemoryKind, source_locations};
        for item in items.iter_mut() {
            match item.kind {
                MemoryKind::Decision => {
                    if let Some(world) = &self.world {
                        match world.committed_entities(record.task.id).await {
                            Ok(entities) => item.entities = entities,
                            Err(error) => {
                                warn!(task = %record.task.id, %error, "a decision's definitions could not be read")
                            }
                        }
                    }
                }
                MemoryKind::Failure | MemoryKind::Unknown => {
                    for (path, line) in source_locations(&item.statement) {
                        let Ok(content) = self.repository.read_file(Path::new(&path)).await else {
                            continue;
                        };
                        let at = crate::world::entities_of(&path, &content)
                            .into_iter()
                            .filter(|entity| {
                                entity
                                    .span
                                    .is_some_and(|(first, last)| first <= line && line <= last)
                            })
                            // WHY the narrowest: a method sits inside its
                            // module's span too.
                            .min_by_key(|entity| {
                                entity.span.map_or(usize::MAX, |(first, last)| last - first)
                            });
                        if let Some(entity) = at
                            && !item.entities.contains(&entity.id)
                        {
                            item.entities.push(entity.id);
                        }
                    }
                }
            }
        }
    }
}

#[async_trait]
impl TaskRecordStore for MemoryKeepingStore {
    async fn save(&self, record: &TaskRecord) -> Result<(), TaskRecordStoreError> {
        self.inner.save(record).await?;
        if record.task.state.is_terminal() {
            let targets = record
                .task
                .writable_paths()
                .iter()
                .map(|path| path.to_string_lossy().replace('\\', "/"))
                .collect::<Vec<_>>();
            let mut hashes = hashes_of(self.repository.as_ref(), targets).await;
            let mut items = items_from(record, |path| hashes.get(path).cloned().flatten());
            self.link_entities(record, &mut items).await;
            // WHY only when trimming is due: staleness then decides what goes,
            // and reading every file the memory names costs a read per file.
            if !items.is_empty()
                && let Ok(known) = self.memory.list().await
                && known.len() + items.len() > koteli_core::memory::MEMORY_MAX_ITEMS
            {
                let paths = known
                    .iter()
                    .flat_map(|item| item.files.iter().map(|file| file.path.clone()))
                    .filter(|path| !hashes.contains_key(path))
                    .collect::<std::collections::BTreeSet<_>>();
                hashes.extend(hashes_of(self.repository.as_ref(), paths).await);
            }
            // WHY logged, not returned: the task's record is saved; memory
            // is what later tasks learn from, and must not fail this one.
            match self.memory.record(items, &hashes).await {
                Ok(pairs) => {
                    if let Some(world) = &self.world
                        && let Err(error) = world.record_supersessions(&pairs).await
                    {
                        warn!(task = %record.task.id, %error, "the world did not record memory supersessions");
                    }
                }
                Err(error) => {
                    warn!(task = %record.task.id, %error, "the project memory did not record a finished task");
                }
            }
        }
        Ok(())
    }

    async fn list(&self) -> Result<StoredTaskRecords, TaskRecordStoreError> {
        self.inner.list().await
    }

    async fn remove(&self, task_id: TaskId) -> Result<(), TaskRecordStoreError> {
        self.inner.remove(task_id).await
    }
}

/// An item as the user lists it: with whether a file it rests on moved on.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ListedItem {
    pub item: MemoryItem,
    pub stale: bool,
}

/// The project memory, newest first, narrowed to items resting on `file`
/// when given, each marked stale when a file's hash moved on.
pub async fn list_memory(
    memory: &dyn MemoryStore,
    repository: &dyn Repository,
    file: Option<&str>,
) -> Result<Vec<ListedItem>, koteli_core::memory::MemoryError> {
    let items: Vec<MemoryItem> = memory
        .list()
        .await?
        .into_iter()
        .filter(|item| file.is_none_or(|file| item.files.iter().any(|known| known.path == file)))
        .collect();
    let paths = items
        .iter()
        .flat_map(|item| item.files.iter().map(|file| file.path.clone()))
        .collect::<std::collections::BTreeSet<_>>();
    let now = hashes_of(repository, paths).await;
    Ok(items
        .into_iter()
        .map(|item| {
            let stale = koteli_core::memory::is_stale(&item, &now);
            ListedItem { item, stale }
        })
        .collect())
}

/// `listed` as clients read it.
pub(crate) fn summary(listed: ListedItem) -> koteli_protocol::MemoryItemSummary {
    use koteli_core::memory::{MemoryKind, MemoryStatus};
    let item = listed.item;
    koteli_protocol::MemoryItemSummary {
        id: item.id,
        kind: match item.kind {
            MemoryKind::Failure => "failure",
            MemoryKind::Decision => "decision",
            MemoryKind::Unknown => "unknown",
        }
        .into(),
        status: match item.status {
            MemoryStatus::Verified => "verified",
            MemoryStatus::Unverified => "unverified",
            MemoryStatus::Superseded => "superseded",
        }
        .into(),
        stale: listed.stale,
        statement: item.statement,
        provenance: item.provenance,
        files: item.files.into_iter().map(|file| file.path).collect(),
        task_id: item.task.to_string(),
        recorded_at: item.recorded_at.to_rfc3339(),
        entities: item.entities,
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;

    use koteli_core::memory::{MemoryKind, MemoryStatus};
    use koteli_core::validation::ValidationResult;
    use koteli_infrastructure::memory_store::FileMemoryStore;
    use koteli_infrastructure::repository::InMemoryRepository;
    use koteli_shared::task::{ContextKind, ContextRef, Scope, Task, TaskState};

    use super::*;

    /// Keeps saved records; fails every save when told to.
    #[derive(Default)]
    struct Records {
        saved: Mutex<Vec<TaskId>>,
        refuse: bool,
    }

    #[async_trait]
    impl TaskRecordStore for Records {
        async fn save(&self, record: &TaskRecord) -> Result<(), TaskRecordStoreError> {
            if self.refuse {
                return Err(TaskRecordStoreError::Io {
                    operation: "saving".into(),
                    reason: "disk full".into(),
                });
            }
            self.saved.lock().unwrap().push(record.task.id);
            Ok(())
        }
        async fn list(&self) -> Result<StoredTaskRecords, TaskRecordStoreError> {
            Ok(StoredTaskRecords::default())
        }
        async fn remove(&self, _: TaskId) -> Result<(), TaskRecordStoreError> {
            Ok(())
        }
    }

    fn task(state: TaskState) -> Task {
        Task {
            id: TaskId::new(),
            description: "add sub".into(),
            kind: "implement".into(),
            state,
            priority: 0,
            dependencies: Vec::new(),
            owner: None,
            context_refs: vec![ContextRef {
                kind: ContextKind::File,
                id: "src/lib.rs".into(),
                scope: Scope::ReadWrite,
            }],
            budget: Default::default(),
            created_at: chrono::Utc::now(),
            deadline: None,
            agent_profile: None,
            model: None,
            model_profile: None,
            tool_permissions: Default::default(),
            retry_feedback: Vec::new(),
            brief: Default::default(),
            session: None,
            parent: None,
            resumes: None,
        }
    }

    struct Fixture {
        _home: tempfile::TempDir,
        memory: Arc<FileMemoryStore>,
        repository: Arc<InMemoryRepository>,
    }

    async fn fixture() -> Fixture {
        let home = tempfile::tempdir().unwrap();
        let memory = Arc::new(FileMemoryStore::new(home.path().join("memory.jsonl")));
        let repository = Arc::new(InMemoryRepository::new());
        repository
            .write_file(Path::new("src/lib.rs"), b"v1")
            .await
            .unwrap();
        Fixture {
            _home: home,
            memory,
            repository,
        }
    }

    #[tokio::test]
    async fn a_finished_record_is_remembered_and_a_running_one_is_not() {
        let fixture = fixture().await;
        let records = Arc::new(Records::default());
        let store = MemoryKeepingStore::new(
            records.clone(),
            fixture.memory.clone(),
            fixture.repository.clone(),
        );
        let mut failed = TaskRecord::new(task(TaskState::Failed));
        failed.checks = vec![ValidationResult::failed("Tests", true, "sub(5, 3) was 8")];

        store
            .save(&TaskRecord::new(task(TaskState::Running)))
            .await
            .unwrap();
        store.save(&failed).await.unwrap();

        assert_eq!(
            records.saved.lock().unwrap().len(),
            2,
            "every record is saved"
        );
        let listed = list_memory(fixture.memory.as_ref(), fixture.repository.as_ref(), None)
            .await
            .unwrap();
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0].item.kind, MemoryKind::Failure);
        assert_eq!(listed[0].item.statement, "Tests failed: sub(5, 3) was 8");
        assert_eq!(listed[0].item.files[0].hash, Some(content_hash(b"v1")));
        assert!(!listed[0].stale);
    }

    #[tokio::test]
    async fn at_the_limit_a_stale_item_goes_before_the_oldest() {
        use koteli_core::memory::{MEMORY_MAX_ITEMS, MEMORY_VERSION, MemoryFile};

        let fixture = fixture().await;
        fixture
            .repository
            .write_file(Path::new("src/old.rs"), b"moved on")
            .await
            .unwrap();
        let fresh = Some(content_hash(b"v1"));
        let filler: Vec<MemoryItem> = (0..MEMORY_MAX_ITEMS)
            .map(|index| {
                let (path, hash) = if index == 7 {
                    ("src/old.rs", Some("before".to_owned()))
                } else {
                    ("src/lib.rs", fresh.clone())
                };
                MemoryItem {
                    memory_version: MEMORY_VERSION,
                    id: format!("filler-{index}"),
                    kind: MemoryKind::Unknown,
                    status: MemoryStatus::Unverified,
                    statement: "filler".into(),
                    provenance: "system".into(),
                    files: vec![MemoryFile {
                        path: path.into(),
                        hash,
                    }],
                    task: TaskId::new(),
                    recorded_at: chrono::Utc::now() - chrono::Duration::minutes(1),
                    entities: Vec::new(),
                }
            })
            .collect();
        fixture
            .memory
            .record(filler, &HashMap::new())
            .await
            .unwrap();
        let store = MemoryKeepingStore::new(
            Arc::new(Records::default()),
            fixture.memory.clone(),
            fixture.repository.clone(),
        );
        let mut failed = TaskRecord::new(task(TaskState::Failed));
        failed.checks = vec![ValidationResult::failed("Tests", true, "boom")];

        store.save(&failed).await.unwrap();

        let ids: Vec<String> = fixture
            .memory
            .list()
            .await
            .unwrap()
            .into_iter()
            .map(|item| item.id)
            .collect();
        assert_eq!(ids.len(), MEMORY_MAX_ITEMS);
        assert!(!ids.contains(&"filler-7".to_owned()), "the stale item went");
        assert!(ids.contains(&"filler-0".to_owned()), "the oldest stayed");
    }

    #[tokio::test]
    async fn items_name_the_definitions_they_are_about() {
        use koteli_core::snapshot_pins::{CommittedFile, WorldObserver};
        use koteli_infrastructure::world_store::FileWorldStore;

        let fixture = fixture().await;
        let source = "pub fn add() {\n    1\n}\n\n#[cfg(test)]\nmod tests {\n    #[test]\n    fn t() {}\n}\n";
        fixture
            .repository
            .write_file(Path::new("src/lib.rs"), source.as_bytes())
            .await
            .unwrap();
        let store = Arc::new(FileWorldStore::new(fixture._home.path().join("world")));
        let world =
            crate::world::WorldService::new(store.clone(), store, fixture.repository.clone());
        world
            .committed(
                koteli_shared::id::CommitId::new(),
                vec![CommittedFile {
                    path: "src/lib.rs".into(),
                    hash: Some(content_hash(source.as_bytes())),
                }],
                None,
                Vec::new(),
            )
            .await;
        let keeping = MemoryKeepingStore::new(
            Arc::new(Records::default()),
            fixture.memory.clone(),
            fixture.repository.clone(),
        )
        .with_world(world.clone());

        let mut failed = TaskRecord::new(task(TaskState::Failed));
        failed.checks = vec![ValidationResult::failed(
            "Tests",
            true,
            "error: --> src/lib.rs:2:5 mismatched\nthread 't' panicked at src/lib.rs:8:5:",
        )];
        keeping.save(&failed).await.unwrap();
        let mut merged = TaskRecord::new(task(TaskState::Merged)).with_committed(vec![
            koteli_core::snapshot_pins::CommittedFile {
                path: "src/lib.rs".into(),
                hash: Some(content_hash(source.as_bytes())),
            },
        ]);
        merged.checks = vec![ValidationResult::passed("Tests", true)];
        world.record_outcome(&merged).await.unwrap();
        keeping.save(&merged).await.unwrap();

        let items = fixture.memory.list().await.unwrap();
        let by_kind = |kind: MemoryKind| {
            items
                .iter()
                .find(|item| item.kind == kind)
                .map(|item| item.entities.clone())
                .unwrap()
        };
        assert_eq!(
            by_kind(MemoryKind::Failure),
            ["rust:src/lib.rs::add#function"],
            "the test's own line names no definition"
        );
        assert_eq!(
            by_kind(MemoryKind::Decision),
            ["rust:src/lib.rs::add#function"]
        );
    }

    #[tokio::test]
    async fn a_record_that_failed_to_save_teaches_nothing() {
        let fixture = fixture().await;
        let store = MemoryKeepingStore::new(
            Arc::new(Records {
                refuse: true,
                ..Records::default()
            }),
            fixture.memory.clone(),
            fixture.repository.clone(),
        );
        let mut failed = TaskRecord::new(task(TaskState::Failed));
        failed.checks = vec![ValidationResult::failed("Tests", true, "boom")];

        assert!(store.save(&failed).await.is_err());
        assert!(fixture.memory.list().await.unwrap().is_empty());
    }

    #[tokio::test]
    async fn listing_marks_an_item_stale_once_its_file_changed_and_filters_by_file() {
        let fixture = fixture().await;
        let store = MemoryKeepingStore::new(
            Arc::new(Records::default()),
            fixture.memory.clone(),
            fixture.repository.clone(),
        );
        let mut merged = TaskRecord::new(task(TaskState::Merged));
        merged.checks = vec![ValidationResult::passed("Tests", true)];
        store.save(&merged).await.unwrap();
        fixture
            .repository
            .write_file(Path::new("src/lib.rs"), b"v2")
            .await
            .unwrap();

        let listed = list_memory(
            fixture.memory.as_ref(),
            fixture.repository.as_ref(),
            Some("src/lib.rs"),
        )
        .await
        .unwrap();
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0].item.status, MemoryStatus::Verified);
        assert!(listed[0].stale, "src/lib.rs moved on since");
        let other = list_memory(
            fixture.memory.as_ref(),
            fixture.repository.as_ref(),
            Some("src/other.rs"),
        )
        .await
        .unwrap();
        assert!(other.is_empty());
    }
}
