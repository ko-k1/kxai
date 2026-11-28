//! Peer daemons (I-059 S2): the signed requests one node sends another,
//! their checks, and `~/.koteli/peers.json`.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

use crate::node_identity::{NodeIdentity, verify_signature};

/// The version of [`PeerRequest`] and `peers.json` this build writes.
pub const PEER_FORMAT: u32 = 1;
const PEERS_FILE: &str = "peers.json";
/// How old a request may be.
const MAX_AGE_SECS: i64 = 300;
/// How far ahead of this node's clock a request may be.
const MAX_AHEAD_SECS: i64 = 60;
/// How long a nonce is remembered, past the oldest age accepted.
const NONCE_SECS: i64 = 600;

/// A request one node signs for another.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PeerRequest {
    pub format: u32,
    pub from_node: String,
    /// The sender's public key, hex.
    pub from_key: String,
    pub to_node: String,
    pub nonce: String,
    pub issued_at: DateTime<Utc>,
    pub body: serde_json::Value,
    /// Ed25519 over the rest, hex.
    pub signature: String,
}

/// Why a peer request is refused.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum PeerRefusal {
    #[error("not a peer: the connection's token was not issued with `pair --peer`")]
    NotAPeer,
    #[error("addressed to {0}, not this node")]
    OtherNode(String),
    #[error("signed by a key other than the one this peer's token is bound to")]
    OtherKey,
    #[error("the signature does not match")]
    BadSignature,
    #[error("issued at {0}, outside the accepted window")]
    Stale(DateTime<Utc>),
    #[error("a replay: nonce {0} was already used")]
    Replay(String),
    #[error("format {0} is not one this build reads")]
    Format(u32),
}

impl PeerRequest {
    /// `body` for `to_node`, signed by `node` at `now`.
    pub fn sign(
        node: &NodeIdentity,
        to_node: &str,
        body: serde_json::Value,
        now: DateTime<Utc>,
    ) -> Self {
        let mut request = Self {
            format: PEER_FORMAT,
            from_node: node.node_id.clone(),
            from_key: node.public_key_hex(),
            to_node: to_node.to_owned(),
            nonce: uuid::Uuid::now_v7().to_string(),
            issued_at: now,
            body,
            signature: String::new(),
        };
        request.signature = node.sign(&request.signed_bytes());
        request
    }

    fn signed_bytes(&self) -> Vec<u8> {
        serde_json::json!([
            self.format,
            self.from_node,
            self.from_key,
            self.to_node,
            self.nonce,
            self.issued_at.to_rfc3339(),
            self.body,
        ])
        .to_string()
        .into_bytes()
    }

    /// Whether this request may be acted on by `to_node`, from a peer
    /// whose token is bound to `bound_key` (`None`: bind it now), at `now`,
    /// not reusing a nonce `nonces` saw.
    pub fn verify(
        &self,
        to_node: &str,
        bound_key: Option<&str>,
        now: DateTime<Utc>,
        nonces: &NonceLog,
    ) -> Result<(), PeerRefusal> {
        if self.format != PEER_FORMAT {
            return Err(PeerRefusal::Format(self.format));
        }
        if self.to_node != to_node {
            return Err(PeerRefusal::OtherNode(self.to_node.clone()));
        }
        if bound_key.is_some_and(|key| key != self.from_key) {
            return Err(PeerRefusal::OtherKey);
        }
        if !verify_signature(&self.from_key, &self.signed_bytes(), &self.signature) {
            return Err(PeerRefusal::BadSignature);
        }
        let age = now - self.issued_at;
        if age > chrono::Duration::seconds(MAX_AGE_SECS)
            || -age > chrono::Duration::seconds(MAX_AHEAD_SECS)
        {
            return Err(PeerRefusal::Stale(self.issued_at));
        }
        // WHY last: only a request that would otherwise be honored spends
        // its nonce, so a forged copy cannot burn a real one.
        if !nonces.first_use(&self.nonce, now) {
            return Err(PeerRefusal::Replay(self.nonce.clone()));
        }
        Ok(())
    }
}

