//! The Semantic World's versions and entities in the daemon (I-055 S2):
//! told of every commit, it derives the committed files' entities and
//! advances the world version.

use std::collections::HashMap;
use std::path::Path;
use std::sync::Arc;

use async_trait::async_trait;
use chrono::Utc;
use koteli_core::execution::{
    StoredTaskRecords, TaskRecord, TaskRecordStore, TaskRecordStoreError,
};
use koteli_core::repository::{Repository, content_hash};
use koteli_core::snapshot_pins::{CommittedFile, WorldObserver};
use koteli_core::turn_checks::KeptCheck;
use koteli_core::world::{
    CausalEdge, CausalKind, EntityKind, EntityTable, Evidence, EvidenceStore, FoundEntity,
    WORLD_FORMAT_VERSION, WorldError, WorldStore, WorldVersion, advance, evidence_from,
    version_of_commit,
};
use koteli_protocol::{
    WorldCausalSummary, WorldEntityResult, WorldEntitySummary, WorldEvidenceSummary,
    WorldStatusResult, WorldVersionSummary,
};
use koteli_semantic::{SymbolKind, extract_rust};
use koteli_shared::id::CommitId;
use koteli_shared::id::TaskId;
use tokio::sync::Mutex;
use tracing::{info, warn};

use crate::code_graph::PARSE_BUDGET;

/// How many versions `world.status` shows.
const STATUS_VERSIONS: usize = 10;

/// How many pieces of evidence `world.entity` shows.
const ENTITY_EVIDENCE: usize = 20;

/// The `commit` of a world version that observed an edit made outside
/// koteli (I-061 S2).
pub const OUTSIDE_COMMIT: &str = "outside";

/// The world of one project: its store and the repository its files are read
/// from.
#[derive(Clone)]
pub struct WorldService {
    store: Arc<dyn WorldStore>,
    evidence: Arc<dyn EvidenceStore>,
    repository: Arc<dyn Repository>,
    /// One version at a time.
    ///
    /// WHY its own lock, not the commit lock: deriving entities reads and
    /// parses files, which must not hold up the next commit.
    advancing: Arc<Mutex<()>>,
    /// The newest version, read without the store (I-056 S3).
    current: Arc<std::sync::atomic::AtomicU64>,
    /// The definitions each file the world did not track held just before
    /// a commit wrote it, taken by that commit's advance (I-082 F18).
    baselines: Arc<std::sync::Mutex<std::collections::HashMap<String, Vec<FoundEntity>>>>,
}

impl WorldService {
    pub fn new(
        store: Arc<dyn WorldStore>,
        evidence: Arc<dyn EvidenceStore>,
        repository: Arc<dyn Repository>,
    ) -> Self {
        Self {
            store,
            evidence,
            repository,
            advancing: Arc::new(Mutex::new(())),
            current: Arc::new(std::sync::atomic::AtomicU64::new(0)),
            baselines: Arc::default(),
        }
    }

    /// Read the newest version from the store, once at start.
    pub async fn load_version(&self) -> Result<u64, WorldError> {
        let version = self
            .store
            .last()
            .await?
            .map_or(0, |last| last.world_version);
        self.current
            .store(version, std::sync::atomic::Ordering::SeqCst);
        Ok(version)
    }

    /// Advance the world by one version for `commit`, which wrote `files`.
    #[cfg(test)]
    async fn advance(
        &self,
        commit: CommitId,
        files: Vec<CommittedFile>,
        session: Option<String>,
    ) -> Result<u64, WorldError> {
        self.advance_checked(commit, files, session, Vec::new())
            .await
    }

    /// [`Self::advance`], keeping `checks`, the chat turn's runs of the
    /// project's validation commands on what it wrote, as check items about
    /// the new version (I-081 S3).
    async fn advance_checked(
        &self,
        commit: CommitId,
        files: Vec<CommittedFile>,
        session: Option<String>,
        checks: Vec<KeptCheck>,
    ) -> Result<u64, WorldError> {
        let _advancing = self.advancing.lock().await;
        let next = self
            .store
            .last()
            .await?
            .map_or(1, |last| last.world_version + 1);
        let mut table = self.store.entities().await?;
        self.seed_baselines(&mut table, &files);
        let before = table.clone();
        let mut blocks = std::collections::BTreeMap::new();
        let mut changed = Vec::new();
        let mut paths = Vec::new();
        for file in files {
            let found = match file.hash {
                // WHY: a deleted file has no entities, so all of its vanish.
                None => Vec::new(),
                Some(_) => match self.repository.read_file(Path::new(&file.path)).await {
                    Ok(content) => {
                        let (found, text) = entities_and_blocks(&file.path, &content);
                        blocks.extend(text);
                        found
                    }
                    Err(error) => {
                        warn!(path = %file.path, %error, "a committed file could not be read for the world");
                        continue;
                    }
                },
            };
            changed.extend(advance(&mut table, &file.path, found, next));
            paths.push(file.path);
        }
        changed.sort();
        changed.dedup();
        let version = WorldVersion {
            format: WORLD_FORMAT_VERSION,
            world_version: next,
            at: Utc::now(),
            commit: commit.to_string(),
            session,
            files: paths,
            entities: changed,
        };
        info!(
            world_version = next,
            entities = version.entities.len(),
            "the world advanced"
        );
        let kept = version.clone();
        self.store.record(version, &table).await?;
        self.current
            .store(next, std::sync::atomic::Ordering::SeqCst);
        self.record_renames(next, &before, &table, &blocks).await;
        self.record_change(&kept, &checks).await;
        Ok(next)
    }

