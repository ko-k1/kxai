use koteli_shared::event::Event;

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
        _ => None,
    }
}

/// WHY: both the create wait-loop and trace stop on terminal task events;
/// a shared predicate keeps them from diverging on which events terminate.
pub fn is_terminal_event(event: &Event) -> bool {
    matches!(event, Event::TaskCompleted(_, _) | Event::TaskFailed(_, _))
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
}
