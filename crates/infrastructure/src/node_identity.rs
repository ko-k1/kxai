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
const SIGNING_FILE: &str = "node.ed25519";

/// Who this daemon is, and the key it signs with.
#[derive(Clone)]
pub struct NodeIdentity {
    pub node_id: String,
    pub rank: u32,
    key: [u8; 32],
    /// Signs this node's requests to its peers (I-059 S2).
    signing: ed25519_dalek::SigningKey,
}

impl std::fmt::Debug for NodeIdentity {
    // WHY by hand: the key must never reach a log.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("NodeIdentity")
            .field("node_id", &self.node_id)
            .field("rank", &self.rank)
            .field("key", &"[REDACTED]")
            .field("public_key", &self.public_key_hex())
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
            signing: ed25519_dalek::SigningKey::from_bytes(&random_key()?),
        })
    }

    /// The public half of this node's signing key, as hex.
    pub fn public_key_hex(&self) -> String {
        hex(self.signing.verifying_key().as_bytes())
    }

    /// `message` signed by this node, as hex.
    pub fn sign(&self, message: &[u8]) -> String {
        use ed25519_dalek::Signer;
        hex(&self.signing.sign(message).to_bytes())
    }
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

fn unhex(text: &str) -> Option<Vec<u8>> {
    let text = text.trim();
    if !text.len().is_multiple_of(2) {
        return None;
    }
    (0..text.len())
        .step_by(2)
        .map(|at| u8::from_str_radix(text.get(at..at + 2)?, 16).ok())
        .collect()
}

/// Whether `signature` (hex) is `public_key`'s (hex) signature of `message`.
pub fn verify_signature(public_key: &str, message: &[u8], signature: &str) -> bool {
    let (Some(key), Some(signature)) = (unhex(public_key), unhex(signature)) else {
        return false;
    };
    let (Ok(key), Ok(signature)) = (
        <[u8; 32]>::try_from(key.as_slice()),
        <[u8; 64]>::try_from(signature.as_slice()),
    ) else {
        return false;
    };
    let Ok(key) = ed25519_dalek::VerifyingKey::from_bytes(&key) else {
        return false;
    };
    key.verify_strict(message, &ed25519_dalek::Signature::from_bytes(&signature))
        .is_ok()
}

impl NodeIdentity {}

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct NodeFile {
    format: u32,
    node_id: String,
    rank: u32,
    created_at: DateTime<Utc>,
    /// The public half of `node.ed25519`, as hex (I-059 S2); absent in
    /// identities from before it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    public_key: Option<String>,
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

/// The identity kept in `koteli_home`, as [`load_or_create`] reads it, or
/// `None` when none was made there: never makes one (I-098 S5).
pub fn load(koteli_home: &Path, rank: u32) -> Result<Option<NodeIdentity>, NodeIdentityError> {
    let made = [NODE_FILE, KEY_FILE]
        .iter()
        .any(|name| koteli_home.join(name).exists());
    if made {
        load_or_create(koteli_home, rank).map(Some)
    } else {
        Ok(None)
    }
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
            let signing_path = koteli_home.join(SIGNING_FILE);
            // WHY created when absent: an identity from before peers lacks
            // only this key, and its grants stay valid.
            let signing = if signing_path.exists() {
                let bytes = std::fs::read(&signing_path)
                    .map_err(|error| unreadable(&signing_path, error.to_string()))?;
                let secret: [u8; 32] = bytes.as_slice().try_into().map_err(|_| {
                    unreadable(&signing_path, format!("{} bytes, not 32", bytes.len()))
                })?;
                ed25519_dalek::SigningKey::from_bytes(&secret)
            } else {
                let secret = random_key()?;
                write_durable(&signing_path, &secret, true)?;
                ed25519_dalek::SigningKey::from_bytes(&secret)
            };
            let public_key = hex(signing.verifying_key().as_bytes());
            if file.rank != rank || file.public_key.as_deref() != Some(public_key.as_str()) {
                file.rank = rank;
                file.public_key = Some(public_key);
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
                signing,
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
            write_durable(
                &koteli_home.join(SIGNING_FILE),
                identity.signing.as_bytes(),
                true,
            )?;
            let file = NodeFile {
                format: NODE_FORMAT,
                node_id: identity.node_id.clone(),
                rank,
                created_at: Utc::now(),
                public_key: Some(identity.public_key_hex()),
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
    fn loading_makes_no_identity_and_reads_one_made_before() {
        let home = tempfile::tempdir().unwrap();
        assert!(load(home.path(), 0).unwrap().is_none());
        assert_eq!(
            std::fs::read_dir(home.path()).unwrap().count(),
            0,
            "loading wrote a file"
        );
        let made = load_or_create(home.path(), 0).unwrap();
        let loaded = load(home.path(), 0).unwrap().expect("the identity made");
        assert_eq!(loaded.node_id, made.node_id);
        std::fs::remove_file(home.path().join(KEY_FILE)).unwrap();
        assert!(
            load(home.path(), 0).is_err(),
            "half an identity is refused, not taken for none"
        );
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

    #[test]
    fn a_node_signs_and_its_public_key_verifies_only_its_own_signature() {
        let home = tempfile::tempdir().unwrap();
        let node = load_or_create(home.path(), 0).unwrap();
        let again = load_or_create(home.path(), 0).unwrap();
        assert_eq!(node.public_key_hex(), again.public_key_hex(), "kept");
        let text = std::fs::read_to_string(home.path().join(NODE_FILE)).unwrap();
        assert!(
            text.contains(&node.public_key_hex()),
            "published in node.json"
        );

        let signature = node.sign(b"run task");
        assert!(verify_signature(
            &node.public_key_hex(),
            b"run task",
            &signature
        ));
        assert!(
            !verify_signature(&node.public_key_hex(), b"run tasks", &signature),
            "changed"
        );
        let other = NodeIdentity::ephemeral(0).unwrap();
        assert!(
            !verify_signature(&other.public_key_hex(), b"run task", &signature),
            "another key"
        );
        assert!(!verify_signature("zz", b"run task", &signature));
    }

    #[test]
    fn an_identity_from_before_peers_gains_its_signing_key() {
        let home = tempfile::tempdir().unwrap();
        let first = load_or_create(home.path(), 0).unwrap();
        std::fs::remove_file(home.path().join(SIGNING_FILE)).unwrap();
        let upgraded = load_or_create(home.path(), 0).unwrap();
        assert_eq!(upgraded.node_id, first.node_id);
        assert_eq!(upgraded.key(), first.key(), "its grants stay valid");
        assert!(home.path().join(SIGNING_FILE).exists());
    }
}
