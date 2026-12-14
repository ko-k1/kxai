use std::path::PathBuf;

use clap::Args;
use koteli_application::daemon::{
    AgentShellConfig, DaemonConfigError, LayeredDaemonFile, load_daemon_file,
    load_home_layered_daemon_file, load_layered_daemon_file, load_user_daemon_file, router_mode,
    session_table,
};
use koteli_client::discovery;
use koteli_shared::config_dir;

use crate::error::{CliError, CliResult};
use crate::output::format::{self, OutputFormat};

pub(super) mod render;

#[derive(Args)]
pub struct ConfigCommand {
    #[command(subcommand)]
    pub action: ConfigAction,
}

#[derive(clap::Subcommand)]
pub enum ConfigAction {
    /// Show each koteli.toml read here, the merged settings, and where each came from
    Show,
    /// Check that koteli.toml parses and uses only supported settings
    Validate,
}

pub async fn handle_config(command: ConfigCommand, output: OutputFormat) -> CliResult<()> {
    match command.action {
        ConfigAction::Show => handle_config_show(output),
        ConfigAction::Validate => handle_config_validate(output),
    }
}

fn handle_config_show(output: OutputFormat) -> CliResult<()> {
    let current_dir = std::env::current_dir().map_err(CliError::internal)?;
    // WHY the home file without a project: before `/init` it is the only
    // file anything reads, the daemon's settings included.
    let layered = match discovery::find_project_root(&current_dir) {
        Some(root) => Some((
            config_dir::resolve(&root, config_dir::CONFIG_FILE),
            load_layered_daemon_file(&root).map_err(map_config_error)?,
        )),
        None => Some((
            home_config_path(),
            load_home_layered_daemon_file().map_err(map_config_error)?,
        )),
    };
    let Some((path, layered)) = layered.filter(|(_, layered)| layered.any_file()) else {
        match output {
            OutputFormat::Text => {
                println!("No koteli.toml found. All settings use defaults or CLI flags.");
            }
            OutputFormat::Json => print!(
                "{}",
                format::render_json(&serde_json::json!({
                    "found": false,
                    "config": serde_json::Value::Null
                }))?
            ),
        }
        return Ok(());
    };
    match output {
        OutputFormat::Text => print!("{}", render::render_layers(&layered)),
        OutputFormat::Json => print!("{}", format::render_json(&show_json(path, &layered))?),
    }
    Ok(())
}

/// The `config show` JSON document.
///
/// WHY `path` and `config` keep their meaning: readers of the earlier
/// document keep working. `path` is the most specific `koteli.toml`, and
/// `config` the merged values, now with `allow_destructive` as it applies;
/// `files`, `sources`, and `ignored` are added.
fn show_json(path: Option<PathBuf>, layered: &LayeredDaemonFile) -> serde_json::Value {
    let mut document = serde_json::Map::new();
    document.insert("found".into(), true.into());
    document.insert("path".into(), serde_json::json!(path));
    document.insert("config".into(), render::config_json(&layered.config));
    document.extend(render::layers_json(layered));
    document.into()
}

fn handle_config_validate(output: OutputFormat) -> CliResult<()> {
    let current_dir = std::env::current_dir().map_err(CliError::internal)?;
    let found = match discovery::find_project_root(&current_dir) {
        Some(root) => config_dir::resolve(&root, config_dir::CONFIG_FILE)
            .map(|_| load_daemon_file(&root))
            .transpose(),
        None => home_config_path()
            .map(|_| load_user_daemon_file())
            .transpose(),
    };
    let Some(file) = found.map_err(map_config_error)? else {
        match output {
            OutputFormat::Text => println!("No koteli.toml found — nothing to validate."),
            OutputFormat::Json => print!(
                "{}",
                format::render_json(&serde_json::json!({
                    "valid": true,
                    "found": false
                }))?
            ),
        }
        return Ok(());
    };
    let (_, mut warnings) = session_table(file.sessions, file.conversations);
    warnings.extend(router_mode(file.router).1);
    warnings.extend(
        file.agent_shell
            .as_ref()
            .and_then(AgentShellConfig::warning),
    );
    match output {
        OutputFormat::Text => {
            // WHY stderr: stdout stays the one-line verdict a script reads.
            for warning in &warnings {
                eprintln!("warning: {warning}");
            }
            println!("koteli.toml is valid and uses supported settings.");
        }
        OutputFormat::Json => {
            let mut verdict = serde_json::json!({
                "valid": true,
                "found": true
            });
            if !warnings.is_empty() {
                verdict["warnings"] = serde_json::json!(warnings);
            }
            print!("{}", format::render_json(&verdict)?);
        }
    }
    Ok(())
}

/// The user's `~/.koteli/koteli.toml`, when it exists.
///
/// In a project, either level counts as "found" (`config_dir::resolve`): a
/// project inherits the user's settings for every key it omits, and
/// reporting only the project file would call a working setup unconfigured.
fn home_config_path() -> Option<PathBuf> {
    config_dir::home()
        .map(|dir| dir.join(config_dir::CONFIG_FILE))
        .filter(|path| path.exists())
}

