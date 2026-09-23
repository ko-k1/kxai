//! Process argument parsing for the daemon executable.
//!
//! File loading, precedence, validation, and secret resolution live in
//! `koteli-application`; this module only preserves which values were explicitly
//! supplied on the command line.

use std::fmt;
use std::path::PathBuf;

use clap::parser::ValueSource;
use clap::{ArgMatches, CommandFactory, FromArgMatches, Parser, ValueEnum};
use koteli_application::daemon::{
    DEFAULT_PORT, DEFAULT_WORKERS, DaemonConfigOverrides, RepositoryMode,
};

#[derive(Debug, Clone, Copy, ValueEnum)]
enum RepositoryModeArg {
    Project,
    Memory,
}

impl From<RepositoryModeArg> for RepositoryMode {
    fn from(value: RepositoryModeArg) -> Self {
        match value {
            RepositoryModeArg::Project => Self::Project,
            RepositoryModeArg::Memory => Self::Memory,
        }
    }
}

#[derive(Clone, Default)]
pub struct Cli {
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
    /// Start in the background and return once the daemon is serving.
    pub daemonize: bool,
}

impl fmt::Debug for Cli {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("Cli")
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
            .field("daemonize", &self.daemonize)
            .finish()
    }
}

#[derive(Parser)]
#[command(name = "kotelid", version, about = "Koteli daemon")]
struct RawCli {
    /// TCP port for CLI/TUI/GUI clients.
    #[arg(long, default_value_t = DEFAULT_PORT)]
    port: u16,

    /// Maximum number of concurrent workers.
    #[arg(long, default_value_t = DEFAULT_WORKERS)]
    workers: usize,

    /// Filesystem repository path (defaults to the daemon project root).
    #[arg(long)]
    repo_path: Option<PathBuf>,

    /// Repository backing mode (project by default, or explicit volatile memory).
    #[arg(long, value_enum)]
    repository_mode: Option<RepositoryModeArg>,

    /// LLM provider (defaults to offline `mock`).
    #[arg(long)]
    llm_provider: Option<String>,

    /// LLM API key.
    #[arg(long)]
    llm_api_key: Option<String>,

    /// LLM model override.
    #[arg(long)]
    llm_model: Option<String>,

    /// OpenAI-compatible base URL override.
    #[arg(long)]
    llm_base_url: Option<String>,

    /// LLM sampling temperature override.
    #[arg(long)]
    llm_temperature: Option<f64>,

    /// Context-window override in tokens.
    #[arg(long)]
    context_window: Option<u64>,

    /// Loopback HTTP dashboard/API port.
    #[arg(long)]
    http_port: Option<u16>,

    /// Start in the background, logging to ~/.koteli/kotelid.log, and return
    /// once the daemon is serving.
    #[arg(long)]
    daemonize: bool,
}

impl Cli {
    pub fn parse() -> Self {
        let matches = RawCli::command().get_matches();
        let raw = RawCli::from_arg_matches(&matches).unwrap_or_else(|error| error.exit());
        Self::from_raw(raw, &matches)
    }

    pub fn into_overrides(self) -> DaemonConfigOverrides {
        DaemonConfigOverrides {
            port: self.port,
            workers: self.workers,
            repo_path: self.repo_path,
            repository_mode: self.repository_mode,
            llm_provider: self.llm_provider,
            llm_api_key: self.llm_api_key,
            llm_model: self.llm_model,
            llm_base_url: self.llm_base_url,
            llm_temperature: self.llm_temperature,
            context_window: self.context_window,
            http_port: self.http_port,
        }
    }

    fn from_raw(raw: RawCli, matches: &ArgMatches) -> Self {
        Self {
            port: command_line_value(matches, "port", raw.port),
            workers: command_line_value(matches, "workers", raw.workers),
            repo_path: raw.repo_path,
            repository_mode: raw.repository_mode.map(Into::into),
            llm_provider: raw.llm_provider,
            llm_api_key: raw.llm_api_key,
            llm_model: raw.llm_model,
            llm_base_url: raw.llm_base_url,
            llm_temperature: raw.llm_temperature,
            context_window: raw.context_window,
            http_port: raw.http_port,
            daemonize: raw.daemonize,
        }
    }
}

fn command_line_value<T>(matches: &ArgMatches, id: &str, value: T) -> Option<T> {
    matches
        .value_source(id)
        .is_some_and(|source| source == ValueSource::CommandLine)
        .then_some(value)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parser_distinguishes_defaults_from_explicit_overrides() {
        let matches = RawCli::command().try_get_matches_from(["kotelid"]).unwrap();
        let raw = RawCli::from_arg_matches(&matches).unwrap();
        let defaults = Cli::from_raw(raw, &matches);
        assert_eq!(defaults.port, None);
        assert_eq!(defaults.workers, None);

        let matches = RawCli::command()
            .try_get_matches_from([
                "kotelid",
                "--port",
                "5001",
                "--workers",
                "7",
                "--context-window",
                "64000",
            ])
            .unwrap();
        let raw = RawCli::from_arg_matches(&matches).unwrap();
        let explicit = Cli::from_raw(raw, &matches);
        assert_eq!(explicit.port, Some(5001));
        assert_eq!(explicit.workers, Some(7));
        assert_eq!(explicit.context_window, Some(64_000));
    }

    #[test]
    fn every_cli_value_maps_to_application_overrides() {
        let overrides = Cli {
            port: Some(5001),
            workers: Some(3),
            repo_path: Some(PathBuf::from("repo")),
            repository_mode: Some(RepositoryMode::Project),
            llm_provider: Some("mock".into()),
            llm_api_key: Some("secret".into()),
            llm_model: Some("model".into()),
            llm_base_url: Some("http://localhost".into()),
            llm_temperature: Some(0.4),
            context_window: Some(32_000),
            http_port: Some(5002),
            daemonize: false,
        }
        .into_overrides();

        assert_eq!(overrides.port, Some(5001));
        assert_eq!(overrides.workers, Some(3));
        assert_eq!(
            overrides.repo_path.as_deref(),
            Some(std::path::Path::new("repo"))
        );
        assert_eq!(overrides.llm_provider.as_deref(), Some("mock"));
        assert_eq!(overrides.llm_api_key.as_deref(), Some("secret"));
        assert_eq!(overrides.llm_model.as_deref(), Some("model"));
        assert_eq!(overrides.llm_base_url.as_deref(), Some("http://localhost"));
        assert_eq!(overrides.llm_temperature, Some(0.4));
        assert_eq!(overrides.context_window, Some(32_000));
        assert_eq!(overrides.http_port, Some(5002));
    }
}
