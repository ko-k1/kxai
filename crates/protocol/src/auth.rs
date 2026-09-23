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
