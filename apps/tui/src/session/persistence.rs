use std::ffi::OsStr;
use std::fs;
#[cfg(unix)]
use std::fs::File;
use std::io::{self, Write};
use std::path::{Component, Path, PathBuf};

use serde::{Deserialize, Serialize};
use uuid::Uuid;

const TRANSACTION_FORMAT_VERSION: u32 = 1;
const TRANSACTIONS_DIR: &str = ".transactions";
const MANIFEST_FILE: &str = "manifest.json";
const MANIFEST_TMP_FILE: &str = "manifest.json.tmp";

#[derive(Debug, Clone, Serialize, Deserialize)]
pub(super) struct TransactionManifest {
    version: u32,
    id: Uuid,
    replacements: Vec<StagedReplacement>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct StagedReplacement {
    stage: String,
    target: TransactionTarget,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub(super) enum TransactionTarget {
    Index,
    Messages { session_id: Uuid },
    Footers { session_id: Uuid },
    PendingRetry { session_id: Uuid },
    CompactionArchive { session_id: Uuid, file_name: String },
}

pub(super) struct Replacement {
    pub target: TransactionTarget,
    pub contents: Vec<u8>,
}

pub(super) fn commit_transaction(
    sessions_dir: &Path,
    replacements: Vec<Replacement>,
) -> io::Result<()> {
    if replacements.is_empty() {
        return Ok(());
    }

    fs::create_dir_all(sessions_dir)?;
    let transaction_id = Uuid::now_v7();
    let transaction_dir = sessions_dir
        .join(TRANSACTIONS_DIR)
        .join(transaction_id.to_string());
    fs::create_dir_all(&transaction_dir)?;

    let mut staged = Vec::with_capacity(replacements.len());
    for (index, replacement) in replacements.into_iter().enumerate() {
        let stage = format!("{index}.stage");
        write_new_synced(&transaction_dir.join(&stage), &replacement.contents)?;
        staged.push(StagedReplacement {
            stage,
            target: replacement.target,
        });
    }

    let manifest = TransactionManifest {
        version: TRANSACTION_FORMAT_VERSION,
        id: transaction_id,
        replacements: staged,
    };
    let manifest_bytes = serde_json::to_vec_pretty(&manifest).map_err(io::Error::other)?;
    let manifest_tmp = transaction_dir.join(MANIFEST_TMP_FILE);
    write_new_synced(&manifest_tmp, &manifest_bytes)?;
    fs::rename(&manifest_tmp, transaction_dir.join(MANIFEST_FILE))?;
    sync_parent(&transaction_dir)?;

    apply_transaction(sessions_dir, &transaction_dir, &manifest)?;
    finish_transaction(&transaction_dir)
}

pub(super) fn recover_transactions(sessions_dir: &Path) -> io::Result<()> {
    let root = sessions_dir.join(TRANSACTIONS_DIR);
    let entries = match fs::read_dir(&root) {
        Ok(entries) => entries,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(error),
    };

    let mut transaction_dirs = Vec::new();
    for entry in entries {
        let entry = entry?;
        if entry.file_type()?.is_dir() {
            transaction_dirs.push(entry.path());
        } else {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!(
                    "unexpected file in session transaction directory: {}",
                    entry.path().display()
                ),
            ));
        }
    }
    transaction_dirs.sort();

    for transaction_dir in transaction_dirs {
        let manifest_path = transaction_dir.join(MANIFEST_FILE);
        if !manifest_path.exists() {
            cleanup_uncommitted_transaction(&transaction_dir)?;
            continue;
        }
        let manifest: TransactionManifest = serde_json::from_slice(&fs::read(&manifest_path)?)
            .map_err(|error| {
                io::Error::new(
                    io::ErrorKind::InvalidData,
                    format!(
                        "invalid session transaction manifest {}: {error}",
                        manifest_path.display()
                    ),
                )
            })?;
        validate_manifest(&transaction_dir, &manifest)?;
        apply_transaction(sessions_dir, &transaction_dir, &manifest)?;
        finish_transaction(&transaction_dir)?;
    }
    Ok(())
}

pub(super) fn atomic_write(path: &Path, contents: &[u8]) -> io::Result<()> {
    let parent = path.parent().ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::InvalidInput,
            format!("path has no parent: {}", path.display()),
        )
    })?;
    fs::create_dir_all(parent)?;
    let file_name = path
        .file_name()
        .and_then(OsStr::to_str)
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "invalid file name"))?;
    let temporary = parent.join(format!(".{file_name}.{}.tmp", Uuid::now_v7()));
    write_new_synced(&temporary, contents)?;
    if let Err(error) = atomic_replace(&temporary, path) {
        let _ = fs::remove_file(&temporary);
        return Err(error);
    }
    sync_parent(parent)
}