    /// Record the commit item of version `version` when no task made it: a
    /// chat turn's or an observed outside edit's (I-081 decision 1), and a
    /// check item per run in `checks` (decision 2). A task's own items are
    /// derived from its record when it ends.
    ///
    /// WHY logged, not failed: the version is recorded; a missing item only
    /// leaves the change reading `UNKNOWN`.
    async fn record_change(&self, version: &WorldVersion, checks: &[KeptCheck]) {
        if version.session.is_none() && version.commit != OUTSIDE_COMMIT {
            return;
        }
        let item = koteli_core::world::change_evidence(version);
        let checked = koteli_core::world::chat_check_evidence(version, checks);
        info!(world_version = version.world_version, source = ?item.source, checks = checked.len(), "a change no task made is kept as evidence");
        let items = std::iter::once(item).chain(checked).collect();
        if let Err(error) = self.evidence.record_evidence(items, Vec::new()).await {
            warn!(world_version = version.world_version, %error, "a change's evidence was not recorded");
        }
    }

    /// Put into `table`, at version 0 (before koteli), the definitions each
    /// of `files` the world does not track held before its commit, so the
    /// commit takes only the definitions it changed.
    ///
    /// WHY version 0 and no maker: the content was there before koteli saw
    /// it; crediting it to the first commit that touched its file named a
    /// task or chat turn as the author of code it never wrote (F18).
    fn seed_baselines(&self, table: &mut EntityTable, files: &[CommittedFile]) {
        let mut baselines = match self.baselines.lock() {
            Ok(baselines) => baselines,
            Err(poisoned) => poisoned.into_inner(),
        };
        for file in files {
            let Some(found) = baselines.remove(&file.path) else {
                continue;
            };
            if table
                .entities
                .values()
                .any(|entity| entity.path == file.path)
            {
                continue;
            }
            for entity in found {
                table.entities.insert(
                    entity.id,
                    koteli_core::world::EntityRecord {
                        kind: entity.kind,
                        path: file.path.clone(),
                        span: entity.span,
                        hash: entity.hash,
                        version: 0,
                    },
                );
            }
        }
    }

    /// Record each rename or move version `version` made, from `before` to
    /// `after` (I-080 decision 2).
    ///
    /// WHY logged, not failed: the version is recorded; a rename not kept
    /// only loses a continuation.
    async fn record_renames(
        &self,
        version: u64,
        before: &EntityTable,
        after: &EntityTable,
        blocks: &std::collections::BTreeMap<String, String>,
    ) {
        let renamed = koteli_core::world::renames(before, after, blocks);
        if renamed.is_empty() {
            return;
        }
        info!(world_version = version, renames = ?renamed, "the world followed renamed or moved definitions");
        let at = Utc::now();
        let edges = renamed
            .into_iter()
            .map(|(old, new)| {
                CausalEdge::new(
                    format!("entity:{old}"),
                    CausalKind::RenamedTo,
                    format!("entity:{new}"),
                    at,
                )
            })
            .collect();
        if let Err(error) = self.evidence.record_evidence(Vec::new(), edges).await {
            warn!(world_version = version, %error, "renamed_to edges not recorded");
        }
    }

    /// Observe `paths` (`/`-separated) as they are now (I-061 S2): when any
    /// tracked one's entities differ from the recorded ones (a block changed,
    /// appeared, or vanished, the file gone), the world advances by one
    /// version with commit [`OUTSIDE_COMMIT`] and those files and entities.
    /// Untracked paths are left alone. The version, or `None` when nothing
    /// changed.
    ///
    /// WHY: an edit outside koteli (an editor, a `git pull`) passes no
    /// commit of koteli's, so without this evidence about the old code
    /// never reads `STALE`.
    pub async fn observe(&self, paths: &[String]) -> Result<Option<u64>, WorldError> {
        let _advancing = self.advancing.lock().await;
        let mut table = self.store.entities().await?;
        let before = table.clone();
        let mut blocks = std::collections::BTreeMap::new();
        let next = self
            .store
            .last()
            .await?
            .map_or(1, |last| last.world_version + 1);
        let mut changed = Vec::new();
        let mut files = Vec::new();
        for path in paths {
            if !table.entities.values().any(|entity| &entity.path == path) {
                continue;
            }
            let found = match self.repository.read_file(Path::new(path)).await {
                Ok(content) => {
                    let (found, text) = entities_and_blocks(path, &content);
                    blocks.extend(text);
                    found
                }
                Err(koteli_shared::error::RepoError::FileNotFound(_)) => Vec::new(),
                Err(error) => {
                    warn!(path = %path, %error, "a tracked file could not be read to observe it");
                    continue;
                }
            };
            let moved = advance(&mut table, path, found, next);
            if !moved.is_empty() {
                changed.extend(moved);
                files.push(path.clone());
            }
        }
        if changed.is_empty() {
            return Ok(None);
        }
        changed.sort();
        changed.dedup();
        let version = WorldVersion {
            format: WORLD_FORMAT_VERSION,
            world_version: next,
            at: Utc::now(),
            commit: OUTSIDE_COMMIT.into(),
            session: None,
            files,
            entities: changed,
        };
        info!(world_version = next, files = ?version.files, entities = version.entities.len(), "the world observed an edit made outside koteli");
        let kept = version.clone();
        self.store.record(version, &table).await?;
        self.current
            .store(next, std::sync::atomic::Ordering::SeqCst);
        self.record_renames(next, &before, &table, &blocks).await;
        self.record_change(&kept, &[]).await;
        Ok(Some(next))
    }

