//! Messages typed while a turn runs. Enter sends the composer's message
//! into the running turn, which reads it at its next model call; where the
//! turn cannot take it (a compaction holds the next turn, an older daemon,
//! a turn ending) it waits, and when the turn completes the oldest waiting
//! one is sent as the next turn, one per turn. Up on an empty composer takes
//! the most recent waiting one back to edit. A failed or interrupted turn
//! returns every message not yet in it to the composer, so nothing is lost
//! and nothing runs unasked.

use chrono::Local;
use koteli_core::tool::ChatMessage;
use tokio::sync::oneshot;

use super::{ChatEntry, ChatEntryKind, ChatModel, InputMention, SteerOutcome};

/// One message typed while a turn ran: the composer's text as typed, with
/// its mentions, and where it stands.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct QueuedMessage {
    pub input: String,
    pub mentions: Vec<InputMention>,
    pub state: QueuedState,
}

/// Where a message typed while a turn ran stands.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum QueuedState {
    /// It waits for the next turn; Up takes it back to edit.
    #[default]
    Waiting,
    /// Sent into the running turn as the id, its answer not yet back.
    Sending(String),
    /// The running turn took it as the id and reads it at its next model
    /// call.
    Taken(String),
}

impl QueuedState {
    /// The id it was sent into the running turn under.
    fn id(&self) -> Option<&str> {
        match self {
            Self::Waiting => None,
            Self::Sending(id) | Self::Taken(id) => Some(id),
        }
    }
}

impl QueuedMessage {
    /// Whether it was sent into the running turn: shown as steering, and
    /// never taken back to edit.
    pub fn is_steering(&self) -> bool {
        self.state != QueuedState::Waiting
    }
}

/// What joins queued messages in the composer when they return to it.
const RETURN_SEPARATOR: &str = "\n\n";

impl ChatModel {
    pub fn queued_messages(&self) -> &std::collections::VecDeque<QueuedMessage> {
        &self.queued
    }

    /// Queue the composer's message, which the composer gives up. Nothing
    /// to queue (a blank composer) queues nothing.
    pub fn queue_input(&mut self) -> bool {
        if self.input.trim().is_empty() {
            return false;
        }
        let mentions = self.take_input_mentions();
        let input = std::mem::take(&mut self.input);
        self.clear_input();
        self.history_index = None;
        self.history_saved_input.clear();
        self.queued.push_back(QueuedMessage {
            input,
            mentions,
            state: QueuedState::Waiting,
        });
        true
    }

    /// Send the newest waiting message into the running turn as
    /// `messages`, prepared as a turn's are. False, and it goes on waiting,
    /// where no turn runs or this tab's turns cannot take one.
    pub(crate) fn steer_newest_queued(&mut self, messages: Vec<ChatMessage>) -> bool {
        if !self.agent_busy
            || self
                .queued
                .back()
                .is_none_or(|newest| newest.state != QueuedState::Waiting)
        {
            return false;
        }
        let Some(conversation_id) = self.conversation_id.clone() else {
            return false;
        };
        let id = uuid::Uuid::now_v7().to_string();
        let Some(reply) = self.launcher.steer(conversation_id, id.clone(), messages) else {
            return false;
        };
        if let Some(newest) = self.queued.back_mut() {
            newest.state = QueuedState::Sending(id.clone());
        }
        self.steer_replies.push((id, reply));
        true
    }

    /// Settle each message the daemon has answered for: a task's taking it
    /// ends it here, the turn's taking it leaves it to join, and a refusal
    /// leaves it waiting for the next turn. Returns whether any changed.
    pub(super) fn poll_steer_replies(&mut self) -> bool {
        let mut changed = false;
        for (id, mut reply) in std::mem::take(&mut self.steer_replies) {
            let outcome = match reply.try_recv() {
                Ok(outcome) => outcome,
                Err(oneshot::error::TryRecvError::Empty) => {
                    self.steer_replies.push((id, reply));
                    continue;
                }
                Err(oneshot::error::TryRecvError::Closed) => SteerOutcome::Refused,
            };
            changed |= self.settle_steer(&id, outcome);
        }
        changed
    }

