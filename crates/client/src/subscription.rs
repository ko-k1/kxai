use std::collections::VecDeque;

use koteli_protocol::frame::MAX_FRAME_BYTES;
use koteli_protocol::{
    DaemonEndpoint, EventFrame, EventGap, ProtocolError, RequestEnvelope, RpcMethod,
    SubscribeFilter, SubscriptionFrame, UnsubscribeParams, UnsubscribeResult,
};
use serde_json::Value;
use tokio::io::AsyncReadExt;

/// Bytes reserved before each socket read of a subscription stream.
const READ_CHUNK_BYTES: usize = 8 * 1024;

use crate::client::DaemonClient;
use crate::connection;
use crate::error::{ClientError, ProtocolViolation};

/// Stable cursor state that can be used to reopen a disconnected subscription.
#[derive(Debug, Clone, PartialEq)]
pub struct SubscriptionCheckpoint {
    pub filter: SubscribeFilter,
    /// Cursor of the next event that has not yet been delivered.
    pub next_cursor: u64,
}

impl SubscriptionCheckpoint {
    /// Construct the cursor to use after the caller has rebuilt its snapshot
    /// in response to a terminal gap.
    pub fn after_resync(filter: SubscribeFilter, gap: &EventGap) -> Self {
        Self {
            filter,
            next_cursor: gap.next_cursor,
        }
    }
}

/// A dedicated event subscription stream on its own TCP connection.
pub struct EventStream {
    pub(crate) stream: crate::socket::Transport,
    pub subscription_id: u64,
    pub start_cursor: u64,
    pub(crate) filter: SubscribeFilter,
    pub(crate) last_cursor: Option<u64>,
    pub(crate) pending_frames: VecDeque<SubscriptionFrame>,
    pub(crate) endpoint: DaemonEndpoint,
    /// Bytes read from `stream` that do not yet form a whole frame.
    read_buf: Vec<u8>,
    /// Event frames skipped because this client does not know their event.
    skipped_events: u64,
}

/// A frame read from the stream, before its subscription id is checked.
enum Incoming {
    Frame(SubscriptionFrame),
    /// A well-formed event frame whose event this client cannot decode: one
    /// a newer daemon added.
    UnknownEvent {
        subscription_id: u64,
        cursor: u64,
    },
}

/// The envelope of an event frame, without decoding its event.
#[derive(serde::Deserialize)]
struct EventEnvelope {
    subscription_id: u64,
    #[serde(default)]
    cursor: u64,
    // WHY decoded though unread: a frame must still look like an event
    // record to be skipped as one.
    #[serde(rename = "event")]
    _event: RecordEnvelope,
}

#[derive(serde::Deserialize)]
struct RecordEnvelope {
    #[serde(rename = "id")]
    _id: koteli_shared::id::EventId,
    #[serde(rename = "timestamp")]
    _timestamp: String,
    #[serde(rename = "event")]
    _event: Value,
}

impl EventStream {
    pub(crate) fn new(
        stream: crate::socket::Transport,
        subscription_id: u64,
        start_cursor: u64,
        filter: SubscribeFilter,
        endpoint: DaemonEndpoint,
    ) -> Self {
        Self {
            stream,
            subscription_id,
            start_cursor,
            filter,
            last_cursor: None,
            pending_frames: VecDeque::new(),
            endpoint,
            read_buf: Vec::new(),
            skipped_events: 0,
        }
    }

    /// How many event frames this stream skipped because their event is
    /// one this client does not know.
    pub fn skipped_events(&self) -> u64 {
        self.skipped_events
    }

    pub fn endpoint(&self) -> &DaemonEndpoint {
        &self.endpoint
    }

    /// The cursor this subscription started at. Opened without a cursor, it
    /// is the daemon's next cursor at that moment: where history ended.
    pub fn start_cursor(&self) -> u64 {
        self.start_cursor
    }

    pub fn last_cursor(&self) -> Option<u64> {
        self.last_cursor
    }

    /// Capture the exact next cursor needed after an ordinary disconnect.
    pub fn checkpoint(&self) -> SubscriptionCheckpoint {
        SubscriptionCheckpoint {
            filter: self.filter.clone(),
            next_cursor: self
                .last_cursor
                .map_or(self.start_cursor, |cursor| cursor.saturating_add(1)),
        }
    }

