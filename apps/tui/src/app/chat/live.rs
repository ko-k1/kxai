//! Observing and interrupting chat turns that are running inside the daemon.

use super::*;

impl App {
    pub(super) fn queue_live_chat_observation(
        &mut self,
        session_id: Uuid,
        resolve_attempts: usize,
    ) {
        let Some(endpoint) = self.connection.chat_daemon_endpoint.current() else {
            return;
        };
        let ledger = self.connection.chat_daemon_endpoint.sessions().clone();
        let link = self.chat.live_link.clone();
        let Some((tab_id, known_message_count, busy)) =
            self.chat.workspace.as_ref().and_then(|workspace| {
                let tab_id = workspace.tab_for_session(session_id)?;
                let tab = workspace.tab(tab_id)?;
                Some((tab_id, tab.chat.messages.len(), tab.chat.agent_busy))
            })
        else {
            return;
        };
        if busy || self.chat.pending_live_observations.contains_key(&tab_id) {
            return;
        }
        // A compaction is rewriting this tab: attaching now would rebuild
        // around pre-compaction messages and let a remote completion
        // overwrite the compacted state. The next tick retries.
        if self.chat.pending_compactions.contains_key(&tab_id) {
            return;
        }
        self.chat
            .live_observation_checks
            .insert(tab_id, std::time::Instant::now());

        let (tx, rx) = tokio::sync::oneshot::channel();
        let task = tokio::spawn(async move {
            let result = crate::daemon::observe_live_conversation(
                endpoint,
                link,
                ledger,
                session_id.to_string(),
                known_message_count,
                resolve_attempts,
            )
            .await;
            let _ = tx.send(result);
        });
        self.chat.pending_live_observations.insert(
            tab_id,
            PendingLiveObservation {
                rx,
                _task: OwnedTask::new(task),
            },
        );
    }

    pub(crate) fn monitor_focused_live_chat(&mut self) {
        const CHECK_INTERVAL: std::time::Duration = std::time::Duration::from_secs(1);
        let Some((tab_id, session_id, busy)) = self.chat.workspace.as_ref().and_then(|workspace| {
            let tab = workspace.focused_tab()?;
            Some((tab.id, tab.session_id?, tab.chat.agent_busy))
        }) else {
            return;
        };
        let observed = self
            .chat
            .workspace
            .as_ref()
            .and_then(|workspace| workspace.tab(tab_id));
        let suppressed = observed
            .and_then(|tab| tab.chat.live_observation_suppressed_until)
            .is_some_and(|deadline| std::time::Instant::now() < deadline);
        // A paused tab stays paused until an explicit user action resumes it.
        let stopped = observed.is_some_and(|tab| tab.chat.live_observation_stopped);
        if busy
            || stopped
            || suppressed
            || self.chat.pending_live_observations.contains_key(&tab_id)
            || self
                .chat
                .live_observation_checks
                .get(&tab_id)
                .is_some_and(|checked| checked.elapsed() < CHECK_INTERVAL)
        {
            return;
        }
        self.queue_live_chat_observation(session_id, 1);
    }

    /// `/stop`: stop the focused tab's running turn at once, as `Esc` twice
    /// does; `false` when no turn runs there.
    pub(crate) fn stop_focused_turn(&mut self) -> bool {
        let Some(tab) = self
            .chat
            .workspace
            .as_ref()
            .and_then(|workspace| workspace.focused_tab())
        else {
            return false;
        };
        if !tab.chat.agent_busy {
            return false;
        }
        let tab_id = tab.id;
        self.interrupt_chat_tab(tab_id)
    }

    pub(crate) fn interrupt_focused_chat(&mut self) -> bool {
        let Some(workspace) = self.chat.workspace.as_mut() else {
            return false;
        };
        let Some(tab) = workspace.focused_tab_mut() else {
            return false;
        };
        let should_interrupt = tab.chat.agent_busy && tab.chat.is_interrupt_armed();
        if !should_interrupt {
            return false;
        }
        let tab_id = tab.id;
        self.interrupt_chat_tab(tab_id)
    }

    /// The tab whose conversation is this chat session, when this client
    /// runs it.
    pub(crate) fn chat_tab_for_conversation(&self, conversation_id: &str) -> Option<ChatTabId> {
        self.chat
            .workspace
            .as_ref()?
            .tabs()
            .iter()
            .find(|tab| tab.chat.conversation_id() == Some(conversation_id))
            .map(|tab| tab.id)
    }

    /// Interrupts a session's running turn from its graph's root card: the
    /// same as interrupting it in its chat, without arming first.
    pub(crate) fn interrupt_conversation(&mut self, conversation_id: &str) -> bool {
        let Some(tab_id) = self.chat_tab_for_conversation(conversation_id) else {
            return false;
        };
        let busy = self
            .chat
            .workspace
            .as_ref()
            .and_then(|workspace| workspace.tab(tab_id))
            .is_some_and(|tab| tab.chat.agent_busy);
        busy && self.interrupt_chat_tab(tab_id)
    }

    fn interrupt_chat_tab(&mut self, tab_id: ChatTabId) -> bool {
        let Some(tab) = self
            .chat
            .workspace
            .as_mut()
            .and_then(|workspace| workspace.tab_mut(tab_id))
        else {
            return false;
        };
        if tab.chat.remote_observation {
            tab.chat.live_observation_stopped = true;
        }
        // Both cases leave a live daemon conversation behind: remote
        // observation streams and just-interrupted local authoring loops.
        // Cancelling at the daemon level aborts the orphaned session and
        // refuses any automatic continuation at the session boundary.
        if let Some(endpoint) = self.connection.chat_daemon_endpoint.current()
            && let Some(conversation_id) = tab.chat.conversation_id()
        {
            spawn_daemon_cancel(endpoint, conversation_id.to_string());
        }
        tab.chat.interrupt();
        true
    }