fn apply_transaction(
    sessions_dir: &Path,
    transaction_dir: &Path,
    manifest: &TransactionManifest,
) -> io::Result<()> {
    validate_manifest(transaction_dir, manifest)?;
    for replacement in &manifest.replacements {
        let stage = transaction_dir.join(&replacement.stage);
        let target = target_path(sessions_dir, &replacement.target)?;
        if stage.exists() {
            if let Some(parent) = target.parent() {
                fs::create_dir_all(parent)?;
            }
            atomic_replace(&stage, &target)?;
            if let Some(parent) = target.parent() {
                sync_parent(parent)?;
            }
        } else if !target.exists() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!(
                    "session transaction {} lost both stage and target {}",
                    manifest.id,
                    target.display()
                ),
            ));
        }
    }
    Ok(())
}

fn target_path(sessions_dir: &Path, target: &TransactionTarget) -> io::Result<PathBuf> {
    match target {
        TransactionTarget::Index => Ok(sessions_dir.join("sessions.json")),
        TransactionTarget::Messages { session_id } => Ok(sessions_dir
            .join(session_id.to_string())
            .join("messages.jsonl")),
        TransactionTarget::Footers { session_id } => Ok(sessions_dir
            .join(session_id.to_string())
            .join("footers.jsonl")),
        TransactionTarget::PendingRetry { session_id } => Ok(sessions_dir
            .join(session_id.to_string())
            .join("pending_retry.json")),
        TransactionTarget::CompactionArchive {
            session_id,
            file_name,
        } => {
            validate_file_name(file_name)?;
            Ok(sessions_dir
                .join(session_id.to_string())
                .join("compactions")
                .join(file_name))
        }
    }
}

fn validate_manifest(transaction_dir: &Path, manifest: &TransactionManifest) -> io::Result<()> {
    if manifest.version != TRANSACTION_FORMAT_VERSION {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!(
                "unsupported session transaction format version {}",
                manifest.version
            ),
        ));
    }
    if transaction_dir.file_name() != Some(OsStr::new(&manifest.id.to_string())) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "session transaction directory does not match manifest id",
        ));
    }
    if manifest.replacements.is_empty() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "session transaction has no replacements",
        ));
    }
    for replacement in &manifest.replacements {
        validate_file_name(&replacement.stage)?;
        if !replacement.stage.ends_with(".stage") {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "session transaction stage has an invalid suffix",
            ));
        }
    }
    Ok(())
}

fn validate_file_name(name: &str) -> io::Result<()> {
    let path = Path::new(name);
    if name.is_empty()
        || path.components().count() != 1
        || !matches!(path.components().next(), Some(Component::Normal(_)))
    {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!("invalid transaction file name: {name}"),
        ));
    }
    Ok(())
}

fn cleanup_uncommitted_transaction(transaction_dir: &Path) -> io::Result<()> {
    for entry in fs::read_dir(transaction_dir)? {
        let path = entry?.path();
        if path.is_file() {
            fs::remove_file(path)?;
        } else {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!(
                    "unexpected directory in uncommitted session transaction: {}",
                    path.display()
                ),
            ));
        }
    }
    fs::remove_dir(transaction_dir)
}

fn finish_transaction(transaction_dir: &Path) -> io::Result<()> {
    let manifest = transaction_dir.join(MANIFEST_FILE);
    if manifest.exists() {
        fs::remove_file(manifest)?;
    }
    let manifest_tmp = transaction_dir.join(MANIFEST_TMP_FILE);
    if manifest_tmp.exists() {
        fs::remove_file(manifest_tmp)?;
    }
    for entry in fs::read_dir(transaction_dir)? {
        let path = entry?.path();
        if path.is_file() {
            fs::remove_file(path)?;
        }
    }
    fs::remove_dir(transaction_dir)
}

/// Append `contents` to `path` in one write and sync it, creating the file
/// (and syncing its directory entry) when it does not exist yet.
pub(super) fn append_synced(path: &Path, contents: &[u8]) -> io::Result<()> {
    let parent = path.parent().ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::InvalidInput,
            format!("path has no parent: {}", path.display()),
        )
    })?;
    fs::create_dir_all(parent)?;
    let created = !path.exists();
    let mut file = fs::OpenOptions::new()
        .append(true)
        .create(true)
        .open(path)?;
    file.write_all(contents)?;
    file.sync_all()?;
    if created {
        sync_parent(parent)?;
    }
    Ok(())
}

/// Cut `path` back to `len` bytes and sync it.
pub(super) fn truncate_synced(path: &Path, len: u64) -> io::Result<()> {
    let file = fs::OpenOptions::new().write(true).open(path)?;
    file.set_len(len)?;
    file.sync_all()
}

fn write_new_synced(path: &Path, contents: &[u8]) -> io::Result<()> {
    let mut file = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(path)?;
    file.write_all(contents)?;
    file.sync_all()
}

#[cfg(not(windows))]
fn atomic_replace(source: &Path, target: &Path) -> io::Result<()> {
    fs::rename(source, target)
}

