use std::collections::HashMap;
use std::collections::HashSet;
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use kxai_shared::id::{AgentId, TaskId};
use kxai_shared::protocol::{
    AgentProfileEntry, ChatCompletionDelta, ChatCompletionParams, ChatCompletionResult,
    ChatStreamDelta, DaemonStatusResult, EventFrame, RequestEnvelope, ResponseEnvelope,
    SubmitTaskParams, SubscribeFilter, SubscribeParams, TaskCreatedResult, TaskSummary,
    UnsubscribeParams,
};
use tokio::net::TcpStream;

use crate::discovery;
use crate::error::ClientError;
use crate::transport;

const DAEMON_HANDSHAKE_TIMEOUT: Duration = Duration::from_millis(250);

/// Client that talks to the running daemon via TCP (request/response).
pub struct DaemonClient {
    stream: TcpStream,
    next_id: AtomicU64,
    port: u16,
}

/// A dedicated event subscription stream (uses its own TCP connection).
pub struct EventStream {
    stream: TcpStream,
    pub subscription_id: u64,
}

impl EventStream {
    /// Read the next event frame from this subscription.
    pub async fn recv(&mut self) -> Result<Option<EventFrame>, ClientError> {
        let frame = transport::recv_frame(&mut self.stream).await?;
        match frame {
            Some(val) => match serde_json::from_value::<EventFrame>(val) {
                Ok(ev) => Ok(Some(ev)),
                Err(_) => Err(ClientError::UnexpectedResponse),
            },
            None => Ok(None),
        }
    }

    /// Close the subscription on the daemon.
    pub async fn close(&mut self) -> Result<(), ClientError> {
        let req = RequestEnvelope {
            id: 0,
            method: "unsubscribe".into(),
            params: serde_json::json!({ "subscription_id": self.subscription_id }),
        };
        transport::send_frame(&mut self.stream, &req).await?;
        Ok(())
    }
}

impl DaemonClient {
    /// Connect to the nearest project daemon, then the user-wide daemon, then
    /// the default port. Stale endpoint files are skipped.
    pub async fn connect(start_dir: &Path) -> Result<Self, ClientError> {
        let mut ports = Vec::new();
        if let Some(info) = discovery::find_daemon(start_dir) {
            ports.push(info.port);
        }
        if let Some(info) = discovery::find_user_daemon() {
            ports.push(info.port);
        }
        ports.push(discovery::DEFAULT_DAEMON_PORT);

        Self::connect_ports(ports).await
    }

    async fn connect_ports(ports: impl IntoIterator<Item = u16>) -> Result<Self, ClientError> {
        let mut seen = HashSet::new();
        let mut last_error = None;
        for port in ports {
            if !seen.insert(port) {
                continue;
            }
            match Self::connect_to("127.0.0.1", port).await {
                Ok(client) => return Ok(client),
                Err(error) => last_error = Some(error),
            }
        }
        Err(last_error.unwrap_or_else(|| {
            ClientError::ConnectionRefused("no daemon endpoint available".into())
        }))
    }

    /// Connect to a daemon at a specific address.
    pub async fn connect_to(host: &str, port: u16) -> Result<Self, ClientError> {
        let addr = format!("{host}:{port}");
        tokio::time::timeout(DAEMON_HANDSHAKE_TIMEOUT, async {
            let stream = TcpStream::connect(&addr)
                .await
                .map_err(|e| ClientError::ConnectionRefused(format!("{addr}: {e}")))?;
            let mut client = Self {
                stream,
                next_id: AtomicU64::new(1),
                port,
            };
            client.daemon_status().await?;
            Ok(client)
        })
        .await
        .map_err(|_| ClientError::DaemonNotFound(format!("{addr}: handshake timed out")))?
    }

    /// Port the daemon is listening on (for opening additional connections).
    pub fn port(&self) -> u16 {
        self.port
    }

    fn next_id(&self) -> u64 {
        self.next_id.fetch_add(1, Ordering::Relaxed)
    }

