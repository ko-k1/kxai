//! Client tokens: named, expiring, revocable secrets a daemon accepts beside
//! its per-start token (ADR-0016 Decision 1).
//!
//! WHY a store of its own: the per-start token cannot expire or be revoked for
//! one client, and changes at every restart, so it cannot be handed to another
//! machine. A client token can, and the daemon keeps only a hash of it.

use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use anyhow::Context;
use koteli_protocol::{CLIENT_TOKEN_PREFIX, ClientTokenIssueResult, ClientTokenSummary};
use serde::{Deserialize, Serialize};
use tokio::sync::watch;
use tracing::warn;

/// The schema this build writes and reads.
const SCHEMA_VERSION: u32 = 1;
/// Random bytes in a token's id.
const ID_BYTES: usize = 8;
/// Random bytes in a token's secret.
///
/// WHY 32: 256 bits, as the per-start token, beyond guessing over a network.
const SECRET_BYTES: usize = 32;
/// The expiry when the caller names none.
pub const DEFAULT_EXPIRY: Duration = Duration::from_secs(30 * 24 * 60 * 60);
/// The longest expiry a token may have.
pub const MAX_EXPIRY: Duration = Duration::from_secs(365 * 24 * 60 * 60);
/// The longest label.
const MAX_LABEL_CHARS: usize = 64;
/// How old a token's recorded last use may be before an authentication
/// records it again.
///
/// WHY: recording it rewrites and syncs `clients.json` on the async runtime,
/// and one client command opens several connections; the listing shows the
/// minute.
const LAST_USED_PRECISION_MS: u64 = 60_000;

/// Why a token operation failed, in categories the RPC layer maps to codes.
#[derive(Debug)]
pub enum ClientTokenError {
    InvalidRequest(String),
    LabelTaken(String),
    NotFound(String),
    Unavailable(String),
}

impl std::fmt::Display for ClientTokenError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::InvalidRequest(message) => formatter.write_str(message),
            Self::LabelTaken(label) => {
                write!(
                    formatter,
                    "a client token named `{label}` exists; revoke it first"
                )
            }
            Self::NotFound(label) => write!(formatter, "no client token named `{label}`"),
            Self::Unavailable(reason) => {
                write!(formatter, "client tokens are unavailable: {reason}")
            }
        }
    }
}

impl std::error::Error for ClientTokenError {}

/// Who a client token says a connection is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClientIdentity {
    pub id: String,
    pub label: String,
}

/// What [`ClientTokens::authenticate`] decided.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ClientTokenCheck {
    Accepted(ClientIdentity),
    Expired,
    /// Unknown, revoked, malformed, or a wrong secret: one answer for all,
    /// so a caller learns nothing about which ids exist.
    Refused,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct StoredTokens {
    schema_version: u32,
    tokens: Vec<StoredToken>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct StoredToken {
    id: String,
    label: String,
    /// Hex of the `blake3` hash of the secret; never the secret.
    secret_blake3: String,
    created_at_unix_ms: u64,
    expires_at_unix_ms: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    last_used_at_unix_ms: Option<u64>,
}

impl StoredToken {
    fn summary(&self) -> ClientTokenSummary {
        ClientTokenSummary {
            id: self.id.clone(),
            label: self.label.clone(),
            created_at_unix_ms: self.created_at_unix_ms,
            expires_at_unix_ms: self.expires_at_unix_ms,
            last_used_at_unix_ms: self.last_used_at_unix_ms,
        }
    }
}

/// The file's identity when it was last read, to notice another daemon's
/// write without parsing on every check.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Stamp {
    modified: Option<SystemTime>,
    len: u64,
}

#[derive(Debug, Default)]
struct Cache {
    /// `None` until read; the stamp of a missing file is `None` inside.
    stamp: Option<Option<Stamp>>,
    tokens: StoredTokens,
}

/// The user's client tokens, kept in `~/.koteli/auth/clients.json`.
///
/// Every daemon of the user reads the same file, so a token opens each of
/// them; each re-reads it when its stamp changes.
pub struct ClientTokens {
    path: Option<PathBuf>,
    cache: Mutex<Cache>,
    /// Bumped on every revoke here, so this daemon's connections re-check at
    /// once instead of at their next periodic check.
    revoked: watch::Sender<u64>,
}

impl std::fmt::Debug for ClientTokens {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("ClientTokens")
            .field("path", &self.path)
            .finish_non_exhaustive()
    }
}