    /// [`Self::observe`] every file the world tracks, as at daemon start.
    pub async fn observe_all(&self) -> Result<Option<u64>, WorldError> {
        let mut paths: Vec<String> = self
            .store
            .entities()
            .await?
            .entities
            .into_values()
            .map(|entity| entity.path)
            .collect();
        paths.sort();
        paths.dedup();
        self.observe(&paths).await
    }

    /// The definitions each task's commit changed (I-069 S2), by task id:
    /// the entities of the version its `caused_by` edge names, each with
    /// that version and its current one when its block moved on since.
    pub async fn changes_by_task(
        &self,
    ) -> Result<HashMap<String, Vec<crate::ledger::Change>>, WorldError> {
        let versions = self.store.latest(usize::MAX).await?;
        let table = self.store.entities().await?;
        let mut changes: HashMap<String, Vec<crate::ledger::Change>> = HashMap::new();
        for edge in self.evidence.edges().await? {
            let (Some(version), Some(task)) = (
                edge.from
                    .strip_prefix("world:")
                    .and_then(|version| version.parse::<u64>().ok()),
                edge.to.strip_prefix("task:"),
            ) else {
                continue;
            };
            if edge.kind != CausalKind::CausedBy {
                continue;
            }
            let Some(made) = versions
                .iter()
                .find(|candidate| candidate.world_version == version)
            else {
                continue;
            };
            let entry = changes.entry(task.to_owned()).or_default();
            for entity in made
                .entities
                .iter()
                .filter(|entity| entity.starts_with("rust:"))
            {
                let now = table
                    .entities
                    .get(entity)
                    .map(|record| record.version)
                    .filter(|current| *current > version);
                entry.push(crate::ledger::Change {
                    entity: entity.clone(),
                    version,
                    now,
                });
            }
        }
        Ok(changes)
    }

    /// Who made each world version ([`changed_by`]).
    pub async fn changed_by(&self) -> Result<HashMap<u64, String>, WorldError> {
        Ok(changed_by(
            &self.store.latest(usize::MAX).await?,
            &self.evidence.edges().await?,
        ))
    }

    /// Every tracked entity and every evidence item, for the Semantic World
    /// section of a worker's context (I-060 S3).
    pub async fn entities_and_evidence(
        &self,
    ) -> Result<
        (
            koteli_core::world::EntityTable,
            Vec<koteli_core::world::Evidence>,
        ),
        WorldError,
    > {
        Ok((
            self.store.entities().await?,
            self.evidence.evidence().await?,
        ))
    }

    /// The world's version, how many entities it tracks, and its newest
    /// steps.
    pub async fn status(&self) -> Result<WorldStatusResult, WorldError> {
        let latest = self.store.latest(STATUS_VERSIONS).await?;
        Ok(WorldStatusResult {
            world_version: latest.first().map_or(0, |version| version.world_version),
            entities_tracked: self.store.entities().await?.entities.len(),
            latest: latest
                .into_iter()
                .map(|version| WorldVersionSummary {
                    world_version: version.world_version,
                    at: version.at.to_rfc3339(),
                    commit: version.commit,
                    session: version.session,
                    files: version.files,
                    entities: version.entities,
                })
                .collect(),
        })
    }

