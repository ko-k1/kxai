//! Recovering a commit or a rollback that a crash, a kill, or a power loss
//! interrupted
//! ([design](../../../../../docs/core/repository-model.md#recovering-an-interrupted-commit-design)).
//!
//! A commit or rollback writes `manifest.json` into its transaction directory
//! before it stages, backs up, or installs anything, and a `done` marker once
//! it is complete (for a commit, once its `commits.jsonl` line is synced). At
//! daemon start, [`recover_interrupted`] undoes each unfinished transaction
//! from its manifest, so the project ends fully before the change, or keeps
//! it when the transaction had completed.

use std::collections::HashSet;
use std::path::{Path, PathBuf};

use koteli_core::repository::{content_hash, is_reserved_repository_path, validate_workspace_path};
use koteli_shared::error::RepoError;
use serde::{Deserialize, Serialize};

use crate::project_path::ProjectPathResolver;
use crate::repository::io_error;
use crate::repository::store::CommitEntry;
use crate::repository::transaction::{TRANSACTIONS_DIR, prune_empty_staging_parents};

/// Where transaction directories live, relative to the project root.
/// The manifest's name inside a transaction directory.
pub(super) const MANIFEST_FILE: &str = "manifest.json";
/// The manifest's temporary name until it is synced and renamed.
pub(super) const MANIFEST_TEMP_FILE: &str = "manifest.json.tmp";
/// Written once the commit is recorded: the transaction needs no undo.
pub(super) const DONE_FILE: &str = "done";
/// The only manifest version this build reads or writes.
pub(super) const MANIFEST_VERSION: u32 = 1;

/// What a transaction directory holds about the change it is applying.
///
/// INVARIANT: persisted; field names and enum spellings are pinned by
/// `manifest_field_names_are_pinned`. A change bumps [`MANIFEST_VERSION`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct TransactionManifest {
    pub version: u32,
    pub operation: TransactionOperation,
    /// The proposal being committed; its `commits.jsonl` label is
    /// `proposal <id>`. Empty, and left out, for a rollback.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub proposal: String,
    /// The snapshot a rollback restores; left out for a commit.
    ///
    /// WHY optional within version 1: a commit's manifest stays byte-equal
    /// to what earlier builds wrote, and an earlier build refuses a rollback
    /// manifest on its unknown operation, which is what it did with rollback
    /// residue before.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub snapshot: Option<String>,
    pub entries: Vec<ManifestEntry>,
    /// Directories the commit creates, parents first, relative to the
    /// staging root (the project root for every daemon repository).
    pub created_dirs: Vec<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum TransactionOperation {
    Commit,
    Rollback,
}

impl TransactionOperation {
    fn noun(self) -> &'static str {
        match self {
            Self::Commit => "commit",
            Self::Rollback => "rollback",
        }
    }
}

/// One file the transaction changes.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct ManifestEntry {
    /// Path relative to the staging root, `/`-separated: a repository
    /// rooted in a subdirectory prefixes it with that subdirectory.
    pub path: String,
    pub change: ManifestChange,
    /// Blake3 of the original bytes (modify, delete).
    pub old_hash: Option<String>,
    /// Blake3 of the new bytes (create, modify).
    pub new_hash: Option<String>,
    /// The staged new bytes' name in the transaction directory.
    pub stage: Option<String>,
    /// The moved original's name in the transaction directory.
    pub backup: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum ManifestChange {
    Create,
    Modify,
    Delete,
}

/// What recovery did with one transaction directory.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RecoveredTransaction {
    /// The transaction directory's name.
    pub id: String,
    pub outcome: RecoveryOutcome,
}

