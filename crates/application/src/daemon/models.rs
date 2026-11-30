//! `model.list`: the models each usable provider serves (I-082 S7).
//!
//! The daemon decides which providers are usable (its own, the offline
//! `mock`, the user's logins, and presets keyed in its environment) and asks
//! each for its models, all at once, each bounded by
//! [`provider::MODEL_LIST_TIMEOUT`]. A provider's answer is cached for
//! [`MODEL_LIST_TTL`]; a provider that cannot be asked still lists the
//! models koteli knows for it, with the reason.

use std::collections::{BTreeMap, HashMap};
use std::path::PathBuf;
use std::time::{Duration, Instant};

use koteli_infrastructure::model::provider::{
    self, CredentialStore, ModelListError, ModelListRequest, PROVIDER_PRESETS,
};
use koteli_protocol::{
    ModelListOrigin, ModelListParams, ModelListResult, ProviderModels, ProviderSource,
};
use tokio::sync::Mutex;

use super::DaemonApplicationError;

/// How long a provider's own list is reused before it is asked again.
pub const MODEL_LIST_TTL: Duration = Duration::from_secs(10 * 60);

/// The offline provider's one model.
pub const MOCK_MODEL: &str = "mock";

/// The provider the daemon's own turns run on, as resolved at startup.
#[derive(Clone, Default)]
pub struct DaemonProvider {
    pub provider: String,
    pub model: Option<String>,
    pub api_key: Option<String>,
    pub base_url: Option<String>,
}

/// A provider's key from the daemon's environment, or `None`.
type EnvironmentKey = fn(&str) -> Option<String>;

fn environment_key(provider: &str) -> Option<String> {
    provider::resolve_api_key(provider, None)
}

/// Lists usable providers' models for `model.list`.
pub struct ModelCatalogService {
    daemon: DaemonProvider,
    /// The `~/.koteli` whose logins count; `None` reads none (tests).
    home: Option<PathBuf>,
    environment_key: EnvironmentKey,
    cache: Mutex<HashMap<String, Cached>>,
}

struct Cached {
    /// The endpoint the list was read from: a new login or key asks again.
    endpoint: (Option<String>, Option<String>),
    read_at: Instant,
    models: Vec<String>,
}

/// One provider to list, before it is asked.
struct Candidate {
    source: ProviderSource,
    default: bool,
    request: ModelListRequest,
    known: Vec<String>,
}

impl ModelCatalogService {
    pub fn new(daemon: DaemonProvider, home: Option<PathBuf>) -> Self {
        Self {
            daemon,
            home,
            environment_key,
            cache: Mutex::new(HashMap::new()),
        }
    }

    #[cfg(test)]
    fn with_environment_key(mut self, key: EnvironmentKey) -> Self {
        self.environment_key = key;
        self
    }

    pub async fn list(
        &self,
        params: ModelListParams,
    ) -> Result<ModelListResult, DaemonApplicationError> {
        let mut candidates = self.candidates()?;
        if let Some(only) = params.provider.as_deref().map(str::trim) {
            candidates.retain(|name, _| name == only);
            if candidates.is_empty() {
                return Err(DaemonApplicationError::NotFound(format!(
                    "'{only}' is not a usable provider; log in with `koteli-cli login {only}`"
                )));
            }
        }
        let lists = self.models_of_all(&candidates, params.refresh).await?;
        let providers = candidates
            .into_iter()
            .zip(lists)
            .map(|((name, candidate), list)| match list {
                Ok(models) => ProviderModels {
                    provider: name,
                    source: candidate.source,
                    default: candidate.default,
                    models,
                    origin: ModelListOrigin::Provider,
                    error: None,
                },
                Err(error) => ProviderModels {
                    provider: name,
                    source: candidate.source,
                    default: candidate.default,
                    models: candidate.known,
                    origin: ModelListOrigin::Known,
                    error: Some(error.to_string()),
                },
            })
            .collect();
        Ok(ModelListResult { providers })
    }