impl ClientTokens {
    /// Tokens kept at `path`; `None` (no home directory) accepts none.
    pub fn new(path: Option<PathBuf>) -> Self {
        Self {
            path,
            cache: Mutex::new(Cache::default()),
            revoked: watch::channel(0).0,
        }
    }

    /// Wakes when a token is revoked through this daemon.
    pub fn revocations(&self) -> watch::Receiver<u64> {
        self.revoked.subscribe()
    }

    /// Issue a token named `label` that expires after `expires_in`
    /// ([`DEFAULT_EXPIRY`] when `None`). The whole token is returned once.
    pub fn issue(
        &self,
        label: &str,
        expires_in: Option<Duration>,
        now_ms: u64,
    ) -> Result<ClientTokenIssueResult, ClientTokenError> {
        validate_label(label)?;
        let expires_in = expires_in.unwrap_or(DEFAULT_EXPIRY);
        if expires_in.is_zero() || expires_in > MAX_EXPIRY {
            return Err(ClientTokenError::InvalidRequest(format!(
                "a client token expires after 1 second to {} days",
                MAX_EXPIRY.as_secs() / 86_400
            )));
        }
        let path = self.path()?;
        let id = random_hex(ID_BYTES)?;
        let secret = random_hex(SECRET_BYTES)?;
        let mut cache = self.lock();
        let mut tokens = load(&path, &mut cache)?;
        // WHY prune here: an expired token can never authenticate again, and
        // its label should be free to reuse.
        tokens
            .tokens
            .retain(|token| token.expires_at_unix_ms > now_ms);
        if tokens.tokens.iter().any(|token| token.label == label) {
            return Err(ClientTokenError::LabelTaken(label.to_owned()));
        }
        let stored = StoredToken {
            id: id.clone(),
            label: label.to_owned(),
            secret_blake3: blake3::hash(secret.as_bytes()).to_hex().to_string(),
            created_at_unix_ms: now_ms,
            expires_at_unix_ms: now_ms
                .saturating_add(u64::try_from(expires_in.as_millis()).unwrap_or(u64::MAX)),
            last_used_at_unix_ms: None,
        };
        let summary = stored.summary();
        tokens.tokens.push(stored);
        save(&path, &mut cache, tokens)?;
        Ok(ClientTokenIssueResult {
            token: format!("{CLIENT_TOKEN_PREFIX}{id}_{secret}"),
            summary,
            remote: None,
        })
    }

    /// Every stored token, soonest to expire first; expired ones included
    /// until the next issue prunes them.
    pub fn list(&self) -> Result<Vec<ClientTokenSummary>, ClientTokenError> {
        let path = self.path()?;
        let mut cache = self.lock();
        refresh(&path, &mut cache)?;
        let mut summaries: Vec<_> = cache
            .tokens
            .tokens
            .iter()
            .map(StoredToken::summary)
            .collect();
        summaries.sort_by_key(|summary| summary.expires_at_unix_ms);
        Ok(summaries)
    }

    /// Remove the token named `label`; this daemon's connections using it
    /// close at once, other daemons' at their next check.
    pub fn revoke(&self, label: &str) -> Result<ClientTokenSummary, ClientTokenError> {
        let path = self.path()?;
        let mut cache = self.lock();
        let mut tokens = load(&path, &mut cache)?;
        let Some(index) = tokens.tokens.iter().position(|token| token.label == label) else {
            return Err(ClientTokenError::NotFound(label.to_owned()));
        };
        let removed = tokens.tokens.remove(index);
        save(&path, &mut cache, tokens)?;
        drop(cache);
        self.revoked.send_modify(|generation| *generation += 1);
        Ok(removed.summary())
    }

