//! The daemon's agent graph (ADR-0012), as clients read it: a snapshot of
//! every agent card and session, then one agent's full timeline on demand.
//!
//! WHY cards and timelines apart: a full graph can hold far more text than
//! one frame carries, and a view needs a timeline only for the pane it opens.

use koteli_shared::event::{AgentControlMode, AgentMessageRole, ApprovalState, ChatTurnOutcome};
use koteli_shared::lifecycle::LifecycleState;
use serde::{Deserialize, Serialize};

/// Every card and session the daemon's graph holds.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GraphSnapshotResult {
    /// The first event cursor the snapshot does not reflect: subscribe from
    /// it to continue the graph without a missed or repeated event.
    pub next_cursor: u64,
    /// False when the daemon's graph missed events (its event history ran
    /// out under it), so some agents may lack steps or be absent.
    pub complete: bool,
    /// The chat sessions, those with tasks oldest first, then those known
    /// only from their turns.
    pub sessions: Vec<GraphSession>,
    /// The agents, oldest first; at most 256, the oldest dropped first.
    pub nodes: Vec<GraphCard>,
}

/// A chat session, the root of its graph.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GraphSession {
    /// The conversation id.
    pub session: String,
    /// The description of its first delegated task, or empty.
    pub title: String,
    pub tasks: usize,
    /// Its tasks that are not settled yet.
    pub open_tasks: usize,
    /// The chat turn that started and has not ended.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub running_turn: Option<String>,
    /// How its latest finished turn ended.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_turn: Option<ChatTurnOutcome>,
    /// The tool whose call the running turn waits for a human to approve.
    /// Absent from older daemons.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub awaiting_approval: Option<String>,
}

/// What an agent is doing.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GraphNodeState {
    Thinking,
    ToolCalling,
    Completed,
    Failed,
}

/// What an agent's model calls cost.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct GraphMetrics {
    pub model_calls: u32,
    pub tokens: u64,
    /// Whether a provider estimated a call's usage instead of reporting it.
    pub estimated: bool,
    /// The model, once the run finished.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    /// The run's wall time, once it finished.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub run_ms: Option<u64>,
}

/// One agent as its card shows it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GraphCard {
    pub id: String,
    pub label: String,
    /// The first line of its task prompt, else its label.
    pub title: String,
    /// The agent that spawned it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent_id: Option<String>,
    pub task_id: String,
    /// The chat session its task belongs to, when the task list names one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session: Option<String>,
    pub state: GraphNodeState,
    /// Its execution lifecycle (ADR-0014) since the client saw its node
    /// spawn; `waiting` is a parent paused on its sub-agents. Absent from
    /// older daemons and before the first move.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lifecycle: Option<LifecycleState>,
    pub control: AgentControlMode,
    /// Whether it reads steering (workers do, coordinators do not).
    pub steerable: bool,
    /// Its output, else its newest thinking step.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub latest_line: Option<String>,
    /// The oldest tool call waiting for a human's decision.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pending_approval: Option<String>,
    /// Its thinking steps and tool calls, each counted up to 100.
    #[serde(default)]
    pub steps: usize,
    #[serde(default)]
    pub tool_calls: usize,
    pub metrics: GraphMetrics,
}

/// Parameters naming one agent of the graph.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GraphNodeParams {
    pub id: String,
    /// Answer only once the graph reflects every event before this cursor
    /// (the daemon waits up to 2 s): a client that has applied events up to
    /// here can then swap its node for the detail without losing a step.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub min_cursor: Option<u64>,
}

/// One agent with everything it did, for its pane.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GraphNodeDetail {
    /// The first event cursor the detail does not reflect: a client that
    /// takes it applies this agent's events from here on.
    #[serde(default)]
    pub next_cursor: u64,
    pub card: GraphCard,
    /// Oldest first; at most 300 entries and about 256 KiB of text, the
    /// oldest dropped first.
    pub timeline: Vec<GraphTimelineEntry>,
}