    /// The entities of `target`'s file now (an entity id narrows them to
    /// that one), each with its world version and whether it changed since.
    pub async fn entity(&self, target: &str) -> Result<WorldEntityResult, WorldError> {
        let (path, only) = parse_target(target);
        let content = self
            .repository
            .read_file(Path::new(&path))
            .await
            .map_err(|error| WorldError::Read(format!("{path}: {error}")))?;
        let table = self.store.entities().await?;
        let by = self.changed_by().await?;
        let all_edges = self.evidence.edges().await?;
        // WHY the newest: a definition renamed back and forth continues the
        // last id it had.
        let renamed_from = |id: &str| {
            let to = format!("entity:{id}");
            all_edges
                .iter()
                .rev()
                .find(|edge| edge.kind == CausalKind::RenamedTo && edge.to == to)
                .and_then(|edge| edge.from.strip_prefix("entity:"))
                .map(str::to_owned)
        };
        let entities: Vec<WorldEntitySummary> = view(&table, &path, entities_of(&path, &content))
            .into_iter()
            .filter(|entity| only.as_ref().is_none_or(|id| &entity.id == id))
            .map(|mut entity| {
                entity.changed_by = by.get(&entity.version).cloned();
                entity.renamed_from = renamed_from(&entity.id);
                entity
            })
            .collect();
        let ids: Vec<&str> = entities.iter().map(|entity| entity.id.as_str()).collect();
        let mut evidence: Vec<Evidence> = self
            .evidence
            .evidence()
            .await?
            .into_iter()
            .filter(|item| item.about.iter().any(|about| ids.contains(&about.as_str())))
            .collect();
        evidence.reverse();
        evidence.truncate(ENTITY_EVIDENCE);
        // WHY these nodes: the edges that explain this file are those of
        // its evidence and of the versions that changed its entities.
        let mut nodes: Vec<String> = evidence
            .iter()
            .map(|item| format!("evidence:{}", item.id))
            .collect();
        for version in self.store.latest(usize::MAX).await? {
            if version.entities.iter().any(|id| ids.contains(&id.as_str())) {
                nodes.push(format!("world:{}", version.world_version));
            }
        }
        let causal = all_edges
            .into_iter()
            .filter(|edge| nodes.contains(&edge.from) || nodes.contains(&edge.to))
            .map(|edge| WorldCausalSummary {
                from: edge.from,
                kind: causal_name(edge.kind).into(),
                to: edge.to,
            })
            .collect();
        Ok(WorldEntityResult {
            entities,
            evidence: evidence.into_iter().map(evidence_summary).collect(),
            causal,
            path,
        })
    }

    /// The causes the world keeps behind `target` (an entity id,
    /// `<path>::<name>`, a path, or a task id), `depth` steps back, with
    /// `tasks` naming each task (I-079).
    ///
    /// # Errors
    ///
    /// `target` names nothing the world tracks or ever tracked, or a store
    /// cannot be read.
    pub async fn why(
        &self,
        target: &str,
        depth: Option<usize>,
        tasks: &HashMap<TaskId, koteli_core::causal_query::TaskFacts>,
    ) -> Result<koteli_protocol::WorldWhyResult, WorldError> {
        use koteli_core::causal_query::{DEFAULT_DEPTH, WhyInputs, WhyTarget, why};
        let mut versions = self.store.latest(usize::MAX).await?;
        versions.reverse();
        let target = target.trim().replace('\\', "/");
        let resolved = match target.parse::<TaskId>() {
            Ok(task) => WhyTarget::Task(task),
            Err(_) => self.why_target(&target, &versions).await?,
        };
        let edges = self.evidence.edges().await?;
        let evidence = self.evidence.evidence().await?;
        let graph = why(
            &resolved,
            depth.unwrap_or(DEFAULT_DEPTH),
            &WhyInputs {
                versions: &versions,
                edges: &edges,
                evidence: &evidence,
                tasks,
            },
        );
        Ok(koteli_protocol::WorldWhyResult {
            target: match &resolved {
                WhyTarget::Entities { label, .. } => label.clone(),
                WhyTarget::Task(task) => task.to_string(),
            },
            nodes: graph
                .nodes
                .into_iter()
                .map(|node| koteli_protocol::WorldWhyNode {
                    id: node.id,
                    kind: node.kind.into(),
                    label: node.label,
                    depth: node.depth,
                    via: node.via.map(Into::into),
                })
                .collect(),
            edges: graph
                .edges
                .into_iter()
                .map(|(from, kind, to)| WorldCausalSummary {
                    from,
                    kind: kind.into(),
                    to,
                })
                .collect(),
            cut: graph.cut,
        })
    }

    /// The entities `target` names: one definition or file entity, or
    /// every entity a path holds now or held in `versions`.
    async fn why_target(
        &self,
        target: &str,
        versions: &[WorldVersion],
    ) -> Result<koteli_core::causal_query::WhyTarget, WorldError> {
        use koteli_core::causal_query::WhyTarget;
        let table = self.store.entities().await?;
        let names_one =
            target.contains("::") || target.starts_with("rust:") || target.starts_with("file:");
        if names_one {
            let id = koteli_core::assumption::resolve(&table, target).or_else(|refused| {
                // WHY history too: a definition that vanished still has its
                // causes.
                let id = if target.starts_with("rust:") || target.starts_with("file:") {
                    target.to_owned()
                } else {
                    return Err(refused);
                };
                versions
                    .iter()
                    .any(|version| version.entities.contains(&id))
                    .then_some(id)
                    .ok_or(refused)
            });
            let id = id.map_err(WorldError::Unknown)?;
            return Ok(WhyTarget::Entities {
                label: koteli_core::assumption::display_entity(&id).to_owned(),
                ids: vec![id],
            });
        }
        let path = target
            .trim_start_matches("./")
            .trim_end_matches('/')
            .to_owned();
        let in_path =
            |id: &str| id == format!("file:{path}") || id.starts_with(&format!("rust:{path}::"));
        let mut ids: Vec<String> = table
            .entities
            .keys()
            .filter(|id| in_path(id))
            .cloned()
            .collect();
        for version in versions {
            for id in &version.entities {
                if in_path(id) && !ids.contains(id) {
                    ids.push(id.clone());
                }
            }
        }
        if ids.is_empty() {
            return Err(WorldError::Unknown(format!(
                "{target} names nothing the Semantic World tracks or tracked (a definition as \
                 <path>::<name>, a file, or a task id)"
            )));
        }
        ids.sort();
        Ok(WhyTarget::Entities { label: path, ids })
    }

