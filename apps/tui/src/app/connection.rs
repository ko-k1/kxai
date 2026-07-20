use kxai_shared::protocol::TaskSummary;
use std::sync::atomic::Ordering;

use crate::daemon::DaemonHandle;
use crate::model::{Mode, tasks::TaskListModel};

use super::App;
impl App {
    fn apply_daemon_connection(&mut self, daemon: DaemonHandle, tasks: Vec<TaskSummary>) {
        let return_to_chat = self.chat_workspace.is_some();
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
        self.status_message = "Connected".into();
        self.mode = if return_to_chat {
            Mode::Chat
        } else {
            Mode::TaskList
        };
    }

    pub fn retry_connect_default(&mut self) {
        let (daemon, tasks) = match tokio::task::block_in_place(|| {
            tokio::runtime::Handle::current().block_on(DaemonHandle::connect())
        }) {
            Ok(result) => result,
            Err(_) => return,
        };
        self.apply_daemon_connection(daemon, tasks);
    }

    pub fn retry_connect_with_port(&mut self, port: u16) {
        let (daemon, tasks) = match tokio::task::block_in_place(|| {
            tokio::runtime::Handle::current().block_on(DaemonHandle::connect_to(port))
        }) {
            Ok(result) => result,
            Err(_) => return,
        };
        self.apply_daemon_connection(daemon, tasks);
    }

    pub fn retry_connect_with_path(&mut self, path: &str) {
        let (daemon, tasks) = match tokio::task::block_in_place(|| {
            tokio::runtime::Handle::current().block_on(DaemonHandle::connect_path(path))
        }) {
            Ok(result) => result,
            Err(_) => return,
        };
        self.apply_daemon_connection(daemon, tasks);
    }
}
