//! Peer daemons (I-059 S2): running a task a paired peer signed for, and
//! asking a paired peer to run one.

use std::path::PathBuf;
use std::sync::{Arc, Mutex, PoisonError};

use koteli_core::repository::WorkspaceRepository;
use koteli_infrastructure::node_identity::{self, NodeIdentity, NodeIdentityError};
use koteli_infrastructure::peers::{NonceLog, PeerRefusal, PeerRequest, PeerStore};
use koteli_protocol::{PeerDelegateParams, PeerTaskBody, PeerTaskResult};
use tracing::{info, warn};

use crate::daemon::CodingTaskPipeline;
use crate::daemon::DaemonApplicationError;

/// This daemon's node identity, made only when first needed (I-098 S5): at
/// start under `[subagents] run_coding_task = true`, whose workers sign
/// grants, else when a peer is first paired or this daemon first signs a
/// peer request.
#[derive(Clone)]
pub struct DaemonNode {
    /// Where it is kept; `None` for a runtime that keeps nothing between
    /// runs, whose identity lasts as long as it does.
    home: Option<PathBuf>,
    rank: u32,
    identity: Arc<Mutex<Option<NodeIdentity>>>,
}

impl DaemonNode {
    /// The identity kept in `home`, loaded now when one was made there.
    ///
    /// WHY loaded at start: a damaged identity must stop the daemon before
    /// it signs anything, not void its grants one by one (I-058 S2).
    pub fn load(home: Option<PathBuf>, rank: u32) -> Result<Self, NodeIdentityError> {
        let identity = match &home {
            Some(home) => node_identity::load(home, rank)?,
            None => None,
        };
        Ok(Self {
            home,
            rank,
            identity: Arc::new(Mutex::new(identity)),
        })
    }

