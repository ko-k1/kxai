mod chat;
mod dispatch;
mod response;
mod subscription;

use std::sync::Arc;

use kxai_application::daemon::DaemonApplication;
use kxai_protocol::frame as transport;
use kxai_protocol::{ProtocolErrorCode, RequestEnvelope, ResponseEnvelope, RpcMethod};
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
        if *shutdown.borrow() {
            break;
        }
        subscriptions.reap_finished().await;
        let frame = tokio::select! {
            changed = shutdown.changed() => {
                if changed.is_err() || *shutdown.borrow() {
                    info!("closing client connection for daemon shutdown");
                    break;
                }
                continue;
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

    use kxai_protocol::frame;
    use kxai_protocol::{
        EventFrame, RequestEnvelope, ResponseEnvelope, RpcMethod, SubscribeFilter, SubscribeParams,
        SubscribeResult, SubscriptionFrame,
    };
    use kxai_shared::event::Event;
    use tokio::net::{TcpListener, TcpStream};

    use super::*;
    use crate::test_support;

    #[tokio::test]
    async fn subscription_ack_precedes_cursor_bearing_events() {
        let (runtime, application) = test_support::daemon().await;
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
            .submit_task(kxai_protocol::SubmitTaskParams::new(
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
}
