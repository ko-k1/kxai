use std::path::PathBuf;

use koteli_application::daemon::{
    DaemonConfigError, DaemonConfigOverrides, DaemonRuntime, ResolvedDaemonConfig,
    bootstrap_daemon_runtime, load_daemon_config,
};

use crate::error::{CliError, CliResult};

/// CLI values that override the shared application configuration.
#[derive(Debug, Clone, Default)]
pub struct CliConfig {
    pub llm_provider: Option<String>,
    pub llm_api_key: Option<String>,
    pub llm_model: Option<String>,
    pub llm_base_url: Option<String>,
    pub llm_temperature: Option<f64>,
    pub repo_path: Option<PathBuf>,
    pub workers: Option<usize>,
}

impl From<CliConfig> for DaemonConfigOverrides {
    fn from(config: CliConfig) -> Self {
        Self {
            workers: config.workers,
            repo_path: config.repo_path,
            llm_provider: config.llm_provider,
            llm_api_key: config.llm_api_key,
            llm_model: config.llm_model,
            llm_base_url: config.llm_base_url,
            llm_temperature: config.llm_temperature,
            ..Self::default()
        }
    }
}

/// Build the same application runtime used by `kotelid`, without opening
/// transport listeners.
pub async fn initialize_runtime(config: CliConfig) -> CliResult<DaemonRuntime> {
    let project_root = std::env::current_dir().map_err(CliError::internal)?;
    initialize_runtime_at(config, project_root).await
}

/// Build the shared application runtime for an explicit project root.
pub async fn initialize_runtime_at(
    config: CliConfig,
    project_root: impl Into<PathBuf>,
) -> CliResult<DaemonRuntime> {
    let resolved = resolve_runtime_config(config, project_root)?;
    bootstrap_daemon_runtime(&resolved)
        .await
        .map_err(CliError::internal)
}

fn resolve_runtime_config(
    config: CliConfig,
    project_root: impl Into<PathBuf>,
) -> CliResult<ResolvedDaemonConfig> {
    load_daemon_config(config.into(), project_root).map_err(map_config_error)
}

/// Join a command run with the shutdown of the runtime it built.
///
/// WHY: every self-contained command (`task create`, `chat`, `start`) builds
/// a runtime, runs, then shuts it down; three copies of this match disagreed
/// about precedence. A run failure outranks a shutdown failure so teardown
/// noise never masks the root cause.
pub fn join_run_and_shutdown(
    run_result: CliResult<()>,
    shutdown_result: CliResult<()>,
) -> CliResult<()> {
    match (run_result, shutdown_result) {
        (Err(error), _) => Err(error),
        (Ok(()), Err(error)) => Err(error),
        (Ok(()), Ok(())) => Ok(()),
    }
}

fn map_config_error(error: DaemonConfigError) -> CliError {
    match error {
        DaemonConfigError::Environment { .. }
        | DaemonConfigError::Parse { .. }
        | DaemonConfigError::Invalid(_)
        | DaemonConfigError::Credentials(_) => CliError::InvalidInput(error.to_string()),
        DaemonConfigError::Initialize { .. } | DaemonConfigError::Read { .. } => {
            CliError::internal(error)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cli_overrides_map_without_inventing_transport_settings() {
        let overrides = DaemonConfigOverrides::from(CliConfig {
            llm_provider: Some("mock".into()),
            workers: Some(2),
            repo_path: Some(PathBuf::from("repo")),
            ..CliConfig::default()
        });

        assert_eq!(overrides.llm_provider.as_deref(), Some("mock"));
        assert_eq!(overrides.workers, Some(2));
        assert_eq!(overrides.repo_path, Some(PathBuf::from("repo")));
        assert!(overrides.port.is_none());
        assert!(overrides.http_port.is_none());
    }

    #[test]
    fn cli_uses_the_application_config_precedence_without_a_second_resolver() {
        let root = tempfile::tempdir().unwrap();
        // WHY a scratch home: the resolver reads (and seeds) `~/.koteli`, and
        // a developer's own file must neither break nor be written by a test.
        let home = tempfile::tempdir().unwrap();
        let saved = ["HOME", "USERPROFILE"].map(|name| (name, std::env::var_os(name)));
        // SAFETY: no other test in this binary reads or sets the home
        // variables, and they are restored before this test returns.
        unsafe {
            std::env::set_var("HOME", home.path());
            std::env::set_var("USERPROFILE", home.path());
        }
        let config_dir = root.path().join(".koteli");
        std::fs::create_dir_all(&config_dir).unwrap();
        // The runtime reads `~/.koteli` alone, so this file must not reach it.
        std::fs::write(
            config_dir.join("koteli.toml"),
            "workers = 3\ndefault_agent = \"from-project\"\n",
        )
        .unwrap();

        let resolved = resolve_runtime_config(
            CliConfig {
                workers: Some(7),
                llm_provider: Some("mock".into()),
                ..CliConfig::default()
            },
            root.path(),
        )
        .unwrap();

        assert_eq!(resolved.workers, 7);
        assert_eq!(resolved.llm_provider, "mock");
        assert_ne!(resolved.default_agent, "from-project");
        for (name, value) in saved {
            // SAFETY: as above.
            unsafe {
                match value {
                    Some(value) => std::env::set_var(name, value),
                    None => std::env::remove_var(name),
                }
            }
        }
        assert_eq!(resolved.project_root, root.path());
    }

    #[test]
    fn run_failures_outrank_shutdown_failures() {
        let run_error = || CliError::OperationFailed("run failed".into());
        let shutdown_error = || CliError::Unavailable("shutdown failed".into());

        assert!(matches!(
            join_run_and_shutdown(Err(run_error()), Err(shutdown_error())),
            Err(CliError::OperationFailed(_))
        ));
        assert!(matches!(
            join_run_and_shutdown(Ok(()), Err(shutdown_error())),
            Err(CliError::Unavailable(_))
        ));
        assert!(join_run_and_shutdown(Ok(()), Ok(())).is_ok());
    }

    #[test]
    fn config_failures_keep_invalid_input_and_internal_categories_distinct() {
        assert!(matches!(
            map_config_error(DaemonConfigError::Invalid(
                "workers must be positive".into()
            )),
            CliError::InvalidInput(_)
        ));
        assert!(matches!(
            map_config_error(DaemonConfigError::Read {
                path: PathBuf::from(".koteli/koteli.toml"),
                source: std::io::Error::new(std::io::ErrorKind::PermissionDenied, "denied"),
            }),
            CliError::Internal(_)
        ));
    }
}
