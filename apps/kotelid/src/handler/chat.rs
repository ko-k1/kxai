//! TCP adaptation for application-owned chat use cases.

use std::future::Future;

use koteli_application::daemon::{ChatService, ChatSessionError};
use koteli_protocol::{
    ChatAgentConfirmParams, ChatAgentInputParams, ChatAgentStartParams, ChatAgentUndoParams,
    ChatCompletionParams, ChatFailure, ChatSessionAttachParams, ChatSessionCancelParams,
    ChatSessionDeltaFrame, ChatSessionIdParams, ChatSessionResolveParams, ProtocolErrorCode,
    RequestEnvelope, ResponseEnvelope,
};
use serde::Serialize;
use tokio::sync::mpsc;
use tracing::warn;

use super::SharedWriter;
use super::response::{
    Reply, parse_params, parse_params_or_reply, send_message, serialized_response,
};

const STREAM_BUFFER_CAPACITY: usize = 64;

pub(super) async fn complete(request: &RequestEnvelope, service: &ChatService) -> Reply {
    let params = parse_chat_params(request)?;
    Ok(provider_reply(request.id, service.complete(params).await))
}

pub(super) async fn complete_stream(
    request: &RequestEnvelope,
    service: &ChatService,
    writer: &SharedWriter,
) -> Reply {
    let params = parse_chat_params(request)?;
    let (output, deltas) = mpsc::channel(STREAM_BUFFER_CAPACITY);
    let completion = service.complete_stream(request.id, params, output);
    let result = forward_deltas(completion, deltas, writer, request.id, None, Ok).await;
    Ok(provider_reply(request.id, result))
}

/// `session.side_question` (I-094): the answer's deltas on this request,
/// then the whole answer; nothing of it is stored.
pub(super) async fn side_question(
    request: &RequestEnvelope,
    service: &ChatService,
    writer: &SharedWriter,
) -> Reply {
    let params: koteli_protocol::SessionSideQuestionParams = parse_params_or_reply(request)?;
    let (output, deltas) = mpsc::channel(STREAM_BUFFER_CAPACITY);
    let answered = service.side_question(request.id, params, output);
    let result = forward_deltas(answered, deltas, writer, request.id, None, Ok).await;
    Ok(session_reply(request.id, result))
}

pub(super) async fn start_session(request: &RequestEnvelope, service: &ChatService) -> Reply {
    let params = parse_chat_params(request)?;
    Ok(session_reply(
        request.id,
        service.start_session(params).await,
    ))
}

pub(super) async fn start_agent_turn(
    request: &RequestEnvelope,
    service: &ChatService,
    client: &str,
) -> Reply {
    let params: ChatAgentStartParams = parse_params_or_reply(request)?;
    Ok(session_reply(
        request.id,
        service.start_agent_turn_from(params, client).await,
    ))
}

pub(super) async fn confirm_agent_tool(
    request: &RequestEnvelope,
    service: &ChatService,
    client: &str,
) -> Reply {
    let params: ChatAgentConfirmParams = parse_params_or_reply(request)?;
    Ok(serialized_response(
        request.id,
        service.confirm_agent_tool_from(params, client).await,
    ))
}

/// Deliver one line of input to a running interactive `bash` call.
pub(super) async fn input_agent_tool(request: &RequestEnvelope, service: &ChatService) -> Reply {
    let params: ChatAgentInputParams = parse_params_or_reply(request)?;
    Ok(serialized_response(
        request.id,
        service.input_agent_tool(params).await,
    ))
}

pub(super) async fn undo_agent_turn(request: &RequestEnvelope, service: &ChatService) -> Reply {
    let params: ChatAgentUndoParams = parse_params_or_reply(request)?;
    Ok(match service.undo_agent_turn(params).await {
        Ok(result) => serialized_response(request.id, result),
        // Every refusal is a state the client can wait out or resolve: a
        // running turn, a later turn to undo first, or a file edited since.
        Err(error) => {
            ResponseEnvelope::coded_err(request.id, ProtocolErrorCode::Conflict, error.to_string())
        }
    })
}

