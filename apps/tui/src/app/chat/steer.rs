//! Sending a message typed while a turn runs into that turn (`session.steer`).

use super::*;

impl App {
    /// Send the shown tab's newest waiting message into its running turn,
    /// prepared as Enter prepares a turn, so the model reads it at its next
    /// call. It goes on waiting for the next turn where the turn cannot take
    /// it.
    pub fn steer_newest_queued(&mut self) {
        let Some(message) = self
            .chat_model()
            .and_then(|chat| chat.queued_messages().back().cloned())
        else {
            return;
        };
        let mut turn = self.prepare_chat_turn(message.input.trim().to_string(), &message.mentions);
        if let Some(chat) = self.chat_model_mut() {
            chat.fit_prepared_turn(&mut turn);
            chat.steer_newest_queued(turn.messages);
        }
    }
}
