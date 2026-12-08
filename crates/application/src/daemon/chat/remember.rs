//! `remember` for a daemon turn: one item appended to the user's or the
//! project's memory file (I-093 S2, ADR-0019).

use async_trait::async_trait;
use koteli_core::tool::{Tool, ToolDef, ToolResult};
use serde_json::Value;

use crate::chat_tools::remember::{self, RememberArgs};
use crate::taught_memory::{Remembered, TaughtMemory};

/// The `remember` tool of one turn, recording the turn's session with each
/// item.
pub(super) struct Remember {
    memory: TaughtMemory,
    session: String,
}

impl Remember {
    pub(super) fn new(memory: TaughtMemory, session: String) -> Self {
        Self { memory, session }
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