pub(super) async fn get_session(request: &RequestEnvelope, service: &ChatService) -> Reply {
    let params: ChatSessionIdParams = parse_params_or_reply(request)?;
    Ok(session_reply(
        request.id,
        service.get_session(&params.session_id).await,
    ))
}

pub(super) async fn cancel_session(request: &RequestEnvelope, service: &ChatService) -> Reply {
    let params: ChatSessionCancelParams = parse_params_or_reply(request)?;
    Ok(session_reply(
        request.id,
        service.cancel_session(&params.conversation_id).await,
    ))
}

pub(super) async fn resolve_session(request: &RequestEnvelope, service: &ChatService) -> Reply {
    let params: ChatSessionResolveParams = parse_params_or_reply(request)?;
    Ok(session_reply(
        request.id,
        service.resolve_session(&params.conversation_id).await,
    ))
}

/// Stream a run's deltas to `writer`; `run_id_frames` names the run
/// `run_id` in each frame, as `session.attach` does.
pub(super) async fn attach_session(
    request: &RequestEnvelope,
    service: &ChatService,
    writer: &SharedWriter,
    run_id_frames: bool,
) -> Reply {
    let params: ChatSessionAttachParams = parse_params_or_reply(request)?;
    let (output, deltas) = mpsc::channel(STREAM_BUFFER_CAPACITY);
    let completion = service.attach_session_accepting(
        &params.session_id,
        params.cursor.unwrap_or(0),
        output,
        &params.events,
    );
    let request_id = request.id;
    let heartbeat = heartbeat_for(&params.events);
    let result = forward_deltas(completion, deltas, writer, request_id, heartbeat, |delta| {
        let frame = serde_json::to_value(ChatSessionDeltaFrame { request_id, delta })?;
        Ok(if run_id_frames {
            koteli_protocol::session_wire::delta_frame_from_legacy(frame)
        } else {
            frame
        })
    })
    .await;
    Ok(session_reply(request.id, result))
}

/// Run `completion` while sending each delta it produces to `writer` as
/// `frame(delta)`, and with `heartbeat`, a heartbeat frame each period, and
/// return its result. Sending stops at the first frame that cannot be
/// encoded or written.
///
/// WHY the receiver is dropped when sending stops: the producer awaits room
/// in the channel and stops only when a send fails. Kept open, the channel
/// filled while nothing read it and the producer — a session attach still
/// counted as an attached client — waited for the turn's whole life, so a
/// prompt parked later ran on the attached deadline with no one there.
async fn forward_deltas<R, D, F: Serialize>(
    completion: impl Future<Output = R>,
    mut deltas: mpsc::Receiver<D>,
    writer: &SharedWriter,
    request_id: u64,
    heartbeat: Option<std::time::Duration>,
    frame: impl Fn(D) -> Result<F, serde_json::Error>,
) -> R {
    let forward = async move {
        let mut beats = heartbeat.map(|period| {
            let mut beats = tokio::time::interval_at(tokio::time::Instant::now() + period, period);
            beats.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
            beats
        });
        loop {
            let sent = tokio::select! {
                delta = deltas.recv() => match delta {
                    Some(delta) => match frame(delta) {
                        Ok(frame) => send_message(writer, &frame)
                            .await
                            .map_err(|error| error.to_string()),
                        Err(error) => Err(format!("could not encode a delta: {error}")),
                    },
                    None => break,
                },
                () = next_beat(&mut beats) => {
                    let beat = koteli_protocol::ChatSessionHeartbeatFrame {
                        request_id,
                        heartbeat: heartbeat.map_or(0, |period| period.as_secs()),
                    };
                    send_message(writer, &beat).await.map_err(|error| error.to_string())
                }
            };
            if let Err(error) = sent {
                warn!(request_id, %error, "failed to forward a streamed delta");
                break;
            }
        }
    };
    let (result, ()) = tokio::join!(completion, forward);
    result
}

