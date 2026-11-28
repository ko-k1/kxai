//! Durable execution: the agent lifecycle, execution snapshots, and the store
//! port that keeps them across restarts (ADR-0014).
//!
//! Pure model and ports; storage adapters live in `koteli-infrastructure`.

mod checkpoint;
mod lifecycle;
mod snapshot;
mod store;
mod task_record;
mod usage_log;

pub use checkpoint::{
    CHECKPOINT_VERSION, CheckpointDecodeError, CheckpointFile, CheckpointStore,
    CheckpointStoreError, ControlRequest, WorkerCheckpoint,
};
pub use lifecycle::{Lifecycle, LifecycleError, LifecycleState, TransitionCause, check_transition};
pub use snapshot::{
    ExecutionSnapshot, OperationStatus, PendingOperation, SNAPSHOT_VERSION, SnapshotDecodeError,
    StateRef,
};
pub use store::{ExecutionStore, ExecutionStoreError, StoredSnapshots};
pub use task_record::{
    StoredComplexity, StoredPlan, StoredRoute, StoredTaskRecords, TASK_RECORD_VERSION, TaskRecord,
    TaskRecordDecodeError, TaskRecordStore, TaskRecordStoreError,
};
pub use usage_log::{
    LoggedUsage, USAGE_RECORD_VERSION, UsageAttempt, UsageLog, UsageLogError, UsageRecord,
};
