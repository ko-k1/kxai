//! Peer daemons (I-059 S2): running a task a paired peer signed for, and
//! asking a paired peer to run one.

use std::path::PathBuf;
use std::sync::Arc;

use koteli_core::repository::WorkspaceRepository;
use koteli_infrastructure::node_identity::NodeIdentity;
use koteli_infrastructure::peers::{NonceLog, PeerRefusal, PeerRequest, PeerStore};
use koteli_protocol::{PeerDelegateParams, PeerTaskBody, PeerTaskResult};
use tracing::{info, warn};

use crate::daemon::CodingTaskPipeline;
use crate::daemon::DaemonApplicationError;

/// This node's side of its peer links.
#[derive(Clone)]
pub struct PeerService {
    node: NodeIdentity,
    store: PeerStore,
    nonces: Arc<NonceLog>,
    pipeline: Option<CodingTaskPipeline>,
    base: Arc<dyn koteli_core::repository::Repository>,
}

/// The token label a peer's client token carries (`pair --peer`).
pub const PEER_LABEL_PREFIX: &str = "peer-";

impl PeerService {
    pub fn new(
        node: NodeIdentity,
        koteli_home: PathBuf,
        pipeline: Option<CodingTaskPipeline>,
        base: Arc<dyn koteli_core::repository::Repository>,
    ) -> Self {
        Self {
            node,
            store: PeerStore::in_home(&koteli_home),
            nonces: Arc::new(NonceLog::default()),
            pipeline,
            base,
        }
    }

    /// Run the task `request` asks for, from the connection whose client
    /// token is labelled `token_label`.
    pub async fn run_task(
        &self,
        token_label: Option<&str>,
        request: serde_json::Value,
    ) -> Result<PeerTaskResult, DaemonApplicationError> {
        let denied = |refusal: PeerRefusal| {
            warn!(%refusal, "a peer request was refused");
            DaemonApplicationError::PermissionDenied(format!("peer request refused: {refusal}"))
        };
        let label = token_label
            .filter(|label| label.starts_with(PEER_LABEL_PREFIX))
            .ok_or_else(|| denied(PeerRefusal::NotAPeer))?;
        let request: PeerRequest = serde_json::from_value(request).map_err(|error| {
            DaemonApplicationError::InvalidInput(format!("not a peer request: {error}"))
        })?;
        let now = chrono::Utc::now();
        // WHY the binding read first and written only once it verified: a
        // forged request must not bind its key to the token.
        let bound = self
            .store
            .load()
            .map_err(DaemonApplicationError::Internal)?
            .inbound
            .into_iter()
            .find(|peer| peer.token_label == label)
            .map(|peer| peer.public_key);
        request
            .verify(&self.node.node_id, bound.as_deref(), now, &self.nonces)
            .map_err(denied)?;
        if bound.is_none() {
            self.store
                .bind(label, &request, now)
                .map_err(DaemonApplicationError::Internal)?;
            info!(peer = %request.from_node, label, "a peer's key was bound to its token");
        }
        let body: PeerTaskBody = serde_json::from_value(request.body.clone()).map_err(|error| {
            DaemonApplicationError::InvalidInput(format!("not a task request: {error}"))
        })?;
        let pipeline = self.pipeline.as_ref().ok_or_else(|| {
            DaemonApplicationError::NotFound(
                "this daemon delegates no coding tasks (memory mode)".into(),
            )
        })?;
        info!(peer = %request.from_node, targets = ?body.targets, "running a task for a peer");
        let args = serde_json::json!({
            "description": body.description,
            "targets": body.targets,
            "acceptance_criteria": body.criteria,
        });
        let overlay = Arc::new(WorkspaceRepository::new(self.base.clone()));
        let outcome = pipeline
            .run_for_peer(overlay, format!("peer:{}", request.from_node), &args)
            .await;
        let (succeeded, report) = match outcome {
            Ok(report) => (true, report),
            Err(report) => (false, report),
        };
        Ok(PeerTaskResult {
            task_id: first_task_id(&report),
            succeeded,
            report,
            node: self.node.node_id.clone(),
        })
    }

    /// Ask the paired peer `params.peer` to run `params.body`.
    pub async fn delegate(
        &self,
        params: PeerDelegateParams,
    ) -> Result<PeerTaskResult, DaemonApplicationError> {
        let file = self
            .store
            .load()
            .map_err(DaemonApplicationError::Internal)?;
        let peer = file
            .peers
            .into_iter()
            .find(|peer| peer.name == params.peer)
            .ok_or_else(|| {
                DaemonApplicationError::NotFound(format!("no peer named {}", params.peer))
            })?;
        let (host, port) = peer
            .address
            .rsplit_once(':')
            .and_then(|(host, port)| Some((host.to_owned(), port.parse::<u16>().ok()?)))
            .ok_or_else(|| {
                DaemonApplicationError::InvalidInput(format!("{}: not host:port", peer.address))
            })?;
        let body = serde_json::to_value(&params.body)
            .map_err(|error| DaemonApplicationError::Internal(error.to_string()))?;
        let request = PeerRequest::sign(&self.node, &peer.node_id, body, chrono::Utc::now());
        let mut endpoint = koteli_protocol::DaemonEndpoint::new(host, port);
        endpoint.auth_token = Some(koteli_protocol::ClientToken::new(peer.token.clone()));
        let mut client = koteli_client::DaemonClient::connect_endpoint(endpoint)
            .await
            .map_err(|error| {
                DaemonApplicationError::NotFound(format!(
                    "peer {} is unreachable: {error}",
                    peer.name
                ))
            })?;
        let request = serde_json::to_value(&request)
            .map_err(|error| DaemonApplicationError::Internal(error.to_string()))?;
        info!(peer = %peer.name, "asking a peer to run a task");
        let answer = client.peer_run_task(request).await.map_err(|error| {
            DaemonApplicationError::Internal(format!("peer {}: {error}", peer.name))
        })?;
        // WHY checked: the answer must come from the node we paired with.
        if answer.node != peer.node_id {
            return Err(DaemonApplicationError::PermissionDenied(format!(
                "peer {} answered as {}, not {}",
                peer.name, answer.node, peer.node_id
            )));
        }
        Ok(answer)
    }
}

/// The first `task-<uuid>` a report names.
fn first_task_id(report: &str) -> Option<String> {
    report
        .split(|c: char| !(c.is_ascii_alphanumeric() || c == '-'))
        .find_map(|word| {
            let id = word.strip_prefix("task-")?;
            (id.len() == 36 && id.chars().filter(|c| *c == '-').count() == 4)
                .then(|| word.to_owned())
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_report_s_first_task_id_is_found() {
        let report = "Task task-01a21b42-82e7-7e41-adcb-7856d61c8ef2 merged; child task-0";
        assert_eq!(
            first_task_id(report).as_deref(),
            Some("task-01a21b42-82e7-7e41-adcb-7856d61c8ef2")
        );
        assert_eq!(first_task_id("no tasks"), None);
    }
}
