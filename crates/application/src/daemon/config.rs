use std::fmt;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};

use kxai_infrastructure::model::provider;
use kxai_infrastructure::process::{AgentSandboxConfig, AgentShellConfig};
use kxai_infrastructure::repository::RepositoryStoreConfig;
use serde::Deserialize;

pub const DEFAULT_PORT: u16 = 42137;
pub const DEFAULT_WORKERS: usize = 5;
pub const DEFAULT_HTTP_PORT: u16 = 42138;
pub const DEFAULT_AUTO_COMPACT_THRESHOLD: u8 = 80;
pub const DEFAULT_PROVIDER: &str = "mock";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum RepositoryMode {
    #[default]
    Project,
    Memory,
}

/// Optional values read from `.kxai/kxai.toml`.
#[derive(Clone, Deserialize, Default)]
#[serde(deny_unknown_fields)]
pub struct DaemonFileConfig {
    pub port: Option<u16>,
    pub workers: Option<usize>,
    pub llm_provider: Option<String>,
    pub llm_api_key: Option<String>,
    pub llm_model: Option<String>,
    pub llm_base_url: Option<String>,
    pub llm_temperature: Option<f64>,
    pub context_window: Option<u64>,
    pub auto_compact: Option<bool>,
    pub auto_compact_threshold: Option<u8>,
    pub repository_mode: Option<RepositoryMode>,
    pub repo_path: Option<PathBuf>,
    pub http_port: Option<u16>,
    pub sandbox: Option<RepositoryStoreConfig>,
    pub agent_sandbox: Option<AgentSandboxConfig>,
    pub agent_shell: Option<AgentShellConfig>,
}

impl fmt::Debug for DaemonFileConfig {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("DaemonFileConfig")
            .field("port", &self.port)
            .field("workers", &self.workers)
            .field("llm_provider", &self.llm_provider)
            .field(
                "llm_api_key",
                &self.llm_api_key.as_ref().map(|_| "<redacted>"),
            )
            .field("llm_model", &self.llm_model)
            .field("llm_base_url", &self.llm_base_url)
            .field("llm_temperature", &self.llm_temperature)
            .field("context_window", &self.context_window)
            .field("auto_compact", &self.auto_compact)
            .field("auto_compact_threshold", &self.auto_compact_threshold)
            .field("repository_mode", &self.repository_mode)
            .field("repo_path", &self.repo_path)
            .field("http_port", &self.http_port)
            .field("sandbox", &self.sandbox)
            .field("agent_sandbox", &self.agent_sandbox)
            .field("agent_shell", &self.agent_shell)
            .finish()
    }
}

/// Explicit process/CLI overrides. `None` preserves file/default precedence.
#[derive(Clone, Default)]
pub struct DaemonConfigOverrides {
    pub port: Option<u16>,
    pub workers: Option<usize>,
    pub repo_path: Option<PathBuf>,
    pub repository_mode: Option<RepositoryMode>,
    pub llm_provider: Option<String>,
    pub llm_api_key: Option<String>,
    pub llm_model: Option<String>,
    pub llm_base_url: Option<String>,
    pub llm_temperature: Option<f64>,
    pub context_window: Option<u64>,
    pub http_port: Option<u16>,
}

impl fmt::Debug for DaemonConfigOverrides {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("DaemonConfigOverrides")
            .field("port", &self.port)
            .field("workers", &self.workers)
            .field("repo_path", &self.repo_path)
            .field("repository_mode", &self.repository_mode)
            .field("llm_provider", &self.llm_provider)
            .field(
                "llm_api_key",
                &self.llm_api_key.as_ref().map(|_| "<redacted>"),
            )
            .field("llm_model", &self.llm_model)
            .field("llm_base_url", &self.llm_base_url)
            .field("llm_temperature", &self.llm_temperature)
            .field("context_window", &self.context_window)
            .field("http_port", &self.http_port)
            .finish()
    }
}

