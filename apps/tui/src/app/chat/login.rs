//! A login being checked with its provider's server for an open `/login`
//! pane (I-105 S3).

use koteli_application::provider_login::{self, LoginError, LoginNote};

use super::*;
use crate::model::chat::ChatTabId;

pub(in crate::app) struct PendingLogin {
    /// The tab whose pane asked.
    tab_id: ChatTabId,
    /// The `~/.koteli` it is kept in.
    dir: std::path::PathBuf,
    provider: String,
    key: Option<String>,
    base_url: Option<String>,
    /// What the server said: a note, or its refusal.
    rx: tokio::sync::oneshot::Receiver<Result<Option<LoginNote>, LoginError>>,
    _task: OwnedTask,
}

impl PendingLogin {
    fn keep(&self) -> Result<String, String> {
        provider_login::keep_login(
            &self.dir,
            &self.provider,
            self.key.as_deref(),
            self.base_url.as_deref(),
        )
        .map(|login| login.provider)
        .map_err(|error| error.to_string())
    }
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
        // WHY it only asks: what it kept, an Esc pressed before the answer
        // was read could not take back.
        let task = tokio::spawn({
            let (provider, key, base_url) = (provider.clone(), key.clone(), base_url.clone());
            async move {
                let said =
                    provider_login::check_login(&provider, key.as_deref(), base_url.as_deref())
                        .await;
                let _ = tx.send(said);
            }
        });
        self.chat.pending_login = Some(PendingLogin {
            tab_id,
            dir,
            provider,
            key,
            base_url,
            rx,
            _task: OwnedTask::new(task),
        });
    }

    /// Keep the login its server took and close the asking pane, or show in
    /// it why not; `true` when the screen changed. A pane that asks no more
    /// (Esc) keeps nothing.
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
            Ok(said) => said.map_err(|error| error.to_string()),
        }
        .and_then(|note| Ok((pending.keep()?, note)));
        match result {
            Ok((provider, note)) => {
                chat.login_pane = None;
                if let Some(LoginNote::KeyAsked { status }) = note {
                    chat.notify_warn(format!(
                        "{provider} is saved without a key, but its server asks for one \
                         (HTTP {status}): /login again with one."
                    ));
                } else {
                    chat.notify_info(format!(
                        "Logged in to {provider}. /models lists its models."
                    ));
                }
                if let Some(LoginNote::Unchecked(note)) = note {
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
