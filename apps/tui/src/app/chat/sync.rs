//! Flushing in-memory chat tab state back into the session store.

use super::*;

/// Daemon cancellations started by a quit.
///
/// WHY: a turn runs in the daemon, so interrupting it here only stops this
/// client's view of it. Quitting records the turn as interrupted; without the
/// cancellation the daemon would finish it — writing files — behind a
/// transcript that says it stopped.
pub(crate) struct QuitCancellations(Vec<tokio::task::JoinHandle<()>>);

impl QuitCancellations {
    #[cfg(test)]
    pub(crate) fn len(&self) -> usize {
        self.0.len()
    }

    /// Block until every cancellation lands or `grace` passes.
    ///
    /// Must run outside the async runtime, as the TUI's main loop does: the
    /// runtime is about to shut down and would drop the requests unsent.
    pub(crate) fn wait(self, grace: std::time::Duration) {
        if self.0.is_empty() {
            return;
        }
        let pending = async {
            for task in self.0 {
                let _ = task.await;
            }
        };
        let _ = tokio::runtime::Handle::current()
            .block_on(async { tokio::time::timeout(grace, pending).await });
    }
}

impl App {
    /// Final flush for application quit: a turn still running at quit time
    /// would otherwise be aborted on drop with no footer, no retry sidecar,
    /// and its prompt only in task memory — losing the user message on
    /// reopen. Interrupting first terminates every busy turn through the
    /// normal path so the same tick persists everything.
    ///
    /// Turns this TUI owns are also cancelled in the daemon. Observed turns
    /// are left running: they belong to another client, which quitting here
    /// must not stop.
    pub fn sync_chat_session_for_quit(&mut self) -> QuitCancellations {
        let endpoint = self.connection.chat_daemon_endpoint.current();
        let mut cancellations = Vec::new();
        if let Some(workspace) = self.chat.workspace.as_mut() {
            for tab in workspace.tabs_mut() {
                if !tab.chat.agent_busy {
                    continue;
                }
                if !tab.chat.remote_observation
                    && let (Some(endpoint), Some(conversation_id)) =
                        (endpoint.clone(), tab.chat.conversation_id())
                {
                    cancellations.push(super::live::spawn_daemon_cancel(
                        endpoint,
                        conversation_id.to_string(),
                    ));
                }
                tab.chat.interrupt();
            }
        }
        self.sync_chat_session();
        QuitCancellations(cancellations)
    }

    pub fn sync_chat_session(&mut self) {
        let jobs = self.collect_chat_sync_jobs();
        if jobs.is_empty() {
            self.set_current_session_to_focused();
            return;
        }

        let mut synced = Vec::with_capacity(jobs.len());
        for job in jobs {
            let mut write_error = None;
            let session_id = match job.session_id {
                Some(session_id) => {
                    let title_is_empty = self
                        .session
                        .store
                        .sessions
                        .iter()
                        .find(|session| session.id == session_id)
                        .is_some_and(|session| session.title.trim().is_empty());
                    if title_is_empty
                        && let Some(title) = job.title.as_deref()
                        && let Err(error) = self.session.store.rename_session(session_id, title)
                    {
                        write_error = Some(error.to_string());
                    }
                    session_id
                }
                // Prefer the queued prompt for the title; fall back to a
                // staged retry prompt so outputless first turns (created
                // after `pending_input` was consumed) are still titled.
                None => match self.session.store.try_create_session_with_title(
                    &job.agent,
                    &job.model,
                    &session_title_for_job(&job),
                ) {
                    Ok(session_id) => session_id,
                    Err(error) => {
                        synced.push(ChatSyncOutcome {
                            tab_id: job.tab_id,
                            session_id: None,
                            written: 0,
                            footers_written: 0,
                            retry_synced: false,
                            token_synced: false,
                            telemetry_synced: false,
                            error: Some(error.to_string()),
                        });
                        continue;
                    }
                },
            };
            // WHY here: a chat's first turn creates its session, and the
            // choice made before it must reach the new record too.
            if let Err(error) = self.session.store.update_model_choice(
                session_id,
                job.model_choice.profile.as_deref(),
                job.model_choice.effort,
            ) {
                write_error.get_or_insert_with(|| error.to_string());
            }
            let pending_len = job.pending.len();
            let mut written = 0;
            for message in job.pending {
                match self.session.store.append_chat_message(
                    session_id,
                    message,
                    &job.agent,
                    &job.model,
                    job.token_usage,
                ) {
                    Ok(()) => written += 1,
                    Err(error) => {
                        write_error = Some(error.to_string());
                        break;
                    }
                }
            }
            let messages_complete = written == pending_len;
            let retry_synced = job.has_retry_update
                && messages_complete
                && match self.session.store.write_pending_retry(
                    session_id,
                    job.pending_retry.as_deref(),
                    job.pending_retry_allowed,
                ) {
                    Ok(()) => true,
                    Err(error) => {
                        write_error.get_or_insert_with(|| error.to_string());
                        false
                    }
                };
            let footers_complete = if messages_complete && !job.pending_footers.is_empty() {
                let compact_head = self
                    .session
                    .store
                    .sessions
                    .iter()
                    .find(|session| session.id == session_id)
                    .map(|session| session.compact_head)
                    .unwrap_or(0);
                let stored: Vec<crate::session::StoredTurnFooter> = job
                    .pending_footers
                    .iter()
                    .map(|footer| crate::session::StoredTurnFooter {
                        after_message_count: compact_head.saturating_add(footer.after_local_count),
                        agent: footer.agent.clone(),
                        model: footer.model.clone(),
                        elapsed: footer.elapsed.clone(),
                        status: footer.status.clone(),
                        log: footer.log.clone(),
                        tool_durations_ms: footer.tool_durations_ms.clone(),
                    })
                    .collect();
                match self.session.store.append_turn_footers(session_id, &stored) {
                    Ok(()) => stored.len(),
                    Err(error) => {
                        write_error.get_or_insert_with(|| error.to_string());
                        0
                    }
                }
            } else {
                0
            };
            let token_synced = job.has_token_update
                && messages_complete
                && match self
                    .session
                    .store
                    .update_token_usage(session_id, job.token_usage)
                {
                    Ok(()) => true,
                    Err(error) => {
                        write_error.get_or_insert_with(|| error.to_string());
                        false
                    }
                };
            let telemetry_synced = job.has_telemetry_update
                && messages_complete
                && match self
                    .session
                    .store
                    .update_telemetry(session_id, job.telemetry.clone())
                {
                    Ok(()) => true,
                    Err(error) => {
                        write_error.get_or_insert_with(|| error.to_string());
                        false
                    }
                };
            synced.push(ChatSyncOutcome {
                tab_id: job.tab_id,
                session_id: Some(session_id),
                written,
                footers_written: footers_complete,
                retry_synced,
                token_synced,
                telemetry_synced,
                error: write_error,
            });
        }

        for outcome in synced {
            if let Some(session_id) = outcome.session_id {
                self.rebind_tab_shell_to_session(outcome.tab_id, session_id);
            }
            if let Some(tab) = self
                .chat
                .workspace
                .as_mut()
                .and_then(|workspace| workspace.tab_mut(outcome.tab_id))
            {
                if let Some(session_id) = outcome.session_id {
                    tab.session_id = Some(session_id);
                    tab.chat.bind_conversation(Some(session_id));
                }
                tab.chat.mark_session_messages_synced_count(outcome.written);
                tab.chat.mark_turn_footers_synced(outcome.footers_written);
                if outcome.retry_synced {
                    tab.chat.mark_retry_turn_synced();
                }
                if outcome.token_synced {
                    tab.chat.mark_session_token_synced();
                }
                if outcome.telemetry_synced {
                    tab.chat.mark_session_telemetry_synced();
                }
                if let Some(error) = outcome.error {
                    tab.chat
                        .notify_error(format!("Session write failed: {error}"));
                }
            }
        }
        self.set_current_session_to_focused();
    }

