use std::sync::Arc;

use async_trait::async_trait;
use koteli_core::chat::{ChatBackend, ChatConfig, ChatResponse};
use koteli_core::tool::{ChatMessage, ToolDef};
use koteli_graph::ToolCallEntry;
use koteli_shared::event::{AgentControlMode, AgentMessageRole, ApprovalState};
use koteli_shared::id::AgentId;

use super::*;
use crate::model::graph::GraphData;

struct NoopBackend;

#[async_trait]
impl ChatBackend for NoopBackend {
    async fn chat(
        &self,
        _messages: &[ChatMessage],
        _system_prompt: Option<&str>,
        _tools: &[ToolDef],
    ) -> Result<ChatResponse, koteli_core::chat::ChatFailure> {
        Ok(ChatResponse {
            content: String::new(),
            reasoning: String::new(),
            reasoning_signature: None,
            provider_state: None,
            tool_calls: Vec::new(),
            token_usage: 0,
            telemetry: None,
        })
    }
}

fn chat() -> ChatModel {
    ChatModel::new(Arc::new(NoopBackend), Vec::new(), ChatConfig::default())
}

fn message(role: AgentMessageRole, text: &str) -> TimelineEntry {
    TimelineEntry::Message {
        role,
        text: text.into(),
    }
}

fn tool(name: &str, args: &str, result: &str) -> TimelineEntry {
    TimelineEntry::Tool(ToolCallEntry {
        tool: name.into(),
        args: args.into(),
        result: result.into(),
    })
}

/// Each row as its kind's name and its text, with a finished tool's
/// outcome and output.
fn shape(rows: &[ChatEntry]) -> Vec<String> {
    rows.iter()
        .map(|row| {
            let kind = match &row.kind {
                ChatEntryKind::UserMessage => "prompt".to_string(),
                ChatEntryKind::AssistantToken => "reply".to_string(),
                ChatEntryKind::Thought { expanded, .. } => format!("thought open={expanded}"),
                ChatEntryKind::ToolCall => match &row.action {
                    Some(ToolActionState::Finished {
                        succeeded,
                        output,
                        expanded,
                        ..
                    }) => format!("tool ok={succeeded} open={expanded} out={output:?}"),
                    Some(_) => "tool running".to_string(),
                    None => "tool waiting".to_string(),
                },
                ChatEntryKind::ResponseFooter => "line".to_string(),
                other => format!("{other:?}"),
            };
            format!("{kind}: {}", row.text)
        })
        .collect()
}

