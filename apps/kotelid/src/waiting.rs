//! The connections waiting to authenticate, bounded, one set per listener.
//!
//! WHY: every client starts unauthenticated, and an idle peer may hold its
//! socket until the TCP authentication deadline, or for ever on HTTP, where
//! hyper never closes a connection that sends nothing. Unbounded, a local
//! flood of such peers exhausted the daemon's file descriptors on either
//! listener (measured in the security model's throttling design). At the bound the *oldest* waiting connection
//! is closed, not the new one: a real client authenticates within
//! milliseconds of connecting, so it is never the oldest for long, while an
//! idle flood socket is.

use std::collections::BTreeMap;
use std::future::{Future, poll_fn};
use std::io;
use std::pin::Pin;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::task::{Context, Poll};
use std::time::{Duration, Instant};

use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::oneshot;
use tracing::{error, warn};

/// How many connections may wait to authenticate at once.
pub const DEFAULT_WAITING_CONNECTIONS: usize = 64;

/// The least time between two eviction warnings in the log.
const WARNING_INTERVAL: Duration = Duration::from_secs(60);

/// Which listener a set bounds; the `listener` label of its metrics.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ListenerKind {
    /// The framed TCP API.
    Tcp,
    /// The loopback HTTP API and dashboard.
    Http,
    /// The opt-in remote TLS listener (ADR-0016).
    Remote,
}

impl ListenerKind {
    /// The label value: `tcp`, `http`, or `remote`.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Tcp => "tcp",
            Self::Http => "http",
            Self::Remote => "remote",
        }
    }
}

/// The connections that have not authenticated yet, oldest first.
pub struct WaitingConnections {
    listener: ListenerKind,
    capacity: usize,
    state: Mutex<State>,
    evicted: AtomicU64,
}

#[derive(Default)]
struct State {
    next: u64,
    /// Admission order to the sender that tells the slot it was evicted.
    slots: BTreeMap<u64, oneshot::Sender<()>>,
    last_warning: Option<Instant>,
}

impl WaitingConnections {
    /// A set of at most `capacity` waiting connections (at least one) on
    /// `listener`.
    pub fn new(listener: ListenerKind, capacity: usize) -> Arc<Self> {
        Arc::new(Self {
            listener,
            capacity: capacity.max(1),
            state: Mutex::default(),
            evicted: AtomicU64::new(0),
        })
    }

    /// A slot for a new connection, evicting the oldest waiting one when the
    /// set is full.
    pub fn admit(self: &Arc<Self>) -> WaitingSlot {
        let mut state = self.lock();
        if state.slots.len() >= self.capacity
            && let Some((_, oldest)) = state.slots.pop_first()
        {
            // A slot whose connection already ended has dropped its
            // receiver; it still counts as evicted from the set.
            let _ = oldest.send(());
            let evicted = self.evicted.fetch_add(1, Ordering::Relaxed) + 1;
            let now = Instant::now();
            if state
                .last_warning
                .is_none_or(|last| now.duration_since(last) >= WARNING_INTERVAL)
            {
                state.last_warning = Some(now);
                warn!(
                    listener = self.listener.as_str(),
                    capacity = self.capacity,
                    evicted_total = evicted,
                    "too many connections waiting to authenticate; closing the oldest"
                );
            }
        }
        let id = state.next;
        state.next += 1;
        let (sender, receiver) = oneshot::channel();
        state.slots.insert(id, sender);
        WaitingSlot {
            set: self.clone(),
            id,
            evicted: Some(receiver),
        }
    }

    /// The listener this set bounds.
    pub fn listener(&self) -> ListenerKind {
        self.listener
    }

    /// Connections waiting to authenticate now.
    pub fn waiting(&self) -> usize {
        self.lock().slots.len()
    }

    /// Waiting connections closed to make room, since the daemon started.
    pub fn evicted(&self) -> u64 {
        self.evicted.load(Ordering::Relaxed)
    }

    fn lock(&self) -> MutexGuard<'_, State> {
        // WHY recover: the state is plain values, and a panic elsewhere
        // must not stop every later connection.
        self.state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }
}