    /// Check a token a connection sent; on success record when it was used,
    /// to the minute.
    pub fn authenticate(&self, candidate: &str, now_ms: u64) -> ClientTokenCheck {
        let Some((id, secret)) = parse(candidate) else {
            return ClientTokenCheck::Refused;
        };
        let Ok(path) = self.path() else {
            return ClientTokenCheck::Refused;
        };
        let mut cache = self.lock();
        if let Err(error) = refresh(&path, &mut cache) {
            // WHY refuse: a file that cannot be read cannot vouch for anyone.
            warn!("refusing a client token: {error}");
            return ClientTokenCheck::Refused;
        }
        let Some(token) = cache.tokens.tokens.iter().find(|token| token.id == id) else {
            return ClientTokenCheck::Refused;
        };
        let Ok(expected) = blake3::Hash::from_hex(&token.secret_blake3) else {
            return ClientTokenCheck::Refused;
        };
        // WHY `Hash` equality: it compares in constant time, so timing does
        // not leak how much of a guess was right.
        if expected != blake3::hash(secret.as_bytes()) {
            return ClientTokenCheck::Refused;
        }
        if token.expires_at_unix_ms <= now_ms {
            return ClientTokenCheck::Expired;
        }
        let identity = ClientIdentity {
            id: token.id.clone(),
            label: token.label.clone(),
        };
        let recorded_lately = token
            .last_used_at_unix_ms
            .is_some_and(|last| now_ms.saturating_sub(last) < LAST_USED_PRECISION_MS);
        if recorded_lately {
            return ClientTokenCheck::Accepted(identity);
        }
        let mut tokens = cache.tokens.clone();
        if let Some(token) = tokens.tokens.iter_mut().find(|token| token.id == id) {
            token.last_used_at_unix_ms = Some(now_ms);
        }
        // WHY only a warning: when it was last used is for the user's
        // listing; failing to record it must not lock a client out.
        if let Err(error) = save(&path, &mut cache, tokens) {
            warn!(label = %identity.label, "failed to record a client token's use: {error}");
        }
        ClientTokenCheck::Accepted(identity)
    }

    /// Whether the token `id` still exists and has not expired; re-reads the
    /// file when another daemon changed it.
    pub fn still_valid(&self, id: &str, now_ms: u64) -> bool {
        let Ok(path) = self.path() else {
            return false;
        };
        let mut cache = self.lock();
        match refresh(&path, &mut cache) {
            Ok(()) => cache
                .tokens
                .tokens
                .iter()
                .any(|token| token.id == id && token.expires_at_unix_ms > now_ms),
            Err(error) => {
                warn!("closing client-token connections: {error}");
                false
            }
        }
    }

    fn path(&self) -> Result<PathBuf, ClientTokenError> {
        self.path
            .clone()
            .ok_or_else(|| ClientTokenError::Unavailable("no home directory".into()))
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Cache> {
        // WHY recover: the cache is re-read from the file, so a panic while
        // it was held leaves nothing a reload does not repair.
        self.cache.lock().unwrap_or_else(|poisoned| {
            let mut cache = poisoned.into_inner();
            cache.stamp = None;
            cache
        })
    }
}

/// Milliseconds since the Unix epoch.
pub fn now_unix_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|elapsed| u64::try_from(elapsed.as_millis()).unwrap_or(u64::MAX))
        .unwrap_or(0)
}

fn validate_label(label: &str) -> Result<(), ClientTokenError> {
    let valid_chars = label
        .chars()
        .all(|character| character.is_ascii_alphanumeric() || "._-".contains(character));
    if label.is_empty() || label.chars().count() > MAX_LABEL_CHARS || !valid_chars {
        return Err(ClientTokenError::InvalidRequest(format!(
            "a client token's name is 1 to {MAX_LABEL_CHARS} of A-Z a-z 0-9 . _ -"
        )));
    }
    Ok(())
}

fn parse(candidate: &str) -> Option<(&str, &str)> {
    let rest = candidate.strip_prefix(CLIENT_TOKEN_PREFIX)?;
    let (id, secret) = rest.split_once('_')?;
    (!id.is_empty() && !secret.is_empty()).then_some((id, secret))
}

fn random_hex(bytes: usize) -> Result<String, ClientTokenError> {
    crate::auth::random_hex(bytes)
        .map_err(|error| ClientTokenError::Unavailable(format!("no secure random source: {error}")))
}

fn stamp(path: &Path) -> Result<Option<Stamp>, ClientTokenError> {
    match std::fs::metadata(path) {
        Ok(metadata) => Ok(Some(Stamp {
            modified: metadata.modified().ok(),
            len: metadata.len(),
        })),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(ClientTokenError::Unavailable(format!(
            "cannot read {}: {error}",
            path.display()
        ))),
    }
}

/// The stored tokens to change and [`save`]: a copy, so a failed save
/// leaves the cache as the file is.
fn load(path: &Path, cache: &mut Cache) -> Result<StoredTokens, ClientTokenError> {
    refresh(path, cache)?;
    Ok(cache.tokens.clone())
}