#[cfg(windows)]
fn atomic_replace(source: &Path, target: &Path) -> io::Result<()> {
    use std::os::windows::ffi::OsStrExt;

    use windows_sys::Win32::Storage::FileSystem::{
        MOVEFILE_REPLACE_EXISTING, MOVEFILE_WRITE_THROUGH, MoveFileExW,
    };

    let source = source
        .as_os_str()
        .encode_wide()
        .chain(std::iter::once(0))
        .collect::<Vec<_>>();
    let target = target
        .as_os_str()
        .encode_wide()
        .chain(std::iter::once(0))
        .collect::<Vec<_>>();
    // SAFETY: both buffers are NUL-terminated and remain alive for the call.
    let result = unsafe {
        MoveFileExW(
            source.as_ptr(),
            target.as_ptr(),
            MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH,
        )
    };
    if result == 0 {
        Err(io::Error::last_os_error())
    } else {
        Ok(())
    }
}

#[cfg(unix)]
fn sync_parent(path: &Path) -> io::Result<()> {
    File::open(path)?.sync_all()
}

#[cfg(not(unix))]
fn sync_parent(_path: &Path) -> io::Result<()> {
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_root() -> PathBuf {
        let root = std::env::temp_dir().join(format!("koteli-persistence-test-{}", Uuid::now_v7()));
        fs::create_dir_all(&root).unwrap();
        root
    }

    #[test]
    fn recovery_finishes_a_partially_applied_transaction() {
        let sessions_dir = test_root();
        let session_id = Uuid::now_v7();
        let transaction_id = Uuid::now_v7();
        let transaction_dir = sessions_dir
            .join(TRANSACTIONS_DIR)
            .join(transaction_id.to_string());
        fs::create_dir_all(&transaction_dir).unwrap();
        fs::create_dir_all(sessions_dir.join(session_id.to_string())).unwrap();
        fs::write(sessions_dir.join("sessions.json"), b"old-index").unwrap();
        fs::write(
            sessions_dir
                .join(session_id.to_string())
                .join("messages.jsonl"),
            b"old-messages",
        )
        .unwrap();

        let manifest = TransactionManifest {
            version: TRANSACTION_FORMAT_VERSION,
            id: transaction_id,
            replacements: vec![
                StagedReplacement {
                    stage: "0.stage".into(),
                    target: TransactionTarget::Index,
                },
                StagedReplacement {
                    stage: "1.stage".into(),
                    target: TransactionTarget::Messages { session_id },
                },
            ],
        };
        fs::write(transaction_dir.join("0.stage"), b"new-index").unwrap();
        fs::write(transaction_dir.join("1.stage"), b"new-messages").unwrap();
        fs::write(
            transaction_dir.join(MANIFEST_FILE),
            serde_json::to_vec_pretty(&manifest).unwrap(),
        )
        .unwrap();

        atomic_replace(
            &transaction_dir.join("0.stage"),
            &sessions_dir.join("sessions.json"),
        )
        .unwrap();
        recover_transactions(&sessions_dir).unwrap();

        assert_eq!(
            fs::read(sessions_dir.join("sessions.json")).unwrap(),
            b"new-index"
        );
        assert_eq!(
            fs::read(
                sessions_dir
                    .join(session_id.to_string())
                    .join("messages.jsonl")
            )
            .unwrap(),
            b"new-messages"
        );
        assert!(!transaction_dir.exists());
    }

    #[test]
    fn recovery_discards_an_uncommitted_staging_directory() {
        let sessions_dir = test_root();
        let transaction_dir = sessions_dir
            .join(TRANSACTIONS_DIR)
            .join(Uuid::now_v7().to_string());
        fs::create_dir_all(&transaction_dir).unwrap();
        fs::write(transaction_dir.join("0.stage"), b"not committed").unwrap();

        recover_transactions(&sessions_dir).unwrap();

        assert!(!transaction_dir.exists());
    }

    #[test]
    fn recovery_rejects_manifest_path_traversal() {
        let sessions_dir = test_root();
        let transaction_id = Uuid::now_v7();
        let transaction_dir = sessions_dir
            .join(TRANSACTIONS_DIR)
            .join(transaction_id.to_string());
        fs::create_dir_all(&transaction_dir).unwrap();
        let manifest = TransactionManifest {
            version: TRANSACTION_FORMAT_VERSION,
            id: transaction_id,
            replacements: vec![StagedReplacement {
                stage: "../outside.stage".into(),
                target: TransactionTarget::Index,
            }],
        };
        fs::write(
            transaction_dir.join(MANIFEST_FILE),
            serde_json::to_vec(&manifest).unwrap(),
        )
        .unwrap();

        let error = recover_transactions(&sessions_dir).unwrap_err();

        assert_eq!(error.kind(), io::ErrorKind::InvalidData);
        assert!(!sessions_dir.join("outside.stage").exists());
    }
}