    /// Record what a finished task's `record` gives the world: its evidence
    /// and the edges between it, its attempts, and its world version.
    pub(crate) async fn record_outcome(&self, record: &TaskRecord) -> Result<(), WorldError> {
        let table = self.store.entities().await?;
        let mut about = Vec::new();
        for path in record.task.writable_paths() {
            let path = path.to_string_lossy().replace('\\', "/");
            about.push(format!("file:{path}"));
            about.extend(
                table
                    .entities
                    .iter()
                    .filter(|(_, entity)| {
                        entity.path == path && entity.kind == EntityKind::RustSymbol
                    })
                    .map(|(id, _)| id.clone()),
            );
        }
        let mut versions = self.store.latest(usize::MAX).await?;
        versions.reverse();
        let edges = self.evidence.edges().await?;
        let claimed: Vec<u64> = edges
            .iter()
            .filter(|edge| edge.kind == CausalKind::CausedBy)
            .filter_map(|edge| edge.from.strip_prefix("world:")?.parse().ok())
            .collect();
        let committed: Vec<String> = record
            .committed
            .iter()
            .map(|file| file.path.clone())
            .collect();
        // WHY the commit id first: two tasks committing the same files close
        // together match by files either way (I-061 S4); an older record
        // without an id falls back to the files.
        let made = match &record.commit {
            Some(commit) => versions.iter().find(|version| {
                &version.commit == commit && !claimed.contains(&version.world_version)
            }),
            None => (!committed.is_empty())
                .then(|| version_of_commit(&versions, &committed, record.saved_at, &claimed))
                .flatten(),
        };
        if record.task.state == koteli_shared::task::TaskState::Merged
            && record.task.parent.is_none()
            && made.is_none()
        {
            info!(task = %record.task.id, "no world version matched the task's commit; no caused_by edge");
        }
        let current = versions.last().map_or(0, |version| version.world_version);
        let (evidence, edges) = evidence_from(record, &about, current, made);
        if evidence.is_empty() && edges.is_empty() {
            return Ok(());
        }
        self.evidence.record_evidence(evidence, edges).await
    }

    /// The files defining each tracked Rust definition, by its own name and
    /// `Owner::name` (I-056 S5: the router finds named definitions here).
    pub async fn definition_files(&self) -> std::collections::HashMap<String, Vec<String>> {
        let mut files: std::collections::HashMap<String, Vec<String>> = Default::default();
        let Ok(table) = self.store.entities().await else {
            return files;
        };
        for (id, record) in &table.entities {
            for name in entity_names(id) {
                let paths = files.entry(name.to_owned()).or_default();
                if !paths.contains(&record.path) {
                    paths.push(record.path.clone());
                }
            }
        }
        files
    }

    /// The definitions `task`'s commit changed, from its commit evidence.
    pub(crate) async fn committed_entities(&self, task: TaskId) -> Result<Vec<String>, WorldError> {
        use koteli_core::world::EvidenceKind;
        Ok(self
            .evidence
            .evidence()
            .await?
            .into_iter()
            .filter(|item| item.task == Some(task) && item.kind == EvidenceKind::Commit)
            .flat_map(|item| item.about)
            .filter(|id| id.starts_with("rust:"))
            .collect())
    }

    /// Record that memory decisions superseded items, `(decision, item)`.
    pub(crate) async fn record_supersessions(
        &self,
        pairs: &[(String, String)],
    ) -> Result<(), WorldError> {
        if pairs.is_empty() {
            return Ok(());
        }
        let at = Utc::now();
        let edges = pairs
            .iter()
            .map(|(decision, item)| {
                CausalEdge::new(
                    format!("memory:{decision}"),
                    CausalKind::Supersedes,
                    format!("memory:{item}"),
                    at,
                )
            })
            .collect();
        self.evidence.record_evidence(Vec::new(), edges).await
    }
}

/// A task record store that also records each finished task's evidence and
/// causal edges into the world.
///
/// WHY at the record store, as the project memory: every path that ends a
/// task saves its record there with its checks, timing, and commit.
pub struct EvidenceKeepingStore {
    inner: Arc<dyn TaskRecordStore>,
    world: WorldService,
}

