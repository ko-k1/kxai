use std::path::Path;
use std::sync::Arc;

use async_trait::async_trait;
use koteli_client::{ClientError, DaemonClient, DaemonEndpoint, EventStream};
use koteli_protocol::{EventFrame, SubmitTaskParams, SubscribeFilter, TaskSummary};
use koteli_shared::id::TaskId;
use tokio::sync::{Mutex, mpsc, watch};

use crate::model::ConnectionTarget;

pub const EVENT_FORWARD_CAPACITY: usize = 256;

pub enum GatewayEvent {
    Frame(Box<EventFrame>),
    Closed(String),
}

#[async_trait]
pub trait DaemonGateway: Send + Sync {
    fn endpoint(&self) -> &DaemonEndpoint;

    async fn subscribe_events(&self) -> Result<EventStream, ClientError>;

    async fn list_tasks(&self) -> Result<Vec<TaskSummary>, ClientError>;

    async fn submit_task(&self, description: &str, targets: &[String]) -> Result<(), ClientError>;

    async fn cancel_task(&self, task_id: &TaskId) -> Result<(), ClientError>;

    async fn retry_task(&self, task_id: &TaskId) -> Result<(), ClientError>;
}

pub struct ClientDaemonGateway {
    endpoint: DaemonEndpoint,
    client: Mutex<DaemonClient>,
}

impl ClientDaemonGateway {
    pub async fn connect(target: &ConnectionTarget) -> Result<Arc<dyn DaemonGateway>, ClientError> {
        let client = match target {
            ConnectionTarget::DiscoverFrom(start_dir) => DaemonClient::connect(start_dir).await?,
            ConnectionTarget::Endpoint(endpoint) => {
                DaemonClient::connect_endpoint(endpoint.clone()).await?
            }
            ConnectionTarget::EndpointFile(path) => {
                let endpoint = koteli_client::discovery::read_endpoint_file(Path::new(path))?;
                DaemonClient::connect_endpoint(endpoint).await?
            }
        };
        let endpoint = client.endpoint().clone();
        let gateway: Arc<dyn DaemonGateway> = Arc::new(Self {
            endpoint,
            client: Mutex::new(client),
        });
        Ok(gateway)
    }
}

#[async_trait]
impl DaemonGateway for ClientDaemonGateway {
    fn endpoint(&self) -> &DaemonEndpoint {
        &self.endpoint
    }

    async fn subscribe_events(&self) -> Result<EventStream, ClientError> {
        let client = self.client.lock().await;
        client.subscribe_events(SubscribeFilter::all()).await
    }

    async fn list_tasks(&self) -> Result<Vec<TaskSummary>, ClientError> {
        self.client.lock().await.list_tasks().await
    }

    async fn submit_task(&self, description: &str, targets: &[String]) -> Result<(), ClientError> {
        self.client
            .lock()
            .await
            .submit_task(SubmitTaskParams::new(
                description,
                targets.iter().map(String::as_str),
                "auto",
            ))
            .await?;
        Ok(())
    }

    async fn cancel_task(&self, task_id: &TaskId) -> Result<(), ClientError> {
        self.client.lock().await.cancel_task(task_id).await
    }

    async fn retry_task(&self, task_id: &TaskId) -> Result<(), ClientError> {
        self.client.lock().await.retry_task(task_id).await
    }
}

pub async fn forward_events(
    mut stream: EventStream,
    tx: mpsc::Sender<GatewayEvent>,
    mut cancel: watch::Receiver<()>,
) {
    loop {
        tokio::select! {
            _ = cancel.changed() => break,
            result = stream.recv() => {
                let event = match result {
                    Ok(Some(frame)) => GatewayEvent::Frame(Box::new(frame)),
                    Ok(None) => GatewayEvent::Closed("Daemon event stream closed.".into()),
                    Err(error) => GatewayEvent::Closed(
                        format!("Daemon event stream failed: {error}")
                    ),
                };
                let terminal = matches!(event, GatewayEvent::Closed(_));
                if tx.send(event).await.is_err() || terminal {
                    break;
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use koteli_protocol::frame::{recv_frame, send_frame};
    use koteli_protocol::{RequestEnvelope, ResponseEnvelope, RpcMethod, SubmitTaskParams};
    use tokio::net::{TcpListener, TcpStream};

    use super::*;

    async fn receive_request(stream: &mut TcpStream) -> RequestEnvelope {
        serde_json::from_value(recv_frame(stream).await.unwrap().unwrap()).unwrap()
    }

    #[test]
    fn endpoint_target_retains_non_default_host_identity() {
        let endpoint = DaemonEndpoint {
            host: "127.0.0.2".into(),
            port: 43199,
            pid: 7,
            version: "phase-11".into(),
            endpoint_version: koteli_protocol::CURRENT_ENDPOINT_VERSION,
            protocol_version: Some(koteli_protocol::CURRENT_PROTOCOL_VERSION),
            instance_id: Some("gui-gateway".into()),
            started_at_unix_ms: None,
            project_root: Some("C:/project".into()),
            http_port: None,
            auth_token: None,
        };
        let target = ConnectionTarget::Endpoint(endpoint.clone());

        assert_eq!(target, ConnectionTarget::Endpoint(endpoint));
    }

    #[tokio::test]
    async fn explicit_endpoint_gateway_submits_on_the_active_connection() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let endpoint = DaemonEndpoint::new("127.0.0.1", listener.local_addr().unwrap().port());
        let server = tokio::spawn(async move {
            let (mut stream, _) = listener.accept().await.unwrap();
            let status = receive_request(&mut stream).await;
            assert_eq!(status.method, RpcMethod::DaemonStatus.as_str());
            send_frame(
                &mut stream,
                &ResponseEnvelope::ok(
                    status.id,
                    serde_json::json!({
                        "running_tasks": 0,
                        "queued_tasks": 0,
                        "total_events": 0,
                        "uptime_secs": 0
                    }),
                ),
            )
            .await
            .unwrap();

            let submit = receive_request(&mut stream).await;
            assert_eq!(submit.method, RpcMethod::SubmitTask.as_str());
            let params: SubmitTaskParams = serde_json::from_value(submit.params).unwrap();
            assert_eq!(params.description, "manual endpoint task");
            send_frame(
                &mut stream,
                &ResponseEnvelope::ok(
                    submit.id,
                    serde_json::json!({
                        "task_id": "0198f440-0f2b-7000-8000-000000000001"
                    }),
                ),
            )
            .await
            .unwrap();
        });

        let gateway = ClientDaemonGateway::connect(&ConnectionTarget::Endpoint(endpoint.clone()))
            .await
            .unwrap();
        gateway
            .submit_task("manual endpoint task", &[])
            .await
            .unwrap();

        assert_eq!(gateway.endpoint(), &endpoint);
        server.await.unwrap();
    }
}
