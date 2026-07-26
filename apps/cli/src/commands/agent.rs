use clap::Args;
use kxai_shared::id::AgentId;

use crate::error::{CliError, CliResult};
use crate::gateway::{AgentGateway, DaemonGateway};
use crate::output::format::{self, OutputFormat};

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

pub async fn handle_agent(command: AgentCommand, output: OutputFormat) -> CliResult<()> {
    match command.action {
        AgentAction::List => {
            let mut gateway = DaemonGateway::connect_current_dir().await?;
            print!("{}", list_agents(&mut gateway, output).await?);
            Ok(())
        }
        AgentAction::Inspect { agent_id } => Err(CliError::Unsupported(format!(
            "agent inspect is unsupported: the daemon has no inspect RPC for {agent_id}"
        ))),
        AgentAction::Kill { agent_id } => {
            let parsed = parse_agent_id(&agent_id)?;
            let mut gateway = DaemonGateway::connect_current_dir().await?;
            gateway.kill_agent(&parsed).await?;
            match output {
                OutputFormat::Text => println!("Kill request sent for agent {parsed}"),
                OutputFormat::Json => print!(
                    "{}",
                    format::render_json(&serde_json::json!({
                        "agent_id": parsed.to_string(),
                        "action": "kill_requested"
                    }))?
                ),
            }
            Ok(())
        }
    }
}

async fn list_agents(gateway: &mut impl AgentGateway, output: OutputFormat) -> CliResult<String> {
    let agents = gateway.list_agents().await?;
    if output == OutputFormat::Json {
        return format::render_json(&agents);
    }
    if agents.is_empty() {
        return Ok("No agents.\n".into());
    }
    let rows = agents
        .into_iter()
        .map(|agent_id| vec![agent_id])
        .collect::<Vec<_>>();
    Ok(format::render_table(&["Agent ID"], &rows))
}

fn parse_agent_id(agent_id: &str) -> CliResult<AgentId> {
    agent_id
        .parse()
        .map_err(|_| CliError::InvalidInput(format!("invalid agent id: {agent_id}")))
}

#[cfg(test)]
mod tests {
    use async_trait::async_trait;

    use super::*;

    struct FakeAgentGateway {
        agents: Vec<String>,
        killed: Vec<AgentId>,
    }

    struct FailingAgentGateway;

    #[async_trait]
    impl AgentGateway for FakeAgentGateway {
        async fn list_agents(&mut self) -> CliResult<Vec<String>> {
            Ok(self.agents.clone())
        }

        async fn kill_agent(&mut self, agent_id: &AgentId) -> CliResult<()> {
            self.killed.push(*agent_id);
            Ok(())
        }
    }

    #[async_trait]
    impl AgentGateway for FailingAgentGateway {
        async fn list_agents(&mut self) -> CliResult<Vec<String>> {
            Err(CliError::Unavailable("daemon offline".into()))
        }

        async fn kill_agent(&mut self, _agent_id: &AgentId) -> CliResult<()> {
            Err(CliError::internal(anyhow::anyhow!("broken response")))
        }
    }

    #[tokio::test]
    async fn fake_gateway_renders_agent_list_and_records_kill() {
        let agent_id = AgentId::new();
        let mut gateway = FakeAgentGateway {
            agents: vec![agent_id.to_string()],
            killed: Vec::new(),
        };

        let output = list_agents(&mut gateway, OutputFormat::Text).await.unwrap();
        gateway.kill_agent(&agent_id).await.unwrap();

        assert!(output.contains(&agent_id.to_string()));
        assert_eq!(gateway.killed, [agent_id]);
    }

    #[test]
    fn invalid_agent_id_has_invalid_input_exit_category() {
        let error = parse_agent_id("not-an-agent").unwrap_err();
        assert!(matches!(error, CliError::InvalidInput(_)));
        assert_eq!(error.exit_status(), 2);
    }

    #[tokio::test]
    async fn agent_use_cases_preserve_unavailable_and_internal_failures() {
        let mut gateway = FailingAgentGateway;
        assert!(matches!(
            list_agents(&mut gateway, OutputFormat::Text).await,
            Err(CliError::Unavailable(_))
        ));
        assert!(matches!(
            gateway.kill_agent(&AgentId::new()).await,
            Err(CliError::Internal(_))
        ));
    }
}