    /// Reopen this filter at the exact next undelivered cursor, using the same
    /// host and port as the original connection.
    pub async fn reconnect(&self) -> Result<Self, ClientError> {
        let checkpoint = self.checkpoint();
        DaemonClient::open_subscription(
            &self.endpoint,
            checkpoint.filter,
            Some(checkpoint.next_cursor),
        )
        .await
    }

    /// Read the next event frame from this subscription.
    ///
    /// Cancel-safe: dropping the future mid-frame keeps the bytes read so far,
    /// so it can race other work in `tokio::select!`.
    pub async fn recv(&mut self) -> Result<Option<EventFrame>, ClientError> {
        let frame = loop {
            let incoming = match self.pending_frames.pop_front() {
                Some(frame) => Some(Incoming::Frame(frame)),
                None => self
                    .next_value()
                    .await?
                    .map(Self::decode_frame)
                    .transpose()?,
            };
            match incoming {
                Some(Incoming::Frame(frame)) => break Some(frame),
                Some(Incoming::UnknownEvent {
                    subscription_id,
                    cursor,
                }) => {
                    self.validate_subscription_id(subscription_id)?;
                    self.skip_unknown_event(cursor);
                    self.last_cursor = Some(cursor);
                }
                None => break None,
            }
        };
        match frame {
            Some(SubscriptionFrame::Event(frame)) => {
                self.validate_subscription_id(frame.subscription_id)?;
                self.last_cursor = Some(frame.cursor);
                Ok(Some(*frame))
            }
            Some(SubscriptionFrame::Gap(frame)) => {
                self.validate_subscription_id(frame.subscription_id)?;
                self.last_cursor = frame.gap.last_delivered_cursor.or(self.last_cursor);
                Err(ClientError::EventGap(Box::new(frame.gap)))
            }
            None => Ok(None),
        }
    }

    /// Close the subscription on the daemon.
    ///
    /// Event frames already queued before the close acknowledgement are
    /// retained and can still be drained with [`Self::recv`].
    pub async fn close(&mut self) -> Result<(), ClientError> {
        let request = RequestEnvelope::new(
            0,
            RpcMethod::Unsubscribe.to_string(),
            serde_json::to_value(&UnsubscribeParams::Id {
                subscription_id: self.subscription_id,
            })?,
        );
        connection::send_frame(&mut self.stream, &request).await?;
        loop {
            let Some(value) = self.next_value().await? else {
                return Err(ClientError::ConnectionClosed);
            };
            if let Ok(frame) = serde_json::from_value::<SubscriptionFrame>(value.clone()) {
                self.validate_frame_subscription_id(&frame)?;
                self.pending_frames.push_back(frame);
                continue;
            }
            if let Ok(envelope) = serde_json::from_value::<EventEnvelope>(value.clone()) {
                self.validate_subscription_id(envelope.subscription_id)?;
                self.skip_unknown_event(envelope.cursor);
                continue;
            }

            let response = connection::decode_response(value, request.id)?;
            let result: UnsubscribeResult =
                connection::response_result(response, RpcMethod::Unsubscribe)?;
            self.validate_subscription_id(result.unsubscribed)?;
            return Ok(());
        }
    }

    /// Read the next length-prefixed JSON frame, buffering partial reads.
    ///
    /// WHY: `frame::recv_frame` reads in several `read_exact` steps, and a
    /// cancelled step discards what it consumed; the next read then parses
    /// body bytes as a length prefix (the TUI's command/event `select!` hit
    /// this as a spurious "frame too large" disconnect). Here the only await
    /// is `read_buf`, which is cancel-safe, and frames decode from `read_buf`.
    /// EOF before any byte is `None`; EOF mid-frame is an I/O error.
    async fn next_value(&mut self) -> Result<Option<Value>, ClientError> {
        loop {
            if let Some(value) = self.take_buffered_frame()? {
                return Ok(Some(value));
            }
            self.read_buf.reserve(READ_CHUNK_BYTES);
            let read = self
                .stream
                .read_buf(&mut self.read_buf)
                .await
                .map_err(|error| ClientError::from(ProtocolError::from(error)))?;
            if read == 0 {
                if self.read_buf.is_empty() {
                    return Ok(None);
                }
                return Err(ProtocolError::from(std::io::Error::new(
                    std::io::ErrorKind::UnexpectedEof,
                    "subscription closed mid-frame",
                ))
                .into());
            }
        }
    }

