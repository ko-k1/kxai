//! `remember` for a daemon turn: one item appended to the user's or the
//! project's memory file (I-093 S2, ADR-0019).

use std::sync::Arc;

use async_trait::async_trait;
use koteli_core::tool::{Tool, ToolDef, ToolResult};
use koteli_core::turn_ledger::TurnLedger;
use serde_json::Value;

use crate::chat_tools::remember::{self, RememberArgs};
use crate::taught_memory::{Remembered, TaughtMemory};

/// The `remember` tool of one turn, recording the turn's session with each
/// item.
pub(super) struct Remember {
    memory: TaughtMemory,
    session: String,
    /// The ledger of a turn that writes in place, to note there what the
    /// turn's `/undo` leaves in the memory file.
    ledger: Option<Arc<TurnLedger>>,
}

/// What `/undo` says of a turn that remembered something.
///
/// WHY said and not taken back: the user approved the line for later
/// sessions, and may have edited the file since (T-509).
const REMEMBERED: &str = "what it remembered, which /memory lists and can remove";

impl Remember {
    pub(super) fn new(
        memory: TaughtMemory,
        session: String,
        ledger: Option<Arc<TurnLedger>>,
    ) -> Self {
        Self {
            memory,
            session,
            ledger,
        }
    }
}

#[async_trait]
impl Tool for Remember {
    fn def(&self) -> ToolDef {
        remember::definition()
    }

    async fn call(&self, args: Value) -> ToolResult {
        let args = match RememberArgs::parse(&args) {
            Ok(args) => args,
            Err(reason) => return ToolResult::Error(reason),
        };
        let (memory, session) = (self.memory.clone(), self.session.clone());
        let date = chrono::Utc::now().format("%Y-%m-%d").to_string();
        let item = args.text.trim().to_owned();
        let scope = args.scope;
        // WHY blocking: the store reads and replaces a file under a lock that
        // serializes every writer in the daemon.
        let outcome = tokio::task::spawn_blocking(move || {
            memory.remember(args.scope, &args.text, &session, &date)
        })
        .await;
        match outcome {
            Ok(Ok(Remembered::Kept)) => {
                if let Some(ledger) = &self.ledger {
                    ledger.note_untaken(REMEMBERED);
                    ledger.flush().await;
                }
                ToolResult::Text(format!("Kept, {}: {item}", scope.reach()))
            }
            Ok(Ok(Remembered::AlreadyKept)) => {
                ToolResult::Text(format!("Already kept, {}: {item}", scope.reach()))
            }
            Ok(Err(reason)) => ToolResult::Error(reason),
            Err(error) => ToolResult::Error(format!("the memory was not written: {error}")),
        }
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    /// T-509: `/undo` of a turn that remembered something left the line in
    /// `MEMORY.md` and did not say so.
    #[tokio::test]
    async fn a_line_kept_is_noted_as_not_taken_back_and_one_not_kept_is_not() {
        let home = tempfile::tempdir().unwrap();
        let project = home.path().join("project");
        std::fs::create_dir_all(&project).unwrap();
        let memory = TaughtMemory::new(&home.path().join(".koteli"), &project);
        let line = json!({"scope": "user", "text": "use tabs"});
        for (args, noted) in [
            (json!({"scope": "team", "text": "x"}), false),
            (line.clone(), true),
            // Kept already: this turn changed nothing.
            (line, false),
        ] {
            let ledger = Arc::new(TurnLedger::new());
            let tool = Remember::new(memory.clone(), "s-1".into(), Some(ledger.clone()));

            tool.call(args.clone()).await;

            let untaken = ledger.undo().untaken;
            assert_eq!(untaken.len(), usize::from(noted), "{args}: {untaken:?}");
            assert!(
                untaken.iter().all(|note| note.contains("/memory")),
                "{untaken:?}"
            );
        }
    }
}
