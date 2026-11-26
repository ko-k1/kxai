//! The Semantic World's versions and entities in the daemon (I-055 S2):
//! told of every commit, it derives the committed files' entities and
//! advances the world version.

use std::path::Path;
use std::sync::Arc;

use async_trait::async_trait;
use chrono::Utc;
use koteli_core::repository::{Repository, content_hash};
use koteli_core::snapshot_pins::{CommittedFile, WorldObserver};
use koteli_core::world::{
    EntityKind, EntityTable, FoundEntity, WORLD_FORMAT_VERSION, WorldError, WorldStore,
    WorldVersion, advance,
};
use koteli_protocol::{
    WorldEntityResult, WorldEntitySummary, WorldStatusResult, WorldVersionSummary,
};
use koteli_semantic::{SymbolKind, extract_rust};
use koteli_shared::id::CommitId;
use tokio::sync::Mutex;
use tracing::{info, warn};

use crate::code_graph::PARSE_BUDGET;

/// How many versions `world.status` shows.
const STATUS_VERSIONS: usize = 10;

/// The world of one project: its store and the repository its files are read
/// from.
#[derive(Clone)]
pub struct WorldService {
    store: Arc<dyn WorldStore>,
    repository: Arc<dyn Repository>,
    /// One version at a time.
    ///
    /// WHY its own lock, not the commit lock: deriving entities reads and
    /// parses files, which must not hold up the next commit.
    advancing: Arc<Mutex<()>>,
}

impl WorldService {
    pub fn new(store: Arc<dyn WorldStore>, repository: Arc<dyn Repository>) -> Self {
        Self {
            store,
            repository,
            advancing: Arc::new(Mutex::new(())),
        }
    }

    /// Advance the world by one version for `commit`, which wrote `files`.
    async fn advance(
        &self,
        commit: CommitId,
        files: Vec<CommittedFile>,
        session: Option<String>,
    ) -> Result<u64, WorldError> {
        let _advancing = self.advancing.lock().await;
        let next = self
            .store
            .last()
            .await?
            .map_or(1, |last| last.world_version + 1);
        let mut table = self.store.entities().await?;
        let mut changed = Vec::new();
        let mut paths = Vec::new();
        for file in files {
            let found = match file.hash {
                // WHY: a deleted file has no entities, so all of its vanish.
                None => Vec::new(),
                Some(_) => match self.repository.read_file(Path::new(&file.path)).await {
                    Ok(content) => entities_of(&file.path, &content),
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
        self.store.record(version, &table).await?;
        Ok(next)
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
        Ok(WorldEntityResult {
            entities: view(&table, &path, entities_of(&path, &content))
                .into_iter()
                .filter(|entity| only.as_ref().is_none_or(|id| &entity.id == id))
                .collect(),
            path,
        })
    }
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
    let mut found = vec![FoundEntity {
        id: format!("file:{path}"),
        kind: EntityKind::File,
        span: None,
        hash: content_hash(content),
    }];
    if !path.ends_with(".rs") {
        return found;
    }
    let Ok(source) = std::str::from_utf8(content) else {
        return found;
    };
    let Ok(symbols) = extract_rust(source, PARSE_BUDGET) else {
        return found;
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
            id,
            kind: EntityKind::RustSymbol,
            span: Some((first, last)),
            hash: content_hash(block.as_bytes()),
        });
    }
    found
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

#[async_trait]
impl WorldObserver for WorldService {
    async fn committed(
        &self,
        commit: CommitId,
        files: Vec<CommittedFile>,
        session: Option<String>,
    ) {
        // WHY logged: the commit landed; the world is what later reasoning
        // reads, and must not undo it.
        if let Err(error) = self.advance(commit, files, session).await {
            warn!(%error, "the world did not advance for a commit");
        }
    }
}

#[cfg(test)]
mod tests;
