use clap::Args;
use koteli_protocol::{GraphNodeDetail, GraphNodeState, GraphTimelineEntry};
use koteli_shared::id::AgentId;
use koteli_shared::message::AgentSteer;

use crate::commands::ids::parse_agent_id;
use crate::error::CliResult;
use crate::gateway::{AgentGateway, DaemonGateway};
use crate::output::format::{self, OutputFormat};

#[derive(Args)]
pub struct AgentCommand {
    #[command(subcommand)]
    pub action: AgentAction,
}

#[derive(clap::Subcommand)]
pub enum AgentAction {
    /// The ids of the agents running now.
    List,
    /// One agent: its task, session, parent, state, and model calls.
    Inspect { agent_id: String },
    /// Stop a running agent by cancelling the task it works on.
    Kill { agent_id: String },
    /// Steer a running worker; it acts at its next model turn or tool call.
    Steer {
        agent_id: String,
        #[command(subcommand)]
        action: SteerAction,
    },
}

#[derive(clap::Subcommand, Debug, PartialEq, Eq)]
pub enum SteerAction {
    /// Add a message before the worker's next model turn.
    Ask { text: String },
    /// Stop at the next model turn or tool call and wait.
    Interrupt,
    /// Wait for a human after every model turn and before every tool call.
    TakeControl,
    /// Go back to working alone.
    Release,
    /// Run the tool call that waits for a decision.
    Approve { call_id: String },
    /// Skip the tool call that waits for a decision.
    Deny {
        call_id: String,
        #[arg(long)]
        reason: Option<String>,
    },
}

impl SteerAction {
    fn into_steer(self) -> AgentSteer {
        match self {
            Self::Ask { text } => AgentSteer::Ask { text },
            Self::Interrupt => AgentSteer::Interrupt,
            Self::TakeControl => AgentSteer::TakeControl,
            Self::Release => AgentSteer::Release,
            Self::Approve { call_id } => AgentSteer::Approve { call_id },
            Self::Deny { call_id, reason } => AgentSteer::Deny { call_id, reason },
        }
    }

    /// The past-tense line the text output prints.
    fn done(&self) -> &'static str {
        match self {
            Self::Ask { .. } => "message queued for",
            Self::Interrupt => "interrupt sent to",
            Self::TakeControl => "control taken of",
            Self::Release => "control released to",
            Self::Approve { .. } => "approval sent to",
            Self::Deny { .. } => "denial sent to",
        }
    }
}

pub async fn handle_agent(command: AgentCommand, output: OutputFormat) -> CliResult<()> {
    match command.action {
        AgentAction::List => {
            let mut gateway = DaemonGateway::connect_current_dir().await?;
            print!("{}", list_agents(&mut gateway, output).await?);
            Ok(())
        }
        AgentAction::Inspect { agent_id } => {
            let parsed = parse_agent_id(&agent_id)?;
            let mut gateway = DaemonGateway::connect_current_dir().await?;
            print!("{}", inspect_agent(&mut gateway, &parsed, output).await?);
            Ok(())
        }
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
        AgentAction::Steer { agent_id, action } => {
            let parsed = parse_agent_id(&agent_id)?;
            let mut gateway = DaemonGateway::connect_current_dir().await?;
            print!(
                "{}",
                steer_agent(&mut gateway, &parsed, action, output).await?
            );
            Ok(())
        }
    }
}

/// Hand `action` to the worker and say what was sent; the worker reports
/// what it does through its agent events (`agent inspect`).
async fn steer_agent(
    gateway: &mut impl AgentGateway,
    agent_id: &AgentId,
    action: SteerAction,
    output: OutputFormat,
) -> CliResult<String> {
    let done = action.done();
    let steered = gateway.steer_agent(agent_id, action.into_steer()).await?;
    if output == OutputFormat::Json {
        return format::render_json(&steered);
    }
    Ok(format!(
        "{done} agent {} (task {}); it acts at its next model turn or tool call\n",
        steered.agent_id, steered.task_id
    ))
}

