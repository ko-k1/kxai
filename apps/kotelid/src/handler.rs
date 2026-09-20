mod chat;
mod dispatch;
mod response;
mod subscription;
mod workspace;

use std::sync::Arc;

use koteli_application::daemon::DaemonApplication;
use koteli_protocol::frame as transport;
use koteli_protocol::{ProtocolErrorCode, RequestEnvelope, ResponseEnvelope, RpcMethod};
use tokio::io::BufReader;
use tokio::net::TcpStream;
use tokio::sync::{Mutex, watch};
use tracing::{info, warn};

use self::response::{method_not_found_response, send_response, unsupported_version_response};
use self::subscription::SubscriptionSet;

pub(crate) type SharedWriter = Arc<Mutex<tokio::net::tcp::OwnedWriteHalf>>;

pub(crate) async fn dispatch_request(
    request: &RequestEnvelope,
    state: &DaemonApplication,
) -> ResponseEnvelope {
    dispatch::dispatch(request, state).await
}

/// Serve one TCP client until it disconnects or daemon shutdown is requested.
pub async fn handle_connection(
    stream: TcpStream,
    state: Arc<DaemonApplication>,
    mut shutdown: watch::Receiver<bool>,
) {
    let (reader, writer) = stream.into_split();
    let writer = Arc::new(Mutex::new(writer));
    let mut reader = BufReader::new(reader);
    let mut subscriptions = SubscriptionSet::new();

    loop {
        // WHY: level-based `requested()` covers prior request + dropped
        // sender, so the borrow/changed pair collapses to one branch.
        subscriptions.reap_finished().await;
        let frame = tokio::select! {
            () = crate::shutdown::requested(&mut shutdown) => {
                info!("closing client connection for daemon shutdown");
                break;
            }
            frame = transport::recv_frame(&mut reader) => frame,
        };

        let value = match frame {
            Ok(Some(value)) => value,
            Ok(None) => {
                info!("client disconnected");
                break;
            }
            Err(error) => {
                warn!("receive error: {error}");
                break;
            }
        };
        let request: RequestEnvelope = match serde_json::from_value(value) {
            Ok(request) => request,
            Err(error) => {
                let response = ResponseEnvelope::coded_err(
                    0,
                    ProtocolErrorCode::InvalidRequest,
                    format!("invalid request: {error}"),
                );
                if send_response(&writer, &response).await.is_err() {
                    break;
                }
                continue;
            }
        };
        if let Some(response) = unsupported_version_response(&request) {
            if send_response(&writer, &response).await.is_err() {
                break;
            }
            continue;
        }

        match request.method.parse::<RpcMethod>() {
            Ok(RpcMethod::Subscribe) => {
                let (response, prepared) =
                    match subscriptions.prepare(&request, state.events()).await {
                        Ok(prepared) => prepared,
                        Err(response) => {
                            if send_response(&writer, &response).await.is_err() {
                                break;
                            }
                            continue;
                        }
                    };
                if send_response(&writer, &response).await.is_err() {
                    break;
                }
                subscriptions.activate(prepared, writer.clone());
            }
            Ok(RpcMethod::Unsubscribe) => {
                let response = subscriptions.unsubscribe(&request).await;
                if send_response(&writer, &response).await.is_err() {
                    break;
                }
            }
            Ok(RpcMethod::ChatCompletionStream) => {
                let response = chat::complete_stream(&request, state.chat(), &writer).await;
                if send_response(&writer, &response).await.is_err() {
                    break;
                }
            }
            Ok(RpcMethod::ChatSessionAttach) => {
                let response = chat::attach_session(&request, state.chat(), &writer).await;
                if send_response(&writer, &response).await.is_err() {
                    break;
                }
            }
            Ok(_) => {
                let response = dispatch_request(&request, &state).await;
                if send_response(&writer, &response).await.is_err() {
                    break;
                }
            }
            Err(_) => {
                let response = method_not_found_response(&request);
                if send_response(&writer, &response).await.is_err() {
                    break;
                }
            }
        }
    }

    subscriptions.shutdown().await;
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use koteli_client::DaemonClient;
    use koteli_protocol::frame;
    use koteli_protocol::{
        ChatCompletionParams, ChatMessage, DaemonEndpoint, EventFrame, LlmRequestContext,
        RequestEnvelope, ResponseEnvelope, RpcMethod, SubscribeFilter, SubscribeParams,
        SubscribeResult, SubscriptionFrame,
    };
    use koteli_shared::event::Event;
    use tokio::net::{TcpListener, TcpStream};

    use super::*;
    use crate::test_support;

    #[tokio::test]
    async fn subscription_ack_precedes_cursor_bearing_events() {
        let (_project_root, runtime, application) = test_support::daemon().await;
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let (shutdown_tx, shutdown_rx) = watch::channel(false);
        let connection = tokio::spawn({
            let application = application.clone();
            async move {
                let (stream, _) = listener.accept().await.unwrap();
                handle_connection(stream, application, shutdown_rx).await;
            }
        });
        let mut client = TcpStream::connect(address).await.unwrap();
        let request = RequestEnvelope::new(
            7,
            RpcMethod::Subscribe.to_string(),
            serde_json::to_value(SubscribeParams::new(SubscribeFilter::all())).unwrap(),
        );
        frame::send_frame(&mut client, &request).await.unwrap();

        let response: ResponseEnvelope =
            serde_json::from_value(frame::recv_frame(&mut client).await.unwrap().unwrap()).unwrap();
        let result: SubscribeResult = serde_json::from_value(response.result.unwrap()).unwrap();
        assert_eq!(result.subscription_id, 1);
        assert_eq!(result.start_cursor, 0);

        application
            .tasks()
            .submit_task(koteli_protocol::SubmitTaskParams::new(
                "test event",
                ["src/lib.rs"],
                "test",
            ))
            .await
            .unwrap();
        let event: SubscriptionFrame =
            serde_json::from_value(frame::recv_frame(&mut client).await.unwrap().unwrap()).unwrap();
        let SubscriptionFrame::Event(event) = event else {
            panic!("expected event frame after subscription acknowledgement");
        };
        let EventFrame { cursor, event, .. } = *event;
        assert_eq!(cursor, result.start_cursor);
        assert!(matches!(event.event, Event::TaskCreated(_)));

        shutdown_tx.send(true).unwrap();
        tokio::time::timeout(Duration::from_secs(2), connection)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(application.events().active_subscriber_count(), 0);
        runtime.shutdown().await.unwrap();
    }

    #[tokio::test]
    async fn second_client_resolves_and_attaches_to_same_conversation() {
        let (_project_root, runtime, application) = test_support::daemon().await;
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let endpoint = DaemonEndpoint::loopback(listener.local_addr().unwrap().port());
        let (shutdown_tx, shutdown_rx) = watch::channel(false);
        let server = tokio::spawn({
            let application = application.clone();
            async move {
                let mut connections = Vec::new();
                for _ in 0..3 {
                    let (stream, _) = listener.accept().await.unwrap();
                    connections.push(tokio::spawn(handle_connection(
                        stream,
                        application.clone(),
                        shutdown_rx.clone(),
                    )));
                }
                for connection in connections {
                    connection.await.unwrap();
                }
            }
        });
        let mut origin = DaemonClient::connect_endpoint(endpoint.clone())
            .await
            .unwrap();
        let started = origin
            .chat_session_start(ChatCompletionParams {
                profile_name: None,
                messages: vec![ChatMessage::user("hello")],
                system_prompt: None,
                tools: Vec::new(),
                request_context: LlmRequestContext {
                    conversation_id: Some("persisted-session".into()),
                    ..LlmRequestContext::default()
                },
            })
            .await
            .unwrap();
        let mut observer = DaemonClient::connect_endpoint(endpoint).await.unwrap();
        let binding = observer
            .chat_session_resolve("persisted-session")
            .await
            .unwrap();
        assert_eq!(binding.session_id, started.session_id);
        assert_eq!(
            binding.request.request_context.conversation_id.as_deref(),
            Some("persisted-session")
        );
        let (stream_tx, _stream_rx) = tokio::sync::mpsc::channel(8);

        let result = tokio::time::timeout(
            Duration::from_secs(2),
            observer.chat_session_attach(binding.session_id, 0, stream_tx),
        )
        .await
        .expect("TUI-style attachment must not hang")
        .unwrap();

        assert_eq!(result.content, "[mock response to: hello]");
        shutdown_tx.send(true).unwrap();
        tokio::time::timeout(Duration::from_secs(2), server)
            .await
            .unwrap()
            .unwrap();
        runtime.shutdown().await.unwrap();
    }
}
