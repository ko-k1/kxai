//! Process argument parsing for the daemon executable.
//!
//! File loading, precedence, validation, and secret resolution live in
//! `koteli-application`; this module only preserves which values were explicitly
//! supplied on the command line.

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

/// What the daemon executable was asked on its command line.
///
/// `Debug` redacts the API key: [`DaemonConfigOverrides`] does.
#[derive(Debug, Clone, Default)]
pub struct Cli {
    /// The values given on the command line; `None` keeps the file's value
    /// or the default.
    pub overrides: DaemonConfigOverrides,
    /// Start in the background and return once the daemon is serving.
    pub daemonize: bool,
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

    /// LLM provider; without it, the model picked last, else none until one is
    /// set up (`mock` is the offline one).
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

    fn from_raw(raw: RawCli, matches: &ArgMatches) -> Self {
        Self {
            overrides: DaemonConfigOverrides {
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
            },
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
        assert_eq!(defaults.overrides.port, None);
        assert_eq!(defaults.overrides.workers, None);
        assert!(!defaults.daemonize);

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
        assert_eq!(explicit.overrides.port, Some(5001));
        assert_eq!(explicit.overrides.workers, Some(7));
        assert_eq!(explicit.overrides.context_window, Some(64_000));
    }

    #[test]
    fn every_flag_maps_to_application_overrides_and_the_key_stays_redacted() {
        let matches = RawCli::command()
            .try_get_matches_from([
                "kotelid",
                "--port",
                "5001",
                "--workers",
                "3",
                "--repo-path",
                "repo",
                "--repository-mode",
                "memory",
                "--llm-provider",
                "mock",
                "--llm-api-key",
                "secret",
                "--llm-model",
                "model",
                "--llm-base-url",
                "http://localhost",
                "--llm-temperature",
                "0.4",
                "--context-window",
                "32000",
                "--http-port",
                "5002",
                "--daemonize",
            ])
            .unwrap();
        let raw = RawCli::from_arg_matches(&matches).unwrap();
        let cli = Cli::from_raw(raw, &matches);
        assert!(cli.daemonize);
        assert!(!format!("{cli:?}").contains("secret"), "{cli:?}");
        let overrides = cli.overrides;

        assert_eq!(overrides.port, Some(5001));
        assert_eq!(overrides.workers, Some(3));
        assert_eq!(
            overrides.repo_path.as_deref(),
            Some(std::path::Path::new("repo"))
        );
        assert!(matches!(
            overrides.repository_mode,
            Some(RepositoryMode::Memory)
        ));
        assert_eq!(overrides.llm_provider.as_deref(), Some("mock"));
        assert_eq!(overrides.llm_api_key.as_deref(), Some("secret"));
        assert_eq!(overrides.llm_model.as_deref(), Some("model"));
        assert_eq!(overrides.llm_base_url.as_deref(), Some("http://localhost"));
        assert_eq!(overrides.llm_temperature, Some(0.4));
        assert_eq!(overrides.context_window, Some(32_000));
        assert_eq!(overrides.http_port, Some(5002));
    }
}