/// Fully resolved daemon/application settings.
#[derive(Clone)]
pub struct ResolvedDaemonConfig {
    pub project_root: PathBuf,
    pub port: u16,
    pub workers: usize,
    pub repository_mode: RepositoryMode,
    pub repo_path: Option<PathBuf>,
    pub llm_provider: String,
    pub llm_api_key: Option<String>,
    pub llm_model: Option<String>,
    pub llm_base_url: Option<String>,
    pub llm_temperature: Option<f64>,
    pub context_window: Option<u64>,
    pub auto_compact: bool,
    pub auto_compact_threshold: u8,
    pub http_port: u16,
    pub sandbox: Option<RepositoryStoreConfig>,
    pub agent_sandbox: Option<AgentSandboxConfig>,
    pub agent_shell: Option<AgentShellConfig>,
}

impl fmt::Debug for ResolvedDaemonConfig {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("ResolvedDaemonConfig")
            .field("project_root", &self.project_root)
            .field("port", &self.port)
            .field("workers", &self.workers)
            .field("repository_mode", &self.repository_mode)
            .field("repo_path", &self.repo_path)
            .field("llm_provider", &self.llm_provider)
            .field(
                "llm_api_key",
                &self.llm_api_key.as_ref().map(|_| "<redacted>"),
            )
            .field("llm_model", &self.llm_model)
            .field("llm_base_url", &self.llm_base_url)
            .field("llm_temperature", &self.llm_temperature)
            .field("context_window", &self.context_window)
            .field("auto_compact", &self.auto_compact)
            .field("auto_compact_threshold", &self.auto_compact_threshold)
            .field("http_port", &self.http_port)
            .field("sandbox", &self.sandbox)
            .field("agent_sandbox", &self.agent_sandbox)
            .field("agent_shell", &self.agent_shell)
            .finish()
    }
}

#[derive(Debug, thiserror::Error)]
pub enum DaemonConfigError {
    #[error("failed to initialize project configuration at {path}: {source}")]
    Initialize {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error("failed to load environment file {path}: {message}")]
    Environment { path: PathBuf, message: String },
    #[error("failed to read daemon config {path}: {source}")]
    Read {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error("failed to parse daemon config {path}: {source}")]
    Parse {
        path: PathBuf,
        #[source]
        source: Box<toml::de::Error>,
    },
    #[error("daemon config is invalid: {0}")]
    Invalid(String),
}

pub fn load_daemon_config(
    overrides: DaemonConfigOverrides,
    project_root: impl Into<PathBuf>,
) -> Result<ResolvedDaemonConfig, DaemonConfigError> {
    let project_root = project_root.into();
    kxai_infrastructure::agent_profiles::generate_config_template(&project_root).map_err(
        |source| DaemonConfigError::Initialize {
            path: project_root.join(".kxai"),
            source,
        },
    )?;

    let environment_path = project_root.join(".kxai/.env");
    if environment_path.exists() {
        dotenvy::from_path(&environment_path).map_err(|error| DaemonConfigError::Environment {
            path: environment_path,
            message: error.to_string(),
        })?;
    }

    let file_config = load_daemon_file(&project_root)?;
    resolve_daemon_config(overrides, file_config, project_root)
}

pub fn load_daemon_file(project_root: &Path) -> Result<DaemonFileConfig, DaemonConfigError> {
    let path = project_root.join(".kxai/kxai.toml");
    let contents = match std::fs::read_to_string(&path) {
        Ok(contents) => contents,
        Err(source) if source.kind() == ErrorKind::NotFound => {
            return Ok(DaemonFileConfig::default());
        }
        Err(source) => return Err(DaemonConfigError::Read { path, source }),
    };
    toml::from_str(&contents).map_err(|source| DaemonConfigError::Parse {
        path,
        source: Box::new(source),
    })
}

