use kxai_shared::protocol::TaskSummary;

use crate::daemon::DaemonHandle;
use crate::model::{Mode, tasks::TaskListModel};

use super::App;
impl App {
    fn apply_daemon_connection(&mut self, daemon: DaemonHandle, tasks: Vec<TaskSummary>) {
        self.daemon = daemon;
        self.tasks = TaskListModel {
            tasks,
            ..TaskListModel::new()
        };
        self.rebind_session_store_to_daemon();
        self.connected = true;
        self.status_message = "Connected".into();
        self.mode = Mode::TaskList;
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