/// The daemon's two waiting sets. WHY two: a flood on one listener must
/// never evict the other's clients.
#[derive(Clone)]
pub struct Connections {
    /// The framed TCP API's set.
    pub tcp: Arc<WaitingConnections>,
    /// The HTTP API's and dashboard's set.
    pub http: Arc<WaitingConnections>,
    /// The remote TLS listener's set; empty while no listener runs.
    pub remote: Arc<WaitingConnections>,
}

impl Connections {
    /// One set per listener, each of at most `capacity`.
    pub fn new(capacity: usize) -> Self {
        Self {
            tcp: WaitingConnections::new(ListenerKind::Tcp, capacity),
            http: WaitingConnections::new(ListenerKind::Http, capacity),
            remote: WaitingConnections::new(ListenerKind::Remote, capacity),
        }
    }

    /// Each set's listener label, waiting count, and evictions, for
    /// [`crate::metrics::render_connections`].
    pub fn counts(&self) -> [(&'static str, usize, u64); 3] {
        [&self.tcp, &self.http, &self.remote]
            .map(|set| (set.listener().as_str(), set.waiting(), set.evicted()))
    }
}

/// One connection's place in [`WaitingConnections`]; dropping it leaves.
pub struct WaitingSlot {
    set: Arc<WaitingConnections>,
    id: u64,
    evicted: Option<oneshot::Receiver<()>>,
}

impl WaitingSlot {
    /// Resolves when a newer connection evicted this one; never resolves
    /// after [`Self::release`].
    pub async fn evicted(&mut self) {
        poll_fn(|cx| self.poll_evicted(cx)).await;
    }

    /// Ready once, when a newer connection evicted this one; pending for
    /// ever after that, and after a release.
    pub fn poll_evicted(&mut self, cx: &mut Context<'_>) -> Poll<()> {
        let Some(receiver) = &mut self.evicted else {
            return Poll::Pending;
        };
        match Pin::new(receiver).poll(cx) {
            Poll::Pending => Poll::Pending,
            Poll::Ready(outcome) => {
                self.evicted = None;
                // WHY: a release drops the sender, which reads as an error
                // here; only a sent value means evicted.
                if outcome.is_ok() {
                    Poll::Ready(())
                } else {
                    Poll::Pending
                }
            }
        }
    }

    /// A handle that releases this slot from elsewhere, such as the HTTP
    /// request that authenticated its connection.
    pub fn release_handle(&self) -> SlotRelease {
        SlotRelease {
            set: self.set.clone(),
            id: self.id,
        }
    }

    /// Leave the set: the connection authenticated and can no longer be
    /// evicted.
    pub fn release(&mut self) {
        self.set.lock().slots.remove(&self.id);
        self.evicted = None;
    }
}

/// Releases one [`WaitingSlot`]; cloneable, so a connection's requests can
/// each carry it.
#[derive(Clone)]
pub struct SlotRelease {
    set: Arc<WaitingConnections>,
    id: u64,
}

impl SlotRelease {
    /// Take the slot out of its set, so it is never evicted. Idempotent.
    pub fn release(&self) {
        self.set.lock().slots.remove(&self.id);
    }
}

impl Drop for WaitingSlot {
    fn drop(&mut self) {
        self.release();
    }
}

/// A TCP listener whose every accepted connection holds a slot in a
/// [`WaitingConnections`] set until something releases it: the HTTP
/// listener's bound, as an axum [`axum::serve::Listener`].
pub struct WaitingListener {
    inner: TcpListener,
    waiting: Arc<WaitingConnections>,
}

impl WaitingListener {
    /// Bound `inner`'s connections by `waiting`.
    pub fn new(inner: TcpListener, waiting: Arc<WaitingConnections>) -> Self {
        Self { inner, waiting }
    }
}

impl axum::serve::Listener for WaitingListener {
    type Io = WaitingStream;
    type Addr = std::net::SocketAddr;