    /// Every usable provider by name. WHY this precedence: the daemon's own
    /// provider carries the key it actually runs with, a login names an
    /// endpoint the user chose, and an environment key only a preset.
    fn candidates(&self) -> Result<BTreeMap<String, Candidate>, DaemonApplicationError> {
        let mut candidates = BTreeMap::new();
        candidates.insert(
            "mock".to_owned(),
            Candidate {
                source: ProviderSource::Builtin,
                default: self.daemon.provider == "mock",
                request: ModelListRequest {
                    provider: "mock".into(),
                    base_url: None,
                    api_key: None,
                },
                known: vec![MOCK_MODEL.into()],
            },
        );
        let daemon = &self.daemon;
        if !daemon.provider.is_empty() && daemon.provider != "mock" {
            candidates.insert(
                daemon.provider.clone(),
                Candidate {
                    source: ProviderSource::Daemon,
                    default: true,
                    request: ModelListRequest {
                        provider: daemon.provider.clone(),
                        base_url: daemon.base_url.clone(),
                        api_key: daemon.api_key.clone(),
                    },
                    known: known_models(&daemon.provider, daemon.model.as_deref()),
                },
            );
        }
        if let Some(home) = &self.home {
            let store = CredentialStore::load_in(home).map_err(|error| {
                DaemonApplicationError::Internal(format!(
                    "logged-in providers are unavailable: {error}"
                ))
            })?;
            for (name, stored) in &store.providers {
                candidates.entry(name.clone()).or_insert_with(|| Candidate {
                    source: ProviderSource::Login,
                    default: false,
                    request: ModelListRequest {
                        provider: name.clone(),
                        base_url: stored.base_url.clone(),
                        api_key: (self.environment_key)(name).or_else(|| stored.api_key.clone()),
                    },
                    known: known_models(name, None),
                });
            }
        }
        for (name, defaults) in PROVIDER_PRESETS {
            if !defaults.needs_key || candidates.contains_key(*name) {
                continue;
            }
            if let Some(key) = (self.environment_key)(name) {
                candidates.insert(
                    (*name).to_owned(),
                    Candidate {
                        source: ProviderSource::Environment,
                        default: false,
                        request: ModelListRequest {
                            provider: (*name).to_owned(),
                            base_url: None,
                            api_key: Some(key),
                        },
                        known: known_models(name, None),
                    },
                );
            }
        }
        Ok(candidates)
    }

    /// Each candidate's models, in the candidates' order: from the cache
    /// when it is fresh, else asked of every remaining provider at once.
    async fn models_of_all(
        &self,
        candidates: &BTreeMap<String, Candidate>,
        refresh: bool,
    ) -> Result<Vec<Result<Vec<String>, ModelListError>>, DaemonApplicationError> {
        let entries: Vec<(&String, &Candidate)> = candidates.iter().collect();
        // INVARIANT: every placeholder below is replaced by its ask's answer,
        // since each spawned ask is joined before this returns.
        let mut lists: Vec<Result<Vec<String>, ModelListError>> = Vec::with_capacity(entries.len());
        let mut asks = tokio::task::JoinSet::new();
        {
            let cache = self.cache.lock().await;
            for (index, (name, candidate)) in entries.iter().enumerate() {
                if name.as_str() == "mock" {
                    lists.push(Ok(candidate.known.clone()));
                    continue;
                }
                let fresh = cache.get(name.as_str()).filter(|cached| {
                    !refresh
                        && cached.endpoint == endpoint_of(&candidate.request)
                        && cached.read_at.elapsed() < MODEL_LIST_TTL
                });
                match fresh {
                    Some(cached) => lists.push(Ok(cached.models.clone())),
                    None => {
                        lists.push(Err(ModelListError::Unreachable));
                        let request = candidate.request.clone();
                        // WHY spawned: the providers are asked at the same
                        // time, each bounded by its own timeout, and every
                        // ask is joined below before this call returns.
                        asks.spawn(async move { (index, provider::list_models(&request).await) });
                    }
                }
            }
        }
        while let Some(joined) = asks.join_next().await {
            let (index, list) = joined.map_err(|error| {
                DaemonApplicationError::Internal(format!("a model list ask failed: {error}"))
            })?;
            if let (Ok(models), Some((name, candidate))) = (&list, entries.get(index)) {
                self.cache.lock().await.insert(
                    (*name).clone(),
                    Cached {
                        endpoint: endpoint_of(&candidate.request),
                        read_at: Instant::now(),
                        models: models.clone(),
                    },
                );
            }
            if let Some(slot) = lists.get_mut(index) {
                *slot = list;
            }
        }
        Ok(lists)
    }
}

/// What a cached list was read with; a different one asks again.
fn endpoint_of(request: &ModelListRequest) -> (Option<String>, Option<String>) {
    (request.base_url.clone(), request.api_key.clone())
}

