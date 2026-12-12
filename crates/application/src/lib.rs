//! Application composition for providers, agents, tools, and use cases.

pub mod agent;
mod atomic_file;
pub mod chat_tools;
pub mod chat_undo;
mod code_graph;
pub mod compaction;
pub mod daemon;
pub mod extensions;
pub mod grants;
pub mod idempotency;
pub mod ledger;
pub mod locks;
pub mod memory;
pub mod peers;
pub mod project_context;
mod project_instructions;
pub mod protocol_conversion;
pub mod provider_login;
pub mod recent_events;
pub mod router;
mod skills;
mod taught_memory;
#[cfg(test)]
mod test_support;
pub mod workspace;
pub mod world;
pub mod world_facts;

pub use agent::ApplicationBehaviorFactory;