/// Bring `cache` up to date with the file, re-reading it only when it
/// changed since.
fn refresh(path: &Path, cache: &mut Cache) -> Result<(), ClientTokenError> {
    let current = stamp(path)?;
    if cache.stamp == Some(current) {
        return Ok(());
    }
    let tokens = match current {
        None => StoredTokens {
            schema_version: SCHEMA_VERSION,
            tokens: Vec::new(),
        },
        Some(_) => {
            let bytes = std::fs::read(path).map_err(|error| {
                ClientTokenError::Unavailable(format!("cannot read {}: {error}", path.display()))
            })?;
            let tokens: StoredTokens = serde_json::from_slice(&bytes).map_err(|error| {
                ClientTokenError::Unavailable(format!("{} is not valid: {error}", path.display()))
            })?;
            // WHY refuse a newer schema: rewriting it would drop what this
            // build does not know.
            if tokens.schema_version != SCHEMA_VERSION {
                return Err(ClientTokenError::Unavailable(format!(
                    "{} has schema version {}; this daemon reads {SCHEMA_VERSION}",
                    path.display(),
                    tokens.schema_version
                )));
            }
            tokens
        }
    };
    cache.stamp = Some(current);
    cache.tokens = tokens;
    Ok(())
}

fn save(path: &Path, cache: &mut Cache, tokens: StoredTokens) -> Result<(), ClientTokenError> {
    write(path, &tokens).map_err(|error| ClientTokenError::Unavailable(format!("{error:#}")))?;
    cache.stamp = Some(stamp(path)?);
    cache.tokens = tokens;
    Ok(())
}