/// How one interrupted transaction ended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RecoveryOutcome {
    /// Nothing in the project had been touched; the directory was removed.
    Empty,
    /// The commit was recorded before the stop; the change stays and only
    /// the leftover files were removed.
    AlreadyCommitted { proposal: String },
    /// The project was put back as it was before the commit.
    RolledBack {
        proposal: String,
        /// Project-relative paths whose original state was restored.
        restored: Vec<PathBuf>,
    },
    /// The rollback had installed every file before the stop; its result
    /// stays and only the leftover files were removed.
    RollbackFinished { snapshot: String },
    /// The project was put back as it was before the rollback.
    RollbackUndone {
        snapshot: String,
        /// Project-relative paths whose pre-rollback state was restored.
        restored: Vec<PathBuf>,
    },
}

/// Write `manifest` durably into `transaction_dir`: temp file, sync, rename,
/// then sync the directory and its parent so the entry survives a power loss.
pub(super) async fn write_manifest(
    transaction_dir: &Path,
    manifest: &TransactionManifest,
) -> std::io::Result<()> {
    let bytes = serde_json::to_vec_pretty(manifest).map_err(std::io::Error::other)?;
    let temporary = transaction_dir.join(MANIFEST_TEMP_FILE);
    crate::repository::write_durable(&temporary, &bytes).await?;
    tokio::fs::rename(&temporary, transaction_dir.join(MANIFEST_FILE)).await?;
    sync_dir(transaction_dir).await?;
    if let Some(parent) = transaction_dir.parent() {
        sync_dir(parent).await?;
    }
    Ok(())
}

/// Sync a directory so renames and creations inside it are durable.
///
/// WHY a no-op off Unix: the standard library cannot open a directory
/// handle to sync on Windows; there, recovery covers a process stop, and a
/// power loss only as far as the file system orders its metadata.
pub(super) async fn sync_dir(path: &Path) -> std::io::Result<()> {
    #[cfg(unix)]
    {
        tokio::fs::File::open(path).await?.sync_all().await
    }
    #[cfg(not(unix))]
    {
        let _ = path;
        Ok(())
    }
}

/// Recover every interrupted transaction under `base_path`.
///
/// Call it once at daemon start, after the project's journal lock is held
/// and before any repository instance commits.
///
/// WHY not on every open: chat turns open their own instance of the same
/// project while the daemon runs; recovering there could undo a commit
/// another instance still has in flight.
///
/// A transaction recovery cannot prove safe (no manifest, an unknown
/// version, a file edited after the stop, a missing backup) is left as it
/// is and returned as an error naming it; nothing of it is changed.
///
/// `commit_logs` are the `commits.jsonl` files that may record the
/// interrupted commit: the store's own, and the one an older layout kept
/// beside the files.
pub async fn recover_interrupted(
    base_path: &Path,
    commit_logs: &[PathBuf],
) -> Result<Vec<RecoveredTransaction>, RepoError> {
    let paths = ProjectPathResolver::new(base_path).map_err(RepoError::from)?;
    let base_path = paths.root().to_path_buf();
    let root = base_path.join(TRANSACTIONS_DIR);
    let mut entries = match std::fs::read_dir(&root) {
        Ok(entries) => entries
            .map(|entry| entry.map(|entry| entry.path()))
            .collect::<Result<Vec<_>, _>>()
            .map_err(|error| io_error("reading repository transaction entry", &root, error))?,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => return Err(io_error("inspecting repository transactions", &root, error)),
    };
    entries.sort();

    let mut recovered = Vec::with_capacity(entries.len());
    let mut commit_labels: Option<HashSet<String>> = None;
    for transaction_dir in entries {
        let outcome =
            recover_one(&paths, &transaction_dir, commit_logs, &mut commit_labels).await?;
        let id = transaction_dir
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_default();
        recovered.push(RecoveredTransaction { id, outcome });
    }
    // WHY: every transaction is gone now, so the staging directories are
    // empty unless an older store or the project's configuration sits there.
    prune_empty_staging_parents(&base_path).await;
    Ok(recovered)
}