/// Nonces seen recently, so a request is acted on once.
#[derive(Debug, Default)]
pub struct NonceLog {
    seen: Mutex<HashMap<String, DateTime<Utc>>>,
}

impl NonceLog {
    /// Whether `nonce` is new at `now`; records it.
    fn first_use(&self, nonce: &str, now: DateTime<Utc>) -> bool {
        let mut seen = self
            .seen
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        seen.retain(|_, at| now - *at < chrono::Duration::seconds(NONCE_SECS));
        seen.insert(nonce.to_owned(), now).is_none()
    }
}

/// A peer this node asks.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Peer {
    pub name: String,
    /// `host:port` of its TCP (loopback) or TLS listener.
    pub address: String,
    /// The client token it issued with `pair --peer`.
    pub token: String,
    pub node_id: String,
    pub public_key: String,
    /// The pinned TLS certificate fingerprint (`sha256:<hex>`) of its TLS
    /// listener (I-064 S1); absent for a loopback peer.
    ///
    /// WHY optional within format 1 (approved 2026-11-28, I-064): a file
    /// without it reads as before, and a peer without it is written so.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fingerprint: Option<String>,
}

/// A peer that asks this node, bound on its first request.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct InboundPeer {
    /// The label of the client token it uses (`peer-<name>`).
    pub token_label: String,
    pub node_id: String,
    pub public_key: String,
    pub bound_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PeersFile {
    pub format: u32,
    #[serde(default)]
    pub peers: Vec<Peer>,
    #[serde(default)]
    pub inbound: Vec<InboundPeer>,
}

/// `peers.json` under a koteli home, readable by its owner only.
#[derive(Debug, Clone)]
pub struct PeerStore {
    path: PathBuf,
}

impl PeerStore {
    pub fn in_home(koteli_home: &Path) -> Self {
        Self {
            path: koteli_home.join(PEERS_FILE),
        }
    }

