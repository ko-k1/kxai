use std::path::PathBuf;

use clap::Args;
use kxai_application::daemon::{DaemonConfigError, DaemonFileConfig, load_daemon_file};
use kxai_client::discovery;

use crate::error::{CliError, CliResult};
use crate::output::format::{self, OutputFormat};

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
                println!("No .kxai/kxai.toml found. All settings use defaults or CLI flags.");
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
            print!("{}", render_config(&config));
        }
        OutputFormat::Json => print!(
            "{}",
            format::render_json(&serde_json::json!({
                "found": true,
                "path": path,
                "config": config_json(&config)
            }))?
        ),
    }
    Ok(())
}

fn handle_config_validate(output: OutputFormat) -> CliResult<()> {
    let Some((root, _)) = project_config_path()? else {
        match output {
            OutputFormat::Text => println!("No .kxai/kxai.toml found — nothing to validate."),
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
        OutputFormat::Text => println!(".kxai/kxai.toml is valid and uses supported settings."),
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
    let path = root.join(".kxai/kxai.toml");
    Ok(path.exists().then_some((root, path)))
}

fn map_config_error(error: DaemonConfigError) -> CliError {
    match error {
        DaemonConfigError::Parse { .. } | DaemonConfigError::Invalid(_) => {
            CliError::InvalidInput(error.to_string())
        }
        error => CliError::internal(error),
    }
}

fn render_config(config: &DaemonFileConfig) -> String {
    let mut rows = Vec::new();
    push_option(&mut rows, "port", config.port);
    push_option(&mut rows, "workers", config.workers);
    push_option_ref(&mut rows, "llm_provider", config.llm_provider.as_deref());
    if config.llm_api_key.is_some() {
        rows.push(vec!["llm_api_key".into(), "<redacted>".into()]);
    }
    push_option_ref(&mut rows, "llm_model", config.llm_model.as_deref());
    push_option_ref(&mut rows, "llm_base_url", config.llm_base_url.as_deref());
    push_option(&mut rows, "llm_temperature", config.llm_temperature);
    push_option(&mut rows, "context_window", config.context_window);
    push_option(&mut rows, "auto_compact", config.auto_compact);
    push_option(
        &mut rows,
        "auto_compact_threshold",
        config.auto_compact_threshold,
    );
    if let Some(mode) = config.repository_mode {
        rows.push(vec![
            "repository_mode".into(),
            format!("{mode:?}").to_lowercase(),
        ]);
    }
    if let Some(path) = &config.repo_path {
        rows.push(vec!["repo_path".into(), path.display().to_string()]);
    }
    push_option(&mut rows, "http_port", config.http_port);
    if let Some(sandbox) = config.sandbox {
        rows.push(vec!["sandbox".into(), format!("{sandbox:?}")]);
    }
    if let Some(sandbox) = &config.agent_sandbox {
        rows.push(vec!["agent_sandbox".into(), format!("{sandbox:?}")]);
    }
    if let Some(shell) = &config.agent_shell {
        rows.push(vec!["agent_shell".into(), format!("{shell:?}")]);
    }

    if rows.is_empty() {
        "  (empty)\n".into()
    } else {
        format::render_table(&["Key", "Value"], &rows)
    }
}

fn config_json(config: &DaemonFileConfig) -> serde_json::Value {
    serde_json::json!({
        "port": config.port,
        "workers": config.workers,
        "llm_provider": config.llm_provider,
        "llm_api_key": config.llm_api_key.as_ref().map(|_| "<redacted>"),
        "llm_model": config.llm_model,
        "llm_base_url": config.llm_base_url,
        "llm_temperature": config.llm_temperature,
        "context_window": config.context_window,
        "auto_compact": config.auto_compact,
        "auto_compact_threshold": config.auto_compact_threshold,
        "repository_mode": config.repository_mode.map(|mode| format!("{mode:?}").to_lowercase()),
        "repo_path": config.repo_path,
        "http_port": config.http_port,
        "sandbox": config.sandbox.as_ref().map(|sandbox| format!("{sandbox:?}")),
        "agent_sandbox": config.agent_sandbox.as_ref().map(|sandbox| format!("{sandbox:?}")),
        "agent_shell": config.agent_shell.as_ref().map(|shell| format!("{shell:?}"))
    })
}

fn push_option<T: std::fmt::Display>(rows: &mut Vec<Vec<String>>, key: &str, value: Option<T>) {
    if let Some(value) = value {
        rows.push(vec![key.into(), value.to_string()]);
    }
}

fn push_option_ref(rows: &mut Vec<Vec<String>>, key: &str, value: Option<&str>) {
    if let Some(value) = value {
        rows.push(vec![key.into(), value.into()]);
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::*;

    #[test]
    fn config_rendering_redacts_api_key() {
        let config = DaemonFileConfig {
            llm_provider: Some("openai".into()),
            llm_api_key: Some("secret-value".into()),
            repo_path: Some(Path::new("repo").into()),
            ..DaemonFileConfig::default()
        };

        let output = render_config(&config);

        assert!(output.contains("openai"));
        assert!(output.contains("<redacted>"));
        assert!(!output.contains("secret-value"));
        let json = config_json(&config);
        assert_eq!(json["llm_api_key"], "<redacted>");
        assert!(!json.to_string().contains("secret-value"));
    }

    #[test]
    fn config_errors_preserve_invalid_and_internal_categories() {
        assert!(matches!(
            map_config_error(DaemonConfigError::Invalid("bad setting".into())),
            CliError::InvalidInput(_)
        ));
        assert!(matches!(
            map_config_error(DaemonConfigError::Read {
                path: PathBuf::from(".kxai/kxai.toml"),
                source: std::io::Error::new(std::io::ErrorKind::PermissionDenied, "denied"),
            }),
            CliError::Internal(_)
        ));
    }
}