    fn settle_steer(&mut self, id: &str, outcome: SteerOutcome) -> bool {
        // WHY none: it joined the turn already, or returned to the composer.
        let Some(index) = self
            .queued
            .iter()
            .position(|message| message.state.id() == Some(id))
        else {
            return false;
        };
        match outcome {
            // WHY waiting once the turn is over: a turn that took it ended
            // without reading it.
            SteerOutcome::Turn if self.agent_busy => {
                self.queued[index].state = QueuedState::Taken(id.to_owned());
            }
            SteerOutcome::Turn | SteerOutcome::Refused => {
                self.queued[index].state = QueuedState::Waiting;
            }
            SteerOutcome::Task(task) => {
                self.queued.remove(index);
                self.notify_info(match task {
                    Some(task) => format!("Sent to running task {task}."),
                    None => "Sent to the running tasks.".to_owned(),
                });
            }
        }
        true
    }

    /// A message sent into the running turn joined it here: shown as a
    /// reopened session shows it, a prompt under its time, and kept with
    /// the turn's retry. `id` names this tab's own; another client's is
    /// announced with its sender.
    pub(super) fn on_message_joined(&mut self, id: &str, messages: Vec<ChatMessage>, by: &str) {
        let own = self
            .queued
            .iter()
            .position(|message| message.state.id() == Some(id))
            .and_then(|index| self.queued.remove(index));
        // WHY the last: attachments go ahead of the request, as a turn's do.
        let Some(request) = messages
            .iter()
            .rev()
            .find(|message| message.is_direct_user_request())
            .map(|message| message.content.clone())
        else {
            return;
        };
        let sent_at = chrono::Utc::now();
        self.push_prompt_separator(sent_at.with_timezone(&Local));
        self.prompt_times
            .push((super::session::prompt_hash(&request), sent_at));
        self.entries.push(ChatEntry {
            kind: ChatEntryKind::UserMessage,
            text: request.clone(),
            action: None,
        });
        self.record_arrival();
        // WHY: a provider retry after this drops only what streams after it.
        self.stream_attempt_entry_start = None;
        self.scroll_to_end();
        if let Some(own) = own {
            self.input_history.push(own.input.trim().to_owned());
        } else {
            self.notify_info(format!("Message from `{by}`"));
        }
        // WHY not an observed turn's: its owner keeps the retry.
        if self.remote_observation {
            return;
        }
        if let Some(mut retry) = self.pending_retry_turn.clone() {
            retry.extend(messages.iter().cloned());
            let allowed = self.pending_retry_allowed;
            self.set_pending_retry_turn(Some(retry), allowed);
        }
        if let Some(active) = &mut self.active_failed_turn
            && !active.prepared.is_empty()
            && active.checkpoint_len == active.turn_start
        {
            active.prepared.extend(messages);
        }
    }

    /// A turn completed: a message it took but never read waits for the
    /// next turn; one whose answer is still on its way settles when it
    /// comes.
    pub(super) fn wait_for_next_turn(&mut self) {
        for message in &mut self.queued {
            if matches!(message.state, QueuedState::Taken(_)) {
                message.state = QueuedState::Waiting;
            }
        }
    }

    /// Up on an empty composer: the most recent waiting message comes back
    /// into it, cursor at its end, to edit and queue again. One sent into
    /// the turn stays.
    pub fn pull_last_queued(&mut self) -> bool {
        if !self.input.is_empty() {
            return false;
        }
        let Some(index) = self
            .queued
            .iter()
            .rposition(|message| message.state == QueuedState::Waiting)
        else {
            return false;
        };
        let Some(message) = self.queued.remove(index) else {
            return false;
        };
        self.clear_input();
        self.input = message.input;
        self.cursor = self.input.len();
        self.input_mentions = message.mentions;
        true
    }