/// How often an attach that named `events` gets a heartbeat; never, unless
/// it asked for [`koteli_protocol::EVENT_HEARTBEAT`].
///
/// WHY only when asked: an older client would read a heartbeat as the
/// attach's final response (I-092, D37).
fn heartbeat_for(events: &[String]) -> Option<std::time::Duration> {
    events
        .iter()
        .any(|event| event == koteli_protocol::EVENT_HEARTBEAT)
        .then(|| std::time::Duration::from_secs(koteli_protocol::HEARTBEAT_INTERVAL_SECS))
}

/// The next heartbeat's time; never, with none asked for.
async fn next_beat(beats: &mut Option<tokio::time::Interval>) {
    match beats {
        Some(beats) => {
            beats.tick().await;
        }
        None => std::future::pending().await,
    }
}

fn parse_chat_params(
    request: &RequestEnvelope,
) -> Result<ChatCompletionParams, Box<ResponseEnvelope>> {
    parse_params(request).map_err(|error| {
        Box::new(ResponseEnvelope::chat_err(
            request.id,
            ChatFailure {
                error: koteli_shared::error::LLMError::InvalidResponse {
                    reason: error.message().to_owned(),
                },
                manifest: None,
            },
        ))
    })
}

/// A provider call's answer: its value, or the failure as a chat error.
fn provider_reply<T: Serialize>(
    request_id: u64,
    result: Result<T, ChatFailure>,
) -> ResponseEnvelope {
    match result {
        Ok(result) => serialized_response(request_id, result),
        Err(failure) => ResponseEnvelope::chat_err(request_id, failure),
    }
}

/// A chat session use case's answer: its value, or its error's code.
pub(super) fn session_reply<T: Serialize>(
    request_id: u64,
    result: Result<T, ChatSessionError>,
) -> ResponseEnvelope {
    match result {
        Ok(result) => serialized_response(request_id, result),
        Err(error) => session_error_response(request_id, error),
    }
}

pub(super) fn session_error_response(request_id: u64, error: ChatSessionError) -> ResponseEnvelope {
    let code = match error {
        ChatSessionError::Provider(failure) => {
            return ResponseEnvelope::chat_err(request_id, failure);
        }
        ChatSessionError::Conversation(error) => {
            return super::conversation::conversation_error_response(request_id, &error);
        }
        ChatSessionError::NotFound | ChatSessionError::NoSuchSkill(_) => {
            ProtocolErrorCode::NotFound
        }
        ChatSessionError::CursorAhead { .. } | ChatSessionError::InvalidRequest(_) => {
            ProtocolErrorCode::InvalidRequest
        }
        ChatSessionError::Detached => ProtocolErrorCode::Internal,
        ChatSessionError::ReplayGap { .. }
        | ChatSessionError::TurnInProgress
        | ChatSessionError::NoRunningTurn
        | ChatSessionError::TaskNotWorking(_) => ProtocolErrorCode::Conflict,
    };
    ResponseEnvelope::coded_err(request_id, code, error.to_string())
}

#[cfg(test)]
mod tests {
    use std::pin::Pin;
    use std::sync::Arc;
    use std::task::{Context, Poll};
    use std::time::Duration;

    use koteli_protocol::frame;
    use tokio::sync::Mutex;

    use super::*;

    /// A connection whose every write fails, as one whose client is gone.
    struct GoneClient;

    impl tokio::io::AsyncWrite for GoneClient {
        fn poll_write(
            self: Pin<&mut Self>,
            _: &mut Context<'_>,
            _: &[u8],
        ) -> Poll<std::io::Result<usize>> {
            Poll::Ready(Err(std::io::ErrorKind::BrokenPipe.into()))
        }

