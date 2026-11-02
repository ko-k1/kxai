//! Durable execution: the agent lifecycle, execution snapshots, and the store
//! port that keeps them across restarts (ADR-0014).
//!
//! Pure model only. The runtime does not drive it yet; storage adapters live
//! in `koteli-infrastructure`.

mod lifecycle;
mod snapshot;
mod store;

pub use lifecycle::{Lifecycle, LifecycleError, LifecycleState, TransitionCause, check_transition};
pub use snapshot::{
    ExecutionSnapshot, OperationStatus, PendingOperation, SNAPSHOT_VERSION, SnapshotDecodeError,
    StateRef,
};
pub use store::{ExecutionStore, ExecutionStoreError, StoredSnapshots};
