use kxai_shared::protocol::TaskSummary;
use std::future::Future;
use std::sync::atomic::Ordering;

use kxai_client::ClientError;

use crate::daemon::DaemonHandle;
use crate::model::{Mode, tasks::TaskListModel};

use super::App;
use super::config::provider_status_message;

pub(super) type ConnectionResult = Result<(DaemonHandle, Vec<TaskSummary>), ClientError>;

impl App {
    fn apply_daemon_connection(&mut self, daemon: DaemonHandle, tasks: Vec<TaskSummary>) {
        let return_to_chat = self.chat_workspace.is_some();
        let status_message = provider_status_message(&daemon).unwrap_or_else(|| "Connected".into());
        self.chat_daemon_port
            .store(daemon.port().unwrap_or(0), Ordering::Relaxed);
        self.daemon = daemon;
        self.tasks = TaskListModel {
            tasks,
            ..TaskListModel::new()
        };
        self.rebind_session_store_to_daemon();
        self.refresh_chat_runtime();
        self.connected = true;
        self.status_message = status_message;
        self.mode = if return_to_chat {
            Mode::Chat
        } else {
            Mode::TaskList
        };
    }

    pub fn retry_connect_default(&mut self) {
        self.start_connection(DaemonHandle::connect());
    }

    pub fn retry_connect_with_port(&mut self, port: u16) {
        self.start_connection(DaemonHandle::connect_to(port));
    }

    pub fn retry_connect_with_path(&mut self, path: &str) {
        let path = path.to_owned();
        self.start_connection(async move { DaemonHandle::connect_path(&path).await });
    }

    fn start_connection(
        &mut self,
        connect: impl Future<Output = ConnectionResult> + Send + 'static,
    ) {
        let (tx, rx) = tokio::sync::oneshot::channel();
        tokio::spawn(async move {
            let _ = tx.send(connect.await);
        });
        self.connection_rx = Some(rx);
        self.status_message = "Connecting…".into();
    }

    pub fn poll_connection(&mut self) {
        let Some(rx) = self.connection_rx.as_mut() else {
            return;
        };
        let result = match rx.try_recv() {
            Ok(result) => result,
            Err(tokio::sync::oneshot::error::TryRecvError::Empty) => return,
            Err(tokio::sync::oneshot::error::TryRecvError::Closed) => {
                self.connection_rx = None;
                return;
            }
        };
        self.connection_rx = None;
        match result {
            Ok((daemon, tasks)) => self.apply_daemon_connection(daemon, tasks),
            Err(_) => self.status_message = "Daemon not found — start kxaid".into(),
        }
    }
}

#[cfg(test)]
mod tests {
    use std::future;

    use super::*;

    #[tokio::test]
    async fn connection_attempt_does_not_block_app_startup() {
        let mut app = App::new_disconnected();

        app.start_connection(future::pending::<ConnectionResult>());

        assert!(!app.connected);
        assert!(app.connection_rx.is_some());
        assert_eq!(app.status_message, "Connecting…");
    }
}
