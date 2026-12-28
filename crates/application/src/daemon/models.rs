//! `model.list`: the models each usable provider serves (I-082 S7).
//!
//! The daemon decides which providers are usable (its own, the offline
//! `mock`, the user's logins, and presets keyed in its environment) and asks
//! each for its models, all at once, each bounded by
//! [`provider::MODEL_LIST_TIMEOUT`]. A provider's answer is cached for
//! [`MODEL_LIST_TTL`]; a provider that cannot be asked still lists the
//! models koteli knows for it, with the reason.

use std::collections::{BTreeMap, HashMap};
use std::io::Write as _;
use std::path::{Path, PathBuf};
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

/// How long a local server's context windows are reused, and how long a
/// provider that did not say them is not asked again: a local model may be
/// loaded again with another window at any time.
const LOCAL_WINDOW_TTL: Duration = Duration::from_secs(30);

/// How long a turn or a status waits for a provider's context windows.
const WINDOW_TIMEOUT: Duration = Duration::from_millis(1_500);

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
    windows: Mutex<HashMap<String, CachedWindows>>,
}

/// The context windows a provider said its models have; none when it was
/// asked and did not say.
struct CachedWindows {
    endpoint: (Option<String>, Option<String>),
    read_at: Instant,
    by_model: HashMap<String, u64>,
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
            windows: Mutex::new(HashMap::new()),
        }
    }

    /// The context window `provider` says `model` has, or `None` when it
    /// does not say or does not answer in [`WINDOW_TIMEOUT`].
    ///
    /// WHY asked and not configured: `context_window` is commented out in
    /// the `koteli.toml` koteli writes, so no session was ever compacted by
    /// itself, though LM Studio and most gateways say the size (T-506).
    pub(crate) async fn context_window(&self, provider: &str, model: &str) -> Option<u64> {
        if provider == "mock" {
            return None;
        }
        let request = self.endpoint(provider).ok()?;
        let endpoint = endpoint_of(&request);
        // WHY held while asking: a status and a turn at the same time ask
        // once, and the wait is bounded.
        let mut windows = self.windows.lock().await;
        let fresh = windows.get(provider).is_some_and(|cached| {
            let lasting = !cached.by_model.is_empty() && !provider::provider_runs_locally(provider);
            let ttl = if lasting {
                MODEL_LIST_TTL
            } else {
                LOCAL_WINDOW_TTL
            };
            cached.endpoint == endpoint && cached.read_at.elapsed() < ttl
        });
        if !fresh {
            let asked =
                tokio::time::timeout(WINDOW_TIMEOUT, provider::list_context_windows(&request));
            let by_model = match asked.await {
                Ok(Ok(by_model)) => by_model,
                Ok(Err(error)) => {
                    tracing::debug!(provider, %error, "a provider did not say its context windows");
                    HashMap::new()
                }
                Err(_) => {
                    tracing::debug!(
                        provider,
                        "a provider's context windows did not come in time"
                    );
                    HashMap::new()
                }
            };
            windows.insert(
                provider.to_owned(),
                CachedWindows {
                    endpoint,
                    read_at: Instant::now(),
                    by_model,
                },
            );
        }
        windows.get(provider)?.by_model.get(model).copied()
    }

    /// [`Self::context_window`] of the model the daemon was started with.
    pub(crate) async fn daemon_context_window(&self) -> Option<u64> {
        let model = self.daemon.model.as_deref()?;
        self.context_window(&self.daemon.provider, model).await
    }

    #[cfg(test)]
    pub(crate) fn with_environment_key(mut self, key: EnvironmentKey) -> Self {
        self.environment_key = key;
        self
    }

    /// Where and with which key `provider` is called, when it is usable;
    /// else why not, naming how to log in.
    pub(crate) fn endpoint(&self, provider: &str) -> Result<ModelListRequest, String> {
        let mut candidates = self.candidates().map_err(|error| error.to_string())?;
        candidates
            .remove(provider)
            .map(|candidate| candidate.request)
            .ok_or_else(|| {
                format!(
                    "'{provider}' is not a usable provider; log in with `koteli-cli login {provider}`"
                )
            })
    }

    /// The providers a turn could pick a model of, the offline `mock` left
    /// out, by name: logins, presets keyed in the environment, and the
    /// daemon's own. Read at each call, so a login made after the daemon
    /// started counts; an unreadable login store counts as none.
    pub(crate) fn usable_providers(&self) -> Vec<String> {
        match self.candidates() {
            Ok(candidates) => candidates
                .into_keys()
                .filter(|name| name != "mock")
                .collect(),
            Err(error) => {
                tracing::warn!(%error, "logged-in providers are unreadable; the setup line names none");
                Vec::new()
            }
        }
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

/// The one line a turn gets when it has no model (I-088 S1): with nothing
/// to pick from, how to log in and pick; with `usable` providers, their
/// names and how to pick one of their models.
///
/// WHY nothing is picked for the user (D12): opencode (`/connect`, then
/// `/models`) and pi (`/login`, then `/model`) ask for the pick, and LM
/// Studio, Ollama, and gateways such as Kilo have no default model to take.
pub fn no_model_line(usable: &[String]) -> String {
    match usable {
        [] => "No model is set up: log in to a provider with `koteli-cli login <provider>` \
               (TUI: /login), then pick a model with /models or \
               `koteli-cli ask --model <provider>/<model>`."
            .to_owned(),
        [provider] => format!(
            "No model is picked: logged in to {provider}; pick one with /models or \
             `koteli-cli ask --model {provider}/<model>` (`koteli-cli models` lists them)."
        ),
        several => format!(
            "No model is picked: logged in to {}; pick one with /models or \
             `koteli-cli ask --model <provider>/<model>` (`koteli-cli models` lists them).",
            several.join(", ")
        ),
    }
}

/// The window to plan with: what the user set, unless the model's own is
/// smaller.
pub(crate) fn smaller_window(set: Option<u64>, said: Option<u64>) -> Option<u64> {
    match (set, said) {
        (Some(set), Some(said)) => Some(set.min(said)),
        (set, said) => set.or(said),
    }
}

/// What a cached list was read with; a different one asks again.
fn endpoint_of(request: &ModelListRequest) -> (Option<String>, Option<String>) {
    (request.base_url.clone(), request.api_key.clone())
}

/// The file under `~/.koteli/runtime` that keeps the last model a client
/// chose, which a turn in auto mode with no model of its own runs on.
pub const DEFAULT_MODEL_FILE: &str = "model.json";

const DEFAULT_MODEL_VERSION: u32 = 1;

/// The last chosen model, `provider/model` (I-082 S9).
#[derive(Debug, Clone)]
pub struct DefaultModel {
    path: PathBuf,
}

#[derive(serde::Serialize, serde::Deserialize)]
struct DefaultModelFile {
    version: u32,
    model: String,
}

impl DefaultModel {
    /// The default kept under `koteli_home` (the daemon's `~/.koteli`).
    pub fn in_home(koteli_home: &Path) -> Self {
        Self {
            path: koteli_home.join("runtime").join(DEFAULT_MODEL_FILE),
        }
    }

    /// The kept model; `None` when none was chosen yet.
    pub fn load(&self) -> Result<Option<String>, String> {
        let contents = match std::fs::read_to_string(&self.path) {
            Ok(contents) => contents,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(format!("cannot read {}: {error}", self.path.display())),
        };
        let file: DefaultModelFile = serde_json::from_str(&contents)
            .map_err(|error| format!("{} is not a default model: {error}", self.path.display()))?;
        if file.version != DEFAULT_MODEL_VERSION {
            return Err(format!(
                "{} has version {}; this koteli reads version {DEFAULT_MODEL_VERSION}",
                self.path.display(),
                file.version
            ));
        }
        Ok(Some(file.model))
    }

    /// Keep `model` as the default: temp file, flush, sync, rename.
    pub fn save(&self, model: &str) -> Result<(), String> {
        let fail = |error: std::io::Error| format!("cannot write {}: {error}", self.path.display());
        let dir = self.path.parent().unwrap_or(Path::new("."));
        std::fs::create_dir_all(dir).map_err(fail)?;
        let contents = serde_json::to_vec(&DefaultModelFile {
            version: DEFAULT_MODEL_VERSION,
            model: model.to_owned(),
        })
        .map_err(|error| fail(std::io::Error::other(error)))?;
        let temporary = self
            .path
            .with_extension(format!("json.{}.tmp", std::process::id()));
        let written = std::fs::File::create(&temporary).and_then(|mut file| {
            file.write_all(&contents)?;
            file.flush()?;
            file.sync_all()
        });
        if let Err(error) = written.and_then(|()| std::fs::rename(&temporary, &self.path)) {
            if let Err(cleanup) = std::fs::remove_file(&temporary) {
                tracing::debug!(%cleanup, "no temporary default model file to remove");
            }
            return Err(fail(error));
        }
        Ok(())
    }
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
    async fn a_daemon_with_no_model_lists_only_mock_and_no_default() {
        let catalog = ModelCatalogService::new(DaemonProvider::default(), None)
            .with_environment_key(no_environment);

        let result = catalog.list(ModelListParams::default()).await.unwrap();

        let summary: Vec<_> = result
            .providers
            .iter()
            .map(|p| (p.provider.as_str(), p.default))
            .collect();
        assert_eq!(summary, vec![("mock", false)]);
        assert!(catalog.usable_providers().is_empty());
    }

    /// T-506: the size is asked once for a turn and the statuses around it,
    /// and a provider that does not say it leaves the window unknown.
    #[tokio::test]
    async fn a_models_context_window_is_what_its_provider_says() {
        let (url, served) = model_server(
            200,
            r#"{"data":[{"id":"configured","context_length":32000}]}"#,
        );
        let catalog =
            ModelCatalogService::new(daemon_on(&url), None).with_environment_key(no_environment);

        assert_eq!(catalog.daemon_context_window().await, Some(32_000));
        let provider = "koteli-catalog-daemon";
        assert_eq!(
            catalog.context_window(provider, "configured").await,
            Some(32_000)
        );
        assert_eq!(catalog.context_window(provider, "other").await, None);
        assert_eq!(served.load(std::sync::atomic::Ordering::SeqCst), 1);
        assert_eq!(catalog.context_window("mock", MOCK_MODEL).await, None);
        assert_eq!(catalog.context_window("nobody", "m").await, None);

        for (status, body) in [(200, r#"{"data":[{"id":"configured"}]}"#), (500, "{}")] {
            let (url, _) = model_server(status, body);
            let silent = ModelCatalogService::new(daemon_on(&url), None)
                .with_environment_key(no_environment);
            assert_eq!(silent.daemon_context_window().await, None, "{status}");
        }
    }

    #[test]
    fn the_smaller_of_the_set_and_the_said_window_counts() {
        assert_eq!(smaller_window(Some(200_000), Some(65_536)), Some(65_536));
        assert_eq!(smaller_window(Some(8_000), Some(65_536)), Some(8_000));
        assert_eq!(smaller_window(None, Some(65_536)), Some(65_536));
        assert_eq!(smaller_window(Some(8_000), None), Some(8_000));
        assert_eq!(smaller_window(None, None), None);
    }

    /// I-088 S1: a login made after the catalog was built counts at once,
    /// and `mock` is never named as something to pick from.
    #[test]
    fn usable_providers_read_the_logins_at_each_call() {
        let home = tempfile::tempdir().unwrap();
        let catalog = ModelCatalogService::new(DaemonProvider::default(), Some(home.path().into()))
            .with_environment_key(no_environment);
        assert!(catalog.usable_providers().is_empty());

        let mut store = CredentialStore::default();
        store.login("kilo", None, Some("http://127.0.0.1:9/v1"));
        store.login("lm-studio", None, Some("http://127.0.0.1:9/v1"));
        store.save_in(home.path()).unwrap();

        assert_eq!(catalog.usable_providers(), ["kilo", "lm-studio"]);
    }

    /// I-088 S1, D12: one line, saying how to set a model up, or naming the
    /// logins and how to pick; never a model picked for the user.
    #[test]
    fn the_no_model_line_says_how_to_set_one_up_or_pick() {
        let none = no_model_line(&[]);
        assert!(none.starts_with("No model is set up:"), "{none}");
        for part in [
            "`koteli-cli login <provider>`",
            "/login",
            "/models",
            "`koteli-cli ask --model <provider>/<model>`",
        ] {
            assert!(none.contains(part), "{none} lacks {part}");
        }

        let one = no_model_line(&["kilo".to_owned()]);
        assert!(
            one.starts_with("No model is picked: logged in to kilo;"),
            "{one}"
        );
        assert!(
            one.contains("`koteli-cli ask --model kilo/<model>`"),
            "{one}"
        );

        let several = no_model_line(&["kilo".to_owned(), "lm-studio".to_owned()]);
        assert!(
            several.contains("logged in to kilo, lm-studio;"),
            "{several}"
        );
        assert!(several.contains("--model <provider>/<model>"), "{several}");

        for line in [none, one, several] {
            assert_eq!(line.lines().count(), 1, "{line}");
            assert!(!line.contains("  "), "a continuation left spaces: {line}");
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

    #[test]
    fn the_default_model_survives_a_round_trip_and_a_bad_file_is_named() {
        let home = tempfile::tempdir().unwrap();
        let default = DefaultModel::in_home(home.path());
        assert_eq!(default.load().unwrap(), None);
        default.save("groq/llama").unwrap();
        default.save("kilo/nvidia/nemotron").unwrap();
        assert_eq!(
            default.load().unwrap().as_deref(),
            Some("kilo/nvidia/nemotron")
        );
        std::fs::write(home.path().join("runtime").join(DEFAULT_MODEL_FILE), "{").unwrap();
        assert!(
            default
                .load()
                .unwrap_err()
                .contains("is not a default model")
        );
    }

    #[test]
    fn an_endpoint_is_found_for_a_usable_provider_only() {
        let catalog = ModelCatalogService::new(
            DaemonProvider {
                provider: "koteli-endpoint-test".into(),
                model: None,
                api_key: Some("k".into()),
                base_url: Some("http://127.0.0.1:9/v1".into()),
            },
            None,
        )
        .with_environment_key(no_environment);
        let found = catalog.endpoint("koteli-endpoint-test").unwrap();
        assert_eq!(found.api_key.as_deref(), Some("k"));
        assert_eq!(found.base_url.as_deref(), Some("http://127.0.0.1:9/v1"));
        assert!(catalog.endpoint("mock").is_ok());
        assert!(
            catalog
                .endpoint("openai")
                .unwrap_err()
                .contains("koteli-cli login openai")
        );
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
