//! Messages typed while a turn runs. Enter queues the composer's message
//! instead of refusing it; when the turn completes, the oldest is sent as
//! the next turn, one per turn. Up on an empty composer takes the most
//! recently queued one back to edit. A failed or interrupted turn returns
//! every queued message to the composer, so nothing is lost and nothing
//! runs unasked.

use super::{ChatModel, InputMention};

/// One queued message: the composer's text as typed, with its mentions.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct QueuedMessage {
    pub input: String,
    pub mentions: Vec<InputMention>,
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
        self.queued.push_back(QueuedMessage { input, mentions });
        true
    }

    /// Up on an empty composer: the most recently queued message comes back
    /// into it, cursor at its end, to edit and queue again.
    pub fn pull_last_queued(&mut self) -> bool {
        if !self.input.is_empty() {
            return false;
        }
        let Some(message) = self.queued.pop_back() else {
            return false;
        };
        self.clear_input();
        self.input = message.input;
        self.cursor = self.input.len();
        self.input_mentions = message.mentions;
        true
    }

    /// The next message to send, oldest first.
    pub(crate) fn take_next_queued(&mut self) -> Option<QueuedMessage> {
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

    /// After a turn that failed or was interrupted: every queued message
    /// returns to the composer, oldest first and ahead of any draft, joined
    /// by blank lines.
    pub(super) fn return_queue_to_composer(&mut self) {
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
