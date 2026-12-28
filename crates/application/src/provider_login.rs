//! Logging in to a model provider: the rules `koteli-cli login` and the
//! TUI's `/login` share (I-082 S6, S8b).
//!
//! A login stores a provider's key or base URL in `credentials.json` under a
//! `.koteli` directory; the daemon reads it when it resolves its provider and
//! at each `model.list` and named-model turn.

use std::path::Path;

use koteli_infrastructure::model::provider::{
    CredentialStore, ModelListError, ModelListRequest, PROVIDER_PRESETS, list_models,
    provider_defaults,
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
    #[error("{provider} refused the key (HTTP {status}), so it was not kept: check it")]
    KeyRefused { provider: String, status: u16 },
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

/// A login that was kept.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Kept {
    pub login: LoggedIn,
    pub note: Option<LoginNote>,
}

/// What a login's server said that the user should know, though the login is
/// kept.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LoginNote {
    /// No key was given and the server asks for one: no turn runs on it
    /// before it has one.
    ///
    /// WHY apart: "Logged in" beside it told the user two things (T-516).
    KeyAsked { status: u16 },
    /// The login could not be checked, and why.
    Unchecked(String),
}

/// Ask `provider`'s server whether it takes the login, then keep it in
/// `koteli_dir`'s store; a key it refuses is not kept, so it replaces no
/// working one (I-105 S3).
pub async fn login_checked(
    koteli_dir: &Path,
    provider: &str,
    key: Option<&str>,
    base_url: Option<&str>,
) -> Result<Kept, LoginError> {
    let note = check_login(provider, key, base_url).await?;
    let login = keep_login(koteli_dir, provider, key, base_url)?;
    Ok(Kept { login, note })
}

/// Ask `provider`'s server whether it takes the login, keeping nothing: its
/// refusal of the key, or a note for the user.
///
/// WHY only a refused key is an error: a model server may be started later,
/// and one may answer turns but list no models.
pub async fn check_login(
    provider: &str,
    key: Option<&str>,
    base_url: Option<&str>,
) -> Result<Option<LoginNote>, LoginError> {
    let provider = provider.trim();
    let mut asked = CredentialStore::default();
    login_into(&mut asked, provider, key, base_url)?;
    check(provider, &asked).await
}

/// Keep the login in `koteli_dir`'s store, unchecked.
pub fn keep_login(
    koteli_dir: &Path,
    provider: &str,
    key: Option<&str>,
    base_url: Option<&str>,
) -> Result<LoggedIn, LoginError> {
    let provider = provider.trim();
    let mut store = load(koteli_dir)?;
    login_into(&mut store, provider, key, base_url)?;
    store
        .save_in(koteli_dir)
        .map_err(|error| LoginError::Store(error.to_string()))?;
    logged_in_from(&store)
        .into_iter()
        .find(|login| login.provider == provider)
        .ok_or_else(|| LoginError::Store("the login was not stored".into()))
}

/// Ask `provider`'s server for its models with the login in `store`: its
/// refusal of the key, or what else is worth a note.
async fn check(provider: &str, store: &CredentialStore) -> Result<Option<LoginNote>, LoginError> {
    let login = store.providers.get(provider);
    let request = ModelListRequest {
        provider: provider.to_owned(),
        base_url: login.and_then(|login| login.base_url.clone()),
        api_key: login.and_then(|login| login.api_key.clone()),
    };
    let has_key = request.api_key.is_some();
    Ok(match list_models(&request).await {
        Ok(_) | Err(ModelListError::NoBaseUrl) => None,
        Err(ModelListError::Unauthorized(status @ 401)) if has_key => {
            return Err(LoginError::KeyRefused {
                provider: provider.to_owned(),
                status,
            });
        }
        Err(ModelListError::Unauthorized(status)) if !has_key => {
            Some(LoginNote::KeyAsked { status })
        }
        Err(ModelListError::Unreachable | ModelListError::TimedOut) => {
            Some(LoginNote::Unchecked(format!(
                "{provider}'s server did not answer, so nothing was checked: make sure it runs \
                 before you ask."
            )))
        }
        Err(error) => Some(LoginNote::Unchecked(format!(
            "The login could not be checked ({error}): if a turn fails, check the base URL \
             and the key."
        ))),
    })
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
        let mut store = load(dir.path()).unwrap();
        login_into(&mut store, "groq", Some("k"), None).unwrap();
        store.save_in(dir.path()).unwrap();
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

    /// A server that answers every request with `status`, on a port of its
    /// own; its base URL.
    async fn server(status: &'static str) -> String {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        tokio::spawn(async move {
            while let Ok((mut socket, _)) = listener.accept().await {
                let mut request = [0; 2048];
                let _ = socket.read(&mut request).await;
                let body = r#"{"data":[{"id":"large"}]}"#;
                let answer = format!(
                    "HTTP/1.1 {status}\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
                    body.len()
                );
                let _ = socket.write_all(answer.as_bytes()).await;
            }
        });
        format!("http://{address}/v1")
    }

    /// I-105 S3: `login` said "Logged in" with a key the provider refuses.
    #[tokio::test]
    async fn a_key_the_server_refuses_is_not_kept_and_replaces_no_other() {
        let dir = tempfile::tempdir().unwrap();
        let (takes, refuses) = (server("200 OK").await, server("401 Unauthorized").await);
        let kept = login_checked(dir.path(), "acme", Some("good"), Some(&takes))
            .await
            .unwrap();
        assert_eq!(kept.note, None);
        assert!(kept.login.has_key);

        let error = login_checked(dir.path(), " acme ", Some("bad"), Some(&refuses))
            .await
            .unwrap_err();

        assert_eq!(
            error.to_string(),
            "acme refused the key (HTTP 401), so it was not kept: check it"
        );
        let stored = load(dir.path()).unwrap();
        assert_eq!(stored.providers["acme"].api_key.as_deref(), Some("good"));
    }

    #[tokio::test]
    async fn a_login_no_server_confirms_is_kept_with_a_note() {
        let dir = tempfile::tempdir().unwrap();
        let closed = {
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            format!("http://{}/v1", listener.local_addr().unwrap())
        };
        for (url, key, expected) in [
            (closed, None, "did not answer, so nothing was checked"),
            (
                server("401 Unauthorized").await,
                None,
                "KeyAsked { status: 401 }",
            ),
            (
                server("403 Forbidden").await,
                Some("k"),
                "could not be checked",
            ),
            (server("404 Not Found").await, Some("k"), "HTTP 404"),
        ] {
            let kept = login_checked(dir.path(), "acme", key, Some(&url))
                .await
                .unwrap();

            let note = format!("{:?}", kept.note.unwrap());
            assert!(note.contains(expected), "{note}");
            assert_eq!(kept.login.base_url.as_deref(), Some(url.as_str()));
        }
    }
}
