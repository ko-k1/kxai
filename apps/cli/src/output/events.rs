use koteli_shared::context::LlmUsageStatus;
use koteli_shared::event::{AgentMessageRole, Event};

/// Single renderer for task-progress and trace/log history output.
///
/// WHY: `task create` progress and `trace`/`log` history each matched on
/// `Event` with their own arms and drifted (e.g. different `TaskBlocked`
/// phrasing, one side missing `TaskCreated`/`SnapshotCreated`). One union
/// keeps them from disagreeing. Returns the plain message body without
/// indentation or trailing newline; callers add their own framing so
/// `AIThinkToken` streams inline while other events render as lines.
pub fn format_event_message(event: &Event) -> Option<String> {
    match event {
        Event::TaskCreated(id) => Some(format!("task {id}: created")),
        Event::TaskStarted(id) => Some(format!("task {id}: started")),
        Event::TaskCompleted(id, Ok(())) => Some(format!("task {id}: completed")),
        Event::TaskCompleted(id, Err(error)) => Some(format!("task {id}: failed {error}")),
        Event::TaskFailed(id, error) => Some(format!("task {id}: failed {error}")),
        Event::TaskBlocked(id, dependencies) => Some(format!(
            "task {id}: blocked on {} task(s)",
            dependencies.len()
        )),
        Event::AgentSpawned(id) => Some(format!("agent {id}: spawned")),
        Event::AgentReady(id) => Some(format!("agent {id}: ready")),
        Event::AgentCompleted(id) => Some(format!("agent {id}: completed")),
        Event::AgentFailed(id, error) => Some(format!("agent {id}: failed {error}")),
        Event::AgentNodeSpawned { id, label, .. } => {
            Some(format!("agent {id}: spawned as {label}"))
        }
        Event::AgentNodeThinking { id, step, .. } => Some(format!("agent {id}: {step}")),
        Event::AgentNodeToolCall { id, tool, .. } => Some(format!("agent {id}: used {tool}")),
        Event::AgentNodeOutput { id, summary, .. } => Some(format!("agent {id}: {summary}")),
        // WHY the assistant's reply in the step's own words: when the model
        // gives no separate reasoning the step repeats it, and trace prints
        // a line that repeats the one before it once.
        Event::AgentNodeMessage {
            id, role, content, ..
        } => Some(match role {
            AgentMessageRole::Assistant => format!("agent {id}: {content}"),
            AgentMessageRole::Human => format!("agent {id}: human: {content}"),
            AgentMessageRole::Task => format!("agent {id}: prompt: {}", first_line(content)),
        }),
        Event::AgentNodeControl { id, mode, .. } => Some(format!("agent {id}: {}", mode.as_str())),
        Event::AgentLifecycleChanged { id, from, to, .. } => {
            Some(format!("agent {id}: {} -> {}", from.as_str(), to.as_str()))
        }
        Event::AgentNodeApproval {
            id, tool, state, ..
        } => Some(format!("agent {id}: tool {tool} {}", state.as_str())),
        Event::LLMCallCompleted {
            agent_id,
            telemetry,
            ..
        } => {
            let estimated = if telemetry.usage.status == LlmUsageStatus::Estimated {
                "~"
            } else {
                ""
            };
            Some(format!(
                "agent {agent_id}: model call, {estimated}{} tokens",
                telemetry.usage.legacy_total()
            ))
        }
        Event::AIThinkStarted {
            agent_id, model, ..
        } => Some(format!("agent {agent_id}: thinking with {model}")),
        Event::AIThinkCompleted {
            agent_id,
            latency_ms,
            ..
        } => Some(format!(
            "agent {agent_id}: thought completed in {latency_ms}ms"
        )),
        Event::AIThinkToken { token, .. } => Some(token.clone()),
        Event::SnapshotCreated(_) => Some("snapshot created".into()),
        Event::CommitAccepted { id, agent } => Some(format!("commit {id} accepted by {agent}")),
        Event::CommitRejected { id, error } => Some(format!("commit {id} rejected: {error}")),
        Event::TaskStale {
            task_id,
            by_task,
            paths,
            affected,
            ..
        } => Some(stale_line(
            *task_id,
            &format!("task {by_task}"),
            paths,
            affected,
        )),
        Event::TaskStaleByChat {
            task_id,
            by_session,
            paths,
            affected,
            ..
        } => Some(stale_line(
            *task_id,
            &format!("chat {by_session}"),
            paths,
            affected,
        )),
        Event::TaskAssumptionInvalidated {
            task_id,
            entity,
            world_version,
            by,
            ..
        } => Some(format!(
            "task {task_id}: assumption about {} invalidated at world v{world_version}{}",
            entity
                .strip_prefix("rust:")
                .or_else(|| entity.strip_prefix("file:"))
                .unwrap_or(entity),
            by.as_deref()
                .map(|by| format!(" by {by}"))
                .unwrap_or_default()
        )),
        _ => None,
    }
}