    async fn call(
        &mut self,
        method: &str,
        params: serde_json::Value,
    ) -> Result<serde_json::Value, ClientError> {
        let id = self.next_id();
        let req = RequestEnvelope {
            id,
            method: method.to_string(),
            params,
        };
        let resp = transport::request(&mut self.stream, &req).await?;
        if let Some(details) = resp.error_details {
            return Err(ClientError::from(details));
        }
        match resp.error {
            Some(err) => Err(ClientError::Daemon(err)),
            None => resp.result.ok_or(ClientError::UnexpectedResponse),
        }
    }

    // ── Task operations ──

    pub async fn submit_task(
        &mut self,
        params: SubmitTaskParams,
    ) -> Result<TaskCreatedResult, ClientError> {
        let params = serde_json::to_value(params)?;
        let val = self.call("submit_task", params).await?;
        serde_json::from_value(val).map_err(Into::into)
    }

    pub async fn list_tasks(&mut self) -> Result<Vec<TaskSummary>, ClientError> {
        let val = self.call("list_tasks", serde_json::Value::Null).await?;
        serde_json::from_value(val).map_err(Into::into)
    }

    pub async fn get_task(&mut self, task_id: &TaskId) -> Result<TaskSummary, ClientError> {
        let params = serde_json::json!({ "task_id": task_id });
        let val = self.call("get_task", params).await?;
        serde_json::from_value(val).map_err(Into::into)
    }

    pub async fn cancel_task(&mut self, task_id: &TaskId) -> Result<(), ClientError> {
        let params = serde_json::json!({ "task_id": task_id });
        self.call("cancel_task", params).await?;
        Ok(())
    }

    pub async fn retry_task(&mut self, task_id: &TaskId) -> Result<(), ClientError> {
        let params = serde_json::json!({ "task_id": task_id });
        self.call("retry_task", params).await?;
        Ok(())
    }

    // ── Agent operations ──

    pub async fn list_agents(&mut self) -> Result<Vec<String>, ClientError> {
        let val = self.call("list_agents", serde_json::Value::Null).await?;
        serde_json::from_value(val).map_err(Into::into)
    }

    pub async fn kill_agent(&mut self, agent_id: &AgentId) -> Result<(), ClientError> {
        let params = serde_json::json!({ "agent_id": agent_id });
        self.call("kill_agent", params).await?;
        Ok(())
    }

    // ── Status ──

    pub async fn daemon_status(&mut self) -> Result<DaemonStatusResult, ClientError> {
        let val = self.call("daemon_status", serde_json::Value::Null).await?;
        serde_json::from_value(val).map_err(Into::into)
    }

    pub async fn get_agent_profiles(
        &mut self,
    ) -> Result<HashMap<String, AgentProfileEntry>, ClientError> {
        let val = self
            .call("get_agent_profiles", serde_json::Value::Null)
            .await?;
        serde_json::from_value(val).map_err(Into::into)
    }

    pub async fn chat_completion(
        &mut self,
        params: ChatCompletionParams,
    ) -> Result<ChatCompletionResult, ClientError> {
        let val = self
            .call("chat_completion", serde_json::to_value(params)?)
            .await?;
        serde_json::from_value(val).map_err(Into::into)
    }

    pub async fn chat_completion_stream(
        &mut self,
        params: ChatCompletionParams,
        stream_tx: tokio::sync::mpsc::UnboundedSender<ChatStreamDelta>,
    ) -> Result<ChatCompletionResult, ClientError> {
        let id = self.next_id();
        transport::send_frame(
            &mut self.stream,
            &RequestEnvelope {
                id,
                method: "chat_completion_stream".into(),
                params: serde_json::to_value(params)?,
            },
        )
        .await?;
        loop {
            let Some(value) = transport::recv_frame(&mut self.stream).await? else {
                return Err(ClientError::ConnectionClosed);
            };
            if let Ok(delta) = serde_json::from_value::<ChatCompletionDelta>(value.clone())
                && delta.request_id == id
            {
                let _ = stream_tx.send(ChatStreamDelta {
                    reasoning: delta.reasoning,
                    content: delta.content,
                    retry: delta.retry,
                });
                continue;
            }
            let response: ResponseEnvelope = serde_json::from_value(value)?;
            if response.id != id {
                continue;
            }
            if let Some(details) = response.error_details {
                return Err(ClientError::from(details));
            }
            if let Some(error) = response.error {
                return Err(ClientError::Daemon(error));
            }
            return serde_json::from_value(response.result.ok_or(ClientError::UnexpectedResponse)?)
                .map_err(Into::into);
        }
    }

