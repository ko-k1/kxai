//! The Semantic World core (I-055): a world version that advances with each
//! commit, and the entities whose versions it tracks ([design]).
//!
//! [design]: ../../../docs/semantic/semantic-world.md

use std::collections::BTreeMap;

use async_trait::async_trait;
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

/// The version of [`WorldVersion`] and [`EntityTable`] this build writes and
/// reads.
pub const WORLD_FORMAT_VERSION: u32 = 1;

/// The most versions `world.jsonl` keeps.
pub const WORLD_VERSIONS_KEPT: usize = 2000;

/// One step of the world: a commit and what it changed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WorldVersion {
    /// Always [`WORLD_FORMAT_VERSION`] for lines this build writes.
    pub format: u32,
    pub world_version: u64,
    pub at: DateTime<Utc>,
    /// The repository's commit id.
    pub commit: String,
    /// The chat session whose turn committed, when one did.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session: Option<String>,
    /// The project-relative files the commit wrote, `/`-separated.
    pub files: Vec<String>,
    /// The entities that appeared, changed, or vanished, sorted.
    pub entities: Vec<String>,
}

/// What kind of thing an entity is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EntityKind {
    /// A whole file, in any language.
    File,
    /// A non-test Rust definition from the syntactic index.
    RustSymbol,
}

/// An entity as found in a file's content now, before versioning.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FoundEntity {
    pub id: String,
    pub kind: EntityKind,
    /// 1-based first and last line of its block; `None` for a file.
    pub span: Option<(usize, usize)>,
    /// The content hash of its block (a file: the whole content).
    pub hash: String,
}

/// An entity as the world keeps it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EntityRecord {
    pub kind: EntityKind,
    pub path: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub span: Option<(usize, usize)>,
    pub hash: String,
    /// The world version at which its block last changed.
    pub version: u64,
}

/// Every tracked entity by id, as `entities.json` keeps it.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EntityTable {
    pub format: u32,
    pub entities: BTreeMap<String, EntityRecord>,
}

/// `table` with the entities `found` in `path` now, at `version`: a new id
/// or a changed hash takes `version`, an id of `path` no longer found is
/// dropped. The ids that appeared, changed, or vanished, sorted.
///
/// WHY a vanished id is dropped, not kept: an id names a definition by its
/// place and name, so after a rename the old id names nothing; its history
/// stays in `world.jsonl`.
pub fn advance(
    table: &mut EntityTable,
    path: &str,
    found: Vec<FoundEntity>,
    version: u64,
) -> Vec<String> {
    let mut changed = Vec::new();
    let found_ids: Vec<String> = found.iter().map(|entity| entity.id.clone()).collect();
    let vanished: Vec<String> = table
        .entities
        .iter()
        .filter(|(id, record)| record.path == path && !found_ids.contains(id))
        .map(|(id, _)| id.clone())
        .collect();
    for id in vanished {
        table.entities.remove(&id);
        changed.push(id);
    }
    for entity in found {
        let moved_on = table
            .entities
            .get(&entity.id)
            .is_none_or(|record| record.hash != entity.hash);
        let record = table
            .entities
            .entry(entity.id.clone())
            .or_insert_with(|| EntityRecord {
                kind: entity.kind,
                path: path.to_owned(),
                span: entity.span,
                hash: entity.hash.clone(),
                version,
            });
        // WHY the span always: a definition moves when lines above it
        // change, without its block changing.
        record.span = entity.span;
        if moved_on {
            record.hash = entity.hash;
            record.version = version;
            changed.push(entity.id);
        }
    }
    changed.sort();
    changed.dedup();
    changed
}

/// Where the world is kept.
#[async_trait]
pub trait WorldStore: Send + Sync {
    /// The newest version, `None` before the first commit.
    async fn last(&self) -> Result<Option<WorldVersion>, WorldError>;
    /// The newest `count` versions, newest first.
    async fn latest(&self, count: usize) -> Result<Vec<WorldVersion>, WorldError>;
    /// The entity table (empty before the first commit).
    async fn entities(&self) -> Result<EntityTable, WorldError>;
    /// Record `version` and the table it left.
    async fn record(&self, version: WorldVersion, table: &EntityTable) -> Result<(), WorldError>;
}

#[derive(Debug, thiserror::Error)]
pub enum WorldError {
    #[error("the world could not be read: {0}")]
    Read(String),
    #[error("the world could not be written: {0}")]
    Write(String),
}

#[cfg(test)]
mod tests;