pub fn resolve_daemon_config(
    overrides: DaemonConfigOverrides,
    file: DaemonFileConfig,
    project_root: PathBuf,
) -> Result<ResolvedDaemonConfig, DaemonConfigError> {
    let port = overrides.port.or(file.port).unwrap_or(DEFAULT_PORT);
    if port == 0 {
        return Err(DaemonConfigError::Invalid(
            "port must be greater than zero".into(),
        ));
    }
    let workers = overrides
        .workers
        .or(file.workers)
        .unwrap_or(DEFAULT_WORKERS);
    if workers == 0 {
        return Err(DaemonConfigError::Invalid(
            "workers must be greater than zero".into(),
        ));
    }

    let llm_provider = non_empty(
        overrides
            .llm_provider
            .or(file.llm_provider)
            .unwrap_or_else(|| DEFAULT_PROVIDER.into()),
        "llm_provider",
    )?;
    let configured_api_key = overrides.llm_api_key.or(file.llm_api_key);
    let llm_api_key = provider::resolve_api_key(&llm_provider, configured_api_key).or_else(|| {
        std::env::var("KXAI_LLM_API_KEY")
            .ok()
            .filter(|key| !key.trim().is_empty())
    });
    let context_window = overrides.context_window.or(file.context_window);
    if context_window == Some(0) {
        return Err(DaemonConfigError::Invalid(
            "context_window must be greater than zero".into(),
        ));
    }
    let auto_compact_threshold = file
        .auto_compact_threshold
        .unwrap_or(DEFAULT_AUTO_COMPACT_THRESHOLD);
    if !(51..=95).contains(&auto_compact_threshold) {
        return Err(DaemonConfigError::Invalid(
            "auto_compact_threshold must be between 51 and 95".into(),
        ));
    }
    let llm_temperature = overrides.llm_temperature.or(file.llm_temperature);
    if llm_temperature.is_some_and(|temperature| !temperature.is_finite()) {
        return Err(DaemonConfigError::Invalid(
            "llm_temperature must be finite".into(),
        ));
    }
    let http_port = overrides
        .http_port
        .or(file.http_port)
        .unwrap_or(DEFAULT_HTTP_PORT);
    if http_port == 0 {
        return Err(DaemonConfigError::Invalid(
            "http_port must be greater than zero".into(),
        ));
    }
    if http_port == port {
        return Err(DaemonConfigError::Invalid(
            "port and http_port must be different".into(),
        ));
    }

    let repository_mode = overrides
        .repository_mode
        .or(file.repository_mode)
        .unwrap_or_default();
    let configured_repo_path = overrides.repo_path.or(file.repo_path);
    if repository_mode == RepositoryMode::Memory && configured_repo_path.is_some() {
        return Err(DaemonConfigError::Invalid(
            "repo_path is only valid when repository_mode = \"project\"".into(),
        ));
    }
    let repo_path = match repository_mode {
        RepositoryMode::Memory => None,
        RepositoryMode::Project => {
            let path = configured_repo_path.unwrap_or_else(|| PathBuf::from("."));
            Some(if path.is_absolute() {
                path
            } else {
                project_root.join(path)
            })
        }
    };

    Ok(ResolvedDaemonConfig {
        project_root,
        port,
        workers,
        repository_mode,
        repo_path,
        llm_provider,
        llm_api_key,
        llm_model: overrides.llm_model.or(file.llm_model),
        llm_base_url: overrides.llm_base_url.or(file.llm_base_url),
        llm_temperature,
        context_window,
        auto_compact: file.auto_compact.unwrap_or(true),
        auto_compact_threshold,
        http_port,
        sandbox: file.sandbox,
        agent_sandbox: file.agent_sandbox,
        agent_shell: file.agent_shell,
    })
}

fn non_empty(value: String, name: &str) -> Result<String, DaemonConfigError> {
    let trimmed = value.trim();
    if trimmed.is_empty() {
        return Err(DaemonConfigError::Invalid(format!(
            "{name} must be non-empty"
        )));
    }
    Ok(trimmed.to_owned())
}

#[cfg(test)]
mod tests {
    use std::fs;

    use super::*;

    #[test]
    fn defaults_to_offline_mock_provider() {
        let resolved = resolve_daemon_config(
            DaemonConfigOverrides::default(),
            DaemonFileConfig::default(),
            PathBuf::from("project"),
        )
        .unwrap();

        assert_eq!(resolved.llm_provider, DEFAULT_PROVIDER);
        assert_eq!(resolved.workers, DEFAULT_WORKERS);
        assert_eq!(resolved.repository_mode, RepositoryMode::Project);
        assert_eq!(resolved.repo_path, Some(PathBuf::from("project").join(".")));
    }