    /// Split one whole frame off the front of `read_buf`, if one is there.
    fn take_buffered_frame(&mut self) -> Result<Option<Value>, ClientError> {
        let len = match self.read_buf.as_slice() {
            [a, b, c, d, ..] => u32::from_le_bytes([*a, *b, *c, *d]) as usize,
            _ => return Ok(None),
        };
        // INVARIANT: rejected before buffering the body, as `recv_frame` does.
        if len > MAX_FRAME_BYTES {
            return Err(ProtocolError::FrameTooLarge {
                len,
                max: MAX_FRAME_BYTES,
            }
            .into());
        }
        let end = 4 + len;
        if self.read_buf.len() < end {
            return Ok(None);
        }
        let value = serde_json::from_slice(&self.read_buf[4..end])
            .map_err(|error| ClientError::from(ProtocolError::from(error)))?;
        self.read_buf.drain(..end);
        Ok(Some(value))
    }

    /// Decode a frame. WHY an event this client does not know is skipped,
    /// not an error: a daemon adds event variants over time, and one new
    /// variant must not end every older client's subscription. Everything
    /// around the event stays strict.
    fn decode_frame(value: serde_json::Value) -> Result<Incoming, ClientError> {
        if let Ok(frame) = serde_json::from_value::<SubscriptionFrame>(value.clone()) {
            return Ok(Incoming::Frame(frame));
        }
        serde_json::from_value::<EventEnvelope>(value)
            .map(|envelope| Incoming::UnknownEvent {
                subscription_id: envelope.subscription_id,
                cursor: envelope.cursor,
            })
            .map_err(|_| {
                ProtocolViolation::UnexpectedFrame {
                    expected: "subscription event or gap",
                }
                .into()
            })
    }

    fn skip_unknown_event(&mut self, cursor: u64) {
        self.skipped_events += 1;
        tracing::warn!(
            subscription = self.subscription_id,
            cursor,
            "skipped an event this client does not know"
        );
    }

    fn validate_frame_subscription_id(&self, frame: &SubscriptionFrame) -> Result<(), ClientError> {
        match frame {
            SubscriptionFrame::Event(frame) => self.validate_subscription_id(frame.subscription_id),
            SubscriptionFrame::Gap(frame) => self.validate_subscription_id(frame.subscription_id),
        }
    }

    fn validate_subscription_id(&self, received: u64) -> Result<(), ClientError> {
        if received == self.subscription_id {
            Ok(())
        } else {
            Err(ProtocolViolation::SubscriptionIdMismatch {
                expected: self.subscription_id,
                received,
            }
            .into())
        }
    }
}

#[cfg(test)]
mod tests {
    use tokio::net::TcpStream;

    use koteli_protocol::{
        EventGap, EventGapFrame, EventGapReason, ResponseEnvelope, SubscribeParams, SubscribeResult,
    };
    use koteli_shared::event::{Event, EventRecord};
    use koteli_shared::id::EventId;
    use tokio::net::TcpListener;

    use super::*;

    fn record() -> EventRecord {
        EventRecord {
            id: EventId::new(),
            timestamp: "2026-07-25T00:00:00Z".parse().unwrap(),
            agent_id: None,
            event: Event::Tick,
            reasoning: None,
            parent_id: None,
        }
    }

    async fn connected_stream(subscription_id: u64, start_cursor: u64) -> (EventStream, TcpStream) {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let connect = tokio::spawn(async move { TcpStream::connect(address).await.unwrap() });
        let (server, _) = listener.accept().await.unwrap();
        let client = connect.await.unwrap();
        (
            EventStream::new(
                crate::socket::Transport::Plain(client),
                subscription_id,
                start_cursor,
                SubscribeFilter::all(),
                DaemonEndpoint::loopback(address.port()),
            ),
            server,
        )
    }

    #[tokio::test]
    async fn event_stream_surfaces_terminal_gap_after_cursor_event() {
        let (mut stream, mut server) = connected_stream(4, 22).await;
        let send = tokio::spawn(async move {
            connection::send_frame(
                &mut server,
                &SubscriptionFrame::Event(Box::new(EventFrame {
                    subscription_id: 4,
                    cursor: 22,
                    event: record(),
                })),
            )
            .await
            .unwrap();
            connection::send_frame(
                &mut server,
                &SubscriptionFrame::Gap(EventGapFrame {
                    subscription_id: 4,
                    gap: EventGap {
                        reason: EventGapReason::HistoryUnavailable,
                        requested_cursor: 23,
                        last_delivered_cursor: Some(22),
                        oldest_available_cursor: 30,
                        next_cursor: 40,
                        resync_required: true,
                    },
                }),
            )
            .await
            .unwrap();
        });

        let event = stream.recv().await.unwrap().unwrap();
        assert_eq!(event.cursor, 22);
        assert_eq!(stream.last_cursor(), Some(22));
        assert_eq!(stream.checkpoint().next_cursor, 23);
        let error = stream.recv().await.unwrap_err();
        let ClientError::EventGap(gap) = error else {
            panic!("expected explicit event gap");
        };
        assert_eq!(gap.last_delivered_cursor, Some(22));
        assert!(gap.resync_required);
        let resynced = SubscriptionCheckpoint::after_resync(SubscribeFilter::all(), &gap);
        assert_eq!(resynced.next_cursor, 40);
        send.await.unwrap();
    }