fn map_config_error(error: DaemonConfigError) -> CliError {
    match error {
        DaemonConfigError::Parse { .. } | DaemonConfigError::Invalid(_) => {
            CliError::InvalidInput(error.to_string())
        }
        error => CliError::internal(error),
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use koteli_application::daemon::{
        ConfigFile, ConfigLevel, DaemonFileConfig, IgnoredReason, IgnoredSetting,
    };

    use super::*;

    /// Home sets the provider; the shared file sets `workers` and
    /// `allow_destructive = true`, neither of which applies from it.
    fn layered() -> LayeredDaemonFile {
        let shared = PathBuf::from("/p/.koteli/koteli.toml");
        LayeredDaemonFile {
            config: DaemonFileConfig {
                default_agent: Some("openai".into()),
                workers: Some(4),
                ..DaemonFileConfig::default()
            },
            files: vec![
                ConfigFile {
                    level: ConfigLevel::Home,
                    path: "/h/.koteli/koteli.toml".into(),
                    exists: true,
                },
                ConfigFile {
                    level: ConfigLevel::Project,
                    path: shared.clone(),
                    exists: true,
                },
                ConfigFile {
                    level: ConfigLevel::Local,
                    path: "/p/.koteli/koteli.local.toml".into(),
                    exists: false,
                },
            ],
            sources: [
                ("default_agent".to_owned(), ConfigLevel::Home),
                ("workers".to_owned(), ConfigLevel::Project),
                ("validation".to_owned(), ConfigLevel::Home),
            ]
            .into(),
            ignored: vec![
                IgnoredSetting {
                    key: "allow_destructive".into(),
                    level: ConfigLevel::Project,
                    path: shared.clone(),
                    reason: IgnoredReason::SharedFileMayNotRelax,
                },
                IgnoredSetting {
                    key: "workers".into(),
                    level: ConfigLevel::Project,
                    path: shared,
                    reason: IgnoredReason::DaemonReadsHomeOnly,
                },
            ],
        }
    }

    #[test]
    fn show_text_names_each_file_each_source_and_what_does_not_apply() {
        let text = render::render_layers(&layered());

        assert!(text.contains("home     /h/.koteli/koteli.toml\n"), "{text}");
        assert!(
            text.contains("local    /p/.koteli/koteli.local.toml  (not found)"),
            "{text}"
        );
        let row = |key: &str| {
            text.lines()
                .find(|line| line.trim_start().starts_with(key))
                .map(|line| {
                    line.split_whitespace()
                        .filter(|cell| *cell != "|")
                        .collect::<Vec<_>>()
                })
        };
        assert_eq!(
            row("default_agent"),
            Some(vec!["default_agent", "openai", "home"])
        );
        assert_eq!(row("workers"), Some(vec!["workers", "4", "project"]));
        assert_eq!(row("validation"), Some(vec!["validation", "(set)", "home"]));
        assert!(
            text.contains(
                "allow_destructive in project: a shared project file may not skip confirmations"
            ),
            "{text}"
        );
        assert!(
            text.contains(
                "workers in project: the daemon reads its settings from ~/.koteli/koteli.toml only"
            ),
            "{text}"
        );
    }

    #[test]
    fn show_json_keeps_path_and_config_and_adds_files_sources_and_ignored() {
        let json = show_json(Some("/p/.koteli/koteli.toml".into()), &layered());

        assert_eq!(json["found"], true);
        assert_eq!(json["path"], "/p/.koteli/koteli.toml");
        assert_eq!(json["config"]["workers"], 4);
        assert_eq!(json["config"]["allow_destructive"], serde_json::Value::Null);
        assert_eq!(json["files"][2]["level"], "local");
        assert_eq!(json["files"][2]["exists"], false);
        assert_eq!(json["sources"]["workers"], "project");
        assert_eq!(json["sources"]["default_agent"], "home");
        assert_eq!(json["ignored"][0]["key"], "allow_destructive");
        assert_eq!(json["ignored"][0]["reason"], "shared_file_may_not_relax");
        assert_eq!(json["ignored"][1]["reason"], "daemon_reads_home_only");
    }

    #[test]
    fn config_rendering_names_no_model_keys() {
        let config = DaemonFileConfig {
            default_agent: Some("openai".into()),
            repo_path: Some(Path::new("repo").into()),
            ..DaemonFileConfig::default()
        };

        let output = render::render_config(&config, &Default::default());

        assert!(output.contains("openai"));
        assert!(!output.contains("llm_provider") && !output.contains("llm_api_key"));
        let json = render::config_json(&config);
        assert_eq!(json["llm_api_key"], serde_json::Value::Null);
    }

    #[test]
    fn config_rendering_keeps_text_and_json_field_shapes_in_sync() {
        let config = DaemonFileConfig {
            workers: Some(4),
            ..DaemonFileConfig::default()
        };

        let text = render::render_config(&config, &Default::default());
        let json = render::config_json(&config);

        assert!(text.contains("workers"));
        assert!(!text.contains("default_agent"));
        assert_eq!(json["workers"], 4);
        assert_eq!(json["default_agent"], serde_json::Value::Null);
    }

    #[test]
    fn config_errors_preserve_invalid_and_internal_categories() {
        assert!(matches!(
            map_config_error(DaemonConfigError::Invalid("bad setting".into())),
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
