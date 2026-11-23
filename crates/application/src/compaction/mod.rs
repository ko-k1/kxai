//! Conversation compaction: where to cut, the summary request, and the
//! local fallback. Shared by the daemon, which compacts stored conversations,
//! and the TUI, which falls back to compacting locally against an older daemon.

pub mod llm_extract;
mod session;

pub use session::{
    accepts_summary, estimate_messages_tokens, local_structured_summary, summary_output_limit,
    whole_turn_split,
};
