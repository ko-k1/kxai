use crate::output::format;
use clap::Args;
use kxai_client::discovery;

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

pub async fn handle_config(command: ConfigCommand) -> anyhow::Result<()> {
    match command.action {
        ConfigAction::Show => handle_config_show().await,
        ConfigAction::Validate => handle_config_validate().await,
    }
}

async fn handle_config_show() -> anyhow::Result<()> {
    let cwd = std::env::current_dir()?;
    let root = match discovery::find_project_root(&cwd) {
        Some(r) => r,
        None => {
            println!("No .kxai/kxai.toml found. All settings use defaults or CLI flags.");
            return Ok(());
        }
    };
    let config_path = root.join(".kxai/kxai.toml");
    if !config_path.exists() {
        println!("No .kxai/kxai.toml found. All settings use defaults or CLI flags.");
        return Ok(());
    }
    let contents = std::fs::read_to_string(&config_path)?;
    println!("Configuration file: {}", config_path.display());
    println!();
    let value: toml::Value = toml::from_str(&contents)
        .map_err(|e| anyhow::anyhow!("failed to parse .kxai/kxai.toml: {e}"))?;
    let rows: Vec<Vec<String>> = match &value {
        toml::Value::Table(t) => t
            .iter()
            .map(|(k, v)| vec![k.clone(), v.to_string()])
            .collect(),
        _ => vec![],
    };
    if rows.is_empty() {
        println!("  (empty)");
    } else {
        format::print_table(&["Key", "Value"], &rows);
    }
    Ok(())
}

async fn handle_config_validate() -> anyhow::Result<()> {
    let cwd = std::env::current_dir()?;
    let root = match discovery::find_project_root(&cwd) {
        Some(r) => r,
        None => {
            println!("No .kxai/kxai.toml found — nothing to validate.");
            return Ok(());
        }
    };
    let config_path = root.join(".kxai/kxai.toml");
    if !config_path.exists() {
        println!("No .kxai/kxai.toml found — nothing to validate.");
        return Ok(());
    }
    let contents = std::fs::read_to_string(&config_path)?;
    match toml::from_str::<toml::Value>(&contents) {
        Ok(_) => {
            println!(".kxai/kxai.toml is valid TOML and parses correctly.");
        }
        Err(e) => {
            println!(".kxai/kxai.toml parse error: {e}");
        }
    }
    Ok(())
}
