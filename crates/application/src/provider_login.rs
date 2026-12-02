//! Logging in to a model provider: the rules `koteli-cli login` and the
//! TUI's `/login` share (I-082 S6, S8b).
//!
//! A login stores a provider's key or base URL in `credentials.json` under a
//! `.koteli` directory; the daemon reads it when it resolves its provider and
//! at each `model.list` and named-model turn.

use std::path::Path;

use koteli_infrastructure::model::provider::{
    CredentialStore, PROVIDER_PRESETS, provider_defaults,
};
use koteli_shared::config_dir;

/// A provider koteli knows how to call without being told where.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KnownProvider {
    pub name: String,
    /// Whether a login needs an API key.
    pub needs_key: bool,
    pub default_base_url: String,
}

/// A stored login, never its key.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LoggedIn {
    pub provider: String,
    pub has_key: bool,
    pub base_url: Option<String>,
}

/// Why a login was refused or could not be kept.
#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum LoginError {
    #[error("name a provider")]
    NoProvider,
    #[error("'mock' is the offline provider and needs no login")]
    Mock,
    #[error("'{0}' is not a known provider; give its OpenAI-compatible server's base URL")]
    UnknownWithoutBaseUrl(String),
    #[error("'{0}' needs an API key")]
    KeyNeeded(String),
    #[error("not logged in to '{0}'")]
    NotLoggedIn(String),
    #[error("{0}")]
    Store(String),
}

/// The presets, by name.
pub fn known_providers() -> Vec<KnownProvider> {
    let mut known: Vec<KnownProvider> = PROVIDER_PRESETS
        .iter()
        .map(|(name, defaults)| KnownProvider {
            name: (*name).to_owned(),
            needs_key: defaults.needs_key,
            default_base_url: defaults.base_url.to_owned(),
        })
        .collect();
    known.sort_by(|a, b| a.name.cmp(&b.name));
    known
}

/// Whether logging in to `provider` needs a key, or why it is refused.
pub fn key_needed(provider: &str, base_url: Option<&str>) -> Result<bool, LoginError> {
    let provider = provider.trim();
    if provider.is_empty() {
        return Err(LoginError::NoProvider);
    }
    if provider == "mock" {
        return Err(LoginError::Mock);
    }
    match provider_defaults(provider) {
        Some(defaults) => Ok(defaults.needs_key),
        // WHY a base URL for any other name: without a preset koteli cannot
        // know where the server is, and calls it as OpenAI-compatible.
        None if base_url.is_some_and(|url| !url.trim().is_empty()) => Ok(true),
        None => Err(LoginError::UnknownWithoutBaseUrl(provider.to_owned())),
    }
}

/// Store a login in `store`, refusing a preset that needs a key without one.
pub fn login_into(
    store: &mut CredentialStore,
    provider: &str,
    key: Option<&str>,
    base_url: Option<&str>,
) -> Result<(), LoginError> {
    let needs_key = key_needed(provider, base_url)?;
    let key = key.map(str::trim).filter(|key| !key.is_empty());
    // WHY only a preset: a custom OpenAI-compatible server may take no key.
    if needs_key && key.is_none() && provider_defaults(provider.trim()).is_some() {
        return Err(LoginError::KeyNeeded(provider.trim().to_owned()));
    }
    let base_url = base_url.map(|url| with_api_path(provider.trim(), url));
    store.login(provider, key, base_url.as_deref());
    Ok(())
}

/// `url` with `/v1` when it names only a server (no path) and `provider` is
/// called as OpenAI-compatible; any other URL as given.
///
/// WHY (I-083 R7): LM Studio, Ollama, and other OpenAI-compatible servers
/// serve their API under `/v1`; a login of `http://host:1234` listed no
/// models and said nothing. Anthropic and Gemini have their own paths.
fn with_api_path(provider: &str, url: &str) -> String {
    let url = url.trim();
    if matches!(provider, "anthropic" | "gemini") {
        return url.to_owned();
    }
    let Some((scheme, rest)) = url.split_once("://") else {
        return url.to_owned();
    };
    let server = rest.trim_end_matches('/');
    if server.is_empty() || server.contains('/') {
        return url.to_owned();
    }
    format!("{scheme}://{server}/v1")
}

/// What `store` holds, without keys.
pub fn logged_in_from(store: &CredentialStore) -> Vec<LoggedIn> {
    store
        .providers
        .iter()
        .map(|(provider, stored)| LoggedIn {
            provider: provider.clone(),
            has_key: stored.api_key.is_some(),
            base_url: stored.base_url.clone(),
        })
        .collect()
}

/// The logins kept in `koteli_dir`.
pub fn logged_in_in(koteli_dir: &Path) -> Result<Vec<LoggedIn>, LoginError> {
    Ok(logged_in_from(&load(koteli_dir)?))
}

