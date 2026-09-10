//! Daemon-wide shutdown signal shared by every transport task.

use tokio::sync::watch;

/// Resolve once shutdown has been requested, or immediately if it already
/// was. A dropped sender counts as a request so no task can outlive the
/// supervisor. Cancel-safe: the signal is a level, not an event.
pub(crate) async fn requested(shutdown: &mut watch::Receiver<bool>) {
    let _ = shutdown.wait_for(|requested| *requested).await;
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;

    #[tokio::test]
    async fn resolves_for_prior_request_later_request_and_dropped_sender() {
        let (tx, mut rx) = watch::channel(true);
        requested(&mut rx).await;
        drop(tx);

        let (tx, mut rx) = watch::channel(false);
        let waiter = tokio::spawn(async move { requested(&mut rx).await });
        tx.send(true).unwrap();
        tokio::time::timeout(Duration::from_secs(1), waiter)
            .await
            .unwrap()
            .unwrap();

        let (tx, mut rx) = watch::channel(false);
        drop(tx);
        tokio::time::timeout(Duration::from_secs(1), requested(&mut rx))
            .await
            .unwrap();
    }

    #[tokio::test]
    async fn stays_pending_while_shutdown_is_not_requested() {
        let (tx, mut rx) = watch::channel(false);
        tx.send(false).unwrap();

        let pending = tokio::time::timeout(Duration::from_millis(50), requested(&mut rx)).await;

        assert!(pending.is_err());
    }
}