/// The models koteli knows for `provider` without asking it.
fn known_models(provider: &str, configured: Option<&str>) -> Vec<String> {
    let mut known: Vec<String> = configured
        .into_iter()
        .chain(provider::provider_default_model(provider))
        .map(str::to_owned)
        .collect();
    known.sort();
    known.dedup();
    known
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read, Write};

    fn no_environment(_: &str) -> Option<String> {
        None
    }

    /// An OpenAI-compatible server answering every request with `body`;
    /// returns its base URL and the count of requests it served.
    fn model_server(
        status: u16,
        body: &'static str,
    ) -> (String, std::sync::Arc<std::sync::atomic::AtomicUsize>) {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let served = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let count = served.clone();
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(mut stream) = stream else { break };
                let mut buffer = [0u8; 4096];
                let _read = stream.read(&mut buffer);
                count.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                let _sent = write!(
                    stream,
                    "HTTP/1.1 {status} X\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
            }
        });
        (url, served)
    }

    fn daemon_on(url: &str) -> DaemonProvider {
        DaemonProvider {
            provider: "koteli-catalog-daemon".into(),
            model: Some("configured".into()),
            api_key: Some("k".into()),
            base_url: Some(url.into()),
        }
    }

    #[tokio::test]
    async fn the_daemon_provider_and_a_login_are_listed_with_mock() {
        let (daemon_url, _) = model_server(200, r#"{"data":[{"id":"big"},{"id":"small"}]}"#);
        let (login_url, _) = model_server(200, r#"{"data":[{"id":"local"}]}"#);
        let home = tempfile::tempdir().unwrap();
        let mut store = CredentialStore::default();
        store.login("koteli-catalog-login", None, Some(&login_url));
        store.save_in(home.path()).unwrap();

        let catalog = ModelCatalogService::new(daemon_on(&daemon_url), Some(home.path().into()))
            .with_environment_key(no_environment);
        let result = catalog.list(ModelListParams::default()).await.unwrap();

        let summary: Vec<_> = result
            .providers
            .iter()
            .map(|p| (p.provider.as_str(), p.source, p.default, p.models.clone()))
            .collect();
        assert_eq!(
            summary,
            vec![
                (
                    "koteli-catalog-daemon",
                    ProviderSource::Daemon,
                    true,
                    vec!["big".to_string(), "small".to_string()]
                ),
                (
                    "koteli-catalog-login",
                    ProviderSource::Login,
                    false,
                    vec!["local".to_string()]
                ),
                (
                    "mock",
                    ProviderSource::Builtin,
                    false,
                    vec!["mock".to_string()]
                ),
            ]
        );
    }

    #[tokio::test]
    async fn an_unreachable_provider_keeps_its_known_model_and_says_why() {
        let (url, _) = model_server(500, "{}");
        let catalog =
            ModelCatalogService::new(daemon_on(&url), None).with_environment_key(no_environment);
        let result = catalog
            .list(ModelListParams {
                provider: Some("koteli-catalog-daemon".into()),
                refresh: false,
            })
            .await
            .unwrap();
        let only = &result.providers[0];
        assert_eq!(only.origin, ModelListOrigin::Known);
        assert_eq!(only.models, vec!["configured".to_string()]);
        assert_eq!(only.error.as_deref(), Some("the server answered HTTP 500"));
        assert!(!only.error.as_deref().unwrap().contains(&url));
    }

    #[tokio::test]
    async fn a_list_is_cached_until_refresh_is_asked() {
        let (url, served) = model_server(200, r#"{"data":[{"id":"m"}]}"#);
        let catalog =
            ModelCatalogService::new(daemon_on(&url), None).with_environment_key(no_environment);
        let only = ModelListParams {
            provider: Some("koteli-catalog-daemon".into()),
            refresh: false,
        };
        catalog.list(only.clone()).await.unwrap();
        catalog.list(only.clone()).await.unwrap();
        assert_eq!(served.load(std::sync::atomic::Ordering::SeqCst), 1);
        catalog
            .list(ModelListParams {
                refresh: true,
                ..only
            })
            .await
            .unwrap();
        assert_eq!(served.load(std::sync::atomic::Ordering::SeqCst), 2);
    }

    #[tokio::test]
    async fn an_unusable_provider_is_named_with_how_to_log_in() {
        let catalog = ModelCatalogService::new(DaemonProvider::default(), None)
            .with_environment_key(no_environment);
        let Err(DaemonApplicationError::NotFound(message)) = catalog
            .list(ModelListParams {
                provider: Some("openai".into()),
                refresh: false,
            })
            .await
        else {
            panic!("expected NotFound");
        };
        assert!(message.contains("koteli-cli login openai"), "{message}");
    }

    #[tokio::test]
    async fn a_preset_keyed_in_the_environment_is_listed_without_a_login() {
        fn openai_only(provider: &str) -> Option<String> {
            (provider == "openai").then(|| "k".to_owned())
        }
        let catalog = ModelCatalogService::new(DaemonProvider::default(), None)
            .with_environment_key(openai_only);
        let candidates = catalog.candidates().unwrap();
        assert_eq!(
            candidates.get("openai").map(|c| c.source),
            Some(ProviderSource::Environment)
        );
        assert!(!candidates.contains_key("groq"));
    }
}