    /// The identity, when one is made.
    pub fn current(&self) -> Option<NodeIdentity> {
        self.identity
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    /// The identity, made now when none is.
    pub fn made(&self) -> Result<NodeIdentity, NodeIdentityError> {
        let mut identity = self.identity.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(identity) = identity.as_ref() {
            return Ok(identity.clone());
        }
        let made = match &self.home {
            Some(home) => node_identity::load_or_create(home, self.rank)?,
            None => NodeIdentity::ephemeral(self.rank)?,
        };
        info!(node = %made.node_id, rank = made.rank, "node identity made");
        *identity = Some(made.clone());
        Ok(made)
    }

    /// As [`Self::made`], its error a daemon's.
    fn signing(&self) -> Result<NodeIdentity, DaemonApplicationError> {
        self.made().map_err(|error| {
            DaemonApplicationError::Internal(format!(
                "this daemon's node identity cannot be made: {error}"
            ))
        })
    }
}

/// This node's side of its peer links.
#[derive(Clone)]
pub struct PeerService {
    node: DaemonNode,
    store: PeerStore,
    nonces: Arc<NonceLog>,
    pipeline: Option<CodingTaskPipeline>,
    base: Arc<dyn koteli_core::repository::Repository>,
}

/// The token label a peer's client token carries (`pair --peer`).
pub const PEER_LABEL_PREFIX: &str = "peer-";

impl PeerService {
    pub fn new(
        node: DaemonNode,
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

    /// `request` (a signed [`PeerRequest`]) from the connection whose client
    /// token is labelled `token_label`, once every check passed; binds the
    /// sender's key to the token on first use.
    pub fn verify(
        &self,
        token_label: Option<&str>,
        request: serde_json::Value,
    ) -> Result<PeerRequest, DaemonApplicationError> {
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
        // WHY refused without one: a peer's token is issued by pairing,
        // which makes the identity its requests are addressed to.
        let node = self.node.current().ok_or_else(|| {
            DaemonApplicationError::PermissionDenied(
                "peer request refused: this daemon has no node identity; pair it with \
                 `koteli-cli pair --peer`"
                    .into(),
            )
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
            .verify(&node.node_id, bound.as_deref(), now, &self.nonces)
            .map_err(denied)?;
        if bound.is_none() {
            self.store
                .bind(label, &request, now)
                .map_err(DaemonApplicationError::Internal)?;
            info!(peer = %request.from_node, label, "a peer's key was bound to its token");
        }
        Ok(request)
    }

    /// Run the task `request` asks for, from the connection whose client
    /// token is labelled `token_label`.
    pub async fn run_task(
        &self,
        token_label: Option<&str>,
        request: serde_json::Value,
    ) -> Result<PeerTaskResult, DaemonApplicationError> {
        let request = self.verify(token_label, request)?;
        self.run_verified(request).await
    }

    /// Run the task a verified `request` asks for.
    pub async fn run_verified(
        &self,
        request: PeerRequest,
    ) -> Result<PeerTaskResult, DaemonApplicationError> {
        let body: PeerTaskBody = serde_json::from_value(request.body.clone()).map_err(|error| {
            DaemonApplicationError::InvalidInput(format!("not a task request: {error}"))
        })?;
        let pipeline = self.pipeline.as_ref().ok_or_else(|| {
            DaemonApplicationError::NotFound(
                "this daemon runs no coding tasks: they run with `[subagents] \
                 run_coding_task = true`, over a project on disk"
                    .into(),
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
            node: self.node.signing()?.node_id,
        })
    }

    /// Send `body`, signed, to the paired peer `name` as `method`, and its
    /// answer.
    pub async fn ask(
        &self,
        name: &str,
        method: koteli_protocol::RpcMethod,
        body: serde_json::Value,
    ) -> Result<serde_json::Value, DaemonApplicationError> {
        let (peer, mut client) = self.connect(name).await?;
        let node = self.node.signing()?;
        let request = PeerRequest::sign(&node, &peer.node_id, body, chrono::Utc::now());
        let request = serde_json::to_value(&request)
            .map_err(|error| DaemonApplicationError::Internal(error.to_string()))?;
        client
            .peer_call(method, request)
            .await
            .map_err(|error| peer_error(name, error))
    }

    /// The paired peer `name` and a connection to it with its token.
    async fn connect(
        &self,
        name: &str,
    ) -> Result<
        (
            koteli_infrastructure::peers::Peer,
            koteli_client::DaemonClient,
        ),
        DaemonApplicationError,
    > {
        let file = self
            .store
            .load()
            .map_err(DaemonApplicationError::Internal)?;
        let peer = file
            .peers
            .into_iter()
            .find(|peer| peer.name == name)
            .ok_or_else(|| DaemonApplicationError::NotFound(format!("no peer named {name}")))?;
        let (host, port) = peer
            .address
            .rsplit_once(':')
            .and_then(|(host, port)| Some((host.to_owned(), port.parse::<u16>().ok()?)))
            .ok_or_else(|| {
                DaemonApplicationError::InvalidInput(format!("{}: not host:port", peer.address))
            })?;
        // WHY refused here too: a hand-edited `peers.json` must not send the
        // token across the network in clear (ADR-0016 Decision 4).
        if peer.fingerprint.is_none() && !koteli_client::remotes::is_loopback(&host) {
            return Err(DaemonApplicationError::InvalidInput(format!(
                "peer {} at {} is not on this machine and has no TLS fingerprint; add it again with `--fingerprint`",
                peer.name, peer.address
            )));
        }
        let mut endpoint = koteli_protocol::DaemonEndpoint::new(host, port);
        endpoint.auth_token = Some(koteli_protocol::ClientToken::new(peer.token.clone()));
        endpoint.tls_fingerprint = peer.fingerprint.clone();
        let client = koteli_client::DaemonClient::connect_endpoint(endpoint)
            .await
            .map_err(|error| {
                DaemonApplicationError::NotFound(format!(
                    "peer {} is unreachable: {error}",
                    peer.name
                ))
            })?;
        Ok((peer, client))
    }

    /// Ask the paired peer `params.peer` to run `params.body`.
    pub async fn delegate(
        &self,
        params: PeerDelegateParams,
    ) -> Result<PeerTaskResult, DaemonApplicationError> {
        let key = match params.idempotency_key {
            Some(key) if koteli_protocol::valid_idempotency_key(&key) => key,
            Some(key) => {
                return Err(DaemonApplicationError::InvalidInput(format!(
                    "{key:?} is not an idempotency key: 1 to 128 characters of A-Z a-z 0-9 . _ : -"
                )));
            }
            None => format!("delegate-{}", uuid::Uuid::now_v7()),
        };
        let body = serde_json::to_value(&params.body)
            .map_err(|error| DaemonApplicationError::Internal(error.to_string()))?;
        let mut resent = false;
        let (peer, answer) = loop {
            let (peer, mut client) = self.connect(&params.peer).await?;
            // WHY signed again on a resend: the first nonce was seen; the
            // key, not the signature, makes the resend run once.
            let node = self.node.signing()?;
            let request = PeerRequest::sign(&node, &peer.node_id, body.clone(), chrono::Utc::now());
            let request = serde_json::to_value(&request)
                .map_err(|error| DaemonApplicationError::Internal(error.to_string()))?;
            info!(peer = %peer.name, %key, resent, "asking a peer to run a task");
            match client.peer_run_task_keyed(request, &key).await {
                Ok(answer) => break (peer, answer),
                Err(
                    koteli_client::ClientError::Io(_)
                    | koteli_client::ClientError::ConnectionClosed,
                ) if !resent => {
                    warn!(peer = %peer.name, %key, "the peer's connection dropped before it answered; resending once with the same key");
                    resent = true;
                }
                Err(error) => return Err(peer_error(&peer.name, error)),
            }
        };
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

/// The peer `name`'s answer `error`, in the category the peer gave it.
///
/// WHY kept: the asker's exit and message must say whether the peer refused
/// (permission), has no such thing (not found), or was given bad input,
/// rather than a bare internal failure.
fn peer_error(name: &str, error: koteli_client::ClientError) -> DaemonApplicationError {
    use koteli_protocol::ProtocolErrorCode;
    let message = format!("peer {name}: {error}");
    match &error {
        koteli_client::ClientError::Daemon {
            code: Some(code), ..
        } => match code {
            ProtocolErrorCode::PermissionDenied => {
                DaemonApplicationError::PermissionDenied(message)
            }
            ProtocolErrorCode::NotFound => DaemonApplicationError::NotFound(message),
            ProtocolErrorCode::InvalidRequest => DaemonApplicationError::InvalidInput(message),
            _ => DaemonApplicationError::Internal(message),
        },
        _ => DaemonApplicationError::Internal(message),
    }
}

/// The ids of the tasks the peer node `from` asked for (session
/// `peer:<from>`) and every sub-task under them, among `tasks`.
pub(crate) fn asked_tasks(
    tasks: &[koteli_protocol::TaskSummary],
    from: &str,
) -> std::collections::HashSet<String> {
    let session = format!("peer:{from}");
    let mut ours: std::collections::HashSet<String> = tasks
        .iter()
        .filter(|task| task.session.as_deref() == Some(session.as_str()))
        .map(|task| task.id.clone())
        .collect();
    // WHY repeated: a split task's steps have its id as their parent, and
    // their own steps theirs.
    loop {
        let before = ours.len();
        for task in tasks {
            if task
                .parent_id
                .as_ref()
                .is_some_and(|parent| ours.contains(parent))
            {
                ours.insert(task.id.clone());
            }
        }
        if ours.len() == before {
            return ours;
        }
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
    fn a_peer_reads_its_own_tasks_and_their_steps_only() {
        let summary = |id: &str, session: Option<&str>, parent: Option<&str>| {
            let mut task: koteli_protocol::TaskSummary =
                serde_json::from_value(serde_json::json!({
                    "id": id, "description": "d", "kind": "implement", "state": "Merged",
                    "created_at": "2026-11-27T00:00:00Z"
                }))
                .unwrap();
            task.session = session.map(str::to_owned);
            task.parent_id = parent.map(str::to_owned);
            task
        };
        let tasks = vec![
            summary("t1", Some("peer:node-a"), None),
            summary("t1-step", None, Some("t1")),
            summary("t1-step-step", None, Some("t1-step")),
            summary("t2", Some("peer:node-x"), None),
            summary("t3", Some("chat-1"), None),
        ];

        let ours = asked_tasks(&tasks, "node-a");

        let mut ours: Vec<&str> = ours.iter().map(String::as_str).collect();
        ours.sort_unstable();
        assert_eq!(ours, ["t1", "t1-step", "t1-step-step"]);
    }

    #[test]
    fn a_peer_s_refusal_keeps_its_category() {
        let daemon = |code| koteli_client::ClientError::Daemon {
            code: Some(code),
            message: "m".into(),
        };
        use koteli_protocol::ProtocolErrorCode as Code;
        assert!(matches!(
            peer_error("b", daemon(Code::PermissionDenied)),
            DaemonApplicationError::PermissionDenied(message) if message.starts_with("peer b: ")
        ));
        assert!(matches!(
            peer_error("b", daemon(Code::NotFound)),
            DaemonApplicationError::NotFound(_)
        ));
        assert!(matches!(
            peer_error("b", daemon(Code::InvalidRequest)),
            DaemonApplicationError::InvalidInput(_)
        ));
        assert!(matches!(
            peer_error("b", daemon(Code::Internal)),
            DaemonApplicationError::Internal(_)
        ));
    }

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