async fn list_agents(gateway: &mut impl AgentGateway, output: OutputFormat) -> CliResult<String> {
    let agents = gateway.list_agents().await?;
    if output == OutputFormat::Json {
        return format::render_json(&agents);
    }
    if agents.is_empty() && gateway.runs_coding_tasks() == Some(false) {
        return Ok(format::no_coding_tasks());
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

async fn inspect_agent(
    gateway: &mut impl AgentGateway,
    agent_id: &AgentId,
    output: OutputFormat,
) -> CliResult<String> {
    let detail = gateway.inspect_agent(agent_id).await?;
    if output == OutputFormat::Json {
        return format::render_json(&detail);
    }
    Ok(render_detail(&detail))
}

fn render_detail(detail: &GraphNodeDetail) -> String {
    let card = &detail.card;
    let metrics = &card.metrics;
    let or_dash = |value: &Option<String>| value.clone().unwrap_or_else(|| "-".into());
    let calls = format!(
        "{} ({} tokens{})",
        metrics.model_calls,
        metrics.tokens,
        if metrics.estimated { ", estimated" } else { "" }
    );
    let mut rows = vec![
        vec!["Agent ID".into(), card.id.clone()],
        vec!["Label".into(), card.label.clone()],
        vec!["Title".into(), card.title.clone()],
        vec!["Task ID".into(), card.task_id.clone()],
        vec!["Session".into(), or_dash(&card.session)],
        vec!["Parent".into(), or_dash(&card.parent_id)],
        vec!["State".into(), state_label(card.state).into()],
        vec![
            "Lifecycle".into(),
            card.lifecycle.map_or("-", |state| state.as_str()).into(),
        ],
        vec!["Control".into(), card.control.as_str().into()],
        vec![
            "Steerable".into(),
            if card.steerable { "yes" } else { "no" }.into(),
        ],
        vec!["Model".into(), or_dash(&metrics.model)],
        vec!["Model calls".into(), calls],
        vec![
            "Run time".into(),
            metrics
                .run_ms
                .map_or_else(|| "-".into(), |ms| format!("{:.1} s", ms as f64 / 1000.0)),
        ],
    ];
    if let Some(approval) = &card.pending_approval {
        rows.push(vec!["Waiting for".into(), approval.clone()]);
    }
    let mut text = format::render_table(&["Field", "Value"], &rows);
    text.push_str(&format!("\nTimeline ({})\n", detail.timeline.len()));
    for entry in &detail.timeline {
        push_entry(&mut text, entry);
    }
    text
}

fn state_label(state: GraphNodeState) -> &'static str {
    match state {
        GraphNodeState::Thinking => "thinking",
        GraphNodeState::ToolCalling => "tool_calling",
        GraphNodeState::Completed => "completed",
        GraphNodeState::Failed => "failed",
    }
}

/// One `[kind]` heading line per entry, its text indented below it.
fn push_entry(text: &mut String, entry: &GraphTimelineEntry) {
    let (heading, body) = match entry {
        GraphTimelineEntry::Thinking { text } => ("[thinking]".to_owned(), text.clone()),
        GraphTimelineEntry::Tool { tool, args, result } => {
            (format!("[tool] {tool} {args}"), format!("→ {result}"))
        }
        GraphTimelineEntry::Output { text } => ("[output]".to_owned(), text.clone()),
        GraphTimelineEntry::Message { role, text } => {
            (format!("[message {}]", role.as_str()), text.clone())
        }
        GraphTimelineEntry::Control { mode } => {
            (format!("[control] {}", mode.as_str()), String::new())
        }
        GraphTimelineEntry::Approval {
            call_id,
            tool,
            args,
            state,
        } => (
            format!("[approval {}] {tool} {args} ({call_id})", state.as_str()),
            String::new(),
        ),
        GraphTimelineEntry::Settled { failed } => (
            format!("[settled] {}", if *failed { "failed" } else { "completed" }),
            String::new(),
        ),
    };
    text.push_str(&heading);
    text.push('\n');
    for line in body.lines() {
        text.push_str("    ");
        text.push_str(line);
        text.push('\n');
    }
}

#[cfg(test)]
mod tests {
    use async_trait::async_trait;
    use koteli_protocol::{GraphCard, GraphMetrics};
    use koteli_shared::event::{AgentControlMode, AgentMessageRole, ApprovalState};

    use super::*;
    use crate::error::CliError;

    struct FakeAgentGateway {
        agents: Vec<String>,
        killed: Vec<AgentId>,
        detail: Option<GraphNodeDetail>,
        steered: Vec<AgentSteer>,
    }

    struct FailingAgentGateway;

    /// A daemon that lists no agent and says whether it runs coding tasks.
    struct NoAgents(Option<bool>);

    #[async_trait]
    impl AgentGateway for NoAgents {
        async fn list_agents(&mut self) -> CliResult<Vec<String>> {
            Ok(Vec::new())
        }

        async fn kill_agent(&mut self, _: &AgentId) -> CliResult<()> {
            unreachable!("the test lists agents only")
        }

        async fn inspect_agent(&mut self, _: &AgentId) -> CliResult<GraphNodeDetail> {
            unreachable!("the test lists agents only")
        }

        async fn steer_agent(
            &mut self,
            _: &AgentId,
            _: AgentSteer,
        ) -> CliResult<koteli_protocol::AgentSteeredResult> {
            unreachable!("the test lists agents only")
        }

        fn runs_coding_tasks(&self) -> Option<bool> {
            self.0
        }
    }

    /// I-101 M2: a daemon without coding tasks says why it lists no agent;
    /// the JSON stays the empty list.
    #[tokio::test]
    async fn a_daemon_without_coding_tasks_says_why_it_lists_no_agent() {
        let listed = list_agents(&mut NoAgents(Some(false)), OutputFormat::Text).await;
        assert_eq!(
            listed.unwrap(),
            "This daemon runs no coding tasks, so it keeps no tasks, agents, or world: start it with `[subagents] run_coding_task = true` in koteli.toml to run them.\n"
        );
        for said in [Some(true), None] {
            let listed = list_agents(&mut NoAgents(said), OutputFormat::Text).await;
            assert_eq!(listed.unwrap(), "No agents.\n");
        }
        assert_eq!(
            list_agents(&mut NoAgents(Some(false)), OutputFormat::Json)
                .await
                .unwrap(),
            list_agents(&mut NoAgents(None), OutputFormat::Json)
                .await
                .unwrap()
        );
    }

    #[async_trait]
    impl AgentGateway for FakeAgentGateway {
        async fn list_agents(&mut self) -> CliResult<Vec<String>> {
            Ok(self.agents.clone())
        }

        async fn kill_agent(&mut self, agent_id: &AgentId) -> CliResult<()> {
            self.killed.push(*agent_id);
            Ok(())
        }

        async fn inspect_agent(&mut self, agent_id: &AgentId) -> CliResult<GraphNodeDetail> {
            self.detail
                .clone()
                .ok_or_else(|| CliError::InvalidInput(format!("graph node {agent_id} not found")))
        }

        async fn steer_agent(
            &mut self,
            agent_id: &AgentId,
            steer: AgentSteer,
        ) -> CliResult<koteli_protocol::AgentSteeredResult> {
            self.steered.push(steer);
            Ok(koteli_protocol::AgentSteeredResult {
                agent_id: agent_id.to_string(),
                task_id: "task-1".into(),
            })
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

        async fn inspect_agent(&mut self, _agent_id: &AgentId) -> CliResult<GraphNodeDetail> {
            Err(CliError::Unavailable("daemon offline".into()))
        }

        async fn steer_agent(
            &mut self,
            _agent_id: &AgentId,
            _steer: AgentSteer,
        ) -> CliResult<koteli_protocol::AgentSteeredResult> {
            Err(CliError::InvalidInput("agent is not steerable".into()))
        }
    }

    fn worker_detail() -> GraphNodeDetail {
        GraphNodeDetail {
            next_cursor: 42,
            card: GraphCard {
                id: "agent-1".into(),
                label: "worker".into(),
                title: "Fix the parser".into(),
                parent_id: Some("agent-0".into()),
                task_id: "task-1".into(),
                session: Some("conversation-1".into()),
                state: GraphNodeState::Completed,
                lifecycle: Some(koteli_shared::lifecycle::LifecycleState::Waiting),
                control: AgentControlMode::Running,
                steerable: true,
                latest_line: Some("done".into()),
                pending_approval: Some("write_file src/lib.rs".into()),
                steps: 2,
                tool_calls: 1,
                metrics: GraphMetrics {
                    model_calls: 3,
                    tokens: 1234,
                    estimated: true,
                    model: Some("stub-model".into()),
                    run_ms: Some(2_150),
                },
            },
            timeline: vec![
                GraphTimelineEntry::Message {
                    role: AgentMessageRole::Task,
                    text: "Fix the parser".into(),
                },
                GraphTimelineEntry::Thinking {
                    text: "read it first\nthen edit".into(),
                },
                GraphTimelineEntry::Tool {
                    tool: "read_file".into(),
                    args: "src/lib.rs".into(),
                    result: "fn main() {}".into(),
                },
                GraphTimelineEntry::Control {
                    mode: AgentControlMode::Paused,
                },
                GraphTimelineEntry::Approval {
                    call_id: "call-7".into(),
                    tool: "write_file".into(),
                    args: "src/lib.rs".into(),
                    state: ApprovalState::Approved,
                },
                GraphTimelineEntry::Output {
                    text: "done".into(),
                },
                GraphTimelineEntry::Settled { failed: false },
            ],
        }
    }

    #[tokio::test]
    async fn inspect_renders_the_card_and_every_timeline_kind() {
        let mut gateway = FakeAgentGateway {
            agents: Vec::new(),
            killed: Vec::new(),
            detail: Some(worker_detail()),
            steered: Vec::new(),
        };

        let text = inspect_agent(&mut gateway, &AgentId::new(), OutputFormat::Text)
            .await
            .unwrap();

        for expected in [
            "agent-1",
            "Fix the parser",
            "task-1",
            "conversation-1",
            "agent-0",
            "completed",
            "waiting",
            "running",
            "Steerable",
            "stub-model",
            "3 (1234 tokens, estimated)",
            "2.1 s",
            "write_file src/lib.rs",
            "Timeline (7)",
            "[message task]\n    Fix the parser\n",
            "[thinking]\n    read it first\n    then edit\n",
            "[tool] read_file src/lib.rs\n    → fn main() {}\n",
            "[control] paused\n",
            "[approval approved] write_file src/lib.rs (call-7)\n",
            "[output]\n    done\n",
            "[settled] completed\n",
        ] {
            assert!(text.contains(expected), "missing {expected:?} in:\n{text}");
        }
    }

    #[tokio::test]
    async fn inspect_json_is_the_daemon_detail_unchanged() {
        let mut gateway = FakeAgentGateway {
            agents: Vec::new(),
            killed: Vec::new(),
            detail: Some(worker_detail()),
            steered: Vec::new(),
        };

        let json = inspect_agent(&mut gateway, &AgentId::new(), OutputFormat::Json)
            .await
            .unwrap();

        let parsed: GraphNodeDetail = serde_json::from_str(&json).unwrap();
        assert_eq!(parsed, worker_detail());
    }

    #[tokio::test]
    async fn inspect_keeps_not_found_and_unavailable_categories() {
        let mut missing = FakeAgentGateway {
            agents: Vec::new(),
            killed: Vec::new(),
            detail: None,
            steered: Vec::new(),
        };
        let error = inspect_agent(&mut missing, &AgentId::new(), OutputFormat::Text)
            .await
            .unwrap_err();
        assert_eq!(error.exit_status(), 2);

        let error = inspect_agent(
            &mut FailingAgentGateway,
            &AgentId::new(),
            OutputFormat::Text,
        )
        .await
        .unwrap_err();
        assert_eq!(error.exit_status(), 3);
    }

    #[tokio::test]
    async fn fake_gateway_renders_agent_list_and_records_kill() {
        let agent_id = AgentId::new();
        let mut gateway = FakeAgentGateway {
            agents: vec![agent_id.to_string()],
            killed: Vec::new(),
            detail: None,
            steered: Vec::new(),
        };

        let output = list_agents(&mut gateway, OutputFormat::Text).await.unwrap();
        gateway.kill_agent(&agent_id).await.unwrap();

        assert!(output.contains(&agent_id.to_string()));
        assert_eq!(gateway.killed, [agent_id]);
    }

    #[derive(clap::Parser)]
    struct Parsed {
        #[command(subcommand)]
        action: AgentAction,
    }

    fn parse(args: &[&str]) -> SteerAction {
        use clap::Parser;
        let parsed =
            Parsed::try_parse_from(["agent", "steer", "agent-1"].iter().chain(args).copied())
                .unwrap();
        let AgentAction::Steer { agent_id, action } = parsed.action else {
            panic!("not a steer command");
        };
        assert_eq!(agent_id, "agent-1");
        action
    }

    #[test]
    fn every_steering_action_parses_to_its_wire_action() {
        for (args, wire) in [
            (
                &["ask", "use the new API"][..],
                serde_json::json!({"action": "ask", "text": "use the new API"}),
            ),
            (&["interrupt"], serde_json::json!({"action": "interrupt"})),
            (
                &["take-control"],
                serde_json::json!({"action": "take_control"}),
            ),
            (&["release"], serde_json::json!({"action": "release"})),
            (
                &["approve", "call-7"],
                serde_json::json!({"action": "approve", "call_id": "call-7"}),
            ),
            (
                &["deny", "call-7", "--reason", "not that file"],
                serde_json::json!({"action": "deny", "call_id": "call-7", "reason": "not that file"}),
            ),
            (
                &["deny", "call-7"],
                serde_json::json!({"action": "deny", "call_id": "call-7"}),
            ),
        ] {
            let steer = parse(args).into_steer();
            assert_eq!(serde_json::to_value(steer).unwrap(), wire, "{args:?}");
        }
    }

    #[tokio::test]
    async fn steer_sends_the_action_and_says_what_was_sent() {
        let agent_id = AgentId::new();
        let mut gateway = FakeAgentGateway {
            agents: Vec::new(),
            killed: Vec::new(),
            detail: None,
            steered: Vec::new(),
        };

        let text = steer_agent(
            &mut gateway,
            &agent_id,
            SteerAction::Interrupt,
            OutputFormat::Text,
        )
        .await
        .unwrap();
        let json = steer_agent(
            &mut gateway,
            &agent_id,
            SteerAction::Ask {
                text: "stop".into(),
            },
            OutputFormat::Json,
        )
        .await
        .unwrap();

        assert_eq!(
            gateway.steered,
            [
                AgentSteer::Interrupt,
                AgentSteer::Ask {
                    text: "stop".into()
                }
            ]
        );
        assert_eq!(
            text,
            format!(
                "interrupt sent to agent {agent_id} (task task-1); it acts at its next model turn or tool call\n"
            )
        );
        let parsed: serde_json::Value = serde_json::from_str(&json).unwrap();
        assert_eq!(parsed["task_id"], "task-1");

        let error = steer_agent(
            &mut FailingAgentGateway,
            &agent_id,
            SteerAction::Release,
            OutputFormat::Text,
        )
        .await
        .unwrap_err();
        assert_eq!(error.exit_status(), 2, "a refused steer exits non-zero");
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
