//! A registry of live input channels for interactive `bash` calls.
//!
//! WHY: the daemon owns a running tool call and parks an input sender for it.
//! A client answers by sending a line over [`crate::protocol::RpcMethod::ChatAgentInput`],
//! which lands in the call's bounded queue. The PTY runner drains that queue
//! and types the line into the command's terminal. The typed line never enters
//! the conversation history, session replay, or logs: only the command's own
//! terminal echo and output are its result.
//!
//! Entries are keyed by `(conversation_id, call_id)` so a line reaches only the
//! command that is waiting. `send` is non-blocking: a full queue or a gone call
//! reports `delivered: false`, and the command keeps running.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

/// Maximum lines buffered for one waiting call. A sender that falls this far
/// behind is not blocking the turn forever.
const INPUT_QUEUE_CAPACITY: usize = 64;

/// One registered interactive call's input queue.
#[derive(Debug)]
struct PendingInput {
    /// The sending end handed to clients; the receiving end is held by the
    /// PTY runner for this call.
    sender: std::sync::mpsc::SyncSender<String>,
}

/// Holds the input senders for every live interactive tool call, keyed by
/// `(conversation_id, call_id)`.
#[derive(Debug, Default)]
pub struct InteractiveInputs {
    entries: Mutex<HashMap<(String, String), PendingInput>>,
}

impl InteractiveInputs {
    /// Create an empty registry.
    pub fn new() -> Self {
        Self::default()
    }

    /// Register a new interactive call and return its receiving end. Returns
    /// `None` when a call with the same key is already registered (a call id
    /// is unique within a turn, so this should not happen).
    pub fn register(
        &self,
        conversation_id: &str,
        call_id: &str,
    ) -> Option<std::sync::mpsc::Receiver<String>> {
        let (sender, receiver) = std::sync::mpsc::sync_channel(INPUT_QUEUE_CAPACITY);

        let key = (conversation_id.to_owned(), call_id.to_owned());
        let inserted = self
            .entries
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(key, PendingInput { sender });
        inserted.is_none().then_some(receiver)
    }

    /// Send one line of input to a registered call. Returns `false` when the
    /// call is no longer registered or its queue is full; the caller should
    /// treat `false` as "not delivered". The line is sent as-is, including its
    /// terminating newline expectation: the PTY runner appends `\n`.
    pub fn send(&self, conversation_id: &str, call_id: &str, input: &str) -> bool {
        let entries = self.entries.lock().unwrap_or_else(|e| e.into_inner());
        let Some(entry) = entries.get(&(conversation_id.to_owned(), call_id.to_owned())) else {
            return false;
        };
        entry.sender.try_send(input.to_owned()).is_ok()
    }

    /// Remove a registered call, e.g. once it has finished. Dropping the
    /// sender unblocks the PTY runner's input thread.
    pub fn remove(&self, conversation_id: &str, call_id: &str) {
        let mut entries = self.entries.lock().unwrap_or_else(|e| e.into_inner());
        entries.remove(&(conversation_id.to_owned(), call_id.to_owned()));
    }

    /// Remove every entry for a conversation, used when a turn ends.
    pub fn remove_conversation(&self, conversation_id: &str) {
        let mut entries = self.entries.lock().unwrap_or_else(|e| e.into_inner());
        entries.retain(|(conv, _), _| conv != conversation_id);
    }

    /// How many calls are currently waiting for input (for diagnostics).
    pub fn len(&self) -> usize {
        self.entries.lock().unwrap_or_else(|e| e.into_inner()).len()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

/// The interactive capability declared for one turn: the shared input registry
/// plus the conversation id under which a running call registers itself.
#[derive(Debug, Clone)]
pub struct InteractiveTurn {
    pub inputs: Arc<InteractiveInputs>,
    pub conversation_id: String,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn send_reaches_only_its_registered_call() {
        let inputs = InteractiveInputs::new();
        let rx1 = inputs.register("conv-1", "call-1").unwrap();
        let rx2 = inputs.register("conv-1", "call-2").unwrap();

        assert!(inputs.send("conv-1", "call-1", "yes\n"));
        assert!(!inputs.send("conv-1", "call-3", "no\n"));
        assert!(!inputs.send("conv-2", "call-1", "no\n"));

        assert_eq!(
            rx1.recv_timeout(std::time::Duration::from_millis(50)).ok(),
            Some("yes\n".to_string())
        );
        assert!(
            rx2.recv_timeout(std::time::Duration::from_millis(50))
                .is_err()
        );
    }

    #[test]
    fn full_queue_rejects_new_input() {
        let inputs = InteractiveInputs::new();
        let _rx = inputs.register("conv-1", "call-1").unwrap();
        // Fill the queue without draining.
        for _ in 0..INPUT_QUEUE_CAPACITY {
            assert!(inputs.send("conv-1", "call-1", "x\n"));
        }
        assert!(!inputs.send("conv-1", "call-1", "overflow\n"));
    }

    #[test]
    fn remove_unblocks_and_conversation_clear() {
        let inputs = InteractiveInputs::new();
        let _rx1 = inputs.register("conv-1", "call-1").unwrap();
        let _rx2 = inputs.register("conv-1", "call-2").unwrap();
        let _rx3 = inputs.register("conv-2", "call-1").unwrap();
        assert_eq!(inputs.len(), 3);

        inputs.remove("conv-1", "call-1");
        assert_eq!(inputs.len(), 2);
        assert!(!inputs.send("conv-1", "call-1", "x\n"));

        inputs.remove_conversation("conv-1");
        assert_eq!(inputs.len(), 1);
        assert!(!inputs.send("conv-1", "call-2", "x\n"));
        assert!(inputs.send("conv-2", "call-1", "x\n"));
    }
}