    // ── Subscribe (dedicated event stream connection) ──

    /// Open a new TCP connection to the daemon and subscribe to events.
    /// Returns an `EventStream` that reads events on its own connection.
    pub async fn subscribe_events(
        &self,
        filter: SubscribeFilter,
    ) -> Result<EventStream, ClientError> {
        let mut stream = TcpStream::connect(format!("127.0.0.1:{}", self.port))
            .await
            .map_err(|e| ClientError::ConnectionRefused(format!("127.0.0.1:{}: {e}", self.port)))?;

        let params = SubscribeParams { filter };
        let req = RequestEnvelope {
            id: 1,
            method: "subscribe".into(),
            params: serde_json::to_value(&params)?,
        };
        transport::send_frame(&mut stream, &req).await?;

        // Read the subscribe response
        loop {
            let frame = transport::recv_frame(&mut stream).await?;
            match frame {
                Some(val) => {
                    if let Ok(resp) = serde_json::from_value::<serde_json::Value>(val.clone()) {
                        if let Some(sub_id) = resp
                            .get("result")
                            .and_then(|r| r.get("subscription_id"))
                            .and_then(|v| v.as_u64())
                        {
                            return Ok(EventStream {
                                stream,
                                subscription_id: sub_id,
                            });
                        }
                        if let Some(err) = resp.get("error").and_then(|v| v.as_str()) {
                            return Err(ClientError::Daemon(err.to_string()));
                        }
                    }
                }
                None => return Err(ClientError::ConnectionClosed),
            }
        }
    }

    pub async fn unsubscribe(&mut self, subscription_id: u64) -> Result<(), ClientError> {
        self.call(
            "unsubscribe",
            serde_json::to_value(&UnsubscribeParams::Id { subscription_id })?,
        )
        .await?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use kxai_shared::protocol::ResponseEnvelope;
    use tokio::net::TcpListener;

    async fn serve_status(listener: TcpListener) {
        let (mut stream, _) = listener.accept().await.unwrap();
        let request: RequestEnvelope =
            serde_json::from_value(transport::recv_frame(&mut stream).await.unwrap().unwrap())
                .unwrap();
        assert_eq!(request.method, "daemon_status");
        transport::send_frame(
            &mut stream,
            &ResponseEnvelope::ok(
                request.id,
                serde_json::json!({
                    "running_tasks": 0,
                    "queued_tasks": 0,
                    "total_events": 0,
                    "uptime_secs": 0,
                }),
            ),
        )
        .await
        .unwrap();
    }

    #[tokio::test]
    async fn stale_endpoint_falls_through_to_the_next_port() {
        let stale_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let stale_port = stale_listener.local_addr().unwrap().port();
        drop(stale_listener);
        let live_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let live_port = live_listener.local_addr().unwrap().port();
        let server = tokio::spawn(serve_status(live_listener));

        let client = DaemonClient::connect_ports([stale_port, live_port])
            .await
            .unwrap();

        assert_eq!(client.port(), live_port);
        server.await.unwrap();
    }

    #[tokio::test]
    async fn tcp_listener_without_daemon_protocol_times_out() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let server = tokio::spawn(async move {
            let (_stream, _) = listener.accept().await.unwrap();
            std::future::pending::<()>().await;
        });

        let error = DaemonClient::connect_to("127.0.0.1", port)
            .await
            .err()
            .unwrap();

        assert!(
            matches!(error, ClientError::DaemonNotFound(message) if message.contains("handshake timed out"))
        );
        server.abort();
    }
}
