use crate::output::format;
use clap::Args;
use kxai_client::client::DaemonClient;
use kxai_shared::id::AgentId;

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
    let cwd = std::env::current_dir()?;
    let mut client = match DaemonClient::connect(&cwd).await {
        Ok(c) => c,
        Err(_) => {
            println!("Daemon not found. Start one with `kxaid`.");
            return Ok(());
        }
    };
    let agents = client.list_agents().await?;
    if agents.is_empty() {
        println!("No agents.");
    } else {
        let rows: Vec<Vec<String>> = agents.into_iter().map(|id| vec![id]).collect();
        format::print_table(&["Agent ID"], &rows);
    }
    Ok(())
}

async fn handle_agent_inspect(_agent_id: String) -> anyhow::Result<()> {
    println!("Agent inspect requires a running daemon. Not available in single-process mode.");
    println!("(no inspect RPC exists on the daemon yet)");
    Ok(())
}

async fn handle_agent_kill(agent_id: String) -> anyhow::Result<()> {
    let cwd = std::env::current_dir()?;
    let mut client = match DaemonClient::connect(&cwd).await {
        Ok(c) => c,
        Err(_) => {
            println!("Daemon not found. Start one with `kxaid`.");
            return Ok(());
        }
    };
    let id: AgentId = match agent_id.parse() {
        Ok(id) => id,
        Err(_) => {
            println!("Invalid agent id: {agent_id}");
            return Ok(());
        }
    };
    client.kill_agent(&id).await?;
    println!("Kill request sent for agent {agent_id}");
    Ok(())
}
