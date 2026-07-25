//! Monotonic clock port used by code-worker telemetry.

use std::time::Instant;

/// Monotonic time source injected into code-worker behavior.
pub trait WorkerClock: Send + Sync {
    fn now(&self) -> Instant;
}

/// Production monotonic time source.
#[derive(Debug, Default)]
pub struct SystemWorkerClock;

impl WorkerClock for SystemWorkerClock {
    fn now(&self) -> Instant {
        Instant::now()
    }
}