impl EvidenceKeepingStore {
    pub fn new(inner: Arc<dyn TaskRecordStore>, world: WorldService) -> Self {
        Self { inner, world }
    }
}

#[async_trait]
impl TaskRecordStore for EvidenceKeepingStore {
    async fn save(&self, record: &TaskRecord) -> Result<(), TaskRecordStoreError> {
        self.inner.save(record).await?;
        if record.task.state.is_terminal()
            && let Err(error) = self.world.record_outcome(record).await
        {
            // WHY logged: the record is saved; evidence must not fail it.
            warn!(task = %record.task.id, %error, "the world did not record a finished task's evidence");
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

fn causal_name(kind: CausalKind) -> &'static str {
    match kind {
        CausalKind::CausedBy => "caused_by",
        CausalKind::VerifiedBy => "verified_by",
        CausalKind::TriggeredBy => "triggered_by",
        CausalKind::Supersedes => "supersedes",
        CausalKind::InvalidatedBy => "invalidated_by",
        CausalKind::InterruptedBy => "interrupted_by",
        CausalKind::RenamedTo => "renamed_to",
    }
}

fn evidence_summary(item: Evidence) -> WorldEvidenceSummary {
    use koteli_core::world::{EvidenceKind, EvidenceOutcome};
    WorldEvidenceSummary {
        id: item.id,
        kind: match item.kind {
            EvidenceKind::Check => "check",
            EvidenceKind::Review => "review",
            EvidenceKind::Commit => "commit",
        }
        .into(),
        outcome: match item.outcome {
            EvidenceOutcome::Passed => "passed",
            EvidenceOutcome::Failed => "failed",
            EvidenceOutcome::Skipped => "skipped",
        }
        .into(),
        statement: item.statement,
        provenance: item.provenance,
        // WHY empty, not absent: the field is required on the wire; a
        // change no task made names its `source` instead (I-081 S2).
        task_id: item.task.map(|task| task.to_string()).unwrap_or_default(),
        source: item.source,
        attempt: item.attempt,
        world_version: item.world_version,
        about: item.about,
        at: item.at.to_rfc3339(),
    }
}

/// Who made each world version (I-061 S3): `chat <session>` for a chat
/// turn's, `outside koteli` for an observed edit, else the task its
/// `caused_by` edge names; versions with none of these are left out.
pub fn changed_by(
    versions: &[WorldVersion],
    edges: &[koteli_core::world::CausalEdge],
) -> HashMap<u64, String> {
    let mut by: HashMap<u64, String> = HashMap::new();
    for edge in edges {
        if edge.kind == koteli_core::world::CausalKind::CausedBy
            && let (Some(version), Some(task)) = (
                edge.from
                    .strip_prefix("world:")
                    .and_then(|version| version.parse::<u64>().ok()),
                edge.to.strip_prefix("task:"),
            )
        {
            by.insert(version, task.to_owned());
        }
    }
    for version in versions {
        if let Some(session) = &version.session {
            by.insert(version.world_version, format!("chat {session}"));
        } else if version.commit == OUTSIDE_COMMIT {
            by.insert(version.world_version, "outside koteli".into());
        }
    }
    by
}

/// The file `target` names and, for an entity id, that id.
fn parse_target(target: &str) -> (String, Option<String>) {
    let target = target.replace('\\', "/");
    if let Some(path) = target.strip_prefix("file:") {
        return (path.to_owned(), Some(target.clone()));
    }
    if let Some(rest) = target.strip_prefix("rust:") {
        let path = rest.split("::").next().unwrap_or(rest).to_owned();
        return (path, Some(target.clone()));
    }
    (target, None)
}

/// `found` with what `table` knows of each.
fn view(table: &EntityTable, path: &str, found: Vec<FoundEntity>) -> Vec<WorldEntitySummary> {
    let tracked = table.entities.contains_key(&format!("file:{path}"));
    found
        .into_iter()
        .map(|entity| {
            let stored = table.entities.get(&entity.id);
            WorldEntitySummary {
                changed_by: None,
                renamed_from: None,
                kind: match entity.kind {
                    EntityKind::File => "file",
                    EntityKind::RustSymbol => "rust_symbol",
                }
                .into(),
                span: entity.span.map(|(first, last)| [first, last]),
                version: stored.map_or(0, |record| record.version),
                // WHY a new entity in a tracked file counts: the world saw
                // the file, so an id it does not know came after.
                changed: stored.map_or(tracked, |record| record.hash != entity.hash),
                id: entity.id,
            }
        })
        .collect()
}

/// The entities of `path` holding `content`: the file, and for Rust every
/// non-test definition with its block.
pub(crate) fn entities_of(path: &str, content: &[u8]) -> Vec<FoundEntity> {
    entities_and_blocks(path, content).0
}

/// [`entities_of`], with each Rust definition's block text by id (I-080:
/// a rename is told by comparing a new block with the name put back).
pub(crate) fn entities_and_blocks(
    path: &str,
    content: &[u8],
) -> (Vec<FoundEntity>, std::collections::BTreeMap<String, String>) {
    let mut blocks = std::collections::BTreeMap::new();
    let mut found = vec![FoundEntity {
        id: format!("file:{path}"),
        kind: EntityKind::File,
        span: None,
        hash: content_hash(content),
    }];
    if !path.ends_with(".rs") {
        return (found, blocks);
    }
    let Ok(source) = std::str::from_utf8(content) else {
        return (found, blocks);
    };
    let Ok(symbols) = extract_rust(source, PARSE_BUDGET) else {
        return (found, blocks);
    };
    let lines: Vec<&str> = source.lines().collect();
    for symbol in symbols.definitions.iter().filter(|symbol| !symbol.is_test) {
        let mut scope = symbol.module_path.clone();
        scope.push(symbol.qualified_name());
        let base = format!(
            "rust:{path}::{}#{}",
            scope.join("::"),
            kind_name(symbol.kind)
        );
        // WHY numbered: two `impl` blocks may each define `Owner::fmt`; the
        // second keeps its own id by its order in the file.
        let mut id = base.clone();
        let mut copy = 1;
        while found.iter().any(|entity| entity.id == id) {
            copy += 1;
            id = format!("{base}~{copy}");
        }
        let first = symbol.line.max(1);
        let last = symbol.end_line.max(first).min(lines.len().max(first));
        let block = lines
            .get(first - 1..last.min(lines.len()))
            .map(|block| block.join("\n"))
            .unwrap_or_default();
        found.push(FoundEntity {
            id: id.clone(),
            kind: EntityKind::RustSymbol,
            span: Some((first, last)),
            hash: content_hash(block.as_bytes()),
        });
        blocks.insert(id, block);
    }
    (found, blocks)
}

/// The names a `rust:` entity id answers to: its own name and, for an owned
/// item, `Owner::name`.
pub(crate) fn entity_names(id: &str) -> Vec<&str> {
    let Some(body) = id
        .strip_prefix("rust:")
        .and_then(|body| body.split('#').next())
    else {
        return Vec::new();
    };
    let parts: Vec<&str> = body.split("::").collect();
    let mut names = Vec::new();
    if let Some(last) = parts.last() {
        names.push(*last);
    }
    if parts.len() >= 3
        && let Some(at) = body.rfind("::")
        && let Some(owner_at) = body[..at].rfind("::")
    {
        names.push(&body[owner_at + 2..]);
    }
    names
}

/// Whether `text` holds `name` as a whole identifier (`::` inside counts).
pub(crate) fn names_word(text: &str, name: &str) -> bool {
    let is_ident = |c: char| c.is_alphanumeric() || c == '_';
    text.match_indices(name).any(|(at, _)| {
        let before = text[..at].chars().next_back();
        let after = text[at + name.len()..].chars().next();
        !before.is_some_and(is_ident) && !after.is_some_and(is_ident)
    })
}

fn kind_name(kind: SymbolKind) -> &'static str {
    match kind {
        SymbolKind::Function => "function",
        SymbolKind::Method => "method",
        SymbolKind::Struct => "struct",
        SymbolKind::Enum => "enum",
        SymbolKind::Trait => "trait",
        SymbolKind::Type => "type",
        SymbolKind::Const => "const",
        SymbolKind::Static => "static",
        SymbolKind::Module => "module",
        SymbolKind::Macro => "macro",
    }
}

/// Each non-file entity of `found` by id, with its block's hash.
fn blocks(found: Vec<FoundEntity>) -> std::collections::BTreeMap<String, String> {
    found
        .into_iter()
        .filter(|entity| entity.kind != EntityKind::File)
        .map(|entity| (entity.id, entity.hash))
        .collect()
}

#[async_trait]
impl koteli_core::world::EntityConflicts for WorldService {
    async fn conflicts(&self, path: &str, base: &[u8], ours: &[u8], current: &[u8]) -> Vec<String> {
        let (base, ours, current) = (
            blocks(entities_of(path, base)),
            blocks(entities_of(path, ours)),
            blocks(entities_of(path, current)),
        );
        let ids: std::collections::BTreeSet<&String> = base
            .keys()
            .chain(ours.keys())
            .chain(current.keys())
            .collect();
        let conflicting: Vec<&String> = ids
            .into_iter()
            .filter(|id| base.get(*id) != ours.get(*id) && base.get(*id) != current.get(*id))
            .collect();
        if conflicting.is_empty() {
            return Vec::new();
        }
        // WHY the version: it says when the definition changed, so the
        // retry's reader can find that change in `koteli-cli world status`.
        let table = self.store.entities().await.unwrap_or_default();
        conflicting
            .into_iter()
            .map(|id| match table.entities.get(id) {
                Some(record) if Some(&record.hash) == current.get(id) => format!(
                    "{id} changed at world v{} since {path} was read",
                    record.version
                ),
                _ => format!("{id} changed outside koteli since {path} was read"),
            })
            .collect()
    }
}

#[async_trait]
impl koteli_core::assumption::EntityLookup for WorldService {
    async fn entities_now(&self) -> Result<(u64, koteli_core::world::EntityTable), WorldError> {
        // WHY under the advancing lock: a version and a table read while a
        // commit advances could disagree, and an assumption would be bound
        // to an entity version its world version does not hold.
        let _advancing = self.advancing.lock().await;
        let table = self.store.entities().await?;
        Ok((self.version_now(), table))
    }
}

impl WorldService {
    /// `ids` followed by every id they were renamed or moved from, at most
    /// ten links back each (I-080 S3: memory about a former id reaches its
    /// continuation).
    pub(crate) async fn with_former(&self, ids: Vec<String>) -> Vec<String> {
        let Ok(edges) = self.evidence.edges().await else {
            return ids;
        };
        let mut all = ids.clone();
        let mut frontier = ids;
        for _ in 0..koteli_core::causal_query::MAX_RENAMES {
            let next: Vec<String> = edges
                .iter()
                .filter(|edge| edge.kind == CausalKind::RenamedTo)
                .filter(|edge| {
                    edge.to
                        .strip_prefix("entity:")
                        .is_some_and(|to| frontier.iter().any(|id| id == to))
                })
                .filter_map(|edge| edge.from.strip_prefix("entity:").map(str::to_owned))
                .filter(|old| !all.contains(old))
                .collect();
            if next.is_empty() {
                break;
            }
            all.extend(next.iter().cloned());
            frontier = next;
        }
        all
    }
}

#[async_trait]
impl koteli_core::assumption::AssumptionWorld for WorldService {
    async fn renamed(&self, entity: &str) -> Option<String> {
        let edges = self.evidence.edges().await.ok()?;
        let mut current = entity.to_owned();
        let mut moved = false;
        for _ in 0..koteli_core::causal_query::MAX_RENAMES {
            let from = format!("entity:{current}");
            // WHY the newest: an id renamed away, then reused and renamed
            // again, continues as its last rename says.
            let Some(next) = edges
                .iter()
                .rev()
                .find(|edge| edge.kind == CausalKind::RenamedTo && edge.from == from)
                .and_then(|edge| edge.to.strip_prefix("entity:"))
            else {
                break;
            };
            current = next.to_owned();
            moved = true;
        }
        moved.then_some(current)
    }

