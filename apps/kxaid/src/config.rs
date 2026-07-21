use std::path::{Path, PathBuf};

use clap::parser::ValueSource;
use clap::{ArgMatches, CommandFactory, FromArgMatches, Parser};
use kxai_infrastructure::llm::provider;
use kxai_infrastructure::sandbox::SandboxConfig;
use serde::Deserialize;

pub const DEFAULT_PORT: u16 = 42137;
pub const DEFAULT_WORKERS: usize = 5;
pub const DEFAULT_HTTP_PORT: u16 = 42138;
pub const DEFAULT_LLM_TEMPERATURE: f64 = 0.7;
pub const DEFAULT_AUTO_COMPACT_THRESHOLD: u8 = 80;

#[derive(Debug, Clone, Default)]
pub struct Cli {
    pub(crate) port: Option<u16>,
    pub(crate) workers: Option<usize>,
    pub(crate) repo_path: Option<PathBuf>,
    pub(crate) llm_provider: Option<String>,
    pub(crate) llm_api_key: Option<String>,
    pub(crate) llm_model: Option<String>,
    pub(crate) llm_base_url: Option<String>,
    pub(crate) llm_temperature: Option<f64>,
    pub(crate) context_window: Option<u64>,
    pub(crate) http_port: Option<u16>,
}

#[derive(Parser, Debug, Clone)]
#[command(
    name = "kxaid",
    version,
    about = "Kxai daemon — TCP backend for CLI/TUI/GUI clients"
)]
struct RawCli {
    #[arg(long, default_value_t = DEFAULT_PORT)]
    port: u16,

    #[arg(long, default_value_t = DEFAULT_WORKERS)]
    workers: usize,

    #[arg(long)]
    repo_path: Option<PathBuf>,

    #[arg(
        long,
        help = "LLM provider (openai, anthropic, gemini, deepseek, groq, lm-studio, ollama, openrouter, z-ai, 302-ai, opencode, opencode-proxy, opencode-zen)"
    )]
    llm_provider: Option<String>,

    #[arg(long, env = "KXAI_LLM_API_KEY")]
    llm_api_key: Option<String>,

    #[arg(long)]
    llm_model: Option<String>,

    #[arg(long)]
    llm_base_url: Option<String>,

    #[arg(long, default_value_t = DEFAULT_LLM_TEMPERATURE)]
    llm_temperature: f64,

    #[arg(long, value_parser = clap::value_parser!(u64).range(1..))]
    context_window: Option<u64>,

    #[arg(long)]
    http_port: Option<u16>,
}

/// Optional TOML config file at `.kxai/kxai.toml` (project root).
/// CLI flags override these values.
#[derive(Debug, Clone, Deserialize, Default)]
pub struct DaemonConfig {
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
    pub repo_path: Option<PathBuf>,
    pub http_port: Option<u16>,
    pub sandbox: Option<SandboxConfig>,
}

impl Cli {
    pub fn parse() -> Self {
        let matches = RawCli::command().get_matches();
        let raw = RawCli::from_arg_matches(&matches).unwrap_or_else(|err| err.exit());
        Self::from_raw(raw, &matches)
    }

    fn from_raw(raw: RawCli, matches: &ArgMatches) -> Self {
        Self {
            port: command_line_value(matches, "port", raw.port),
            workers: command_line_value(matches, "workers", raw.workers),
            repo_path: raw.repo_path,
            llm_provider: raw.llm_provider,
            llm_api_key: raw.llm_api_key,
            llm_model: raw.llm_model,
            llm_base_url: raw.llm_base_url,
            llm_temperature: command_line_value(matches, "llm_temperature", raw.llm_temperature),
            context_window: raw.context_window,
            http_port: raw.http_port,
        }
    }
}

fn command_line_value<T>(matches: &ArgMatches, id: &str, value: T) -> Option<T> {
    matches
        .value_source(id)
        .is_some_and(|source| source == ValueSource::CommandLine)
        .then_some(value)
}

#[derive(Debug, Clone)]
pub struct ResolvedDaemonConfig {
    pub project_root: PathBuf,
    pub port: u16,
    pub workers: usize,
    pub repo_path: Option<PathBuf>,
    pub llm_provider: String,
    pub llm_api_key: Option<String>,
    pub llm_model: Option<String>,
    pub llm_base_url: Option<String>,
    pub llm_temperature: f64,
    pub context_window: Option<u64>,
    pub auto_compact: bool,
    pub auto_compact_threshold: u8,
    pub http_port: u16,
    pub sandbox: Option<SandboxConfig>,
}

impl DaemonConfig {
    pub fn load(project_root: &Path) -> Self {
        let path = project_root.join(".kxai/kxai.toml");
        match std::fs::read_to_string(&path) {
            Ok(contents) => toml::from_str(&contents).unwrap_or_else(|e| {
                eprintln!("warning: failed to parse {}: {e}", path.display());
                DaemonConfig::default()
            }),
            Err(_) => DaemonConfig::default(),
        }
    }
}