async fn recover_one(
    paths: &ProjectPathResolver,
    transaction_dir: &Path,
    commit_logs: &[PathBuf],
    commit_labels: &mut Option<HashSet<String>>,
) -> Result<RecoveryOutcome, RepoError> {
    let interrupted = || RepoError::InterruptedTransaction {
        path: transaction_dir.to_path_buf(),
    };
    let metadata = std::fs::symlink_metadata(transaction_dir)
        .map_err(|error| io_error("inspecting repository transaction", transaction_dir, error))?;
    if !metadata.is_dir() {
        return Err(interrupted());
    }
    let names = std::fs::read_dir(transaction_dir)
        .and_then(|entries| {
            entries
                .map(|entry| entry.map(|entry| entry.file_name().to_string_lossy().into_owned()))
                .collect::<Result<HashSet<_>, _>>()
        })
        .map_err(|error| io_error("reading repository transaction", transaction_dir, error))?;

    // WHY safe to remove: a commit or rollback writes its manifest before
    // anything else, so a directory holding nothing else never touched the
    // project.
    if names.iter().all(|name| name == MANIFEST_TEMP_FILE) {
        remove_transaction(transaction_dir).await?;
        return Ok(RecoveryOutcome::Empty);
    }
    if !names.contains(MANIFEST_FILE) {
        // Snapshot apply, a rollback that replaced a directory, or an older
        // daemon: no record of what the residue belongs to, so it is kept
        // for a human, as before.
        return Err(interrupted());
    }
    let manifest = read_manifest(transaction_dir)?;

    let operation = manifest.operation;
    let noun = operation.noun();
    // WHY the commit log too: a stop between its synced line and the `done`
    // marker must not undo a commit the log already records. A rollback
    // records nothing there, so only its marker counts.
    let completed = names.contains(DONE_FILE)
        || (operation == TransactionOperation::Commit
            && commit_labels_of(commit_logs, commit_labels)
                .contains(&format!("proposal {}", manifest.proposal)));
    if completed {
        remove_transaction(transaction_dir).await?;
        return Ok(match operation {
            TransactionOperation::Commit => RecoveryOutcome::AlreadyCommitted {
                proposal: manifest.proposal,
            },
            TransactionOperation::Rollback => RecoveryOutcome::RollbackFinished {
                snapshot: manifest.snapshot.unwrap_or_default(),
            },
        });
    }

    let plan = plan_undo(paths, transaction_dir, &manifest)?;
    let mut restored = Vec::new();
    for step in plan.steps {
        match step.action {
            UndoAction::Keep => continue,
            UndoAction::Remove => {
                tokio::fs::remove_file(&step.target)
                    .await
                    .map_err(|error| {
                        io_error(
                            &format!("removing an interrupted {noun}'s file"),
                            &step.relative,
                            error,
                        )
                    })?;
            }
            UndoAction::RestoreBackup(backup) => {
                if std::fs::symlink_metadata(&step.target).is_ok() {
                    tokio::fs::remove_file(&step.target)
                        .await
                        .map_err(|error| {
                            io_error(
                                &format!("removing an interrupted {noun}'s file"),
                                &step.relative,
                                error,
                            )
                        })?;
                }
                if let Some(parent) = step.target.parent() {
                    tokio::fs::create_dir_all(parent).await.map_err(|error| {
                        io_error("recreating a restored file's directory", parent, error)
                    })?;
                }
                tokio::fs::rename(&backup, &step.target)
                    .await
                    .map_err(|error| {
                        io_error(
                            &format!("restoring an interrupted {noun}'s original"),
                            &step.relative,
                            error,
                        )
                    })?;
                if let Some(parent) = step.target.parent() {
                    sync_dir(parent).await.map_err(|error| {
                        io_error("syncing a restored file's directory", parent, error)
                    })?;
                }
            }
        }
        restored.push(step.relative);
    }
    // Deepest first, and only when empty: a directory someone else put files
    // in since stays.
    for directory in plan.created_dirs.iter().rev() {
        match tokio::fs::remove_dir(directory).await {
            Ok(()) => {}
            Err(error)
                if matches!(
                    error.kind(),
                    std::io::ErrorKind::NotFound | std::io::ErrorKind::DirectoryNotEmpty
                ) => {}
            Err(error) => {
                return Err(io_error(
                    &format!("removing an interrupted {noun}'s directory"),
                    directory,
                    error,
                ));
            }
        }
    }
    remove_transaction(transaction_dir).await?;
    Ok(match operation {
        TransactionOperation::Commit => RecoveryOutcome::RolledBack {
            proposal: manifest.proposal,
            restored,
        },
        TransactionOperation::Rollback => RecoveryOutcome::RollbackUndone {
            snapshot: manifest.snapshot.unwrap_or_default(),
            restored,
        },
    })
}

