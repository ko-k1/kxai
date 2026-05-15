use clap::Args;

#[derive(Args)]
pub struct AgentCommand {
    #[command(subcommand)]
    pub action: AgentAction,
}

#[derive(clap::Subcommand)]
pub enum AgentAction {
    List,
    Inspect { agent_id: String },
    Kill { agent_id: String },
}

pub async fn handle_agent(command: AgentCommand) -> anyhow::Result<()> {
    match command.action {
        AgentAction::List => handle_agent_list().await,
        AgentAction::Inspect { agent_id } => handle_agent_inspect(agent_id).await,
        AgentAction::Kill { agent_id } => handle_agent_kill(agent_id).await,
    }
}

async fn handle_agent_list() -> anyhow::Result<()> {
    println!("Agent listing requires a running daemon (single-process mode does not support cross-invocation state).");
    println!("Use `kxai start` to run in daemon mode, then query agents from another terminal.");
    Ok(())
}

async fn handle_agent_inspect(_agent_id: String) -> anyhow::Result<()> {
    println!("Agent inspect requires a running daemon. Not available in single-process mode.");
    Ok(())
}

async fn handle_agent_kill(_agent_id: String) -> anyhow::Result<()> {
    println!("Agent kill requires a running daemon. Not available in single-process mode.");
    Ok(())
}
