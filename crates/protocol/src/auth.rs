//! Client authentication for the daemon's TCP protocol.

use std::fmt;

use serde::{Deserialize, Serialize};

/// Parameters of [`crate::RpcMethod::Authenticate`], the first request on
/// every connection.
///
/// WHY a first request, not an envelope field: one check per connection
/// keeps the secret off every later frame and out of request logs.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AuthenticateParams {
    /// The daemon's per-start token, read from the user's token file.
    pub token: String,
}

impl fmt::Debug for AuthenticateParams {
    // WHY by hand: a derived `Debug` would print the secret into logs.
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("AuthenticateParams")
            .field("token", &"<redacted>")
            .finish()
    }
}

/// A daemon's client token as a client holds it.
///
/// WHY its own type: it rides on [`crate::DaemonEndpoint`] to every socket a
/// client opens, and must never be serialized with the endpoint or printed.
#[derive(Clone, PartialEq, Eq)]
pub struct ClientToken(String);

impl ClientToken {
    pub fn new(token: impl Into<String>) -> Self {
        Self(token.into())
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Debug for ClientToken {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("ClientToken(<redacted>)")
    }
}

/// Result of a successful [`crate::RpcMethod::Authenticate`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AuthenticateResult {
    pub authenticated: bool,
}

/// The prefix of every client token (ADR-0016): `kt1_<id>_<secret>`.
pub const CLIENT_TOKEN_PREFIX: &str = "kt1_";

/// Parameters of [`crate::RpcMethod::ClientTokenIssue`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ClientTokenIssueParams {
    /// The name the token is listed, revoked, and shown by: 1 to 64 of
    /// `A-Z a-z 0-9 . _ -`, unique among the daemon's tokens.
    pub label: String,
    /// Seconds until the token expires; the daemon's default (30 days)
    /// when absent, and at most 365 days.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expires_in_secs: Option<u64>,
}

/// One client token as the daemon lists it; never its secret.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ClientTokenSummary {
    pub id: String,
    pub label: String,
    pub created_at_unix_ms: u64,
    pub expires_at_unix_ms: u64,
    /// When a connection last authenticated with it; absent until then.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_used_at_unix_ms: Option<u64>,
}

/// How a daemon's remote TLS listener is reached (ADR-0016 Decision 4).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RemoteListenerInfo {
    /// The address it binds, as `[remote] listen` names it.
    pub listen: String,
    /// `sha256:<hex>` of its certificate, which a client pins.
    pub tls_fingerprint: String,
}

/// Result of [`crate::RpcMethod::ClientTokenIssue`]: the token, shown once.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ClientTokenIssueResult {
    /// The whole token, `kt1_<id>_<secret>`; the daemon keeps only a hash
    /// of the secret, so it cannot be shown again.
    pub token: String,
    pub summary: ClientTokenSummary,
    /// The remote TLS listener, when `[remote] listen` started one; older
    /// daemons and daemons without it send none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub remote: Option<RemoteListenerInfo>,
}

impl fmt::Debug for ClientTokenIssueResult {
    // WHY by hand: a derived `Debug` would print the secret into logs.
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("ClientTokenIssueResult")
            .field("token", &"<redacted>")
            .field("summary", &self.summary)
            .field("remote", &self.remote)
            .finish()
    }
}

/// Result of [`crate::RpcMethod::ClientTokenList`], soonest to expire first.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ClientTokenListResult {
    pub tokens: Vec<ClientTokenSummary>,
}

/// Parameters of [`crate::RpcMethod::ClientTokenRevoke`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ClientTokenRevokeParams {
    pub label: String,
}

/// Result of [`crate::RpcMethod::ClientTokenRevoke`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ClientTokenRevokeResult {
    /// The token removed.
    pub revoked: ClientTokenSummary,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn debug_output_never_shows_the_token() {
        let params = AuthenticateParams {
            token: "secret-token-value".into(),
        };

        let debug = format!("{params:?}");

        assert!(!debug.contains("secret-token-value"), "{debug}");
        assert!(debug.contains("<redacted>"));
        assert!(!format!("{:?}", ClientToken::new("secret-token-value")).contains("secret"));
        let issued = ClientTokenIssueResult {
            token: "kt1_abc_secret-token-value".into(),
            summary: ClientTokenSummary {
                id: "abc".into(),
                label: "laptop".into(),
                created_at_unix_ms: 1,
                expires_at_unix_ms: 2,
                last_used_at_unix_ms: None,
            },
            remote: None,
        };
        let debug = format!("{issued:?}");
        assert!(!debug.contains("secret-token-value"), "{debug}");
        assert!(debug.contains("laptop"), "{debug}");
    }

    #[test]
    fn an_endpoint_never_serializes_its_token() {
        let mut endpoint = crate::DaemonEndpoint::loopback(42137);
        endpoint.auth_token = Some(ClientToken::new("secret-token-value"));

        let json = serde_json::to_string(&endpoint).unwrap();
        let debug = format!("{endpoint:?}");

        assert!(!json.contains("secret-token-value"), "{json}");
        assert!(!debug.contains("secret-token-value"), "{debug}");
        let back: crate::DaemonEndpoint = serde_json::from_str(&json).unwrap();
        assert_eq!(back.auth_token, None);
    }
}