    #[test]
    fn memory_mode_is_explicit_and_cannot_have_a_path() {
        let memory = resolve_daemon_config(
            DaemonConfigOverrides {
                repository_mode: Some(RepositoryMode::Memory),
                ..DaemonConfigOverrides::default()
            },
            DaemonFileConfig::default(),
            PathBuf::from("project"),
        )
        .unwrap();
        assert_eq!(memory.repository_mode, RepositoryMode::Memory);
        assert!(memory.repo_path.is_none());

        let error = resolve_daemon_config(
            DaemonConfigOverrides {
                repository_mode: Some(RepositoryMode::Memory),
                repo_path: Some(PathBuf::from(".")),
                ..DaemonConfigOverrides::default()
            },
            DaemonFileConfig::default(),
            PathBuf::from("project"),
        )
        .unwrap_err();
        assert!(matches!(error, DaemonConfigError::Invalid(_)));
    }

    #[test]
    fn explicit_overrides_win_over_file_values() {
        let resolved = resolve_daemon_config(
            DaemonConfigOverrides {
                port: Some(7000),
                workers: Some(3),
                llm_provider: Some("mock".into()),
                llm_model: Some("override".into()),
                ..DaemonConfigOverrides::default()
            },
            DaemonFileConfig {
                port: Some(5000),
                workers: Some(9),
                llm_provider: Some("openai".into()),
                llm_model: Some("file".into()),
                ..DaemonFileConfig::default()
            },
            PathBuf::from("project"),
        )
        .unwrap();

        assert_eq!(resolved.port, 7000);
        assert_eq!(resolved.workers, 3);
        assert_eq!(resolved.llm_provider, "mock");
        assert_eq!(resolved.llm_model.as_deref(), Some("override"));
    }

    #[test]
    fn malformed_file_is_a_startup_error() {
        let root = std::env::temp_dir().join(format!(
            "kxai-application-config-test-{}",
            kxai_shared::id::TaskId::new()
        ));
        fs::create_dir_all(root.join(".kxai")).unwrap();
        fs::write(root.join(".kxai/kxai.toml"), "workers = [broken").unwrap();

        let error = load_daemon_file(&root).unwrap_err();

        assert!(matches!(error, DaemonConfigError::Parse { .. }));
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn unknown_file_setting_is_a_startup_error() {
        let root = std::env::temp_dir().join(format!(
            "kxai-application-config-unknown-test-{}",
            kxai_shared::id::TaskId::new()
        ));
        fs::create_dir_all(root.join(".kxai")).unwrap();
        fs::write(root.join(".kxai/kxai.toml"), "future_setting = true").unwrap();

        let error = load_daemon_file(&root).unwrap_err();

        assert!(matches!(error, DaemonConfigError::Parse { .. }));
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn malformed_project_environment_is_a_startup_error() {
        let root = std::env::temp_dir().join(format!(
            "kxai-application-config-env-test-{}",
            kxai_shared::id::TaskId::new()
        ));
        fs::create_dir_all(root.join(".kxai")).unwrap();
        fs::write(root.join(".kxai/.env"), "BROKEN='unterminated").unwrap();

        let error = load_daemon_config(DaemonConfigOverrides::default(), &root).unwrap_err();

        assert!(matches!(error, DaemonConfigError::Environment { .. }));
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn debug_output_redacts_api_keys() {
        let config = DaemonConfigOverrides {
            llm_api_key: Some("super-secret".into()),
            ..DaemonConfigOverrides::default()
        };

        let rendered = format!("{config:?}");

        assert!(!rendered.contains("super-secret"));
        assert!(rendered.contains("<redacted>"));
    }

    #[test]
    fn file_config_debug_output_redacts_api_keys() {
        let config = DaemonFileConfig {
            llm_api_key: Some("file-secret".into()),
            ..DaemonFileConfig::default()
        };

        let rendered = format!("{config:?}");

        assert!(!rendered.contains("file-secret"));
        assert!(rendered.contains("<redacted>"));
    }

    #[test]
    fn rejects_unusable_or_colliding_listener_ports() {
        for (port, http_port) in [(0, 42138), (42137, 0), (42137, 42137)] {
            let error = resolve_daemon_config(
                DaemonConfigOverrides {
                    port: Some(port),
                    http_port: Some(http_port),
                    ..DaemonConfigOverrides::default()
                },
                DaemonFileConfig::default(),
                PathBuf::from("project"),
            )
            .unwrap_err();

            assert!(matches!(error, DaemonConfigError::Invalid(_)));
        }
    }
}
