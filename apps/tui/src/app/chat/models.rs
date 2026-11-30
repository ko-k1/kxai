//! The daemon's model list for an open `/models` pane (I-082 S8).

use super::*;
use crate::model::chat::ChatTabId;

type ModelListReply = Result<koteli_protocol::ModelListResult, String>;

pub(in crate::app) struct PendingModelList {
    /// The tab whose pane asked; another tab's pane is not filled.
    tab_id: ChatTabId,
    rx: tokio::sync::oneshot::Receiver<ModelListReply>,
    _task: OwnedTask,
}

impl App {
    /// Ask the daemon which models its usable providers serve, for the
    /// focused tab's open pane. `false` when no daemon can be asked.
    pub(crate) fn request_model_list(&mut self) -> bool {
        let Some(endpoint) = self.connection.chat_daemon_endpoint.current() else {
            return false;
        };
        let Some(tab_id) = self
            .chat
            .workspace
            .as_ref()
            .map(|workspace| workspace.focused_tab_id())
        else {
            return false;
        };
        let (tx, rx) = tokio::sync::oneshot::channel();
        let task = tokio::spawn(async move {
            let _ = tx.send(crate::daemon::list_daemon_models(endpoint).await);
        });
        // WHY replace: a pane opened again asks again; the older answer
        // would fill a pane that no longer waits for it.
        self.chat.pending_model_list = Some(PendingModelList {
            tab_id,
            rx,
            _task: OwnedTask::new(task),
        });
        true
    }

    /// Fill the asking tab's pane when the list arrived; `true` when the
    /// screen changed.
    pub(crate) fn poll_model_list(&mut self) -> bool {
        let Some(pending) = self.chat.pending_model_list.as_mut() else {
            return false;
        };
        let reply = match pending.rx.try_recv() {
            Err(tokio::sync::oneshot::error::TryRecvError::Empty) => return false,
            Err(tokio::sync::oneshot::error::TryRecvError::Closed) => {
                Err("the model list request ended without an answer".to_owned())
            }
            Ok(reply) => reply,
        };
        let tab_id = pending.tab_id;
        self.chat.pending_model_list = None;
        let Some(chat) = self
            .chat
            .workspace
            .as_mut()
            .and_then(|workspace| workspace.tab_mut(tab_id))
            .map(|tab| &mut tab.chat)
        else {
            return false;
        };
        let current = chat.model_choice.clone();
        let Some(picker) = chat.model_picker.as_mut() else {
            return false;
        };
        match reply {
            Ok(result) => picker.add_catalog(&result, &current),
            Err(reason) => picker.catalog_failed(reason),
        }
        true
    }
}
