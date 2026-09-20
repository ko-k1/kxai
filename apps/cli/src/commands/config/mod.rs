use std::path::PathBuf;

use clap::Args;
use koteli_application::daemon::{DaemonConfigError, load_daemon_file};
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
    Show,
    Validate,
}

pub async fn handle_config(command: ConfigCommand, output: OutputFormat) -> CliResult<()> {
    match command.action {
        ConfigAction::Show => handle_config_show(output),
        ConfigAction::Validate => handle_config_validate(output),
    }
}

fn handle_config_show(output: OutputFormat) -> CliResult<()> {
    let Some((root, path)) = project_config_path()? else {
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
    let config = load_daemon_file(&root).map_err(map_config_error)?;
    match output {
        OutputFormat::Text => {
            println!("Configuration file: {}", path.display());
            println!();
            print!("{}", render::render_config(&config));
        }
        OutputFormat::Json => print!(
            "{}",
            format::render_json(&serde_json::json!({
                "found": true,
                "path": path,
                "config": render::config_json(&config)
            }))?
        ),
    }
    Ok(())
}

fn handle_config_validate(output: OutputFormat) -> CliResult<()> {
    let Some((root, _)) = project_config_path()? else {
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
    load_daemon_file(&root).map_err(map_config_error)?;
    match output {
        OutputFormat::Text => println!("koteli.toml is valid and uses supported settings."),
        OutputFormat::Json => print!(
            "{}",
            format::render_json(&serde_json::json!({
                "valid": true,
                "found": true
            }))?
        ),
    }
    Ok(())
}

fn project_config_path() -> CliResult<Option<(PathBuf, PathBuf)>> {
    let current_dir = std::env::current_dir().map_err(CliError::internal)?;
    let Some(root) = discovery::find_project_root(&current_dir) else {
        return Ok(None);
    };
    // Either level counts as "found": a project inherits the user's settings
    // for every key it omits, and reporting only the project file would call a
    // working setup unconfigured.
    let path = config_dir::resolve(&root, config_dir::CONFIG_FILE);
    Ok(path.map(|path| (root, path)))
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

    use koteli_application::daemon::DaemonFileConfig;

    use super::*;

    #[test]
    fn config_rendering_redacts_api_key() {
        let config = DaemonFileConfig {
            llm_provider: Some("openai".into()),
            llm_api_key: Some("secret-value".into()),
            repo_path: Some(Path::new("repo").into()),
            ..DaemonFileConfig::default()
        };

        let output = render::render_config(&config);

        assert!(output.contains("openai"));
        assert!(output.contains("<redacted>"));
        assert!(!output.contains("secret-value"));
        let json = render::config_json(&config);
        assert_eq!(json["llm_api_key"], "<redacted>");
        assert!(!json.to_string().contains("secret-value"));
    }

    #[test]
    fn config_rendering_keeps_text_and_json_field_shapes_in_sync() {
        let config = DaemonFileConfig {
            workers: Some(4),
            ..DaemonFileConfig::default()
        };

        let text = render::render_config(&config);
        let json = render::config_json(&config);

        assert!(text.contains("workers"));
        assert!(!text.contains("llm_provider"));
        assert_eq!(json["workers"], 4);
        assert_eq!(json["llm_provider"], serde_json::Value::Null);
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