        fn poll_flush(self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<std::io::Result<()>> {
            Poll::Ready(Ok(()))
        }

        fn poll_shutdown(self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<std::io::Result<()>> {
            Poll::Ready(Ok(()))
        }
    }

    /// Sends `count` deltas as a session attach does, stopping at the first
    /// send that fails; returns the delta it stopped at.
    async fn producer(output: mpsc::Sender<usize>, count: usize) -> Option<usize> {
        for delta in 0..count {
            if output.send(delta).await.is_err() {
                return Some(delta);
            }
        }
        None
    }

    #[tokio::test]
    async fn a_stream_whose_client_is_gone_releases_its_producer() {
        let writer: SharedWriter = Arc::new(Mutex::new(Box::new(GoneClient)));
        let (output, deltas) = mpsc::channel(STREAM_BUFFER_CAPACITY);
        let count = STREAM_BUFFER_CAPACITY * 4;

        let stopped = tokio::time::timeout(
            Duration::from_secs(5),
            forward_deltas(producer(output, count), deltas, &writer, 1, None, Ok),
        )
        .await
        .expect("the producer was left blocked on a full channel nobody reads");

        assert!(stopped.is_some(), "every delta was taken by a gone client");
    }

    #[tokio::test]
    async fn a_stream_sends_every_delta_in_order() {
        let (client, server) = tokio::io::duplex(64 * 1024);
        let writer: SharedWriter = Arc::new(Mutex::new(Box::new(server)));
        let (output, deltas) = mpsc::channel(STREAM_BUFFER_CAPACITY);

        let stopped = forward_deltas(producer(output, 10), deltas, &writer, 1, None, Ok).await;

        assert_eq!(stopped, None);
        let mut client = tokio::io::BufReader::new(client);
        for expected in 0..10 {
            let delta = frame::recv_frame(&mut client).await.unwrap().unwrap();
            assert_eq!(delta, serde_json::json!(expected));
        }
    }
    /// Sends one delta, waits as a quiet turn does, then sends another.
    async fn quiet_producer(output: mpsc::Sender<usize>, quiet: Duration) -> Option<usize> {
        let _ = output.send(0).await;
        tokio::time::sleep(quiet).await;
        let _ = output.send(1).await;
        None
    }

    async fn frames_of(heartbeat: Option<Duration>, quiet: Duration) -> Vec<serde_json::Value> {
        let (client, server) = tokio::io::duplex(64 * 1024);
        let writer: SharedWriter = Arc::new(Mutex::new(Box::new(server)));
        let (output, deltas) = mpsc::channel(STREAM_BUFFER_CAPACITY);
        forward_deltas(
            quiet_producer(output, quiet),
            deltas,
            &writer,
            3,
            heartbeat,
            Ok,
        )
        .await;
        drop(writer);
        let mut client = tokio::io::BufReader::new(client);
        let mut frames = Vec::new();
        while let Ok(Some(frame)) = frame::recv_frame(&mut client).await {
            frames.push(frame);
        }
        frames
    }

    #[test]
    fn only_an_attach_that_asks_for_heartbeats_gets_them() {
        assert_eq!(heartbeat_for(&[]), None, "an older client asks for none");
        assert_eq!(
            heartbeat_for(&["prompt".into(), "user_message".into()]),
            None
        );
        assert_eq!(
            heartbeat_for(&["prompt".into(), "heartbeat".into()]),
            Some(Duration::from_secs(15))
        );
    }

    #[tokio::test]
    async fn a_quiet_stream_that_asked_gets_heartbeats_and_one_that_did_not_gets_none() {
        // WHY a short period: the beat's own period is the daemon's choice;
        // this is about a quiet stream beating, and only when asked.
        let period = Duration::from_millis(30);
        let quiet = Duration::from_millis(110);

        let asked = frames_of(Some(period), quiet).await;
        let beats: Vec<_> = asked
            .iter()
            .filter(|frame| koteli_protocol::ChatSessionHeartbeatFrame::is_heartbeat(frame))
            .collect();
        assert!(
            beats.len() >= 2,
            "beats while the stream is quiet: {asked:?}"
        );
        assert_eq!(beats[0]["request_id"], 3);
        assert_eq!(asked.first(), Some(&serde_json::json!(0)));
        assert_eq!(
            asked.last(),
            Some(&serde_json::json!(1)),
            "the deltas still in order"
        );

        let unasked = frames_of(None, quiet).await;
        assert_eq!(
            unasked,
            [serde_json::json!(0), serde_json::json!(1)],
            "none unasked"
        );
    }
}