    /// Mark the newest message as sent into the turn, for views to draw.
    #[cfg(test)]
    pub(crate) fn mark_newest_steering(&mut self) {
        if let Some(newest) = self.queued.back_mut() {
            newest.state = QueuedState::Sending("test".into());
        }
    }

    /// The next message to send, oldest first; none while the oldest is
    /// still being sent into a turn, so none overtakes it.
    pub(crate) fn take_next_queued(&mut self) -> Option<QueuedMessage> {
        if self.queued.front()?.state != QueuedState::Waiting {
            return None;
        }
        self.queued.pop_front()
    }

    /// Send a queued message's turn without touching what is being typed.
    /// WHY: sending clears the composer, which here holds a new draft, not
    /// the message being sent.
    pub(crate) fn send_prepared_keeping_draft(&mut self, turn: super::PreparedChatTurn) -> bool {
        let input = std::mem::take(&mut self.input);
        let cursor = self.cursor;
        let mentions = std::mem::take(&mut self.input_mentions);
        let (trigger, selection) = (self.mention_trigger, self.mention_selection);
        let history_index = self.history_index;
        let history_saved = std::mem::take(&mut self.history_saved_input);
        let sent = self.send_prepared(turn);
        self.input = input;
        self.cursor = cursor;
        self.input_mentions = mentions;
        (self.mention_trigger, self.mention_selection) = (trigger, selection);
        self.history_index = history_index;
        self.history_saved_input = history_saved;
        self.sync_mention_picker();
        sent
    }

    /// Put back a message that could not be sent yet, ahead of the rest.
    pub(crate) fn requeue_next(&mut self, message: QueuedMessage) {
        self.queued.push_front(message);
    }

    /// After a turn that failed or was interrupted: every message not in
    /// it returns to the composer, oldest first and ahead of any draft,
    /// joined by blank lines.
    pub(super) fn return_queue_to_composer(&mut self) {
        // WHY forgotten: what the turn took and never read went with it.
        self.steer_replies.clear();
        if self.queued.is_empty() {
            return;
        }
        let draft = std::mem::take(&mut self.input);
        let draft_mentions = std::mem::take(&mut self.input_mentions);
        self.clear_input();
        let mut input = String::new();
        let mut mentions = Vec::new();
        let parts = self
            .queued
            .drain(..)
            .map(|message| (message.input, message.mentions))
            .chain((!draft.is_empty()).then_some((draft, draft_mentions)));
        for (text, text_mentions) in parts {
            if !input.is_empty() {
                input.push_str(RETURN_SEPARATOR);
            }
            let offset = input.len();
            input.push_str(&text);
            mentions.extend(text_mentions.into_iter().map(|mut mention| {
                mention.range = mention.range.start + offset..mention.range.end + offset;
                mention
            }));
        }
        self.input = input;
        self.cursor = self.input.len();
        self.input_mentions = mentions;
    }
}