    pub(crate) fn poll_live_chat_observations(&mut self) -> bool {
        let tab_ids = self
            .chat
            .pending_live_observations
            .keys()
            .copied()
            .collect::<Vec<_>>();
        let mut changed = false;
        for tab_id in tab_ids {
            let outcome = self
                .chat
                .pending_live_observations
                .get_mut(&tab_id)
                .map(|pending| pending.rx.try_recv());
            let Some(outcome) = outcome else {
                continue;
            };
            match outcome {
                Ok(Ok(Some(observation))) => {
                    self.chat.pending_live_observations.remove(&tab_id);
                    let Some(tab) = self
                        .chat
                        .workspace
                        .as_mut()
                        .and_then(|workspace| workspace.tab_mut(tab_id))
                    else {
                        observation.task.abort();
                        continue;
                    };
                    if !should_attach_live_observation(
                        observation.status,
                        &observation.initial_messages,
                        &tab.chat.messages,
                        tab.chat.pending_retry_turn(),
                    ) {
                        // Stale or already-held replay: attaching would only
                        // rebuild the transcript (visible flash) and
                        // re-report a recorded terminal. Its follower must
                        // not outlive the decision: it would keep polling
                        // the daemon for a continuation that never comes.
                        observation.task.abort();
                        continue;
                    }
                    let live = observation.status == ChatSessionStatus::Running;
                    tab.chat.observe_remote_turn(
                        observation.initial_messages,
                        observation.event_rx,
                        observation.result_rx,
                        observation.task,
                    );
                    tab.chat.time_observed_turn(live, observation.elapsed);
                    if live {
                        tab.chat
                            .notify_info("Following this session's live turn from another client.");
                    }
                    changed = true;
                }
                Ok(Ok(None)) => {
                    self.chat.pending_live_observations.remove(&tab_id);
                    // Nothing live to follow: the turn may have ended where
                    // only the daemon's stored conversation still has it.
                    self.queue_stored_conversation_read(tab_id);
                }
                Err(tokio::sync::oneshot::error::TryRecvError::Closed) => {
                    self.chat.pending_live_observations.remove(&tab_id);
                }
                Ok(Err(error)) => {
                    self.chat.pending_live_observations.remove(&tab_id);
                    if let Some(tab) = self
                        .chat
                        .workspace
                        .as_mut()
                        .and_then(|workspace| workspace.tab_mut(tab_id))
                    {
                        tab.chat
                            .notify_warn(format!("Following the live turn failed: {error}"));
                        changed = true;
                    }
                }
                Err(tokio::sync::oneshot::error::TryRecvError::Empty) => {}
            }
        }
        changed
    }
}

/// Whether attaching to the observed daemon conversation adds anything the
/// tab doesn't already show.
///
/// - Running sessions always attach: live output is worth following.
/// - Completed sessions attach only with more messages than the tab holds;
///   a replay without new content only rebuilds the transcript (visible
///   flash) and re-reports a recorded completion — and unlike a failure it
///   always carries an answer worth catching up on, so the staged prompt
///   never counts as held here.
/// - Failed sessions attach only when their request goes beyond what the tab
///   holds (sent messages plus the staged retry prompt, which never reached
///   `messages`): every TUI turn runs on the daemon, so replaying an
///   already-held failure stacks a daemon-wrapped duplicate marker for a
///   single provider call.
pub(super) fn should_attach_live_observation(
    status: ChatSessionStatus,
    initial: &[ChatMessage],
    messages: &[ChatMessage],
    staged_retry: Option<&[ChatMessage]>,
) -> bool {
    match status {
        ChatSessionStatus::Running => true,
        ChatSessionStatus::Completed => initial.len() > messages.len(),
        ChatSessionStatus::Failed => !failed_request_already_held(messages, staged_retry, initial),
    }
}

/// Whether the whole failed request is already visible locally: a prefix of
/// the sent messages plus any staged (not yet tail-matching) retry prompt.
pub(super) fn failed_request_already_held(
    messages: &[ChatMessage],
    staged_retry: Option<&[ChatMessage]>,
    request: &[ChatMessage],
) -> bool {
    let staged: &[ChatMessage] = match staged_retry {
        Some(staged)
            if !staged.is_empty()
                && !crate::model::chat::message_tail_matches(messages, staged) =>
        {
            staged
        }
        _ => &[],
    };
    if request.len() > messages.len() + staged.len() {
        return false;
    }
    request.iter().enumerate().all(|(index, expected)| {
        let held = if index < messages.len() {
            &messages[index]
        } else {
            &staged[index - messages.len()]
        };
        expected.role == held.role && expected.content == held.content
    })
}

/// Ask the daemon to stop `conversation_id`'s turn and refuse its automatic
/// continuations.
pub(super) fn spawn_daemon_cancel(
    endpoint: koteli_protocol::DaemonEndpoint,
    conversation_id: String,
) -> tokio::task::JoinHandle<()> {
    tokio::spawn(async move {
        if let Err(error) = crate::daemon::cancel_live_conversation(endpoint, conversation_id).await
        {
            tracing::warn!("chat turn could not be cancelled in the daemon: {error}");
        }
    })
}
