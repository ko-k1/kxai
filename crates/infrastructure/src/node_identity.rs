//! This daemon's node identity (I-058 S2): an id and rank in
//! `~/.koteli/node.json`, and the key that signs its grants in
//! `~/.koteli/node.key`.

use std::path::{Path, PathBuf};

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

/// The version of `node.json` this build writes and reads.
pub const NODE_FORMAT: u32 = 1;
const NODE_FILE: &str = "node.json";
const KEY_FILE: &str = "node.key";

/// Who this daemon is, and the key it signs with.
#[derive(Clone)]
pub struct NodeIdentity {
    pub node_id: String,
    pub rank: u32,
    key: [u8; 32],
}

impl std::fmt::Debug for NodeIdentity {
    // WHY by hand: the key must never reach a log.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("NodeIdentity")
            .field("node_id", &self.node_id)
            .field("rank", &self.rank)
            .field("key", &"[REDACTED]")
            .finish()
    }
}

impl NodeIdentity {
    /// The signing key.
    pub fn key(&self) -> &[u8; 32] {
        &self.key
    }

    /// An identity for tests and in-memory daemons, never written.
    pub fn ephemeral(rank: u32) -> Result<Self, NodeIdentityError> {
        Ok(Self {
            node_id: format!("node-{}", uuid::Uuid::now_v7()),
            rank,
            key: random_key()?,
        })
    }
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct NodeFile {
    format: u32,
    node_id: String,
    rank: u32,
    created_at: DateTime<Utc>,
}

#[derive(Debug, thiserror::Error)]
pub enum NodeIdentityError {
    #[error("{path}: {reason}")]
    Unreadable { path: PathBuf, reason: String },
    #[error("could not write {path}: {reason}")]
    Write { path: PathBuf, reason: String },
    #[error("no random source for the node key: {0}")]
    Random(String),
}

fn random_key() -> Result<[u8; 32], NodeIdentityError> {
    let mut key = [0u8; 32];
    getrandom::fill(&mut key).map_err(|error| NodeIdentityError::Random(error.to_string()))?;
    Ok(key)
}

/// The identity kept in `koteli_home`, created on first use with `rank`; an
/// existing identity keeps its own rank but takes `rank` when it differs
/// (the config's is authoritative).
///
/// WHY refused rather than replaced when unreadable: a new key would quietly
/// void every grant issued before, so a damaged identity needs a person.
pub fn load_or_create(koteli_home: &Path, rank: u32) -> Result<NodeIdentity, NodeIdentityError> {
    let node_path = koteli_home.join(NODE_FILE);
    let key_path = koteli_home.join(KEY_FILE);
    let unreadable = |path: &Path, reason: String| NodeIdentityError::Unreadable {
        path: path.to_path_buf(),
        reason,
    };
    match (node_path.exists(), key_path.exists()) {
        (true, true) => {
            let text = std::fs::read_to_string(&node_path)
                .map_err(|error| unreadable(&node_path, error.to_string()))?;
            let mut file: NodeFile = serde_json::from_str(&text)
                .map_err(|error| unreadable(&node_path, error.to_string()))?;
            if file.format != NODE_FORMAT {
                return Err(unreadable(
                    &node_path,
                    format!("format {} is not one this build reads", file.format),
                ));
            }
            let bytes = std::fs::read(&key_path)
                .map_err(|error| unreadable(&key_path, error.to_string()))?;
            let key: [u8; 32] = bytes
                .as_slice()
                .try_into()
                .map_err(|_| unreadable(&key_path, format!("{} bytes, not 32", bytes.len())))?;
            if file.rank != rank {
                file.rank = rank;
                write_durable(
                    &node_path,
                    &serde_json::to_vec_pretty(&file).unwrap_or_default(),
                    false,
                )?;
            }
            Ok(NodeIdentity {
                node_id: file.node_id,
                rank,
                key,
            })
        }
        (false, false) => {
            std::fs::create_dir_all(koteli_home).map_err(|error| NodeIdentityError::Write {
                path: koteli_home.to_path_buf(),
                reason: error.to_string(),
            })?;
            let identity = NodeIdentity::ephemeral(rank)?;
            // WHY the key first: a node file without its key is refused at
            // the next start, while a key without a node file is not read.
            write_durable(&key_path, identity.key(), true)?;
            let file = NodeFile {
                format: NODE_FORMAT,
                node_id: identity.node_id.clone(),
                rank,
                created_at: Utc::now(),
            };
            write_durable(
                &node_path,
                &serde_json::to_vec_pretty(&file).unwrap_or_default(),
                false,
            )?;
            Ok(identity)
        }
        (true, false) => Err(unreadable(&key_path, "missing beside node.json".into())),
        (false, true) => Err(unreadable(&node_path, "missing beside node.key".into())),
    }
}

/// Write `bytes` to `path` through a synced temporary file and a rename;
/// `secret` makes it readable by its owner only.
fn write_durable(path: &Path, bytes: &[u8], secret: bool) -> Result<(), NodeIdentityError> {
    use std::io::Write;
    let failed = |reason: String| NodeIdentityError::Write {
        path: path.to_path_buf(),
        reason,
    };
    let temporary = path.with_extension(format!("tmp-{}", uuid::Uuid::now_v7()));
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    if secret {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    #[cfg(not(unix))]
    let _ = secret;
    let result = options
        .open(&temporary)
        .and_then(|mut file| {
            file.write_all(bytes)?;
            file.sync_all()
        })
        .and_then(|()| std::fs::rename(&temporary, path));
    if let Err(error) = result {
        if let Err(cleanup) = std::fs::remove_file(&temporary)
            && cleanup.kind() != std::io::ErrorKind::NotFound
        {
            tracing::warn!(path = %temporary.display(), %cleanup, "a temporary node file was left behind");
        }
        return Err(failed(error.to_string()));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_identity_is_created_once_and_kept_with_its_key() {
        let home = tempfile::tempdir().unwrap();
        let first = load_or_create(home.path(), 0).unwrap();
        let again = load_or_create(home.path(), 2).unwrap();
        assert_eq!(first.node_id, again.node_id);
        assert_eq!(first.key(), again.key());
        assert_eq!(again.rank, 2, "the config's rank applies");
        assert!(
            !format!("{first:?}").contains(&format!("{:?}", first.key())),
            "never logged"
        );
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(home.path().join(KEY_FILE))
                .unwrap()
                .permissions()
                .mode();
            assert_eq!(mode & 0o777, 0o600);
        }
    }

    #[test]
    fn a_damaged_or_half_identity_is_refused_not_replaced() {
        let home = tempfile::tempdir().unwrap();
        load_or_create(home.path(), 0).unwrap();
        std::fs::write(home.path().join(KEY_FILE), b"short").unwrap();
        let error = load_or_create(home.path(), 0).unwrap_err().to_string();
        assert!(error.contains("5 bytes, not 32"), "{error}");
        std::fs::remove_file(home.path().join(KEY_FILE)).unwrap();
        assert!(
            load_or_create(home.path(), 0)
                .unwrap_err()
                .to_string()
                .contains("missing beside node.json")
        );
    }
}
