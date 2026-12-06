//! An agent of the chat's session, shown as the chat shows itself: its
//! timeline turned into transcript rows (its task as a prompt, its replies
//! in markdown, its reasoning as thought rows, its tool calls as tool rows)
//! in a transcript of its own, so folds, scrolling, and selection work as
//! they do in the chat.

use koteli_graph::{GraphNode, TimelineEntry, ToolCallEntry};
use koteli_shared::event::{AgentControlMode, AgentMessageRole, ApprovalState};

use super::session::restored_tool_result;
use super::{ChatEntry, ChatEntryKind, ChatModel, ToolActionState};
use super::{tool_call_entry_text, tool_expanded_by_default};

/// What the agent view says under a call that waits for a decision: the
/// chat's keys do not answer it, the graph's pane does.
const APPROVAL_HINT: &str = "Approve or deny it in the graph (Ctrl+G)";

/// The first row while the agent's history before this client connected
/// is still loading.
const LOADING_NOTICE: &str = "Loading what it did before this view connected…";

/// An agent shown in the transcript's place.
pub struct AgentView {
    /// The agent's graph node id (`agent-<uuid>`).
    pub id: String,
    /// The agent's rows, with their own scroll and folds. It never runs a
    /// turn: nothing types into it.
    pub transcript: Box<ChatModel>,
    /// The timeline the rows were last built from, and whether it lacked
    /// what happened before this client connected.
    synced: Option<(bool, Vec<TimelineEntry>)>,
}

impl AgentView {
    pub(super) fn new(id: &str, transcript: ChatModel) -> Self {
        Self {
            id: id.to_string(),
            transcript: Box::new(transcript),
            synced: None,
        }
    }

    /// Brings the rows up to `node`'s timeline, keeping the folds opened or
    /// closed on rows that did not change; the transcript's layout follows
    /// the newest row unless scrolled back. Returns whether the rows changed.
    pub fn sync(&mut self, node: &GraphNode) -> bool {
        let partial = node.history_partial();
        if self
            .synced
            .as_ref()
            .is_some_and(|(was, timeline)| *was == partial && *timeline == node.timeline)
        {
            return false;
        }
        let mut rows = Vec::new();
        if partial {
            rows.push(notice(LOADING_NOTICE));
        }
        rows.extend(timeline_rows(&node.timeline));
        keep_folds(&self.transcript.entries, &mut rows);
        self.transcript.entries = rows;
        self.synced = Some((partial, node.timeline.clone()));
        true
    }
}

impl std::fmt::Debug for AgentView {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AgentView")
            .field("id", &self.id)
            .field("rows", &self.transcript.entries.len())
            .finish_non_exhaustive()
    }
}

fn row(kind: ChatEntryKind, text: impl Into<String>) -> ChatEntry {
    ChatEntry {
        kind,
        text: text.into(),
        action: None,
    }
}

/// A grey line, as the chat draws a turn's footer.
fn notice(text: impl Into<String>) -> ChatEntry {
    row(ChatEntryKind::ResponseFooter, text)
}

/// The text a tool row heads with, from the JSON the worker reported.
fn tool_text(tool: &str, args: &str) -> String {
    let args =
        serde_json::from_str(args).unwrap_or_else(|_| serde_json::Value::String(args.into()));
    tool_call_entry_text(tool, &args)
}

fn tool_row(call: &ToolCallEntry) -> ChatEntry {
    let text = tool_text(&call.tool, &call.args);
    let (succeeded, output) = restored_tool_result(&call.result);
    ChatEntry {
        action: Some(ToolActionState::Finished {
            // WHY none: the graph keeps a call's result, not how long it took.
            duration: None,
            succeeded,
            output: output.to_string(),
            expanded: tool_expanded_by_default(&text),
        }),
        ..row(ChatEntryKind::ToolCall, text)
    }
}

fn control_text(mode: AgentControlMode) -> &'static str {
    match mode {
        AgentControlMode::Running => "Working on its own",
        AgentControlMode::Interrupting => "Stopping at its next step…",
        AgentControlMode::Paused => "Paused — waiting for you",
        AgentControlMode::Controlled => "You are in control",
        AgentControlMode::Awaiting => "Waiting for your decision or instruction",
    }
}