/// Write the file readable by the user only, as the per-start token is.
fn write(path: &Path, tokens: &StoredTokens) -> anyhow::Result<()> {
    let bytes = serde_json::to_vec_pretty(tokens).context("failed to encode client tokens")?;
    crate::endpoint::file::write_private(path, &bytes)
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOW: u64 = 1_764_000_000_000;

    fn store() -> (tempfile::TempDir, ClientTokens) {
        let home = tempfile::tempdir().unwrap();
        let tokens = ClientTokens::new(Some(home.path().join("auth").join("clients.json")));
        (home, tokens)
    }

    #[test]
    fn an_issued_token_authenticates_until_it_expires() {
        let (_home, tokens) = store();
        let issued = tokens
            .issue("laptop", Some(Duration::from_secs(60)), NOW)
            .unwrap();

        assert!(issued.token.starts_with("kt1_"));
        assert_eq!(
            tokens.authenticate(&issued.token, NOW + 1_000),
            ClientTokenCheck::Accepted(ClientIdentity {
                id: issued.summary.id.clone(),
                label: "laptop".into(),
            })
        );
        assert_eq!(
            tokens.list().unwrap()[0].last_used_at_unix_ms,
            Some(NOW + 1_000)
        );
        assert_eq!(
            tokens.authenticate(&issued.token, NOW + 60_000),
            ClientTokenCheck::Expired
        );
        assert!(!tokens.still_valid(&issued.summary.id, NOW + 60_000));
    }

    /// Recording a use rewrites and syncs the file, and one client command
    /// opens several connections; the listing shows the minute.
    #[test]
    fn a_tokens_use_is_recorded_at_most_once_a_minute() {
        let (home, tokens) = store();
        let path = home.path().join("auth").join("clients.json");
        let issued = tokens.issue("laptop", None, NOW).unwrap();
        let last_used = || tokens.list().unwrap()[0].last_used_at_unix_ms;

        assert!(matches!(
            tokens.authenticate(&issued.token, NOW + 1_000),
            ClientTokenCheck::Accepted(_)
        ));
        assert_eq!(last_used(), Some(NOW + 1_000));
        let written = std::fs::read(&path).unwrap();

        assert!(matches!(
            tokens.authenticate(&issued.token, NOW + 59_000),
            ClientTokenCheck::Accepted(_)
        ));
        assert_eq!(last_used(), Some(NOW + 1_000), "rewritten within a minute");
        assert_eq!(std::fs::read(&path).unwrap(), written);

        assert!(matches!(
            tokens.authenticate(&issued.token, NOW + 61_000),
            ClientTokenCheck::Accepted(_)
        ));
        assert_eq!(last_used(), Some(NOW + 61_000));
    }

    #[test]
    fn a_wrong_secret_or_malformed_token_is_refused() {
        let (_home, tokens) = store();
        let issued = tokens.issue("laptop", None, NOW).unwrap();
        let mut wrong = issued.token.clone();
        wrong.pop();
        wrong.push(if issued.token.ends_with('0') {
            '1'
        } else {
            '0'
        });

        for candidate in [
            wrong.as_str(),
            "kt1_",
            "kt1__secret",
            "not-a-client-token",
            &format!("kt1_{}_", issued.summary.id),
        ] {
            assert_eq!(
                tokens.authenticate(candidate, NOW),
                ClientTokenCheck::Refused,
                "{candidate}"
            );
        }
    }

    #[test]
    fn a_revoked_token_is_refused_and_wakes_connections() {
        let (_home, tokens) = store();
        let issued = tokens.issue("laptop", None, NOW).unwrap();
        let revocations = tokens.revocations();

        let revoked = tokens.revoke("laptop").unwrap();

        assert_eq!(revoked.id, issued.summary.id);
        assert!(revocations.has_changed().unwrap());
        assert_eq!(
            tokens.authenticate(&issued.token, NOW),
            ClientTokenCheck::Refused
        );
        assert!(!tokens.still_valid(&issued.summary.id, NOW));
        assert!(matches!(
            tokens.revoke("laptop"),
            Err(ClientTokenError::NotFound(_))
        ));
    }

    #[test]
    fn another_daemons_revoke_is_seen_through_the_file() {
        let (home, tokens) = store();
        let issued = tokens.issue("laptop", None, NOW).unwrap();
        assert!(tokens.still_valid(&issued.summary.id, NOW));

        let other = ClientTokens::new(Some(home.path().join("auth").join("clients.json")));
        other.revoke("laptop").unwrap();

        assert!(!tokens.still_valid(&issued.summary.id, NOW));
    }

    #[test]
    fn the_file_keeps_only_a_hash_and_is_private() {
        let (home, tokens) = store();
        let issued = tokens.issue("laptop", None, NOW).unwrap();
        let path = home.path().join("auth").join("clients.json");
        let text = std::fs::read_to_string(&path).unwrap();
        let secret = issued.token.rsplit('_').next().unwrap();

        assert!(!text.contains(secret), "{text}");
        assert!(text.contains("\"schema_version\": 1"), "{text}");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&path).unwrap().permissions().mode();
            assert_eq!(mode & 0o077, 0, "{mode:o}");
        }
    }

    #[test]
    fn labels_and_expiries_are_checked() {
        let (_home, tokens) = store();
        tokens.issue("laptop", None, NOW).unwrap();

        assert!(matches!(
            tokens.issue("laptop", None, NOW),
            Err(ClientTokenError::LabelTaken(_))
        ));
        for label in ["", "has space", "a/b", &"x".repeat(65)] {
            assert!(
                matches!(
                    tokens.issue(label, None, NOW),
                    Err(ClientTokenError::InvalidRequest(_))
                ),
                "{label:?}"
            );
        }
        for expiry in [Duration::ZERO, MAX_EXPIRY + Duration::from_secs(1)] {
            assert!(matches!(
                tokens.issue("other", Some(expiry), NOW),
                Err(ClientTokenError::InvalidRequest(_))
            ));
        }
        // An expired token's label is free again.
        tokens
            .issue("short", Some(Duration::from_secs(1)), NOW)
            .unwrap();
        tokens.issue("short", None, NOW + 2_000).unwrap();
    }

    #[test]
    fn a_newer_or_broken_file_refuses_everyone_and_is_never_rewritten() {
        let home = tempfile::tempdir().unwrap();
        let path = home.path().join("auth").join("clients.json");
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        for contents in [r#"{"schema_version":2,"tokens":[]}"#, "not json"] {
            std::fs::write(&path, contents).unwrap();
            let tokens = ClientTokens::new(Some(path.clone()));

            assert!(matches!(
                tokens.issue("laptop", None, NOW),
                Err(ClientTokenError::Unavailable(_))
            ));
            assert_eq!(
                tokens.authenticate("kt1_ab_cd", NOW),
                ClientTokenCheck::Refused
            );
            assert_eq!(std::fs::read_to_string(&path).unwrap(), contents);
        }
    }

    #[test]
    fn without_a_home_no_token_is_accepted() {
        let tokens = ClientTokens::new(None);
        assert!(matches!(
            tokens.issue("laptop", None, NOW),
            Err(ClientTokenError::Unavailable(_))
        ));
        assert_eq!(
            tokens.authenticate("kt1_ab_cd", NOW),
            ClientTokenCheck::Refused
        );
    }
}
