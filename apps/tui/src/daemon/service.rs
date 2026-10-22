use std::fmt;
use std::sync::Arc;

use koteli_client::{DaemonClient, EventStream};
use koteli_protocol::{DaemonStatusResult, EventFrame, SubmitTaskParams, TaskSummary};
use koteli_shared::id::{AgentId, TaskId};
use koteli_shared::message::AgentSteer;
use tokio::sync::{Mutex, mpsc};
use tokio::task::JoinHandle;

const COMMAND_CAPACITY: usize = 32;
const RESULT_CAPACITY: usize = 512;

#[derive(Debug)]
pub(super) enum DaemonCommand {
    Cancel(TaskId),
    Retry(TaskId),
    Submit {
        description: String,
        targets: Vec<String>,
    },
    Refresh,
    Steer {
        agent_id: AgentId,
        steer: AgentSteer,
    },
}

impl DaemonCommand {
    fn name(&self) -> &'static str {
        match self {
            Self::Cancel(_) => "cancel task",
            Self::Retry(_) => "retry task",
            Self::Submit { .. } => "submit task",
            Self::Refresh => "refresh daemon",
            Self::Steer { .. } => "steer agent",
        }
    }
}

#[derive(Debug)]
pub(super) enum DaemonServiceEvent {
    DaemonEvent(EventFrame),
    TasksRefreshed(Vec<TaskSummary>),
    StatusRefreshed(DaemonStatusResult),
    CommandFailed {
        operation: &'static str,
        message: String,
    },
    Disconnected(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DaemonCommandError {
    kind: DaemonCommandErrorKind,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum DaemonCommandErrorKind {
    Busy,
    Disconnected,
}

impl fmt::Display for DaemonCommandError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(match self.kind {
            DaemonCommandErrorKind::Busy => "daemon command queue is busy",
            DaemonCommandErrorKind::Disconnected => "daemon is disconnected",
        })
    }
}

impl std::error::Error for DaemonCommandError {}

pub(super) struct DaemonService {
    command_tx: Option<mpsc::Sender<DaemonCommand>>,
    result_rx: mpsc::Receiver<DaemonServiceEvent>,
    task: Option<JoinHandle<()>>,
}

impl DaemonService {
    pub(super) fn spawn(client: Arc<Mutex<DaemonClient>>, events: EventStream) -> Self {
        let (command_tx, command_rx) = mpsc::channel(COMMAND_CAPACITY);
        let (result_tx, result_rx) = mpsc::channel(RESULT_CAPACITY);
        let task = tokio::spawn(Self::run(client, events, command_rx, result_tx));
        Self {
            command_tx: Some(command_tx),
            result_rx,
            task: Some(task),
        }
    }

    pub(super) fn disconnected() -> Self {
        let (_result_tx, result_rx) = mpsc::channel(1);
        Self {
            command_tx: None,
            result_rx,
            task: None,
        }
    }

    pub(super) fn try_send(&self, command: DaemonCommand) -> Result<(), DaemonCommandError> {
        let Some(command_tx) = &self.command_tx else {
            return Err(DaemonCommandError {
                kind: DaemonCommandErrorKind::Disconnected,
            });
        };
        command_tx.try_send(command).map_err(|error| {
            let kind = match error {
                mpsc::error::TrySendError::Full(_) => DaemonCommandErrorKind::Busy,
                mpsc::error::TrySendError::Closed(_) => DaemonCommandErrorKind::Disconnected,
            };
            DaemonCommandError { kind }
        })
    }

    pub(super) fn try_recv(&mut self) -> Result<DaemonServiceEvent, mpsc::error::TryRecvError> {
        self.result_rx.try_recv()
    }

    async fn run(
        client: Arc<Mutex<DaemonClient>>,
        mut events: EventStream,
        mut command_rx: mpsc::Receiver<DaemonCommand>,
        result_tx: mpsc::Sender<DaemonServiceEvent>,
    ) {
        loop {
            tokio::select! {
                command = command_rx.recv() => {
                    let Some(command) = command else {
                        break;
                    };
                    if !Self::execute_command(&client, command, &result_tx).await {
                        break;
                    }
                }
                event = events.recv() => {
                    match event {
                        Ok(Some(frame)) => {
                            if result_tx
                                .send(DaemonServiceEvent::DaemonEvent(frame))
                                .await
                                .is_err()
                            {
                                break;
                            }
                        }
                        Ok(None) => {
                            let _ = result_tx
                                .send(DaemonServiceEvent::Disconnected(
                                    "daemon event stream closed".into(),
                                ))
                                .await;
                            break;
                        }
                        Err(error) => {
                            let _ = result_tx
                                .send(DaemonServiceEvent::Disconnected(error.to_string()))
                                .await;
                            break;
                        }
                    }
                }
            }
        }
    }

    async fn execute_command(
        client: &Arc<Mutex<DaemonClient>>,
        command: DaemonCommand,
        result_tx: &mpsc::Sender<DaemonServiceEvent>,
    ) -> bool {
        let operation = command.name();
        let result = match command {
            DaemonCommand::Cancel(id) => client.lock().await.cancel_task(&id).await.map(|_| None),
            DaemonCommand::Retry(id) => client.lock().await.retry_task(&id).await.map(|_| None),
            DaemonCommand::Steer { agent_id, steer } => client
                .lock()
                .await
                .steer_agent(&agent_id, steer)
                .await
                .map(|_| None),
            DaemonCommand::Submit {
                description,
                targets,
            } => {
                let params =
                    SubmitTaskParams::new(&description, targets.iter().map(String::as_str), "auto");
                client.lock().await.submit_task(params).await.map(|_| None)
            }
            DaemonCommand::Refresh => {
                let mut client = client.lock().await;
                match client.list_tasks().await {
                    Ok(tasks) => {
                        if result_tx
                            .send(DaemonServiceEvent::TasksRefreshed(tasks))
                            .await
                            .is_err()
                        {
                            return false;
                        }
                    }
                    Err(error) => {
                        return result_tx
                            .send(DaemonServiceEvent::CommandFailed {
                                operation,
                                message: error.to_string(),
                            })
                            .await
                            .is_ok();
                    }
                }
                client.daemon_status().await.map(Some)
            }
        };

        match result {
            Ok(Some(status)) => result_tx
                .send(DaemonServiceEvent::StatusRefreshed(status))
                .await
                .is_ok(),
            Ok(None) => true,
            Err(error) => result_tx
                .send(DaemonServiceEvent::CommandFailed {
                    operation,
                    message: error.to_string(),
                })
                .await
                .is_ok(),
        }
    }
}

impl Drop for DaemonService {
    fn drop(&mut self) {
        self.command_tx.take();
        if let Some(task) = self.task.take() {
            task.abort();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn disconnected_service_rejects_commands() {
        let service = DaemonService::disconnected();

        let error = service.try_send(DaemonCommand::Refresh).unwrap_err();

        assert_eq!(error.kind, DaemonCommandErrorKind::Disconnected);
        assert_eq!(error.to_string(), "daemon is disconnected");
    }

    #[test]
    fn full_mailbox_reports_backpressure() {
        let (command_tx, _command_rx) = mpsc::channel(1);
        let (_result_tx, result_rx) = mpsc::channel(1);
        let service = DaemonService {
            command_tx: Some(command_tx),
            result_rx,
            task: None,
        };

        service.try_send(DaemonCommand::Refresh).unwrap();
        let error = service.try_send(DaemonCommand::Refresh).unwrap_err();

        assert_eq!(error.kind, DaemonCommandErrorKind::Busy);
        assert_eq!(error.to_string(), "daemon command queue is busy");
    }
}
