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
        let return_to_chat = self.mode == Mode::Chat;
        let active_profile = self
            .chat_model()
            .map(|chat| chat.current_agent.profile_name());
        let status_message =
            provider_status_message(&daemon, active_profile).unwrap_or_else(|| "Connected".into());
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
        self.start_user_connection(DaemonHandle::connect());
    }

    pub fn retry_connect_with_port(&mut self, port: u16) {
        self.start_user_connection(DaemonHandle::connect_to(port));
    }

    pub fn retry_connect_with_path(&mut self, path: &str) {
        let path = path.to_owned();
        self.start_user_connection(async move { DaemonHandle::connect_path(&path).await });
    }

    fn start_user_connection(
        &mut self,
        connect: impl Future<Output = ConnectionResult> + Send + 'static,
    ) {
        self.start_connection(connect);
        self.status_message = "Connecting…".into();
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
    }

    pub fn is_connecting(&self) -> bool {
        self.connection_rx.is_some()
    }

    pub fn is_starting(&self) -> bool {
        self.initial_connection && self.is_connecting()
    }

    pub fn is_user_connecting(&self) -> bool {
        self.is_connecting() && self.status_message == "Connecting…"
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
                self.initial_connection = false;
                return;
            }
        };
        self.connection_rx = None;
        self.initial_connection = false;
        match result {
            Ok((daemon, tasks)) => self.apply_daemon_connection(daemon, tasks),
            Err(_) => self.status_message = "Daemon not found — start kxaid".into(),
        }
    }

    pub fn auto_reconnect(&mut self) {
        if !self.connected && !self.is_connecting() && self.daemon.reconnect_due() {
            self.start_connection(DaemonHandle::connect());
        }
    }

    pub fn handle_daemon_disconnect(&mut self) {
        self.connected = false;
        self.chat_daemon_port.store(0, Ordering::Relaxed);
        self.daemon = DaemonHandle::disconnected();
        self.start_connection(DaemonHandle::connect());
    }
}

#[cfg(test)]
mod tests {
    use std::future;
    use std::time::Duration;

    use super::*;
    use tokio::net::TcpListener;

    #[tokio::test]
    async fn connection_attempt_does_not_block_app_startup() {
        let mut app = App::new_disconnected();

        app.start_user_connection(future::pending::<ConnectionResult>());

        assert!(!app.connected);
        assert!(app.is_connecting());
        assert!(app.is_starting());
        assert_eq!(app.status_message, "Connecting…");
    }

    #[tokio::test]
    async fn closed_daemon_port_does_not_leave_startup_pending() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        drop(listener);
        let mut app = App::new_disconnected();
        app.retry_connect_with_port(port);

        tokio::time::timeout(Duration::from_secs(1), async {
            while app.is_connecting() {
                app.poll_connection();
                tokio::task::yield_now().await;
            }
        })
        .await
        .unwrap();

        assert!(!app.connected);
        assert!(!app.is_starting());
        assert_eq!(app.status_message, "Daemon not found — start kxaid");
    }

    #[tokio::test]
    async fn daemon_disconnect_starts_reconnect() {
        let mut app = App::new_disconnected();
        app.connected = true;
        app.initial_connection = false;

        app.handle_daemon_disconnect();

        assert!(!app.connected);
        assert!(app.is_connecting());
        assert!(!app.is_user_connecting());
        assert!(!app.is_starting());
        assert_eq!(app.chat_daemon_port.load(Ordering::Relaxed), 0);
    }
}