fn read_manifest(transaction_dir: &Path) -> Result<TransactionManifest, RepoError> {
    let path = transaction_dir.join(MANIFEST_FILE);
    let refuse = |reason: String| RepoError::Io {
        operation: "reading an interrupted transaction's manifest".into(),
        path: path.clone(),
        reason: format!("{reason}; the transaction is kept for inspection"),
    };
    let bytes = std::fs::read(&path).map_err(|error| refuse(error.to_string()))?;
    let value: serde_json::Value =
        serde_json::from_slice(&bytes).map_err(|error| refuse(error.to_string()))?;
    // WHY the version first: a newer daemon's manifest may differ in shape,
    // and guessing at it could undo the wrong files.
    match value.get("version").and_then(serde_json::Value::as_u64) {
        Some(version) if version == u64::from(MANIFEST_VERSION) => {}
        Some(version) => return Err(refuse(format!("unsupported manifest version {version}"))),
        None => return Err(refuse("manifest has no version".into())),
    }
    serde_json::from_value(value).map_err(|error| refuse(error.to_string()))
}

fn commit_labels_of<'a>(
    commit_logs: &[PathBuf],
    cache: &'a mut Option<HashSet<String>>,
) -> &'a HashSet<String> {
    cache.get_or_insert_with(|| {
        commit_logs
            .iter()
            // WHY lenient: the store itself skips a torn last line, and a
            // missing log means nothing was recorded.
            .flat_map(|path| {
                std::fs::read_to_string(path)
                    .unwrap_or_default()
                    .lines()
                    .filter_map(|line| serde_json::from_str::<CommitEntry>(line).ok())
                    .map(|entry| entry.label)
                    .collect::<Vec<_>>()
            })
            .collect()
    })
}

struct UndoPlan {
    steps: Vec<UndoStep>,
    created_dirs: Vec<PathBuf>,
}

struct UndoStep {
    relative: PathBuf,
    target: PathBuf,
    action: UndoAction,
}

enum UndoAction {
    /// Already in its original state.
    Keep,
    /// A file the commit created.
    Remove,
    /// Put the original back from this backup.
    RestoreBackup(PathBuf),
}

enum Current {
    Missing,
    File(String),
}