#[test]
fn an_agents_timeline_reads_as_the_chats_rows() {
    let rows = timeline_rows(&[
        message(AgentMessageRole::Task, "part one"),
        message(AgentMessageRole::Task, "part two"),
        TimelineEntry::Thinking("plan the fix".into()),
        tool("read_file", r#"{"path":"a.rs"}"#, "fn a() {}"),
        tool(
            "write_file",
            r#"{"path":"a.rs"}"#,
            "error: denied by policy",
        ),
        message(AgentMessageRole::Assistant, "**done**"),
        TimelineEntry::Output("**done**".into()),
        TimelineEntry::Settled { failed: false },
    ]);

    assert_eq!(
        shape(&rows),
        [
            "prompt: part one\n\npart two",
            "thought open=false: plan the fix",
            "tool ok=true open=false out=\"fn a() {}\": [read_file] {\n  \"path\": \"a.rs\"\n}",
            "tool ok=false open=true out=\"denied by policy\": [write_file] {\n  \"path\": \"a.rs\"\n}",
            "reply: **done**",
            "line: Task finished",
        ],
        "one prompt from its parts, the output that repeats the reply dropped"
    );
}

#[test]
fn an_output_that_says_more_than_the_last_reply_is_shown() {
    let rows = timeline_rows(&[
        message(AgentMessageRole::Assistant, "looking"),
        TimelineEntry::Output("the parser is fixed".into()),
        TimelineEntry::Settled { failed: true },
    ]);
    assert_eq!(
        shape(&rows),
        [
            "reply: looking",
            "reply: the parser is fixed",
            "line: Task failed"
        ]
    );
}

#[test]
fn approvals_steering_and_control_read_as_grey_lines() {
    let approval = |state| TimelineEntry::Approval {
        call_id: "call-1".into(),
        tool: "bash".into(),
        args: r#"{"command":"ls"}"#.into(),
        state,
    };
    let rows = timeline_rows(&[
        approval(ApprovalState::Pending),
        TimelineEntry::Control(AgentControlMode::Paused),
        TimelineEntry::Control(AgentControlMode::Controlled),
        TimelineEntry::Control(AgentControlMode::Awaiting),
        message(AgentMessageRole::Human, "try the other file"),
        approval(ApprovalState::Denied),
        TimelineEntry::Control(AgentControlMode::Running),
    ]);
    assert_eq!(
        shape(&rows),
        [
            "tool waiting: [bash] {\n  \"command\": \"ls\"\n}",
            "line: Wants to run bash — Approve or deny it in the graph (Ctrl+G)",
            "line: Paused — waiting for you",
            "line: You are in control",
            "prompt: try the other file",
            "line: Denied bash",
            "line: Working on its own",
        ],
        "control once while a human drives it"
    );
}

#[test]
fn syncing_keeps_open_folds_and_follows_the_newest_row() {
    let mut graph = GraphData::new();
    let agent = AgentId::new();
    graph.add_node(agent, None, "code", "task-a");
    graph.add_thinking_step(agent, "plan");
    graph.add_tool_call(agent, "read_file", r#"{"path":"a.rs"}"#, "fn a() {}");
    let id = agent.to_string();

    let mut parent = chat();
    parent.view_agent(Some(&id));
    let view = parent.viewed_agent.as_mut().unwrap();
    assert!(view.sync(graph.node(&id).unwrap()));
    assert!(
        !view.sync(graph.node(&id).unwrap()),
        "nothing new, nothing rebuilt"
    );
    assert!(view.transcript.toggle_details(1), "the tool row opens");
    view.transcript.max_scroll = 10;
    view.transcript.scroll = 10;

    graph.add_thinking_step(agent, "write the fix");
    assert!(view.sync(graph.node(&id).unwrap()));
    assert_eq!(
        shape(&view.transcript.entries)[1..],
        [
            "tool ok=true open=true out=\"fn a() {}\": [read_file] {\n  \"path\": \"a.rs\"\n}",
            "thought open=false: write the fix",
        ],
        "the open fold stays open"
    );
    assert!(view.transcript.auto_scroll, "at the bottom, it follows");

    // Scrolled back, a new row leaves the view where it is.
    view.transcript.scroll_up();
    let scroll = view.transcript.scroll;
    graph.add_thinking_step(agent, "run the tests");
    assert!(view.sync(graph.node(&id).unwrap()));
    assert_eq!(view.transcript.scroll, scroll);
    assert!(!view.transcript.auto_scroll);
}

#[test]
fn choosing_the_agent_shown_keeps_its_transcript() {
    let mut parent = chat();
    parent.view_agent(Some("agent-1"));
    parent.viewed_agent.as_mut().unwrap().transcript.scroll = 7;
    parent.view_agent(Some("agent-1"));
    assert_eq!(parent.viewed_agent.as_ref().unwrap().transcript.scroll, 7);
    parent.view_agent(Some("agent-2"));
    assert_eq!(parent.viewed_agent.as_ref().unwrap().transcript.scroll, 0);

    // The transcript on screen is the agent's only while a frame drew it.
    parent.entries.push(row(ChatEntryKind::UserMessage, "mine"));
    assert_eq!(parent.shown_transcript(true).entries.len(), 0);
    assert_eq!(parent.shown_transcript(false).entries.len(), 1);
    parent.view_agent(None);
    assert_eq!(parent.shown_transcript_mut(true).entries.len(), 1);
}

#[test]
fn an_agent_known_only_from_a_snapshot_says_its_history_is_loading() {
    let mut graph = GraphData::new();
    let agent = AgentId::new();
    graph.add_node(agent, None, "code", "task-a");
    graph.add_thinking_step(agent, "plan");
    let graph = GraphData::from_snapshot(&graph.snapshot(5, true));
    let id = agent.to_string();
    let node = graph.node(&id).unwrap();
    assert!(node.history_partial());

    let mut parent = chat();
    parent.view_agent(Some(&id));
    let view = parent.viewed_agent.as_mut().unwrap();
    view.sync(node);
    assert_eq!(
        shape(&view.transcript.entries).first().map(String::as_str),
        Some("line: Loading what it did before this view connected…")
    );
}