/// A task prompt's first line, cut short: the whole prompt can run to pages.
fn first_line(text: &str) -> String {
    const LIMIT: usize = 120;
    let line = text.trim().lines().next().unwrap_or_default();
    if line.chars().count() > LIMIT || text.trim().lines().nth(1).is_some() {
        let cut: String = line.chars().take(LIMIT).collect();
        format!("{}…", cut.trim_end())
    } else {
        line.to_owned()
    }
}

/// WHY: both the create wait-loop and trace stop on terminal task events;
/// a shared predicate keeps them from diverging on which events terminate.
pub fn is_terminal_event(event: &Event) -> bool {
    matches!(event, Event::TaskCompleted(_, _) | Event::TaskFailed(_, _))
}

/// `task <id>: stale, <by> changed <paths>; affected: <edges>`.
fn stale_line(
    task_id: koteli_shared::id::TaskId,
    by: &str,
    paths: &[String],
    affected: &[koteli_shared::event::ReadDependency],
) -> String {
    let mut line = format!("task {task_id}: stale, {by} changed");
    if !paths.is_empty() {
        line.push_str(&format!(" {}", paths.join(", ")));
    }
    if !affected.is_empty() {
        let edges: Vec<String> = affected
            .iter()
            .map(koteli_shared::event::ReadDependency::short)
            .collect();
        line.push_str(&format!("; affected: {}", edges.join(", ")));
    }
    line
}

#[cfg(test)]
mod tests {
    use koteli_shared::id::TaskId;

    use super::*;

    #[test]
    fn terminal_and_progress_events_share_one_renderer() {
        let task_id = TaskId::new();

        let started = format_event_message(&Event::TaskStarted(task_id)).unwrap();
        assert!(started.contains("started"));
        assert!(started.contains(&task_id.to_string()));

        let completed = format_event_message(&Event::TaskCompleted(task_id, Ok(()))).unwrap();
        assert!(completed.contains("completed"));
        assert!(!completed.contains("failed"));

        assert!(is_terminal_event(&Event::TaskCompleted(task_id, Ok(()))));
        assert!(!is_terminal_event(&Event::TaskStarted(task_id)));
    }

    #[test]
    fn a_stale_task_names_the_files_and_the_task_that_changed_them() {
        let (task_id, by_task) = (TaskId::new(), TaskId::new());
        let line = format_event_message(&Event::TaskStale {
            task_id,
            agent_id: koteli_shared::id::AgentId::new(),
            by_task,
            paths: vec!["src/a.rs".into(), "src/b.rs".into()],
            affected: Vec::new(),
        })
        .unwrap();
        assert_eq!(
            line,
            format!("task {task_id}: stale, task {by_task} changed src/a.rs, src/b.rs")
        );
        assert!(!is_terminal_event(&Event::TaskStale {
            task_id,
            agent_id: koteli_shared::id::AgentId::new(),
            by_task,
            paths: Vec::new(),
            affected: Vec::new(),
        }));
    }

    #[test]
    fn a_task_a_chat_turn_made_stale_names_the_chat() {
        let task_id = TaskId::new();
        let event = Event::TaskStaleByChat {
            task_id,
            agent_id: koteli_shared::id::AgentId::new(),
            by_session: "chat-1".into(),
            paths: vec!["src/a.rs".into()],
            affected: Vec::new(),
        };
        assert_eq!(
            format_event_message(&event).unwrap(),
            format!("task {task_id}: stale, chat chat-1 changed src/a.rs")
        );
        assert!(!is_terminal_event(&event));
    }