    /// An event frame carrying a variant this build does not know.
    fn future_event_frame(subscription_id: u64, cursor: u64) -> Value {
        let mut frame = serde_json::to_value(SubscriptionFrame::Event(Box::new(EventFrame {
            subscription_id,
            cursor,
            event: record(),
        })))
        .unwrap();
        frame["event"]["event"] = serde_json::json!({ "AgentFromTheFuture": { "id": 1 } });
        frame
    }

    #[tokio::test]
    async fn an_event_this_client_does_not_know_is_skipped_not_fatal() {
        let (mut stream, mut server) = connected_stream(4, 22).await;
        let send = tokio::spawn(async move {
            connection::send_frame(&mut server, &future_event_frame(4, 22))
                .await
                .unwrap();
            connection::send_frame(
                &mut server,
                &SubscriptionFrame::Event(Box::new(EventFrame {
                    subscription_id: 4,
                    cursor: 23,
                    event: record(),
                })),
            )
            .await
            .unwrap();
        });

        let event = stream.recv().await.unwrap().unwrap();
        assert_eq!(event.cursor, 23);
        assert_eq!(stream.skipped_events(), 1);
        assert_eq!(stream.checkpoint().next_cursor, 24);
        send.await.unwrap();
    }

    #[tokio::test]
    async fn an_unknown_event_for_another_subscription_is_still_a_violation() {
        let (mut stream, mut server) = connected_stream(4, 22).await;
        let send = tokio::spawn(async move {
            connection::send_frame(&mut server, &future_event_frame(9, 22))
                .await
                .unwrap();
        });

        let error = stream.recv().await.unwrap_err();
        assert!(
            matches!(
                error,
                ClientError::ProtocolViolation(ProtocolViolation::SubscriptionIdMismatch { .. })
            ),
            "{error:?}"
        );
        send.await.unwrap();
    }

    #[tokio::test]
    async fn a_frame_that_is_no_event_record_stays_a_violation() {
        let (mut stream, mut server) = connected_stream(4, 22).await;
        let send = tokio::spawn(async move {
            connection::send_frame(
                &mut server,
                &serde_json::json!({ "subscription_id": 4, "cursor": 22, "event": { "kind": 1 } }),
            )
            .await
            .unwrap();
        });

        assert!(stream.recv().await.is_err());
        assert_eq!(stream.skipped_events(), 0);
        send.await.unwrap();
    }

    #[tokio::test]
    async fn close_preserves_events_that_arrive_before_acknowledgement() {
        let (mut stream, mut server) = connected_stream(5, 31).await;
        let server = tokio::spawn(async move {
            let request: RequestEnvelope =
                serde_json::from_value(connection::recv_frame(&mut server).await.unwrap().unwrap())
                    .unwrap();
            connection::send_frame(
                &mut server,
                &SubscriptionFrame::Event(Box::new(EventFrame {
                    subscription_id: 5,
                    cursor: 31,
                    event: record(),
                })),
            )
            .await
            .unwrap();
            connection::send_frame(
                &mut server,
                &ResponseEnvelope::ok(
                    request.id,
                    serde_json::to_value(UnsubscribeResult { unsubscribed: 5 }).unwrap(),
                ),
            )
            .await
            .unwrap();
        });

        stream.close().await.unwrap();
        let queued = stream.recv().await.unwrap().unwrap();

        assert_eq!(queued.cursor, 31);
        assert_eq!(stream.checkpoint().next_cursor, 32);
        server.await.unwrap();
    }

    fn event_frame_bytes(subscription_id: u64, cursor: u64) -> Vec<u8> {
        let json = serde_json::to_vec(&SubscriptionFrame::Event(Box::new(EventFrame {
            subscription_id,
            cursor,
            event: record(),
        })))
        .unwrap();
        let mut bytes = (json.len() as u32).to_le_bytes().to_vec();
        bytes.extend(json);
        bytes
    }