    fn collect_chat_sync_jobs(&mut self) -> Vec<ChatSyncJob> {
        let Some(workspace) = self.chat.workspace.as_mut() else {
            return Vec::new();
        };
        let mut jobs = Vec::new();
        for tab in workspace.tabs_mut() {
            let has_pending_messages = !tab.chat.pending_session_messages().is_empty();
            let has_pending_footers = !tab.chat.pending_turn_footers().is_empty();
            let has_retry_update = tab.chat.retry_turn_needs_sync();
            let has_token_update = tab.chat.session_token_needs_sync();
            let has_telemetry_update = tab.chat.session_telemetry_needs_sync();
            let has_queued_turn = tab.chat.has_queued_turn();
            let needs_session = tab.session_id.is_none() && has_queued_turn;
            let needs_title = has_queued_turn
                && tab.session_id.is_some_and(|session_id| {
                    self.session
                        .store
                        .sessions
                        .iter()
                        .find(|session| session.id == session_id)
                        .is_some_and(|session| session.title.trim().is_empty())
                });
            if !has_pending_messages
                && !has_pending_footers
                && !has_retry_update
                && !has_token_update
                && !has_telemetry_update
                && !needs_session
                && !needs_title
            {
                continue;
            }
            if tab.session_id.is_none()
                && !has_pending_messages
                && !has_pending_footers
                && !has_retry_update
                && !needs_session
            {
                tab.chat.mark_session_token_synced();
                tab.chat.mark_session_telemetry_synced();
                continue;
            }
            jobs.push(ChatSyncJob {
                tab_id: tab.id,
                session_id: tab.session_id,
                has_token_update,
                has_telemetry_update,
                agent: tab.chat.current_agent.name().to_string(),
                model: tab.chat.model_name.clone(),
                // The "/retry" queue slot carries no prompt text (the worker
                // resumes from the failed turn): never let it become the
                // session title — fall back to the staged retry prompt.
                title: tab
                    .chat
                    .queued_turn_prompt()
                    .filter(|prompt| *prompt != crate::model::chat::RETRY_QUEUED_INPUT)
                    .map(normalize_session_title)
                    .filter(|title| !title.is_empty()),
                token_usage: tab.chat.token_usage,
                pending: tab.chat.pending_session_messages().to_vec(),
                pending_footers: tab.chat.pending_turn_footers().to_vec(),
                pending_retry: tab.chat.pending_retry_turn().map(|retry| retry.to_vec()),
                pending_retry_allowed: tab.chat.pending_retry_allowed(),
                has_retry_update,
                telemetry: tab.chat.last_telemetry.clone(),
                model_choice: tab.chat.model_choice.clone(),
            });
        }
        jobs
    }

    pub(in crate::app) fn rebind_session_store_to_daemon(&mut self) {
        let koteli_dir = resolve_session_koteli_dir(self.connection.daemon.get_project_root());
        if self.session.store.koteli_dir() == koteli_dir.as_path() {
            return;
        }

        self.session.store = SessionStore::from_koteli_dir(&koteli_dir);
        self.shell.sessions.clear();
        self.shell.active_session = None;
        self.chat.pending_live_observations.clear();
        self.chat.live_observation_checks.clear();
        if let Some(workspace) = self.chat.workspace.as_mut() {
            for tab in workspace.tabs_mut() {
                tab.session_id = None;
                tab.chat.bind_conversation(None);
                tab.shell_session_id = None;
                tab.chat.reset_session_sync_tracking();
            }
        }
        self.sync_chat_session();
    }
}
