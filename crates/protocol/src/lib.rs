//! Transport-neutral daemon protocol contracts.
//!
//! DTO definitions remain compatibility-backed by `koteli-shared` during the
//! base-type migration, but this crate is the canonical transport-facing API.
//! Framing and method ownership are native here.

pub mod agent;
pub mod agent_loop;
pub mod auth;
pub mod chat;
pub mod conversation;
pub mod envelope;
pub mod error;
pub mod extension;
pub mod frame;
pub mod grant;
pub mod graph;
pub mod mcp;
pub mod memory;
pub mod method;
pub mod model_catalog;
pub mod peer;
pub mod profile;
pub mod provider;
pub mod session_wire;
pub mod skills;
pub mod status;
pub mod subscription;
pub mod task;
pub mod task_stats;
pub mod tool_summary;
pub mod wording;
pub mod workspace;
pub mod world;

pub use agent::*;
pub use agent_loop::*;
pub use auth::*;
pub use chat::*;
pub use conversation::*;
pub use envelope::*;
pub use error::ProtocolError;
pub use extension::*;
pub use grant::*;
pub use graph::*;
pub use mcp::*;
pub use memory::*;
pub use method::{RpcMethod, TASKS_COME_FROM_AGENTS, UnknownRpcMethod, removed_method_guidance};
pub use model_catalog::*;
pub use peer::*;
pub use profile::*;
pub use provider::*;
pub use skills::*;
pub use status::*;
pub use subscription::*;
pub use task::*;
pub use task_stats::*;
pub use wording::{
    NO_TAUGHT_MEMORY, NOT_CONNECTED, PromptDecision, daemon_advice, daemon_not_reachable,
    prompt_settled_text,
};
pub use workspace::*;
pub use world::*;
