//! The daemon's per-start client token and the file clients read it from.
//!
//! WHY: the daemon runs model-written code (task validation, agent shells)
//! for anyone who can talk to it. Loopback alone admits every local user and
//! every process; a secret only the daemon's own user can read limits it to
//! that user.

use std::fmt;
use std::path::PathBuf;

use anyhow::Result;
use tracing::warn;

/// Random bytes in a token.
///
/// WHY 32: 256 bits, beyond guessing over a loopback socket.
const TOKEN_BYTES: usize = 32;

/// `bytes` as lowercase hex.
pub(crate) fn hex(bytes: &[u8]) -> String {
    const DIGITS: &[u8; 16] = b"0123456789abcdef";
    bytes
        .iter()
        .flat_map(|byte| {
            [
                char::from(DIGITS[usize::from(byte >> 4)]),
                char::from(DIGITS[usize::from(byte & 0x0f)]),
            ]
        })
        .collect()
}

/// `len` bytes from the operating system's secure random source, as hex.
pub(crate) fn random_hex(len: usize) -> std::result::Result<String, getrandom::Error> {
    let mut bytes = vec![0_u8; len];
    getrandom::fill(&mut bytes)?;
    Ok(hex(&bytes))
}

/// A daemon's client token.
#[derive(Clone)]
pub struct AuthToken(String);

impl AuthToken {
    /// A fresh token from the operating system's secure random source.
    pub fn generate() -> Result<Self> {
        random_hex(TOKEN_BYTES)
            .map(Self)
            .map_err(|error| anyhow::anyhow!("no secure random source: {error}"))
    }

    /// A known token, for tests that drive the daemon's controllers.
    #[cfg(test)]
    pub(crate) fn fixed(token: &str) -> Self {
        Self(token.to_owned())
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// Whether `candidate` is this token.
    ///
    /// WHY constant time: a comparison that stops at the first differing
    /// byte leaks, through timing, how much of a guess was right.
    pub fn matches(&self, candidate: &str) -> bool {
        let (expected, candidate) = (self.0.as_bytes(), candidate.as_bytes());
        expected.len() == candidate.len()
            && expected
                .iter()
                .zip(candidate)
                .fold(0_u8, |difference, (left, right)| {
                    difference | (left ^ right)
                })
                == 0
    }
}

impl fmt::Debug for AuthToken {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("AuthToken(<redacted>)")
    }
}

/// What a TCP connection may authenticate with: the per-start token, or a
/// client token (ADR-0016). Cheap to clone; every connection holds one.
#[derive(Clone, Debug)]
pub struct Authenticator {
    /// `None` on the remote listener, which takes client tokens only.
    token: Option<AuthToken>,
    clients: std::sync::Arc<crate::client_tokens::ClientTokens>,
    /// The remote listener's cap on authenticated connections.
    remote_slots: Option<std::sync::Arc<RemoteSlots>>,
    /// The remote listener, as `koteli-cli pair` tells a client to reach it.
    remote_listener: Option<koteli_protocol::RemoteListenerInfo>,
}

impl Authenticator {
    /// The loopback listener: the per-start token or a client token.
    pub fn new(
        token: AuthToken,
        clients: std::sync::Arc<crate::client_tokens::ClientTokens>,
    ) -> Self {
        Self {
            token: Some(token),
            clients,
            remote_slots: None,
            remote_listener: None,
        }
    }

    /// The remote TLS listener: client tokens only, at most `max_clients`
    /// authenticated connections at once.
    pub fn remote(
        clients: std::sync::Arc<crate::client_tokens::ClientTokens>,
        max_clients: usize,
    ) -> Self {
        Self {
            token: None,
            clients,
            remote_slots: Some(std::sync::Arc::new(RemoteSlots::new(max_clients))),
            remote_listener: None,
        }
    }

    /// Tell token issuers how the remote listener is reached.
    pub fn with_remote_listener(mut self, listener: koteli_protocol::RemoteListenerInfo) -> Self {
        self.remote_listener = Some(listener);
        self
    }

    pub fn token(&self) -> Option<&AuthToken> {
        self.token.as_ref()
    }

    pub fn clients(&self) -> &crate::client_tokens::ClientTokens {
        &self.clients
    }

    pub(crate) fn remote_slots(&self) -> Option<&std::sync::Arc<RemoteSlots>> {
        self.remote_slots.as_ref()
    }

    pub(crate) fn remote_listener(&self) -> Option<&koteli_protocol::RemoteListenerInfo> {
        self.remote_listener.as_ref()
    }
}

/// The remote listener's cap: at most `capacity` distinct client tokens
/// connected at once (ADR-0016 Decision 4, as amended 2026-11-24).
///
/// WHY tokens, not connections: one client opens several connections (a
/// request socket, an event subscription, a stream per chat), so counting
/// connections let a single `koteli-cli ask` refuse itself under a cap of 1.
#[derive(Debug)]
pub struct RemoteSlots {
    capacity: usize,
    /// Open connections per client token id.
    connected: std::sync::Mutex<std::collections::HashMap<String, usize>>,
}

