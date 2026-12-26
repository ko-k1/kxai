//! A login being checked with its provider's server for an open `/login`
//! pane (I-105 S3).

use koteli_application::provider_login::{self, Kept, LoginError};

use super::*;
use crate::model::chat::ChatTabId;

pub(in crate::app) struct PendingLogin {
    /// The tab whose pane asked.
    tab_id: ChatTabId,
    rx: tokio::sync::oneshot::Receiver<Result<Kept, LoginError>>,
    /// Dropped with the pane: a login cancelled while it is checked is not
    /// kept.
    _task: OwnedTask,
}

impl App {
    /// Check the login with its server and keep it, for the focused tab's
    /// open pane; [`Self::poll_login`] brings the answer.
    pub(crate) fn request_login(
        &mut self,
        provider: String,
        key: Option<String>,
        base_url: Option<String>,
    ) {
        let Some(dir) = self.connection.login_dir.clone() else {
            return;
        };
        let Some(workspace) = self.chat.workspace.as_mut() else {
            return;
        };
        let tab_id = workspace.focused_tab_id();
        if let Some(pane) = workspace
            .tab_mut(tab_id)
            .and_then(|tab| tab.chat.login_pane.as_mut())
        {
            pane.checking = true;
        }
        let (tx, rx) = tokio::sync::oneshot::channel();
        let task = tokio::spawn(async move {
            let kept =
                provider_login::login_checked(&dir, &provider, key.as_deref(), base_url.as_deref())
                    .await;
            let _ = tx.send(kept);
        });
        self.chat.pending_login = Some(PendingLogin {
            tab_id,
            rx,
            _task: OwnedTask::new(task),
        });
    }

    /// Close the asking pane when its login was kept, or show in it why it
    /// was not; `true` when the screen changed.
    pub(crate) fn poll_login(&mut self) -> bool {
        let Some(pending) = self.chat.pending_login.as_mut() else {
            return false;
        };
        let answer = pending.rx.try_recv();
        let chat = self
            .chat
            .workspace
            .as_mut()
            .and_then(|workspace| workspace.tab_mut(pending.tab_id))
            .map(|tab| &mut tab.chat)
            .filter(|chat| chat.login_pane.as_ref().is_some_and(|pane| pane.checking));
        let Some(chat) = chat else {
            self.chat.pending_login = None;
            return false;
        };
        let result = match answer {
            Err(tokio::sync::oneshot::error::TryRecvError::Empty) => return false,
            Err(tokio::sync::oneshot::error::TryRecvError::Closed) => {
                Err("the check ended without an answer".to_owned())
            }
            Ok(result) => result.map_err(|error| error.to_string()),
        };
        match result {
            Ok(kept) => {
                chat.login_pane = None;
                chat.notify_info(format!(
                    "Logged in to {}. /models lists its models.",
                    kept.login.provider
                ));
                if let Some(note) = kept.note {
                    chat.notify_warn(note);
                }
            }
            Err(error) => {
                if let Some(pane) = chat.login_pane.as_mut() {
                    pane.checking = false;
                    pane.error = Some(error);
                }
            }
        }
        self.chat.pending_login = None;
        true
    }
}