impl ResolvedDaemonConfig {
    pub fn load(cli: Cli) -> anyhow::Result<Self> {
        let project_root = std::env::current_dir()?;
        Self::load_from_project_root(cli, project_root)
    }

    pub fn load_from_project_root(
        cli: Cli,
        project_root: impl Into<PathBuf>,
    ) -> anyhow::Result<Self> {
        let project_root = project_root.into();

        // Always use the current working directory for the .kxai config directory.
        // Walking up to an ancestor project can silently create daemon files in
        // the wrong place for the command the user ran.
        if let Err(e) = kxai_infrastructure::agent_profiles::generate_config_template(&project_root)
        {
            tracing::error!("Failed to create .kxai config directory: {e}");
            return Err(e.into());
        }

        let kxai_env = project_root.join(".kxai/.env");
        if kxai_env.exists() {
            dotenvy::from_path(kxai_env).ok();
        }

        let file_config = DaemonConfig::load(&project_root);
        Self::resolve(cli, file_config, project_root)
    }

    pub fn resolve(
        cli: Cli,
        file_config: DaemonConfig,
        project_root: PathBuf,
    ) -> anyhow::Result<Self> {
        let port = cli.port.or(file_config.port).unwrap_or(DEFAULT_PORT);
        let workers = cli
            .workers
            .or(file_config.workers)
            .unwrap_or(DEFAULT_WORKERS);
        let repo_path = cli.repo_path.or(file_config.repo_path);
        let llm_provider = cli
            .llm_provider
            .or(file_config.llm_provider)
            .ok_or_else(|| {
                anyhow::anyhow!(
                    "no LLM provider specified. Use --llm-provider or set llm_provider in .kxai/kxai.toml"
                )
            })?;
        let configured_api_key = cli.llm_api_key.or(file_config.llm_api_key);
        let llm_api_key =
            provider::resolve_api_key(&llm_provider, configured_api_key).or_else(|| {
                std::env::var("KXAI_LLM_API_KEY")
                    .ok()
                    .filter(|k| !k.is_empty())
            });
        let llm_model = cli.llm_model.or(file_config.llm_model);
        let llm_base_url = cli.llm_base_url.or(file_config.llm_base_url);
        let llm_temperature = cli
            .llm_temperature
            .or(file_config.llm_temperature)
            .unwrap_or(DEFAULT_LLM_TEMPERATURE);
        let context_window = cli.context_window.or(file_config.context_window);
        let auto_compact = file_config.auto_compact.unwrap_or(true);
        let auto_compact_threshold = file_config
            .auto_compact_threshold
            .unwrap_or(DEFAULT_AUTO_COMPACT_THRESHOLD);
        if !(51..=95).contains(&auto_compact_threshold) {
            anyhow::bail!("auto_compact_threshold must be between 51 and 95");
        }
        let http_port = cli
            .http_port
            .or(file_config.http_port)
            .unwrap_or(DEFAULT_HTTP_PORT);

        Ok(Self {
            project_root,
            port,
            workers,
            repo_path,
            llm_provider,
            llm_api_key,
            llm_model,
            llm_base_url,
            llm_temperature,
            context_window,
            auto_compact,
            auto_compact_threshold,
            http_port,
            sandbox: file_config.sandbox,
        })
    }
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use super::*;

    fn cli_with_provider(provider_name: &str) -> Cli {
        Cli {
            llm_provider: Some(provider_name.to_string()),
            ..Cli::default()
        }
    }

    #[test]
    fn cli_parser_preserves_defaults_without_marking_them_explicit() {
        let matches = RawCli::command().try_get_matches_from(["kxaid"]).unwrap();
        let raw = RawCli::from_arg_matches(&matches).unwrap();
        let cli = Cli::from_raw(raw, &matches);

        assert_eq!(cli.port, None);
        assert_eq!(cli.workers, None);
        assert_eq!(cli.llm_temperature, None);

        let matches = RawCli::command()
            .try_get_matches_from([
                "kxaid",
                "--port",
                "5001",
                "--workers",
                "7",
                "--llm-temperature",
                "0.4",
            ])
            .unwrap();
        let raw = RawCli::from_arg_matches(&matches).unwrap();
        let cli = Cli::from_raw(raw, &matches);

        assert_eq!(cli.port, Some(5001));
        assert_eq!(cli.workers, Some(7));
        assert_eq!(cli.llm_temperature, Some(0.4));

        let matches = RawCli::command()
            .try_get_matches_from(["kxaid", "--context-window", "64000"])
            .unwrap();
        let raw = RawCli::from_arg_matches(&matches).unwrap();
        assert_eq!(Cli::from_raw(raw, &matches).context_window, Some(64_000));
    }