/// Whether a mode means a human steers the agent.
fn under_control(mode: AgentControlMode) -> bool {
    matches!(
        mode,
        AgentControlMode::Controlled | AgentControlMode::Awaiting
    )
}

/// The transcript rows an agent's timeline reads as, in order.
pub(crate) fn timeline_rows(timeline: &[TimelineEntry]) -> Vec<ChatEntry> {
    let mut rows: Vec<ChatEntry> = Vec::new();
    // WHY joined: a task prompt arrives in parts, one message each.
    let mut prompt: Vec<&str> = Vec::new();
    let mut control = AgentControlMode::Running;
    for entry in timeline {
        if let TimelineEntry::Message {
            role: AgentMessageRole::Task,
            text,
        } = entry
        {
            prompt.push(text);
            continue;
        }
        if !prompt.is_empty() {
            rows.push(row(ChatEntryKind::UserMessage, prompt.join("\n\n")));
            prompt.clear();
        }
        match entry {
            TimelineEntry::Message {
                role: AgentMessageRole::Human,
                text,
            } => rows.push(row(ChatEntryKind::UserMessage, text.clone())),
            TimelineEntry::Message { text, .. } => {
                rows.push(row(ChatEntryKind::AssistantToken, text.clone()));
            }
            TimelineEntry::Thinking(text) => rows.push(row(
                ChatEntryKind::Thought {
                    duration: None,
                    expanded: false,
                },
                text.clone(),
            )),
            TimelineEntry::Tool(call) => rows.push(tool_row(call)),
            // WHY skipped when it repeats: a worker's output is usually its
            // last reply, which is already shown.
            TimelineEntry::Output(text) => {
                let repeats = rows
                    .iter()
                    .rev()
                    .find(|row| !matches!(row.kind, ChatEntryKind::ResponseFooter));
                if !repeats.is_some_and(|row| {
                    row.kind == ChatEntryKind::AssistantToken && row.text.trim() == text.trim()
                }) {
                    rows.push(row(ChatEntryKind::AssistantToken, text.clone()));
                }
            }
            TimelineEntry::Approval {
                tool, args, state, ..
            } => match state {
                ApprovalState::Pending => {
                    rows.push(row(ChatEntryKind::ToolCall, tool_text(tool, args)));
                    rows.push(notice(format!("Wants to run {tool} — {APPROVAL_HINT}")));
                }
                ApprovalState::Approved => rows.push(notice(format!("Approved {tool}"))),
                ApprovalState::Denied => rows.push(notice(format!("Denied {tool}"))),
            },
            TimelineEntry::Control(mode) => {
                let was = control;
                control = *mode;
                // WHY once: steering moves between these two while a human
                // drives it, which says nothing new.
                if !(under_control(*mode) && under_control(was)) {
                    let shown = if under_control(*mode) {
                        AgentControlMode::Controlled
                    } else {
                        *mode
                    };
                    rows.push(notice(control_text(shown)));
                }
            }
            TimelineEntry::Settled { failed } => rows.push(notice(if *failed {
                "Task failed"
            } else {
                "Task finished"
            })),
        }
    }
    if !prompt.is_empty() {
        rows.push(row(ChatEntryKind::UserMessage, prompt.join("\n\n")));
    }
    rows
}

/// Carries the folds of `old` onto the same rows of `new`: a row at the same
/// place with the same kind and text keeps whether it was open.
fn keep_folds(old: &[ChatEntry], new: &mut [ChatEntry]) {
    for (old, new) in old.iter().zip(new.iter_mut()) {
        if old.text != new.text {
            continue;
        }
        match (&old.kind, &mut new.kind) {
            (
                ChatEntryKind::Thought { expanded: was, .. },
                ChatEntryKind::Thought { expanded, .. },
            ) => *expanded = *was,
            (ChatEntryKind::ToolCall, ChatEntryKind::ToolCall) => {
                if let (
                    Some(ToolActionState::Finished { expanded: was, .. }),
                    Some(ToolActionState::Finished { expanded, .. }),
                ) = (&old.action, &mut new.action)
                {
                    *expanded = *was;
                }
            }
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests;