    #[test]
    fn a_task_reading_a_dependent_names_the_edge() {
        let (task_id, by_task) = (TaskId::new(), TaskId::new());
        let line = format_event_message(&Event::TaskStale {
            task_id,
            agent_id: koteli_shared::id::AgentId::new(),
            by_task,
            paths: Vec::new(),
            affected: vec![
                koteli_shared::event::ReadDependency {
                    path: "src/y.rs".into(),
                    depends_on: "src/x.rs".into(),
                    line: 3,
                    via: None,
                },
                koteli_shared::event::ReadDependency {
                    path: "src/z.rs".into(),
                    depends_on: "src/x.rs".into(),
                    line: 5,
                    via: Some("src/y.rs".into()),
                },
            ],
        })
        .unwrap();
        assert_eq!(
            line,
            format!(
                "task {task_id}: stale, task {by_task} changed; affected: src/y.rs:3 uses src/x.rs, src/z.rs:5 uses src/y.rs → src/x.rs"
            )
        );
    }

    #[test]
    fn completion_payload_errors_are_not_rendered_as_success() {
        let task_id = TaskId::new();
        let event = Event::TaskCompleted(
            task_id,
            Err(koteli_shared::error::SystemError::Internal(
                "worker failed".into(),
            )),
        );

        let output = format_event_message(&event).unwrap();

        assert!(output.contains("failed"));
        assert!(output.contains("worker failed"));
        assert!(!output.contains("completed"));
    }

    #[test]
    fn worker_conversation_steering_and_model_calls_read_as_one_line_each() {
        use koteli_shared::context::{LlmCallTelemetry, LlmUsage};
        use koteli_shared::event::{AgentControlMode, ApprovalState};
        use koteli_shared::id::AgentId;

        let id = AgentId::new();
        let task_id = TaskId::new();
        let message = |role, content: &str| {
            format_event_message(&Event::AgentNodeMessage {
                id,
                task_id,
                role,
                content: content.into(),
            })
            .unwrap()
        };
        let call = |status| {
            format_event_message(&Event::LLMCallCompleted {
                agent_id: id,
                task_id,
                telemetry: LlmCallTelemetry {
                    usage: LlmUsage {
                        status,
                        total_tokens: Some(15),
                        ..LlmUsage::default()
                    },
                    ..Default::default()
                },
            })
            .unwrap()
        };

        assert_eq!(
            message(AgentMessageRole::Assistant, "Let me read it."),
            format_event_message(&Event::AgentNodeThinking {
                id,
                task_id,
                step: "Let me read it.".into(),
            })
            .unwrap()
        );
        assert_eq!(
            message(AgentMessageRole::Human, "keep it short"),
            format!("agent {id}: human: keep it short")
        );
        let long = format!("Tidy src/lib.rs\n{}", "context ".repeat(100));
        assert_eq!(
            message(AgentMessageRole::Task, &long),
            format!("agent {id}: prompt: Tidy src/lib.rs…")
        );
        assert_eq!(
            message(AgentMessageRole::Task, &"x".repeat(200)),
            format!("agent {id}: prompt: {}…", "x".repeat(120))
        );
        assert_eq!(
            call(LlmUsageStatus::Exact),
            format!("agent {id}: model call, 15 tokens")
        );
        assert_eq!(
            call(LlmUsageStatus::Estimated),
            format!("agent {id}: model call, ~15 tokens")
        );
        assert_eq!(
            format_event_message(&Event::AgentNodeControl {
                id,
                task_id,
                mode: AgentControlMode::Paused,
            })
            .unwrap(),
            format!("agent {id}: paused")
        );
        assert_eq!(
            format_event_message(&Event::AgentNodeApproval {
                id,
                task_id,
                call_id: "c1".into(),
                tool: "edit_file".into(),
                args: "{}".into(),
                state: ApprovalState::Approved,
            })
            .unwrap(),
            format!("agent {id}: tool edit_file approved")
        );
    }
}
