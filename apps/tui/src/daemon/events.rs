use std::time::{Duration, Instant};

use kxai_client::{ClientError, DaemonClient, EventStream};
use kxai_shared::event::Event;
use kxai_shared::protocol::{EventFrame, SubscribeFilter};

use crate::model::tasks::TaskListModel;

use super::DaemonHandle;

// ponytail: fixed local retry; add backoff only if daemon discovery becomes remote.
const RECONNECT_INTERVAL: Duration = Duration::from_secs(1);

impl DaemonHandle {
    pub fn poll_events(&mut self, tasks: &mut TaskListModel, token_usage: &mut u64) -> bool {
        let disconnected = loop {
            let frame = match self.event_rx.try_recv() {
                Ok(frame) => frame,
                Err(tokio::sync::mpsc::error::TryRecvError::Empty) => break false,
                Err(tokio::sync::mpsc::error::TryRecvError::Disconnected) => break true,
            };
            match &frame.event.event {
                Event::TaskCreated(_)
                | Event::TaskStarted(_)
                | Event::TaskCompleted(_, _)
                | Event::TaskFailed(_, _) => {
                    self.auto_refresh_now();
                }
                Event::AIThinkStarted { .. } => {
                    tasks.start_thinking();
                }
                Event::AIThinkToken { token, .. } => {
                    tasks.add_think_token(token);
                }
                Event::AIThinkCompleted {
                    token_usage: usage, ..
                } => {
                    *token_usage = token_usage.saturating_add(*usage);
                    let reasoning = frame.event.reasoning.as_deref().unwrap_or("").to_string();
                    tasks.finish_thinking(reasoning);
                }
                Event::AgentNodeSpawned {
                    id,
                    parent_id,
                    label,
                    task_id,
                } => {
                    tasks
                        .graph
                        .add_node(*id, *parent_id, label, &task_id.to_string());
                }
                Event::AgentNodeThinking { id, step, .. } => {
                    tasks.graph.add_thinking_step(*id, step);
                }
                Event::AgentNodeToolCall {
                    id,
                    tool,
                    args,
                    result,
                    ..
                } => {
                    tasks.graph.add_tool_call(*id, tool, args, result);
                }
                Event::AgentNodeOutput { id, summary, .. } => {
                    tasks.graph.set_output(*id, summary);
                }
                _ => {
                    let s = frame
                        .event
                        .event
                        .format_readable_with_reasoning(frame.event.reasoning.as_deref());
                    tasks.push_event(&s);
                }
            }
        };

        if let Ok(mut pending) = self.pending_tasks.try_lock()
            && let Some(new_tasks) = pending.take()
        {
            tasks.tasks = new_tasks;
        }

        disconnected
    }

    pub fn reconnect_due(&mut self) -> bool {
        if self.client.is_some() || self.last_refresh.elapsed() < RECONNECT_INTERVAL {
            return false;
        }
        self.last_refresh = Instant::now();
        true
    }

    pub fn auto_refresh(&mut self) {
        if self.last_refresh.elapsed().as_secs() >= 5 {
            self.auto_refresh_now();
        }
    }

    fn auto_refresh_now(&mut self) {
        self.last_refresh = Instant::now();
        if let Some(ref client) = self.client {
            let client = client.clone();
            let pending = self.pending_tasks.clone();
            tokio::spawn(async move {
                let mut c = client.lock().await;
                if let Ok(list) = c.list_tasks().await
                    && let Ok(mut p) = pending.lock()
                {
                    *p = Some(list);
                }
                let _ = c.daemon_status().await;
            });
        }
    }

    pub fn refresh(&mut self) {
        self.auto_refresh_now();
    }
    pub(super) async fn subscribe(port: u16) -> Result<EventStream, ClientError> {
        let c = DaemonClient::connect_to("127.0.0.1", port).await?;
        c.subscribe_events(SubscribeFilter::all()).await
    }

    pub(super) async fn forward_events(
        mut sub: EventStream,
        tx: tokio::sync::mpsc::UnboundedSender<EventFrame>,
    ) {
        loop {
            match sub.recv().await {
                Ok(Some(frame)) => {
                    if tx.send(frame).is_err() {
                        break;
                    }
                }
                Ok(None) => break,
                Err(_) => break,
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn disconnected_event_stream_and_reconnect_timer_are_reported() {
        let mut daemon = DaemonHandle::disconnected();
        let mut tasks = TaskListModel::new();
        let mut tokens = 0;

        assert!(daemon.poll_events(&mut tasks, &mut tokens));
        assert!(!daemon.reconnect_due());

        daemon.last_refresh = Instant::now() - RECONNECT_INTERVAL;
        assert!(daemon.reconnect_due());
        assert!(!daemon.reconnect_due());
    }
}