    async fn accept(&mut self) -> (Self::Io, Self::Addr) {
        loop {
            match crate::server::accept_client(&self.inner).await {
                Ok((stream, peer)) => {
                    let slot = self.waiting.admit();
                    return (WaitingStream::new(stream, slot), peer);
                }
                Err(accept_error) => {
                    // WHY the TCP listener's policy: exhausted descriptors
                    // clear as connections close, so retry after a pause
                    // rather than spin or stop serving.
                    if let Some(delay) = crate::server::accept_retry_delay(&accept_error) {
                        error!(
                            listener = self.waiting.listener().as_str(),
                            error = %accept_error,
                            "accept failed; retrying"
                        );
                        tokio::time::sleep(delay).await;
                    }
                }
            }
        }
    }

    fn local_addr(&self) -> io::Result<Self::Addr> {
        self.inner.local_addr()
    }
}

/// An accepted connection holding its [`WaitingSlot`]. Once evicted it reads
/// as closed and refuses writes, so the server drops it and its descriptor.
pub struct WaitingStream {
    inner: TcpStream,
    slot: WaitingSlot,
    evicted: bool,
}

impl WaitingStream {
    fn new(inner: TcpStream, slot: WaitingSlot) -> Self {
        Self {
            inner,
            slot,
            evicted: false,
        }
    }

    /// Releases this connection's slot once a request authenticates.
    pub fn release_handle(&self) -> SlotRelease {
        self.slot.release_handle()
    }

    fn check_evicted(&mut self, cx: &mut Context<'_>) -> bool {
        if !self.evicted && self.slot.poll_evicted(cx).is_ready() {
            self.evicted = true;
        }
        self.evicted
    }
}

impl AsyncRead for WaitingStream {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        if self.check_evicted(cx) {
            // WHY end of stream: an idle HTTP/1 connection that reads EOF is
            // closed cleanly, as the TCP listener closes an evicted peer.
            return Poll::Ready(Ok(()));
        }
        Pin::new(&mut self.inner).poll_read(cx, buf)
    }
}

impl AsyncWrite for WaitingStream {
    fn poll_write(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<io::Result<usize>> {
        if self.check_evicted(cx) {
            return Poll::Ready(Err(io::ErrorKind::BrokenPipe.into()));
        }
        Pin::new(&mut self.inner).poll_write(cx, buf)
    }

    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.inner).poll_flush(cx)
    }

    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.inner).poll_shutdown(cx)
    }
}

#[cfg(test)]
mod tests {
    use std::future::poll_fn;
    use std::task::Poll;

    use super::*;

    /// Whether `slot` was evicted, without waiting.
    async fn was_evicted(slot: &mut WaitingSlot) -> bool {
        let evicted = slot.evicted();
        tokio::pin!(evicted);
        poll_fn(|cx| Poll::Ready(evicted.as_mut().poll(cx).is_ready())).await
    }

    #[tokio::test]
    async fn past_the_capacity_the_oldest_waiting_slot_is_evicted() {
        let set = WaitingConnections::new(ListenerKind::Tcp, 2);
        let mut first = set.admit();
        let mut second = set.admit();

        let mut third = set.admit();

        assert!(was_evicted(&mut first).await, "the oldest goes");
        assert!(!was_evicted(&mut second).await);
        assert!(!was_evicted(&mut third).await, "the newest stays");
        assert_eq!((set.waiting(), set.evicted()), (2, 1));
    }

    #[tokio::test]
    async fn a_released_slot_leaves_and_is_never_evicted() {
        let set = WaitingConnections::new(ListenerKind::Tcp, 1);
        let mut authenticated = set.admit();
        authenticated.release();

        let mut next = set.admit();
        let _newer = set.admit();

        assert!(
            !was_evicted(&mut authenticated).await,
            "released before the flood"
        );
        assert!(was_evicted(&mut next).await);
        assert_eq!((set.waiting(), set.evicted()), (1, 1));
    }

    #[test]
    fn a_dropped_slot_leaves_the_set() {
        let set = WaitingConnections::new(ListenerKind::Tcp, 4);
        let slot = set.admit();
        assert_eq!(set.waiting(), 1);

        drop(slot);

        assert_eq!((set.waiting(), set.evicted()), (0, 0));
    }
}