impl RemoteSlots {
    pub fn new(capacity: usize) -> Self {
        Self {
            capacity,
            connected: std::sync::Mutex::new(std::collections::HashMap::new()),
        }
    }

    pub fn capacity(&self) -> usize {
        self.capacity
    }

    /// A slot for one connection of token `id`: shared with the token's
    /// other connections, or a new one while fewer than `capacity` tokens
    /// are connected. `None` when the cap is reached.
    pub fn acquire(self: &std::sync::Arc<Self>, id: &str) -> Option<RemoteSlot> {
        let mut connected = self
            .connected
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if !connected.contains_key(id) && connected.len() >= self.capacity {
            return None;
        }
        *connected.entry(id.to_owned()).or_insert(0) += 1;
        Some(RemoteSlot {
            slots: self.clone(),
            id: id.to_owned(),
        })
    }
}

/// One connection's share of a token's slot; dropping it leaves.
#[derive(Debug)]
pub struct RemoteSlot {
    slots: std::sync::Arc<RemoteSlots>,
    id: String,
}

impl Drop for RemoteSlot {
    fn drop(&mut self) {
        let mut connected = self
            .slots
            .connected
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        // INVARIANT: every slot incremented this entry once.
        if let Some(count) = connected.get_mut(&self.id) {
            *count -= 1;
            if *count == 0 {
                connected.remove(&self.id);
            }
        }
    }
}

/// The token file of a running daemon, removed when the daemon stops.
pub(crate) struct AuthTokenFile {
    path: PathBuf,
    token: AuthToken,
}

impl AuthTokenFile {
    /// Write `token` to `path`, readable by the daemon's user only.
    pub(crate) fn publish(path: PathBuf, token: AuthToken) -> Result<Self> {
        crate::endpoint::file::write_private(&path, token.as_str().as_bytes())?;
        Ok(Self { path, token })
    }

    pub(crate) fn token(&self) -> &AuthToken {
        &self.token
    }
}

impl Drop for AuthTokenFile {
    fn drop(&mut self) {
        // WHY only our own: a daemon restarted on the same port writes its
        // token before this one exits, and must keep it.
        match std::fs::read_to_string(&self.path) {
            Ok(contents) if self.token.matches(contents.trim()) => {
                if let Err(error) = std::fs::remove_file(&self.path) {
                    warn!(path = %self.path.display(), "failed to remove daemon token: {error}");
                }
            }
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hex_spells_each_byte_as_two_lowercase_digits() {
        assert_eq!(hex(&[0x00, 0x0f, 0xa5, 0xff]), "000fa5ff");
        assert_eq!(hex(&[]), "");
        let token = AuthToken::generate().unwrap();
        assert_eq!(token.as_str().len(), TOKEN_BYTES * 2);
        assert!(token.as_str().bytes().all(|byte| byte.is_ascii_hexdigit()));
    }

    #[test]
    fn remote_slots_count_tokens_not_connections() {
        let slots = std::sync::Arc::new(RemoteSlots::new(1));

        let first = slots.acquire("laptop").expect("a first token");
        let second_connection = slots
            .acquire("laptop")
            .expect("the same token shares its slot");
        assert!(
            slots.acquire("desk").is_none(),
            "a second token is past the cap"
        );

        drop(first);
        assert!(
            slots.acquire("desk").is_none(),
            "laptop still has a connection"
        );
        drop(second_connection);
        assert!(slots.acquire("desk").is_some(), "laptop left, so desk fits");
    }

    #[test]
    fn tokens_are_random_hex_of_the_intended_length() {
        let first = AuthToken::generate().unwrap();
        let second = AuthToken::generate().unwrap();

        assert_eq!(first.as_str().len(), TOKEN_BYTES * 2);
        assert!(
            first
                .as_str()
                .chars()
                .all(|character| character.is_ascii_hexdigit())
        );
        assert_ne!(first.as_str(), second.as_str());
    }

    #[test]
    fn only_the_exact_token_matches() {
        let token = AuthToken::fixed("abcdef");

        assert!(token.matches("abcdef"));
        for wrong in ["", "abcde", "abcdeg", "abcdef0", "ABCDEF"] {
            assert!(!token.matches(wrong), "{wrong:?}");
        }
        assert!(!format!("{token:?}").contains("abcdef"));
    }

    #[test]
    fn the_token_file_holds_the_token_and_leaves_with_its_daemon_only() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("auth").join("42137.token");

        let file = AuthTokenFile::publish(path.clone(), AuthToken::fixed("first")).unwrap();
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "first");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&path).unwrap().permissions().mode();
            assert_eq!(mode & 0o077, 0, "{mode:o}");
        }
        drop(file);
        assert!(!path.exists());

        // A replacement daemon's token survives the old daemon's exit.
        let old = AuthTokenFile::publish(path.clone(), AuthToken::fixed("old")).unwrap();
        let _new = AuthTokenFile::publish(path.clone(), AuthToken::fixed("new")).unwrap();
        drop(old);
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "new");
    }
}
