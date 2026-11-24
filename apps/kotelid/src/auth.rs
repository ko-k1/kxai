//! The daemon's per-start client token and the file clients read it from.
//!
//! WHY: the daemon runs model-written code (task validation, agent shells)
//! for anyone who can talk to it. Loopback alone admits every local user and
//! every process; a secret only the daemon's own user can read limits it to
//! that user.

use std::fmt;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use tracing::warn;

/// Random bytes in a token.
///
/// WHY 32: 256 bits, beyond guessing over a loopback socket.
const TOKEN_BYTES: usize = 32;

/// A daemon's client token.
#[derive(Clone)]
pub struct AuthToken(String);

impl AuthToken {
    /// A fresh token from the operating system's secure random source.
    pub fn generate() -> Result<Self> {
        let mut bytes = [0_u8; TOKEN_BYTES];
        getrandom::fill(&mut bytes)
            .map_err(|error| anyhow::anyhow!("no secure random source: {error}"))?;
        Ok(Self(
            bytes.iter().map(|byte| format!("{byte:02x}")).collect(),
        ))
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
    token: AuthToken,
    clients: std::sync::Arc<crate::client_tokens::ClientTokens>,
}

impl Authenticator {
    pub fn new(
        token: AuthToken,
        clients: std::sync::Arc<crate::client_tokens::ClientTokens>,
    ) -> Self {
        Self { token, clients }
    }

    pub fn token(&self) -> &AuthToken {
        &self.token
    }

    pub fn clients(&self) -> &crate::client_tokens::ClientTokens {
        &self.clients
    }
}

/// The token file of a running daemon, removed when the daemon stops.
pub(crate) struct AuthTokenFile {
    path: PathBuf,
    token: AuthToken,
}

impl AuthTokenFile {
    /// Write `token` to `path`, readable by the daemon's user only.
    ///
    /// WHY those permissions: on Unix the directory is made 0700 and the file
    /// is created 0600 by the temporary-file writer; on Windows the file
    /// inherits the user profile's access list, which admits only that user
    /// and administrators.
    pub(crate) fn publish(path: PathBuf, token: AuthToken) -> Result<Self> {
        let parent = path.parent().unwrap_or_else(|| Path::new("."));
        std::fs::create_dir_all(parent)
            .with_context(|| format!("failed to create {}", parent.display()))?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(parent, std::fs::Permissions::from_mode(0o700))
                .with_context(|| format!("failed to restrict {}", parent.display()))?;
        }
        crate::endpoint::file::atomic_replace(&path, token.as_str().as_bytes())?;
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