/// Log in to `provider` in `koteli_dir`'s store.
pub fn login_in(
    koteli_dir: &Path,
    provider: &str,
    key: Option<&str>,
    base_url: Option<&str>,
) -> Result<(), LoginError> {
    let mut store = load(koteli_dir)?;
    login_into(&mut store, provider, key, base_url)?;
    store
        .save_in(koteli_dir)
        .map_err(|error| LoginError::Store(error.to_string()))
}

/// Forget `provider` in `koteli_dir`'s store.
pub fn logout_in(koteli_dir: &Path, provider: &str) -> Result<(), LoginError> {
    let mut store = load(koteli_dir)?;
    if !store.logout(provider) {
        return Err(LoginError::NotLoggedIn(provider.trim().to_owned()));
    }
    store
        .save_in(koteli_dir)
        .map_err(|error| LoginError::Store(error.to_string()))
}

/// The user's `~/.koteli`, where the daemon reads logins.
pub fn user_koteli_dir() -> Result<std::path::PathBuf, LoginError> {
    config_dir::home().ok_or_else(|| {
        LoginError::Store("the home directory is unknown, so ~/.koteli cannot be found".into())
    })
}

fn load(koteli_dir: &Path) -> Result<CredentialStore, LoginError> {
    CredentialStore::load_in(koteli_dir).map_err(|error| LoginError::Store(error.to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_preset_needs_its_key_and_a_local_server_does_not() {
        let mut store = CredentialStore::default();
        assert_eq!(
            login_into(&mut store, "openai", None, None),
            Err(LoginError::KeyNeeded("openai".into()))
        );
        login_into(&mut store, "openai", Some("sk-test"), None).unwrap();
        login_into(
            &mut store,
            "lm-studio",
            None,
            Some("http://127.0.0.1:1234/v1"),
        )
        .unwrap();
        assert_eq!(
            logged_in_from(&store),
            vec![
                LoggedIn {
                    provider: "lm-studio".into(),
                    has_key: false,
                    base_url: Some("http://127.0.0.1:1234/v1".into()),
                },
                LoggedIn {
                    provider: "openai".into(),
                    has_key: true,
                    base_url: None,
                },
            ]
        );
    }

    /// I-083 R7: `login lm-studio --base-url http://host:1234` was stored as
    /// given, and `models` then listed "no models known" with no error: the
    /// OpenAI-compatible API is under `/v1`.
    #[test]
    fn a_base_url_with_no_path_is_stored_with_v1() {
        let mut store = CredentialStore::default();
        for (given, stored) in [
            ("http://192.168.0.200:1234", "http://192.168.0.200:1234/v1"),
            ("http://127.0.0.1:1234/", "http://127.0.0.1:1234/v1"),
            ("http://127.0.0.1:1234/v1", "http://127.0.0.1:1234/v1"),
            (
                "https://api.kilo.ai/api/gateway",
                "https://api.kilo.ai/api/gateway",
            ),
        ] {
            let provider = if given.contains("kilo") {
                "kilo"
            } else {
                "lm-studio"
            };
            login_into(&mut store, provider, None, Some(given)).unwrap();
            assert_eq!(
                store.provider(provider).unwrap().base_url.as_deref(),
                Some(stored),
                "{given}"
            );
        }
    }

    #[test]
    fn an_unknown_provider_needs_a_base_url_and_mock_no_login() {
        let mut store = CredentialStore::default();
        assert_eq!(
            login_into(&mut store, "kilo", Some("k"), None),
            Err(LoginError::UnknownWithoutBaseUrl("kilo".into()))
        );
        login_into(
            &mut store,
            "kilo",
            Some("k"),
            Some("https://example.invalid/v1"),
        )
        .unwrap();
        assert_eq!(
            login_into(&mut store, "mock", None, None),
            Err(LoginError::Mock)
        );
        assert_eq!(
            login_into(&mut store, " ", None, None),
            Err(LoginError::NoProvider)
        );
    }

    #[test]
    fn login_and_logout_change_the_store_on_disk() {
        let dir = tempfile::tempdir().unwrap();
        login_in(dir.path(), "groq", Some("k"), None).unwrap();
        assert_eq!(logged_in_in(dir.path()).unwrap()[0].provider, "groq");
        logout_in(dir.path(), "groq").unwrap();
        assert!(logged_in_in(dir.path()).unwrap().is_empty());
        assert_eq!(
            logout_in(dir.path(), "groq"),
            Err(LoginError::NotLoggedIn("groq".into()))
        );
    }

    #[test]
    fn the_known_providers_are_the_presets_by_name() {
        let known = known_providers();
        assert!(known.windows(2).all(|pair| pair[0].name < pair[1].name));
        let studio = known.iter().find(|p| p.name == "lm-studio").unwrap();
        assert!(!studio.needs_key);
        assert!(studio.default_base_url.starts_with("http://"));
    }
}
