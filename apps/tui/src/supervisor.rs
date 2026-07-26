use tokio::task::JoinHandle;

/// A single background task that is cancelled when its owner drops it.
pub struct OwnedTask(JoinHandle<()>);

impl OwnedTask {
    pub fn new(handle: JoinHandle<()>) -> Self {
        Self(handle)
    }

    #[cfg(test)]
    pub fn abort_handle(&self) -> tokio::task::AbortHandle {
        self.0.abort_handle()
    }
}

impl Drop for OwnedTask {
    fn drop(&mut self) {
        self.0.abort();
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, Ordering};

    use super::*;

    struct DropSignal(Arc<AtomicBool>);

    impl Drop for DropSignal {
        fn drop(&mut self) {
            self.0.store(true, Ordering::Release);
        }
    }

    #[tokio::test]
    async fn dropping_owned_task_cancels_it() {
        let dropped = Arc::new(AtomicBool::new(false));
        let signal = Arc::clone(&dropped);
        let task = OwnedTask::new(tokio::spawn(async move {
            let _signal = DropSignal(signal);
            std::future::pending::<()>().await;
        }));
        tokio::task::yield_now().await;

        drop(task);
        tokio::task::yield_now().await;

        assert!(dropped.load(Ordering::Acquire));
    }
}