    async fn made_by(&self, version: u64) -> Option<String> {
        let versions = self.store.latest(usize::MAX).await.ok()?;
        let edges = self.evidence.edges().await.ok()?;
        changed_by(&versions, &edges)
            .remove(&version)
            .map(|by| match by.split_once(' ') {
                // WHY: `changed_by` names a task by its bare id.
                None => format!("task {by}"),
                Some(_) => by,
            })
    }

    async fn record_edges(&self, edges: Vec<CausalEdge>) -> Result<(), WorldError> {
        if edges.is_empty() {
            return Ok(());
        }
        self.evidence.record_evidence(Vec::new(), edges).await
    }

    async fn blocks_in(&self, path: &str, content: &[u8]) -> Vec<(String, String)> {
        entities_of(path, content)
            .into_iter()
            .map(|entity| (entity.id, entity.hash))
            .collect()
    }
}

impl WorldService {
    fn version_now(&self) -> u64 {
        self.current.load(std::sync::atomic::Ordering::SeqCst)
    }
}

impl koteli_core::world::WorldClock for WorldService {
    fn version(&self) -> u64 {
        self.current.load(std::sync::atomic::Ordering::SeqCst)
    }
}

#[async_trait]
impl WorldObserver for WorldService {
    async fn committed(
        &self,
        commit: CommitId,
        files: Vec<CommittedFile>,
        session: Option<String>,
        checks: Vec<KeptCheck>,
    ) {
        // WHY logged: the commit landed; the world is what later reasoning
        // reads, and must not undo it.
        if let Err(error) = self.advance_checked(commit, files, session, checks).await {
            warn!(%error, "the world did not advance for a commit");
        }
    }

    async fn before_commit(&self, previous: &[(String, Option<Arc<[u8]>>)]) {
        // WHY the table read: only a file the world does not track yet needs
        // its earlier definitions; a tracked one has them as entities.
        let tracked: std::collections::HashSet<String> = match self.store.entities().await {
            Ok(table) => table
                .entities
                .into_values()
                .map(|entity| entity.path)
                .collect(),
            Err(error) => {
                warn!(%error, "the world could not read its entities before a commit");
                return;
            }
        };
        let found: Vec<(String, Vec<FoundEntity>)> = previous
            .iter()
            .filter(|(path, _)| !tracked.contains(path))
            .filter_map(|(path, content)| {
                content
                    .as_ref()
                    .map(|content| (path.clone(), entities_and_blocks(path, content).0))
            })
            .collect();
        let mut baselines = match self.baselines.lock() {
            Ok(baselines) => baselines,
            Err(poisoned) => poisoned.into_inner(),
        };
        baselines.extend(found);
    }
}

#[cfg(test)]
mod tests;