    #[tokio::test]
    async fn recv_cancelled_mid_frame_resumes_without_losing_bytes() {
        use tokio::io::AsyncWriteExt;
        let (mut stream, mut server) = connected_stream(9, 1).await;
        let first = event_frame_bytes(9, 1);
        let second = event_frame_bytes(9, 2);
        let (sent_half, release) = tokio::sync::oneshot::channel::<()>();
        let (release_tx, release_rx) = tokio::sync::oneshot::channel::<()>();
        let server = tokio::spawn(async move {
            server.write_all(&first[..first.len() / 2]).await.unwrap();
            sent_half.send(()).unwrap();
            release_rx.await.unwrap();
            server.write_all(&first[first.len() / 2..]).await.unwrap();
            server.write_all(&second).await.unwrap();
            server
        });
        release.await.unwrap();

        // A competing select! branch wins while the first frame is half read.
        tokio::select! {
            biased;
            () = tokio::time::sleep(std::time::Duration::from_millis(50)) => {}
            _ = stream.recv() => panic!("the frame is still in flight"),
        }
        release_tx.send(()).unwrap();

        assert_eq!(stream.recv().await.unwrap().unwrap().cursor, 1);
        assert_eq!(stream.recv().await.unwrap().unwrap().cursor, 2);
        drop(server.await.unwrap());
        assert!(stream.recv().await.unwrap().is_none());
    }

    #[tokio::test]
    async fn recv_rejects_oversized_and_truncated_frames() {
        use tokio::io::AsyncWriteExt;
        let (mut stream, mut server) = connected_stream(9, 1).await;
        server
            .write_all(&((MAX_FRAME_BYTES as u32) + 1).to_le_bytes())
            .await
            .unwrap();
        assert!(matches!(
            stream.recv().await.unwrap_err(),
            ClientError::FrameTooLarge { .. }
        ));

        let (mut stream, mut server) = connected_stream(9, 1).await;
        let frame = event_frame_bytes(9, 1);
        server.write_all(&frame[..frame.len() - 3]).await.unwrap();
        drop(server);
        let error = stream.recv().await.unwrap_err();
        assert!(
            !matches!(error, ClientError::FrameTooLarge { .. }),
            "truncated frame must be an I/O failure: {error:?}"
        );
    }

    #[tokio::test]
    async fn mismatched_subscription_id_is_a_protocol_violation() {
        let (mut stream, mut server) = connected_stream(6, 1).await;
        connection::send_frame(
            &mut server,
            &SubscriptionFrame::Event(Box::new(EventFrame {
                subscription_id: 7,
                cursor: 1,
                event: record(),
            })),
        )
        .await
        .unwrap();

        let error = stream.recv().await.unwrap_err();

        assert!(matches!(
            error,
            ClientError::ProtocolViolation(ProtocolViolation::SubscriptionIdMismatch {
                expected: 6,
                received: 7
            })
        ));
    }

    #[tokio::test]
    async fn reconnect_uses_same_endpoint_and_next_undelivered_cursor() {
        let listener = TcpListener::bind("127.0.0.2:0").await.unwrap();
        let endpoint = DaemonEndpoint::new("127.0.0.2", listener.local_addr().unwrap().port());
        let server = tokio::spawn(async move {
            let (mut stream, _) = listener.accept().await.unwrap();
            let request: RequestEnvelope =
                serde_json::from_value(connection::recv_frame(&mut stream).await.unwrap().unwrap())
                    .unwrap();
            let params: SubscribeParams = serde_json::from_value(request.params).unwrap();
            assert_eq!(params.cursor, Some(15));
            connection::send_frame(
                &mut stream,
                &ResponseEnvelope::ok(
                    request.id,
                    serde_json::to_value(SubscribeResult {
                        subscription_id: 12,
                        start_cursor: 15,
                    })
                    .unwrap(),
                ),
            )
            .await
            .unwrap();
        });
        let (mut original, _original_server) = connected_stream(4, 10).await;
        original.endpoint = endpoint.clone();
        original.last_cursor = Some(14);

        let resumed = original.reconnect().await.unwrap();

        assert_eq!(resumed.endpoint(), &endpoint);
        assert_eq!(resumed.start_cursor, 15);
        assert_eq!(resumed.subscription_id, 12);
        server.await.unwrap();
    }
}
