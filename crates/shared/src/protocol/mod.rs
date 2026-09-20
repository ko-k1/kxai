//! Compatibility location for daemon protocol contracts.
//!
//! New transport-facing code should import these contracts through
//! `koteli-protocol`. The definitions remain in `koteli-shared` during the
//! base-type dependency migration so protocol DTOs can reuse shared IDs,
//! events, errors, and context telemetry without a crate cycle.

pub mod agent;
pub mod chat;
pub mod envelope;
pub mod profile;
pub mod provider;
pub mod status;
pub mod subscription;
pub mod task;

pub use agent::*;
pub use chat::*;
pub use envelope::*;
pub use profile::*;
pub use provider::*;
pub use status::*;
pub use subscription::*;
pub use task::*;