/// Decide every file's undo before changing any, so a refusal changes
/// nothing.
fn plan_undo(
    paths: &ProjectPathResolver,
    transaction_dir: &Path,
    manifest: &TransactionManifest,
) -> Result<UndoPlan, RepoError> {
    let noun = manifest.operation.noun();
    let refuse = |path: &Path, why: &str| RepoError::Io {
        operation: format!("recovering an interrupted {noun}"),
        path: path.to_path_buf(),
        reason: format!(
            "{why}; nothing was changed and the transaction is kept at {}",
            transaction_dir.display()
        ),
    };
    let mut steps = Vec::with_capacity(manifest.entries.len());
    for entry in &manifest.entries {
        let relative =
            checked_relative(&entry.path).map_err(|why| refuse(Path::new(&entry.path), why))?;
        let target = paths
            .resolve_without_links(&relative)
            .map_err(|error| refuse(&relative, &error.to_string()))?;
        let current = match std::fs::symlink_metadata(&target) {
            Ok(metadata) if metadata.is_file() => {
                let bytes = std::fs::read(&target).map_err(|error| {
                    io_error("reading a file during recovery", &relative, error)
                })?;
                Current::File(content_hash(&bytes))
            }
            Ok(_) => return Err(refuse(&relative, "is no longer a regular file")),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Current::Missing,
            Err(error) => {
                return Err(io_error(
                    "inspecting a file during recovery",
                    &relative,
                    error,
                ));
            }
        };
        let backup = match &entry.backup {
            Some(name) => {
                let name = checked_residue_name(name, "backup")
                    .ok_or_else(|| refuse(&relative, "names an invalid backup"))?;
                let path = transaction_dir.join(name);
                std::fs::symlink_metadata(&path)
                    .is_ok_and(|metadata| metadata.is_file())
                    .then_some(path)
            }
            None => None,
        };
        if let Some(name) = &entry.stage {
            checked_residue_name(name, "stage")
                .ok_or_else(|| refuse(&relative, "names an invalid stage file"))?;
        }
        let is = |hash: &Option<String>| matches!((&current, hash), (Current::File(found), Some(expected)) if found == expected);
        let action = match (entry.change, backup) {
            (ManifestChange::Create, _) => match current {
                Current::Missing => UndoAction::Keep,
                _ if is(&entry.new_hash) => UndoAction::Remove,
                _ => {
                    return Err(refuse(
                        &relative,
                        &format!("was changed after the interrupted {noun}"),
                    ));
                }
            },
            (ManifestChange::Modify | ManifestChange::Delete, _) if is(&entry.old_hash) => {
                UndoAction::Keep
            }
            (ManifestChange::Modify, Some(backup)) => match current {
                Current::Missing => UndoAction::RestoreBackup(backup),
                _ if is(&entry.new_hash) => UndoAction::RestoreBackup(backup),
                _ => {
                    return Err(refuse(
                        &relative,
                        &format!("was changed after the interrupted {noun}"),
                    ));
                }
            },
            (ManifestChange::Delete, Some(backup)) => match current {
                Current::Missing => UndoAction::RestoreBackup(backup),
                _ => {
                    return Err(refuse(
                        &relative,
                        &format!("was created again after the interrupted {noun}"),
                    ));
                }
            },
            (ManifestChange::Modify | ManifestChange::Delete, None) => {
                return Err(refuse(
                    &relative,
                    "has neither its original bytes nor a backup",
                ));
            }
        };
        steps.push(UndoStep {
            relative,
            target,
            action,
        });
    }
    let mut created_dirs = Vec::with_capacity(manifest.created_dirs.len());
    for directory in &manifest.created_dirs {
        let relative =
            checked_relative(directory).map_err(|why| refuse(Path::new(directory), why))?;
        created_dirs.push(
            paths
                .resolve_without_links(&relative)
                .map_err(|error| refuse(&relative, &error.to_string()))?,
        );
    }
    Ok(UndoPlan {
        steps,
        created_dirs,
    })
}

/// A manifest path as a project-relative path outside the reserved store.
fn checked_relative(path: &str) -> Result<PathBuf, &'static str> {
    let relative =
        validate_workspace_path(Path::new(path)).map_err(|_| "is not a valid project path")?;
    if is_reserved_repository_path(&relative) {
        return Err("is inside the reserved repository store");
    }
    Ok(relative)
}

/// `<prefix>-<digits>`, so a manifest can never point outside its directory.
fn checked_residue_name<'a>(name: &'a str, prefix: &str) -> Option<&'a str> {
    let digits = name.strip_prefix(prefix)?.strip_prefix('-')?;
    (!digits.is_empty() && digits.bytes().all(|byte| byte.is_ascii_digit())).then_some(name)
}

async fn remove_transaction(transaction_dir: &Path) -> Result<(), RepoError> {
    tokio::fs::remove_dir_all(transaction_dir)
        .await
        .map_err(|error| io_error("removing a recovered transaction", transaction_dir, error))
}