#[cfg(test)]
mod steer_tests;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::chat::MentionKind;

    fn chat() -> ChatModel {
        crate::model::chat::tests::test_chat()
    }

    fn mention(range: std::ops::Range<usize>, target: &str) -> InputMention {
        InputMention {
            range,
            kind: MentionKind::File,
            target: target.into(),
            generated_separator: false,
        }
    }

    fn type_text(chat: &mut ChatModel, text: &str) {
        for ch in text.chars() {
            chat.insert_at_cursor(ch);
        }
    }

    #[test]
    fn a_queued_message_leaves_the_composer_and_waits_in_order() {
        let mut chat = chat();
        assert!(!chat.queue_input(), "nothing to queue");
        type_text(&mut chat, "   ");
        assert!(!chat.queue_input(), "blank is nothing");
        chat.clear_input();
        type_text(&mut chat, "first");
        assert!(chat.queue_input());
        assert_eq!((chat.input.as_str(), chat.cursor), ("", 0));
        type_text(&mut chat, "second");
        chat.queue_input();
        let queued: Vec<_> = chat
            .queued_messages()
            .iter()
            .map(|m| m.input.as_str())
            .collect();
        assert_eq!(queued, ["first", "second"]);
        assert_eq!(
            chat.take_next_queued().unwrap().input,
            "first",
            "oldest first"
        );
    }

    #[test]
    fn up_takes_back_the_latest_queued_message_only_into_an_empty_composer() {
        let mut chat = chat();
        type_text(&mut chat, "see ");
        chat.input_mentions = vec![mention(0..3, "see.rs")];
        chat.queue_input();
        type_text(&mut chat, "later");
        chat.queue_input();
        type_text(&mut chat, "draft");
        assert!(!chat.pull_last_queued(), "a draft keeps Up for the cursor");
        chat.clear_input();
        assert!(chat.pull_last_queued());
        assert_eq!((chat.input.as_str(), chat.cursor), ("later", 5));
        chat.clear_input();
        assert!(chat.pull_last_queued());
        assert_eq!(chat.input, "see ");
        assert_eq!(
            chat.input_mentions,
            [mention(0..3, "see.rs")],
            "its mentions too"
        );
        chat.clear_input();
        assert!(!chat.pull_last_queued(), "the queue is empty");
    }

    /// A chat mid-turn with "queued" waiting, and the sender of its events.
    fn busy_with_queue() -> (
        ChatModel,
        tokio::sync::mpsc::Sender<koteli_core::chat::ChatEvent>,
    ) {
        let mut chat = chat();
        let (tx, rx) = tokio::sync::mpsc::channel(koteli_core::chat::CHAT_EVENT_CHANNEL_CAPACITY);
        chat.event_rx = rx;
        chat.agent_busy = true;
        type_text(&mut chat, "queued");
        chat.queue_input();
        type_text(&mut chat, "draft");
        (chat, tx)
    }

    #[test]
    fn a_completed_turn_keeps_the_queue_for_the_next_turn() {
        let (mut chat, tx) = busy_with_queue();
        tx.try_send(koteli_core::chat::ChatEvent::Done).unwrap();
        chat.poll_events();
        assert!(!chat.agent_busy);
        assert_eq!(chat.queued_messages().len(), 1);
        assert_eq!(chat.input, "draft");
    }

    #[test]
    fn a_failed_or_interrupted_turn_returns_the_queue_to_the_composer() {
        let (mut chat, tx) = busy_with_queue();
        tx.try_send(koteli_core::chat::ChatEvent::Error(
            koteli_core::chat::ChatFailure::invalid("boom"),
        ))
        .unwrap();
        chat.poll_events();
        assert!(chat.queued_messages().is_empty());
        assert_eq!(chat.input, "queued\n\ndraft", "nothing runs unasked");

        let (mut chat, _tx) = busy_with_queue();
        chat.interrupt();
        assert!(chat.queued_messages().is_empty());
        assert_eq!(chat.input, "queued\n\ndraft");
    }

    #[test]
    fn a_new_session_drops_the_queue() {
        let (mut chat, _tx) = busy_with_queue();
        chat.clear_deleted_current_session("gone");
        assert!(chat.queued_messages().is_empty());
    }

    #[test]
    fn a_returned_queue_lands_ahead_of_the_draft_with_its_mentions_shifted() {
        let mut chat = chat();
        type_text(&mut chat, "one");
        chat.queue_input();
        type_text(&mut chat, "two @a");
        chat.input_mentions = vec![mention(4..6, "a")];
        chat.queue_input();
        type_text(&mut chat, "@b draft");
        chat.input_mentions = vec![mention(0..2, "b")];
        chat.return_queue_to_composer();
        assert_eq!(chat.input, "one\n\ntwo @a\n\n@b draft");
        assert_eq!(chat.cursor, chat.input.len());
        assert!(chat.queued_messages().is_empty());
        let ranges: Vec<_> = chat
            .input_mentions
            .iter()
            .map(|mention| &chat.input[mention.range.clone()])
            .collect();
        assert_eq!(ranges, ["@a", "@b"], "each mention still covers its text");
    }
}