/// One thing an agent did, tagged by `kind`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum GraphTimelineEntry {
    Thinking {
        text: String,
    },
    Tool {
        tool: String,
        args: String,
        result: String,
    },
    Output {
        text: String,
    },
    Message {
        role: AgentMessageRole,
        text: String,
    },
    Control {
        mode: AgentControlMode,
    },
    Approval {
        call_id: String,
        tool: String,
        args: String,
        state: ApprovalState,
    },
    /// The agent's task ended.
    Settled {
        failed: bool,
    },
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn card() -> GraphCard {
        GraphCard {
            id: "a1".into(),
            label: "implement".into(),
            title: "edit src/lib.rs".into(),
            parent_id: None,
            task_id: "task-1".into(),
            session: Some("s1".into()),
            state: GraphNodeState::ToolCalling,
            lifecycle: Some(LifecycleState::Waiting),
            control: AgentControlMode::Awaiting,
            steerable: true,
            latest_line: None,
            pending_approval: Some("call-1".into()),
            steps: 3,
            tool_calls: 1,
            metrics: GraphMetrics {
                model_calls: 2,
                tokens: 1200,
                ..GraphMetrics::default()
            },
        }
    }

    #[test]
    fn a_snapshot_pins_its_field_names_and_spellings() {
        let snapshot = GraphSnapshotResult {
            next_cursor: 42,
            complete: true,
            sessions: vec![GraphSession {
                session: "s1".into(),
                title: "fix the build".into(),
                tasks: 1,
                open_tasks: 1,
                running_turn: Some("t1".into()),
                last_turn: Some(ChatTurnOutcome::Interrupted),
                awaiting_approval: Some("write_file".into()),
            }],
            nodes: vec![card()],
        };
        let wire = serde_json::to_value(&snapshot).unwrap();
        assert_eq!(
            wire,
            json!({
                "next_cursor": 42,
                "complete": true,
                "sessions": [{
                    "session": "s1",
                    "title": "fix the build",
                    "tasks": 1,
                    "open_tasks": 1,
                    "running_turn": "t1",
                    "last_turn": "interrupted",
                    "awaiting_approval": "write_file"
                }],
                "nodes": [{
                    "id": "a1",
                    "label": "implement",
                    "title": "edit src/lib.rs",
                    "task_id": "task-1",
                    "session": "s1",
                    "state": "tool_calling",
                    "lifecycle": "waiting",
                    "control": "awaiting",
                    "steerable": true,
                    "pending_approval": "call-1",
                    "steps": 3,
                    "tool_calls": 1,
                    "metrics": {"model_calls": 2, "tokens": 1200, "estimated": false}
                }]
            })
        );
        let back: GraphSnapshotResult = serde_json::from_value(wire).unwrap();
        assert_eq!(back, snapshot);
    }

    #[test]
    fn timeline_entries_are_tagged_by_kind() {
        let entries = vec![
            GraphTimelineEntry::Thinking {
                text: "plan".into(),
            },
            GraphTimelineEntry::Message {
                role: AgentMessageRole::Human,
                text: "stop".into(),
            },
            GraphTimelineEntry::Approval {
                call_id: "c".into(),
                tool: "bash".into(),
                args: "ls".into(),
                state: ApprovalState::Pending,
            },
            GraphTimelineEntry::Settled { failed: true },
        ];
        let wire = serde_json::to_value(&entries).unwrap();
        assert_eq!(
            wire,
            json!([
                {"kind": "thinking", "text": "plan"},
                {"kind": "message", "role": "human", "text": "stop"},
                {"kind": "approval", "call_id": "c", "tool": "bash", "args": "ls", "state": "pending"},
                {"kind": "settled", "failed": true}
            ])
        );
        let back: Vec<GraphTimelineEntry> = serde_json::from_value(wire).unwrap();
        assert_eq!(back, entries);
    }

    #[test]
    fn optional_fields_default_and_unknown_fields_are_ignored() {
        let session: GraphSession = serde_json::from_value(json!({
            "session": "s1", "title": "", "tasks": 0, "open_tasks": 0, "future": 1
        }))
        .unwrap();
        assert_eq!(session.running_turn, None);
        assert_eq!(session.last_turn, None);
        let metrics: GraphMetrics =
            serde_json::from_value(json!({"model_calls": 0, "tokens": 0, "estimated": false}))
                .unwrap();
        assert_eq!(metrics, GraphMetrics::default());
    }

    #[test]
    fn a_node_request_names_its_cursor_only_when_it_has_one() {
        let bare = GraphNodeParams {
            id: "a1".into(),
            min_cursor: None,
        };
        assert_eq!(serde_json::to_value(&bare).unwrap(), json!({"id": "a1"}));
        let waiting = GraphNodeParams {
            min_cursor: Some(9),
            ..bare
        };
        assert_eq!(
            serde_json::to_value(&waiting).unwrap(),
            json!({"id": "a1", "min_cursor": 9})
        );
        let detail: GraphNodeDetail = serde_json::from_value(json!({
            "card": serde_json::to_value(card()).unwrap(), "timeline": []
        }))
        .unwrap();
        assert_eq!(
            detail.next_cursor, 0,
            "a detail without a cursor reflects nothing"
        );
    }
}
