use clap::Args;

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
    println!("Configuration (Phase 2 - self-contained mode):");
    println!("  Mode: single-process per invocation");
    println!("  Persistence: disabled (no cross-invocation state)");
    println!("  LLM providers are configured via CLI flags on `kxai task create` or `kxai start`");
    println!();
    println!("Supported LLM providers: mock, openai, anthropic, gemini, deepseek, groq,");
    println!("  lm-studio, ollama, openrouter, opencode, opencode-proxy, z-ai, 302-ai");
    Ok(())
}

async fn handle_config_validate() -> anyhow::Result<()> {
    println!("Configuration validation: Not yet implemented (Phase 3+).");
    println!("In single-process mode, configuration is provided via CLI flags and validated at runtime.");
    Ok(())
}