    #[test]
    fn config_resolution_uses_defaults_without_file_values() {
        let resolved = ResolvedDaemonConfig::resolve(
            cli_with_provider("mock"),
            DaemonConfig::default(),
            PathBuf::from("/tmp/project"),
        )
        .unwrap();

        assert_eq!(resolved.project_root, PathBuf::from("/tmp/project"));
        assert_eq!(resolved.port, DEFAULT_PORT);
        assert_eq!(resolved.workers, DEFAULT_WORKERS);
        assert_eq!(resolved.http_port, DEFAULT_HTTP_PORT);
        assert_eq!(resolved.llm_temperature, DEFAULT_LLM_TEMPERATURE);
        assert_eq!(resolved.context_window, None);
        assert!(resolved.auto_compact);
        assert_eq!(resolved.auto_compact_threshold, 80);
        assert_eq!(resolved.llm_provider, "mock");
        assert_eq!(resolved.llm_api_key, None);
        assert_eq!(resolved.repo_path, None);
        assert_eq!(resolved.sandbox.map(|s| s.max_blob_size), None);
    }

    #[test]
    fn config_resolution_file_values_override_defaults() {
        let file_config = DaemonConfig {
            port: Some(5000),
            workers: Some(9),
            llm_provider: Some("mock".into()),
            llm_model: Some("file-model".into()),
            llm_base_url: Some("http://file".into()),
            llm_temperature: Some(0.2),
            repo_path: Some(PathBuf::from("repo-from-file")),
            http_port: Some(6000),
            sandbox: Some(SandboxConfig {
                max_blob_size: Some(128),
            }),
            ..DaemonConfig::default()
        };

        let resolved =
            ResolvedDaemonConfig::resolve(Cli::default(), file_config, PathBuf::from("/tmp/p"))
                .unwrap();

        assert_eq!(resolved.port, 5000);
        assert_eq!(resolved.workers, 9);
        assert_eq!(resolved.http_port, 6000);
        assert_eq!(resolved.llm_provider, "mock");
        assert_eq!(resolved.llm_model.as_deref(), Some("file-model"));
        assert_eq!(resolved.llm_base_url.as_deref(), Some("http://file"));
        assert_eq!(resolved.llm_temperature, 0.2);
        assert_eq!(
            resolved.repo_path.as_deref(),
            Some(Path::new("repo-from-file"))
        );
        assert_eq!(resolved.sandbox.and_then(|s| s.max_blob_size), Some(128));
    }

    #[test]
    fn config_resolution_explicit_cli_options_override_file_values() {
        let cli = Cli {
            port: Some(7000),
            workers: Some(11),
            repo_path: Some(PathBuf::from("repo-from-cli")),
            llm_provider: Some("mock".into()),
            llm_api_key: Some("cli-key".into()),
            llm_model: Some("cli-model".into()),
            llm_base_url: Some("http://cli".into()),
            llm_temperature: Some(0.9),
            context_window: Some(64_000),
            http_port: Some(8000),
        };
        let file_config = DaemonConfig {
            port: Some(5000),
            workers: Some(9),
            llm_provider: Some("openai".into()),
            llm_api_key: Some("file-key".into()),
            llm_model: Some("file-model".into()),
            llm_base_url: Some("http://file".into()),
            llm_temperature: Some(0.2),
            context_window: Some(32_000),
            auto_compact: Some(false),
            auto_compact_threshold: Some(75),
            repo_path: Some(PathBuf::from("repo-from-file")),
            http_port: Some(6000),
            sandbox: Some(SandboxConfig {
                max_blob_size: Some(128),
            }),
        };

        let resolved =
            ResolvedDaemonConfig::resolve(cli, file_config, PathBuf::from("/tmp/p")).unwrap();

        assert_eq!(resolved.port, 7000);
        assert_eq!(resolved.workers, 11);
        assert_eq!(resolved.http_port, 8000);
        assert_eq!(resolved.llm_provider, "mock");
        assert_eq!(resolved.llm_api_key.as_deref(), Some("cli-key"));
        assert_eq!(resolved.llm_model.as_deref(), Some("cli-model"));
        assert_eq!(resolved.llm_base_url.as_deref(), Some("http://cli"));
        assert_eq!(resolved.llm_temperature, 0.9);
        assert_eq!(resolved.context_window, Some(64_000));
        assert_eq!(
            resolved.repo_path.as_deref(),
            Some(Path::new("repo-from-cli"))
        );
        assert_eq!(resolved.sandbox.and_then(|s| s.max_blob_size), Some(128));
    }

    #[test]
    fn config_resolution_requires_llm_provider() {
        let err =
            ResolvedDaemonConfig::resolve(Cli::default(), DaemonConfig::default(), PathBuf::new())
                .unwrap_err();

        assert_eq!(
            err.to_string(),
            "no LLM provider specified. Use --llm-provider or set llm_provider in .kxai/kxai.toml"
        );
    }

    #[test]
    fn rejects_auto_compaction_threshold_outside_safe_range() {
        let error = ResolvedDaemonConfig::resolve(
            cli_with_provider("mock"),
            DaemonConfig {
                auto_compact_threshold: Some(50),
                ..DaemonConfig::default()
            },
            PathBuf::new(),
        )
        .unwrap_err();
        assert!(error.to_string().contains("between 51 and 95"));
    }
}