    pub fn load(&self) -> Result<PeersFile, String> {
        match std::fs::read_to_string(&self.path) {
            Ok(text) => {
                let file: PeersFile = serde_json::from_str(&text)
                    .map_err(|error| format!("{}: {error}", self.path.display()))?;
                if file.format != PEER_FORMAT {
                    return Err(format!(
                        "{}: format {} is not one this build reads",
                        self.path.display(),
                        file.format
                    ));
                }
                Ok(file)
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(PeersFile {
                format: PEER_FORMAT,
                ..PeersFile::default()
            }),
            Err(error) => Err(format!("{}: {error}", self.path.display())),
        }
    }

    pub fn save(&self, file: &PeersFile) -> Result<(), String> {
        use std::io::Write;
        if let Some(directory) = self.path.parent() {
            std::fs::create_dir_all(directory).map_err(|error| error.to_string())?;
        }
        let bytes = serde_json::to_vec_pretty(file).map_err(|error| error.to_string())?;
        let temporary = self
            .path
            .with_extension(format!("tmp-{}", uuid::Uuid::now_v7()));
        let mut options = std::fs::OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        let written = options
            .open(&temporary)
            .and_then(|mut out| {
                out.write_all(&bytes)?;
                out.sync_all()
            })
            .and_then(|()| std::fs::rename(&temporary, &self.path));
        written.map_err(|error| {
            if let Err(cleanup) = std::fs::remove_file(&temporary)
                && cleanup.kind() != std::io::ErrorKind::NotFound
            {
                tracing::warn!(path = %temporary.display(), %cleanup, "a temporary peers file was left behind");
            }
            format!("{}: {error}", self.path.display())
        })
    }

    /// The key bound to `token_label`, binding `request`'s on first use.
    ///
    /// WHY trust on first use: the token already proves the user handed it
    /// out; binding the first key that uses it keeps a stolen token from
    /// being used with another node's key afterwards.
    pub fn bind(
        &self,
        token_label: &str,
        request: &PeerRequest,
        now: DateTime<Utc>,
    ) -> Result<Option<String>, String> {
        let mut file = self.load()?;
        if let Some(bound) = file
            .inbound
            .iter()
            .find(|peer| peer.token_label == token_label)
        {
            return Ok(Some(bound.public_key.clone()));
        }
        file.inbound.push(InboundPeer {
            token_label: token_label.to_owned(),
            node_id: request.from_node.clone(),
            public_key: request.from_key.clone(),
            bound_at: now,
        });
        self.save(&file)?;
        Ok(None)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_peer_keeps_its_fingerprint_and_one_without_writes_no_field() {
        let peer = |fingerprint: Option<&str>| Peer {
            name: "b".into(),
            address: "10.0.0.5:42139".into(),
            token: "kt1_x".into(),
            node_id: "node-b".into(),
            public_key: "ab".into(),
            fingerprint: fingerprint.map(str::to_owned),
        };
        let pinned = serde_json::to_value(peer(Some("sha256:ab"))).unwrap();
        assert_eq!(pinned["fingerprint"], "sha256:ab");
        let plain = serde_json::to_value(peer(None)).unwrap();
        assert!(plain.get("fingerprint").is_none(), "{plain}");
        let older: Peer = serde_json::from_value(plain).unwrap();
        assert_eq!(older.fingerprint, None);
    }

    #[test]
    fn a_request_verifies_once_and_each_refusal_names_why() {
        let asker = NodeIdentity::ephemeral(0).unwrap();
        let now = Utc::now();
        let nonces = NonceLog::default();
        let request = PeerRequest::sign(
            &asker,
            "node-b",
            serde_json::json!({"description": "x"}),
            now,
        );

        assert_eq!(request.verify("node-b", None, now, &nonces), Ok(()));
        assert_eq!(
            request.verify("node-b", None, now, &nonces),
            Err(PeerRefusal::Replay(request.nonce.clone()))
        );
        let fresh = || {
            PeerRequest::sign(
                &asker,
                "node-b",
                serde_json::json!({"description": "x"}),
                now,
            )
        };
        let mut forged = fresh();
        forged.body = serde_json::json!({"description": "rm -rf"});
        assert_eq!(
            forged.verify("node-b", None, now, &nonces),
            Err(PeerRefusal::BadSignature)
        );
        assert_eq!(
            fresh().verify("node-c", None, now, &nonces),
            Err(PeerRefusal::OtherNode("node-b".into()))
        );
        let other = NodeIdentity::ephemeral(0).unwrap();
        assert_eq!(
            fresh().verify("node-b", Some(&other.public_key_hex()), now, &nonces),
            Err(PeerRefusal::OtherKey)
        );
        let late = now + chrono::Duration::seconds(MAX_AGE_SECS + 1);
        let old = fresh();
        assert_eq!(
            old.verify("node-b", None, late, &nonces),
            Err(PeerRefusal::Stale(old.issued_at))
        );
    }

    #[test]
    fn a_token_binds_its_first_key_and_the_file_is_private() {
        let home = tempfile::tempdir().unwrap();
        let store = PeerStore::in_home(home.path());
        let asker = NodeIdentity::ephemeral(0).unwrap();
        let request = PeerRequest::sign(&asker, "node-b", serde_json::json!({}), Utc::now());

        assert_eq!(
            store.bind("peer-a", &request, Utc::now()).unwrap(),
            None,
            "bound now"
        );
        assert_eq!(
            store.bind("peer-a", &request, Utc::now()).unwrap(),
            Some(asker.public_key_hex())
        );
        assert_eq!(store.load().unwrap().inbound[0].node_id, asker.node_id);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(home.path().join(PEERS_FILE))
                .unwrap()
                .permissions()
                .mode();
            assert_eq!(mode & 0o777, 0o600);
        }
    }
}
