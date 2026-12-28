mod chat;
mod client_token;
mod conversation;
mod dispatch;
mod response;
mod session;
mod subscription;
mod workspace;

use std::sync::Arc;
use std::time::Duration;

use koteli_application::daemon::DaemonApplication;
use koteli_protocol::frame as transport;
use koteli_protocol::{
    AuthenticateParams, AuthenticateResult, CLIENT_TOKEN_PREFIX, ProtocolErrorCode,
    RequestEnvelope, ResponseEnvelope, RpcMethod,
};
use tokio::io::BufReader;
use tokio::net::TcpStream;
use tokio::sync::{Mutex, watch};
use tracing::{debug, info, warn};

use self::response::{
    into_response, method_not_found_response, reply, send_message, serialized_response,
    unsupported_version_response,
};
use self::subscription::SubscriptionSet;
use crate::auth::Authenticator;
use crate::client_tokens::{ClientIdentity, ClientTokenCheck, now_unix_ms};
use crate::waiting::WaitingSlot;

/// The writing half of a connection, plain TCP or TLS.
pub(crate) type SharedWriter = Arc<Mutex<Box<dyn tokio::io::AsyncWrite + Send + Unpin>>>;

/// Dispatch as the HTTP API's tests call it, with the `http` label.
#[cfg(test)]
pub(crate) async fn dispatch_request(
    request: &RequestEnvelope,
    state: &DaemonApplication,
) -> ResponseEnvelope {
    match request.method.parse() {
        Ok(method) => dispatch::dispatch(method, request, state, "http").await,
        Err(_) => method_not_found_response(request),
    }
}

/// A label for the next connection, which chat events name as the client
/// that sent a message or answered a prompt (ADR-0015 Decision 5).
///
/// WHY a counter: it tells two clients on one conversation apart without
/// naming anyone; a remote session would take the label from its token.
fn next_client_label() -> String {
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
    format!(
        "client-{}",
        NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
    )
}

/// How long a new connection has to authenticate before it is closed.
///
/// WHY: a peer that never authenticates must not hold a connection (and a
/// partly received frame of up to `MAX_FRAME_BYTES`) open indefinitely.
const AUTHENTICATION_DEADLINE: Duration = Duration::from_secs(10);

/// How often a client-token connection re-checks that its token still exists
/// and has not expired.
///
/// WHY a period: a revoke through another of the user's daemons reaches this
/// one only through the shared file; a revoke here wakes connections at once.
const REVALIDATE_EVERY: Duration = Duration::from_secs(2);

/// Serve one TCP client until it disconnects or daemon shutdown is requested.
///
/// The first request must authenticate with the per-start token or a client
/// token, within [`AUTHENTICATION_DEADLINE`]; see [`authenticate`]. Until it
/// does, the connection holds `waiting`, and is closed if a newer connection
/// evicts it. A client-token connection closes when its token is revoked or
/// expires.
pub async fn handle_connection(
    stream: TcpStream,
    state: Arc<DaemonApplication>,
    authenticator: Authenticator,
    shutdown: watch::Receiver<bool>,
    waiting: WaitingSlot,
) {
    let authenticate_by = tokio::time::Instant::now() + AUTHENTICATION_DEADLINE;
    serve_connection(
        stream,
        state,
        authenticator,
        shutdown,
        authenticate_by,
        waiting,
    )
    .await;
}

/// Serve one client of the remote TLS listener (ADR-0016 Decision 4).
///
/// The TLS handshake and the first `authenticate` share one
/// [`AUTHENTICATION_DEADLINE`], and the connection holds `waiting` until it
/// authenticates, so a peer that stalls in the handshake is bounded like one
/// that never authenticates. `authenticator` accepts client tokens only.
pub async fn handle_remote_connection(
    stream: TcpStream,
    acceptor: tokio_rustls::TlsAcceptor,
    state: Arc<DaemonApplication>,
    authenticator: Authenticator,
    mut shutdown: watch::Receiver<bool>,
    mut waiting: WaitingSlot,
) {
    let authenticate_by = tokio::time::Instant::now() + AUTHENTICATION_DEADLINE;
    let tls = tokio::select! {
        () = crate::shutdown::requested(&mut shutdown) => return,
        () = tokio::time::sleep_until(authenticate_by) => {
            warn!("closing remote connection that did not finish TLS in time");
            return;
        }
        () = waiting.evicted() => return,
        accepted = acceptor.accept(stream) => match accepted {
            Ok(tls) => tls,
            Err(error) => {
                warn!("remote TLS handshake failed: {error}");
                return;
            }
        },
    };
    serve_connection(
        tls,
        state,
        authenticator,
        shutdown,
        authenticate_by,
        waiting,
    )
    .await;
}

/// What a connection authenticated with.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Credential {
    /// The per-start token, read from the daemon user's token file.
    Daemon,
    /// A client token (ADR-0016).
    Client(ClientIdentity),
}

async fn serve_connection<S>(
    stream: S,
    state: Arc<DaemonApplication>,
    authenticator: Authenticator,
    mut shutdown: watch::Receiver<bool>,
    authenticate_by: tokio::time::Instant,
    mut waiting: WaitingSlot,
) where
    S: tokio::io::AsyncRead + tokio::io::AsyncWrite + Send + Unpin + 'static,
{
    let mut credential: Option<Credential> = None;
    // Held while the connection lives: one of the remote listener's slots.
    let mut _remote_slot: Option<crate::auth::RemoteSlot> = None;
    let (reader, writer) = tokio::io::split(stream);
    let writer: SharedWriter = Arc::new(Mutex::new(Box::new(writer)));
    let mut reader = BufReader::new(reader);
    let mut subscriptions = SubscriptionSet::new();
    let mut client = next_client_label();
    let mut revocations = authenticator.clients().revocations();

    loop {
        let authenticated = credential.is_some();
        // WHY: level-based `requested()` covers prior request + dropped
        // sender, so the borrow/changed pair collapses to one branch.
        subscriptions.reap_finished().await;
        let frame = tokio::select! {
            () = crate::shutdown::requested(&mut shutdown) => {
                info!("closing client connection for daemon shutdown");
                break;
            }
            () = tokio::time::sleep_until(authenticate_by), if !authenticated => {
                warn!("closing client connection that did not authenticate in time");
                break;
            }
            // Logged once a minute by the waiting set, not per connection: a
            // flood would otherwise flood the log.
            () = waiting.evicted(), if !authenticated => break,
            () = access_lost(credential.as_ref(), &authenticator, &mut revocations) => {
                info!(client = %client, "closing connection: its client token was revoked or expired");
                break;
            }
            frame = transport::recv_frame(&mut reader) => frame,
        };

        let value = match frame {
            Ok(Some(value)) => value,
            Ok(None) => {
                debug!("client disconnected");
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
                // WHY close before authentication: an unauthenticated peer
                // gets one answer, whatever it sent, so it cannot use the
                // socket to probe the protocol.
                if send_message(&writer, &response).await.is_err() || !authenticated {
                    break;
                }
                continue;
            }
        };
        if let Some(response) = unsupported_version_response(&request) {
            if send_message(&writer, &response).await.is_err() || !authenticated {
                break;
            }
            continue;
        }

        let Some(current) = credential.clone() else {
            match authenticate(&request, &authenticator) {
                Authentication::Accepted(response, accepted, slot) => {
                    _remote_slot = slot;
                    // WHY the token's name: chat events name the client that
                    // sent a message or answered a prompt (ADR-0016 Decision 5).
                    if let Credential::Client(identity) = &accepted {
                        info!(client = %identity.label, "client authenticated with a client token");
                        client = identity.label.clone();
                    }
                    credential = Some(accepted);
                    waiting.release();
                    if send_message(&writer, &response).await.is_err() {
                        break;
                    }
                    continue;
                }
                Authentication::Refused(response) => {
                    // WHY close: an unauthenticated peer gets one answer, so
                    // it cannot use the socket to probe the API.
                    let _ = send_message(&writer, &response).await;
                    warn!("closing unauthenticated client connection");
                    break;
                }
            }
        };

        // WHY race the request: a chat stream or attach can run for a whole
        // turn; a revoked token must not keep following it, and daemon
        // shutdown must not wait out the listener's drain deadline and abort
        // the connection before its subscriptions are shut down.
        let keep_serving = tokio::select! {
            () = crate::shutdown::requested(&mut shutdown) => {
                info!("closing client connection for daemon shutdown");
                false
            }
            keep = serve_request(
                &request,
                &state,
                &mut subscriptions,
                &writer,
                &client,
                &current,
                &authenticator,
            ) => keep,
            () = access_lost(Some(&current), &authenticator, &mut revocations) => {
                info!(client = %client, "closing connection: its client token was revoked or expired");
                false
            }
        };
        if !keep_serving {
            break;
        }
    }

    subscriptions.shutdown().await;
}

/// Answer one authenticated request; `false` when the connection must close.
async fn serve_request(
    request: &RequestEnvelope,
    state: &DaemonApplication,
    subscriptions: &mut SubscriptionSet,
    writer: &SharedWriter,
    client: &str,
    credential: &Credential,
    authenticator: &Authenticator,
) -> bool {
    let Ok(method) = request.method.parse::<RpcMethod>() else {
        return send_message(writer, &method_not_found_response(request))
            .await
            .is_ok();
    };
    // WHY before routing: a repeat of a keyed request is answered with the
    // first one's response and never runs again (I-059 S4a).
    let ticket = match idempotent_begin(method, request, state, credential).await {
        Ok(ticket) => ticket,
        Err(response) => return send_message(writer, &response).await.is_ok(),
    };
    session::note_legacy_call(method, client);
    let response = match method {
        RpcMethod::Subscribe => {
            let (response, prepared) = match subscriptions.prepare(request, state.events()).await {
                Ok(prepared) => prepared,
                Err(response) => return send_message(writer, &response).await.is_ok(),
            };
            if send_message(writer, &response).await.is_err() {
                return false;
            }
            subscriptions.activate(prepared, writer.clone());
            return true;
        }
        RpcMethod::Unsubscribe => into_response(subscriptions.unsubscribe(request).await),
        RpcMethod::ChatCompletionStream => {
            into_response(chat::complete_stream(request, state.chat(), writer).await)
        }
        // WHY here: the answer streams on this connection as it is made.
        RpcMethod::SessionSideQuestion => {
            into_response(chat::side_question(request, state.chat(), writer).await)
        }
        RpcMethod::ChatSessionAttach => {
            into_response(chat::attach_session(request, state.chat(), writer, false).await)
        }
        method if koteli_protocol::session_wire::is_session_method(method) => {
            session::respond(method, request, state, writer, client).await
        }
        // WHY here: these names' handlers now take the `session.*` shape,
        // so the old shape is renamed in and out around them.
        method if koteli_protocol::session_wire::request_is_session_shaped(method) => {
            session::respond_legacy(method, request, state, client).await
        }
        RpcMethod::ClientTokenIssue | RpcMethod::ClientTokenList | RpcMethod::ClientTokenRevoke => {
            client_token::respond(
                method,
                request,
                credential,
                authenticator.clients(),
                authenticator.remote_listener(),
                state,
            )
        }
        // WHY here: whether the caller is a peer is its client token's label,
        // which only this handler knows (I-059 S2).
        RpcMethod::PeerRunTask | RpcMethod::PeerTask | RpcMethod::PeerEvents => {
            let label = match credential {
                Credential::Client(identity) => Some(identity.label.as_str()),
                Credential::Daemon => None,
            };
            peer_request(method, request, state, label).await
        }
        method => dispatch::dispatch(method, request, state, client).await,
    };
    if let Some(ticket) = ticket {
        // WHY only a success is kept: a failed request may run again.
        ticket.finish(response.result.clone().filter(|_| response.error.is_none()));
    }
    send_message(writer, &response).await.is_ok()
}

/// The methods whose repeats an idempotency key answers here;
/// `peer.run_task` answers its own, once the request is verified.
const IDEMPOTENT_METHODS: [RpcMethod; 4] = [
    RpcMethod::ChatAgentStart,
    RpcMethod::ConversationSend,
    RpcMethod::SessionImport,
    RpcMethod::SessionSend,
];

/// For a keyed request to an idempotent method: the ticket to run it, or the
/// response to send instead (the kept answer, or an invalid key's refusal).
async fn idempotent_begin(
    method: RpcMethod,
    request: &RequestEnvelope,
    state: &DaemonApplication,
    credential: &Credential,
) -> Result<Option<koteli_application::idempotency::Ticket>, Box<ResponseEnvelope>> {
    let Some(key) = request.idempotency_key.as_deref() else {
        return Ok(None);
    };
    if !IDEMPOTENT_METHODS.contains(&method) {
        return Ok(None);
    }
    if !koteli_protocol::valid_idempotency_key(key) {
        return Err(Box::new(ResponseEnvelope::coded_err(
            request.id,
            ProtocolErrorCode::InvalidRequest,
            "invalid idempotency_key: 1 to 128 characters of A-Z a-z 0-9 . _ : -".to_owned(),
        )));
    }
    let scope = match credential {
        Credential::Client(identity) => identity.label.as_str(),
        Credential::Daemon => "daemon",
    };
    match state.idempotency().begin(scope, method.as_str(), key).await {
        koteli_application::idempotency::Begin::Answered(result) => {
            info!(%method, scope, "a keyed request was answered from its first run");
            Err(Box::new(ResponseEnvelope::ok(request.id, result)))
        }
        koteli_application::idempotency::Begin::Run(ticket) => Ok(Some(ticket)),
    }
}

/// Completes when a client-token connection's token was revoked or expired;
/// never for the per-start token or before authentication.
async fn access_lost(
    credential: Option<&Credential>,
    authenticator: &Authenticator,
    revocations: &mut watch::Receiver<u64>,
) {
    let Some(Credential::Client(identity)) = credential else {
        return std::future::pending().await;
    };
    loop {
        tokio::select! {
            () = tokio::time::sleep(REVALIDATE_EVERY) => {}
            changed = revocations.changed() => {
                // WHY pending: the store outlives every connection, so a
                // closed channel only means no revoke can come through it;
                // the periodic check still runs.
                if changed.is_err() {
                    tokio::time::sleep(REVALIDATE_EVERY).await;
                }
            }
        }
        if !authenticator
            .clients()
            .still_valid(&identity.id, now_unix_ms())
        {
            return;
        }
    }
}

/// Answer a peer's signed `method` request on a connection whose client
/// token is labelled `label` (I-059).
async fn peer_request(
    method: RpcMethod,
    request: &RequestEnvelope,
    state: &DaemonApplication,
    label: Option<&str>,
) -> ResponseEnvelope {
    let params: koteli_protocol::PeerRunTaskParams =
        match serde_json::from_value(request.params.clone()) {
            Ok(params) => params,
            Err(error) => {
                return ResponseEnvelope::coded_err(
                    request.id,
                    ProtocolErrorCode::InvalidRequest,
                    format!("invalid `{method}` parameters: {error}"),
                );
            }
        };
    match method {
        RpcMethod::PeerRunTask => {
            let key = request.idempotency_key.as_deref();
            reply(
                request.id,
                state.peer_run_task(label, params.request, key).await,
            )
        }
        RpcMethod::PeerTask => reply(
            request.id,
            state.peer_read_task(label, params.request).await,
        ),
        _ => reply(
            request.id,
            state.peer_read_events(label, params.request).await,
        ),
    }
}

/// Check a connection's first request: it must be `authenticate` carrying
/// the daemon's per-start token or a client token.
///
/// WHY: the daemon runs model-written code for its callers, and loopback
/// admits every local user and process; the token file is readable by the
/// daemon's user only, and a client token was handed out by that user.
fn authenticate(request: &RequestEnvelope, authenticator: &Authenticator) -> Authentication {
    let denied = |message: &str| {
        Authentication::Refused(ResponseEnvelope::coded_err(
            request.id,
            ProtocolErrorCode::PermissionDenied,
            message,
        ))
    };
    if request.method != RpcMethod::Authenticate.as_str() {
        return denied(
            "authentication required: send `authenticate` first with the token in \
             ~/.koteli/auth/<port>.token (clients older than this daemon cannot; upgrade them)",
        );
    }
    let Ok(params) = serde_json::from_value::<AuthenticateParams>(request.params.clone()) else {
        return denied("invalid `authenticate` parameters");
    };
    let credential = if authenticator
        .token()
        .is_some_and(|token| token.matches(&params.token))
    {
        Credential::Daemon
    } else if params.token.starts_with(CLIENT_TOKEN_PREFIX) {
        match authenticator
            .clients()
            .authenticate(&params.token, now_unix_ms())
        {
            ClientTokenCheck::Accepted(identity) => Credential::Client(identity),
            ClientTokenCheck::Expired => {
                return denied(
                    "client token expired: pair again with `koteli-cli pair` on the daemon's machine",
                );
            }
            ClientTokenCheck::Refused => return denied("invalid daemon token"),
        }
    } else if authenticator.token().is_none() {
        // WHY say so: on the remote listener the per-start token is refused
        // even when right; it never leaves the daemon's machine.
        return denied("this listener takes client tokens only: issue one with `koteli-cli pair`");
    } else {
        return denied("invalid daemon token");
    };
    // WHY after the token check: a stranger must not learn the cap, and a
    // refused peer must not hold a slot.
    let slot = match (authenticator.remote_slots(), &credential) {
        (Some(slots), Credential::Client(identity)) => match slots.acquire(&identity.id) {
            Some(slot) => Some(slot),
            None => {
                return denied(&format!(
                    "this daemon allows {} remote clients at once (`[remote] max_clients`); \
                     another client token must disconnect first",
                    slots.capacity()
                ));
            }
        },
        _ => None,
    };
    let result = AuthenticateResult {
        authenticated: true,
    };
    Authentication::Accepted(serialized_response(request.id, result), credential, slot)
}

/// The answer to a connection's first request.
enum Authentication {
    /// Serve the connection as `Credential`, holding a remote slot if the
    /// listener has a cap.
    Accepted(
        ResponseEnvelope,
        Credential,
        Option<crate::auth::RemoteSlot>,
    ),
    /// Answer once, then close the connection.
    Refused(ResponseEnvelope),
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
    use crate::waiting::{ListenerKind, WaitingConnections};

    /// A slot in a set of its own, which nothing else can fill.
    fn slot() -> WaitingSlot {
        WaitingConnections::new(ListenerKind::Tcp, 1).admit()
    }

    /// Every `session.*` method answers over a connection, naming the
    /// session `session_id` and its run `run_id`; the old spelling still
    /// answers in its old shape.
    #[tokio::test]
    async fn the_session_spelling_answers_every_session_method() {
        let (project, _runtime, application) = test_support::daemon().await;
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let (_shutdown_tx, shutdown_rx) = watch::channel(false);
        let server_application = application.clone();
        let _server = tokio::spawn(async move {
            while let Ok((stream, _)) = listener.accept().await {
                tokio::spawn(handle_connection(
                    stream,
                    server_application.clone(),
                    test_support::authenticator(),
                    shutdown_rx.clone(),
                    slot(),
                ));
            }
        });
        let mut stream = TcpStream::connect(address).await.unwrap();
        test_support::authenticate(&mut stream).await;
        let mut next_id = 10;
        // The response to one request, and the delta frames sent before it.
        let mut ask = async |method: &str, params: serde_json::Value, key: Option<&str>| {
            next_id += 1;
            let mut request = RequestEnvelope::new(next_id, method, params);
            request.idempotency_key = key.map(str::to_owned);
            frame::send_frame(&mut stream, &request).await.unwrap();
            let mut frames = Vec::new();
            loop {
                let value = frame::recv_frame(&mut stream).await.unwrap().unwrap();
                if value.get("request_id").is_some() {
                    frames.push(value);
                    continue;
                }
                let answer: ResponseEnvelope = serde_json::from_value(value).unwrap();
                return (answer, frames);
            }
        };
        let ok = |(answer, _): (ResponseEnvelope, Vec<serde_json::Value>)| {
            assert!(answer.error.is_none(), "{:?}", answer.error);
            answer.result.unwrap()
        };
        let json = |value| -> serde_json::Value { value };

        let created = ok(ask("session.create", serde_json::Value::Null, None).await);
        let id = created["session_id"].as_str().unwrap().to_owned();
        assert!(created.get("conversation_id").is_none(), "{created}");
        let send = json(serde_json::json!({
            "session_id": id,
            "root": project.path(),
            "messages": [{"role": "user", "content": "once"}],
        }));
        let started = ok(ask("session.send", send.clone(), Some("send-1")).await);
        let run = started["run_id"].as_str().unwrap().to_owned();
        let (attached, frames) = ask(
            "session.attach",
            serde_json::json!({"session_id": id, "cursor": 0}),
            None,
        )
        .await;
        let repeat = ok(ask("session.send", send, Some("send-1")).await);
        let listed = ok(ask("session.list", serde_json::Value::Null, None).await);
        let page = ok(ask(
            "session.messages",
            serde_json::json!({"session_id": id}),
            None,
        )
        .await);
        let renamed = ok(ask(
            "session.rename",
            serde_json::json!({"session_id": id, "title": "S2"}),
            None,
        )
        .await);
        let permitted = ok(ask(
            "session.permissions",
            serde_json::json!({"session_id": id, "destructive_allowed": true}),
            None,
        )
        .await);
        let newest = ok(ask("session.run", serde_json::json!({"session_id": id}), None).await);
        let by_run = ok(ask("session.run", serde_json::json!({"run_id": run}), None).await);
        let confirmed = ok(ask(
            "session.confirm",
            serde_json::json!({"session_id": id, "confirmation_id": "none",
                "action": {"action": "allow_once"}}),
            None,
        )
        .await);
        let cancelled = ok(ask(
            "session.cancel",
            serde_json::json!({"session_id": id}),
            None,
        )
        .await);
        let undone = ask(
            "session.undo",
            serde_json::json!({"session_id": id, "run_id": run}),
            None,
        )
        .await;
        let old = ok(ask("conversation.list", serde_json::Value::Null, None).await);
        let (nameless, _) = ask("session.attach", serde_json::json!({"cursor": 0}), None).await;
        let deleted = ok(ask(
            "session.delete",
            serde_json::json!({"session_id": id}),
            None,
        )
        .await);
        let (gone, _) = ask(
            "session.messages",
            serde_json::json!({"session_id": id}),
            None,
        )
        .await;

        assert!(attached.error.is_none(), "{:?}", attached.error);
        assert!(!frames.is_empty(), "the run's deltas stream");
        for frame in &frames {
            assert_eq!(frame["run_id"], run.as_str(), "{frame}");
            assert!(frame.get("session_id").is_none(), "{frame}");
        }
        assert_eq!(
            repeat["run_id"],
            run.as_str(),
            "a keyed repeat gets the first run"
        );
        assert_eq!(listed["sessions"][0]["session_id"], id.as_str());
        assert!(listed.get("conversations").is_none(), "{listed}");
        assert_eq!(page["summary"]["session_id"], id.as_str());
        assert_eq!(page["summary"]["message_count"], 2);
        assert_eq!(renamed["title"], "S2");
        assert_eq!(permitted["destructive_allowed"], true);
        assert_eq!(
            (newest["session_id"].as_str(), newest["run_id"].as_str()),
            (Some(id.as_str()), Some(run.as_str()))
        );
        assert_eq!(by_run["run_id"], run.as_str());
        assert_eq!(confirmed["delivered"], false, "nothing waits on that id");
        assert_eq!(cancelled["cancelled"], false, "the run already ended");
        assert!(undone.0.error.is_none(), "{:?}", undone.0.error);
        assert_eq!(
            old["conversations"][0]["conversation_id"],
            id.as_str(),
            "the old shape"
        );
        assert_eq!(nameless.error_code, Some(ProtocolErrorCode::InvalidRequest));
        assert_eq!(deleted["deleted"], true);
        assert_eq!(gone.error_code, Some(ProtocolErrorCode::NotFound));
    }

    /// A stream runs for a whole turn: daemon shutdown must close its
    /// connection, not wait out the listener's drain deadline and abort it.
    #[tokio::test]
    async fn shutdown_closes_a_connection_whose_request_is_still_running() {
        let silent_model = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base_url = format!("http://{}", silent_model.local_addr().unwrap());
        let _model = tokio::spawn(async move {
            let mut held = Vec::new();
            while let Ok((stream, _)) = silent_model.accept().await {
                held.push(stream);
            }
        });
        let (_project, runtime, application) =
            test_support::daemon_with(koteli_application::daemon::DaemonConfigOverrides {
                llm_provider: Some("stub".into()),
                llm_base_url: Some(base_url),
                llm_model: Some("stub".into()),
                llm_api_key: Some("stub-key".into()),
                ..Default::default()
            })
            .await;
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let (shutdown_tx, shutdown_rx) = watch::channel(false);
        let connection = tokio::spawn(async move {
            let (stream, _) = listener.accept().await.unwrap();
            handle_connection(
                stream,
                application,
                test_support::authenticator(),
                shutdown_rx,
                slot(),
            )
            .await;
        });
        let mut client = TcpStream::connect(address).await.unwrap();
        test_support::authenticate(&mut client).await;
        let params = ChatCompletionParams {
            profile_name: None,
            messages: vec![ChatMessage::user("hello")],
            system_prompt: None,
            tools: Vec::new(),
            request_context: LlmRequestContext::default(),
        };
        frame::send_frame(
            &mut client,
            &RequestEnvelope::new(
                7,
                RpcMethod::ChatCompletionStream.to_string(),
                serde_json::to_value(params).unwrap(),
            ),
        )
        .await
        .unwrap();
        // The stream is waiting on the model, not finished.
        let early =
            tokio::time::timeout(Duration::from_millis(300), frame::recv_frame(&mut client));
        assert!(early.await.is_err(), "the stream ended before shutdown");

        shutdown_tx.send(true).unwrap();
        let closed = tokio::time::timeout(Duration::from_secs(1), connection).await;
        assert!(
            matches!(closed, Ok(Ok(()))),
            "the connection outlived a shutdown request"
        );
        runtime.shutdown().await.unwrap();
    }

    #[tokio::test]
    async fn a_keyed_conversation_send_runs_once_and_a_bad_key_is_refused() {
        let (project, _runtime, application) = test_support::daemon().await;
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let (_shutdown_tx, shutdown_rx) = watch::channel(false);
        let server_application = application.clone();
        let _server = tokio::spawn(async move {
            while let Ok((stream, _)) = listener.accept().await {
                tokio::spawn(handle_connection(
                    stream,
                    server_application.clone(),
                    test_support::authenticator(),
                    shutdown_rx.clone(),
                    slot(),
                ));
            }
        });
        let mut stream = TcpStream::connect(address).await.unwrap();
        test_support::authenticate(&mut stream).await;
        let mut next_id = 10;
        let mut ask = async |method: RpcMethod, params: serde_json::Value, key: Option<&str>| {
            next_id += 1;
            let mut request = RequestEnvelope::new(next_id, method.to_string(), params);
            request.idempotency_key = key.map(str::to_owned);
            frame::send_frame(&mut stream, &request).await.unwrap();
            let answer: ResponseEnvelope =
                serde_json::from_value(frame::recv_frame(&mut stream).await.unwrap().unwrap())
                    .unwrap();
            answer
        };
        let created = ask(RpcMethod::ConversationCreate, serde_json::Value::Null, None).await;
        let id = created.result.unwrap()["conversation_id"]
            .as_str()
            .unwrap()
            .to_owned();
        let send = serde_json::json!({
            "conversation_id": id,
            "root": project.path(),
            "messages": [{"role": "user", "content": "once"}],
        });

        let first = ask(RpcMethod::ConversationSend, send.clone(), Some("send-1")).await;
        let session = first.result.clone().expect("the first send runs")["session_id"].clone();
        let (output, _deltas) = tokio::sync::mpsc::channel(1024);
        application
            .chat()
            .attach_session(session.as_str().unwrap(), 0, output)
            .await
            .unwrap();
        let repeat = ask(RpcMethod::ConversationSend, send.clone(), Some("send-1")).await;
        let bad = ask(RpcMethod::ConversationSend, send, Some("not a key")).await;
        let page = ask(
            RpcMethod::ConversationGet,
            serde_json::json!({"conversation_id": id}),
            None,
        )
        .await;

        assert_eq!(
            repeat.result.unwrap()["session_id"],
            session,
            "the repeat gets the first answer"
        );
        assert_eq!(
            page.result.unwrap()["summary"]["message_count"].as_u64(),
            Some(2),
            "one turn ran: the user's message and the reply"
        );
        assert_eq!(
            bad.error_code,
            Some(ProtocolErrorCode::InvalidRequest),
            "{:?}",
            bad.error
        );
    }

    #[tokio::test]
    async fn a_newer_connection_evicts_the_oldest_waiting_one_but_never_an_authenticated_one() {
        let (_project_root, _runtime, application) = test_support::daemon().await;
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let (_shutdown_tx, shutdown_rx) = watch::channel(false);
        let waiting = WaitingConnections::new(ListenerKind::Tcp, 1);
        let set = waiting.clone();
        let _server = tokio::spawn(async move {
            while let Ok((stream, _)) = listener.accept().await {
                tokio::spawn(handle_connection(
                    stream,
                    application.clone(),
                    test_support::authenticator(),
                    shutdown_rx.clone(),
                    set.admit(),
                ));
            }
        });
        async fn closed(client: &mut TcpStream) -> bool {
            let next = tokio::time::timeout(Duration::from_secs(2), frame::recv_frame(client));
            matches!(next.await, Ok(Ok(None) | Err(_)))
        }
        async fn wait_for(waiting: &WaitingConnections, count: usize) {
            for _ in 0..200 {
                if waiting.waiting() == count {
                    return;
                }
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
            panic!("expected {count} waiting, have {}", waiting.waiting());
        }

        let mut authenticated = TcpStream::connect(address).await.unwrap();
        test_support::authenticate(&mut authenticated).await;
        let mut idle = TcpStream::connect(address).await.unwrap();
        wait_for(&waiting, 1).await;

        let _newer = TcpStream::connect(address).await.unwrap();

        assert!(closed(&mut idle).await, "the oldest waiting peer is closed");
        wait_for(&waiting, 1).await;
        assert_eq!(waiting.evicted(), 1);
        let status = RequestEnvelope::new(
            1,
            RpcMethod::DaemonStatus.to_string(),
            serde_json::Value::Null,
        );
        frame::send_frame(&mut authenticated, &status)
            .await
            .unwrap();
        let answer: ResponseEnvelope = serde_json::from_value(
            frame::recv_frame(&mut authenticated)
                .await
                .unwrap()
                .unwrap(),
        )
        .unwrap();
        assert!(
            answer.error.is_none(),
            "the authenticated client still works"
        );
    }

    #[tokio::test]
    async fn unauthenticated_peers_get_one_answer_and_a_deadline() {
        let (_project_root, runtime, application) = test_support::daemon().await;
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let (_shutdown_tx, shutdown_rx) = watch::channel(false);
        let server = tokio::spawn(async move {
            while let Ok((stream, _)) = listener.accept().await {
                tokio::spawn(serve_connection(
                    stream,
                    application.clone(),
                    test_support::authenticator(),
                    shutdown_rx.clone(),
                    tokio::time::Instant::now() + Duration::from_millis(200),
                    slot(),
                ));
            }
        });
        async fn answer(client: &mut TcpStream) -> ResponseEnvelope {
            serde_json::from_value(frame::recv_frame(client).await.unwrap().unwrap()).unwrap()
        }
        async fn closed(client: &mut TcpStream) -> bool {
            let next = tokio::time::timeout(Duration::from_secs(2), frame::recv_frame(client));
            matches!(next.await, Ok(Ok(None) | Err(_)))
        }

        // A malformed request before authentication: one answer, then closed.
        let mut client = TcpStream::connect(address).await.unwrap();
        frame::send_frame(&mut client, &serde_json::json!({ "not": "an envelope" }))
            .await
            .unwrap();
        assert_eq!(
            answer(&mut client).await.error_code,
            Some(ProtocolErrorCode::InvalidRequest)
        );
        assert!(closed(&mut client).await);

        // A silent peer is closed once the deadline passes.
        let mut silent = TcpStream::connect(address).await.unwrap();
        assert!(closed(&mut silent).await);

        // Authenticated in time: the deadline no longer applies, and a
        // malformed request is answered without closing the connection.
        let mut client = TcpStream::connect(address).await.unwrap();
        frame::send_frame(
            &mut client,
            &RequestEnvelope::new(
                0,
                RpcMethod::Authenticate.to_string(),
                serde_json::json!({ "token": test_support::TEST_TOKEN }),
            ),
        )
        .await
        .unwrap();
        assert!(answer(&mut client).await.error.is_none());
        tokio::time::sleep(Duration::from_millis(400)).await;
        frame::send_frame(&mut client, &serde_json::json!({ "not": "an envelope" }))
            .await
            .unwrap();
        assert_eq!(
            answer(&mut client).await.error_code,
            Some(ProtocolErrorCode::InvalidRequest)
        );
        let status = RequestEnvelope::new(
            1,
            RpcMethod::DaemonStatus.to_string(),
            serde_json::Value::Null,
        );
        frame::send_frame(&mut client, &status).await.unwrap();
        assert!(answer(&mut client).await.error.is_none());

        server.abort();
        runtime.shutdown().await.unwrap();
    }

    #[tokio::test]
    async fn connections_must_authenticate_before_anything_else() {
        let (_project_root, runtime, application) = test_support::daemon().await;
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let (shutdown_tx, shutdown_rx) = watch::channel(false);
        let server = tokio::spawn({
            let application = application.clone();
            async move {
                for _ in 0..3 {
                    let (stream, _) = listener.accept().await.unwrap();
                    handle_connection(
                        stream,
                        application.clone(),
                        test_support::authenticator(),
                        shutdown_rx.clone(),
                        slot(),
                    )
                    .await;
                }
            }
        });
        let status = RequestEnvelope::new(
            1,
            RpcMethod::DaemonStatus.to_string(),
            serde_json::Value::Null,
        );
        let authenticate = |token: &str| {
            RequestEnvelope::new(
                0,
                RpcMethod::Authenticate.to_string(),
                serde_json::json!({ "token": token }),
            )
        };
        let exchange = |requests: Vec<RequestEnvelope>| async move {
            let mut client = TcpStream::connect(address).await.unwrap();
            let mut responses = Vec::new();
            for request in requests {
                // WHY tolerate errors: once the daemon has closed a refused
                // connection, a further send or receive fails outright.
                if frame::send_frame(&mut client, &request).await.is_err() {
                    break;
                }
                match frame::recv_frame(&mut client).await {
                    Ok(Some(value)) => {
                        responses.push(serde_json::from_value::<ResponseEnvelope>(value).unwrap())
                    }
                    Ok(None) | Err(_) => break,
                }
            }
            // The daemon closes a refused connection after its one answer.
            // WHY a bound: a connection left open must fail the test, not hang it.
            let next = tokio::time::timeout(Duration::from_secs(2), frame::recv_frame(&mut client));
            let closed = matches!(next.await, Ok(Ok(None) | Err(_)));
            (responses, closed)
        };

        // No authentication: refused, then closed.
        let (responses, closed) = exchange(vec![status.clone()]).await;
        assert_eq!(
            responses[0].error_code,
            Some(ProtocolErrorCode::PermissionDenied)
        );
        assert!(closed);

        // A wrong token: refused, and the request after it never runs.
        let (responses, closed) = exchange(vec![authenticate("wrong"), status.clone()]).await;
        assert_eq!(responses.len(), 1);
        assert_eq!(
            responses[0].error_code,
            Some(ProtocolErrorCode::PermissionDenied)
        );
        assert!(closed);

        // The right token: accepted, and requests are served.
        let mut client = TcpStream::connect(address).await.unwrap();
        for request in [authenticate(test_support::TEST_TOKEN), status] {
            frame::send_frame(&mut client, &request).await.unwrap();
            let response: ResponseEnvelope =
                serde_json::from_value(frame::recv_frame(&mut client).await.unwrap().unwrap())
                    .unwrap();
            assert!(response.error.is_none(), "{:?}", response.error);
        }
        drop(client);

        shutdown_tx.send(true).unwrap();
        tokio::time::timeout(Duration::from_secs(2), server)
            .await
            .unwrap()
            .unwrap();
        runtime.shutdown().await.unwrap();
    }

    #[tokio::test]
    async fn a_client_token_connects_cannot_manage_tokens_and_closes_when_revoked() {
        let (_project_root, runtime, application) = test_support::daemon().await;
        let home = tempfile::tempdir().unwrap();
        let path = home.path().join("auth").join("clients.json");
        let authenticator =
            test_support::authenticator_with(crate::client_tokens::ClientTokens::new(Some(path)));
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let (shutdown_tx, shutdown_rx) = watch::channel(false);
        let server = tokio::spawn({
            let application = application.clone();
            let authenticator = authenticator.clone();
            async move {
                let mut connections = tokio::task::JoinSet::new();
                while let Ok((stream, _)) = listener.accept().await {
                    connections.spawn(handle_connection(
                        stream,
                        application.clone(),
                        authenticator.clone(),
                        shutdown_rx.clone(),
                        slot(),
                    ));
                }
            }
        });
        async fn call(
            client: &mut TcpStream,
            method: RpcMethod,
            params: serde_json::Value,
        ) -> Option<ResponseEnvelope> {
            let request = RequestEnvelope::new(7, method.to_string(), params);
            frame::send_frame(client, &request).await.ok()?;
            match frame::recv_frame(client).await {
                Ok(Some(value)) => Some(serde_json::from_value(value).unwrap()),
                _ => None,
            }
        }
        let authenticate = |token: String| serde_json::json!({ "token": token });

        // The per-start token issues a token.
        let mut admin = TcpStream::connect(address).await.unwrap();
        test_support::authenticate(&mut admin).await;
        let issued = call(
            &mut admin,
            RpcMethod::ClientTokenIssue,
            serde_json::json!({ "label": "laptop" }),
        )
        .await
        .unwrap();
        assert!(issued.error.is_none(), "{:?}", issued.error);
        let issued: koteli_protocol::ClientTokenIssueResult =
            serde_json::from_value(issued.result.unwrap()).unwrap();

        // The client token authenticates and is served.
        let mut remote = TcpStream::connect(address).await.unwrap();
        let accepted = call(
            &mut remote,
            RpcMethod::Authenticate,
            authenticate(issued.token.clone()),
        )
        .await
        .unwrap();
        assert!(accepted.error.is_none(), "{:?}", accepted.error);
        let status = call(
            &mut remote,
            RpcMethod::DaemonStatus,
            serde_json::Value::Null,
        )
        .await
        .unwrap();
        assert!(status.error.is_none(), "{:?}", status.error);

        // It cannot issue, list, or revoke tokens.
        for (method, params) in [
            (
                RpcMethod::ClientTokenIssue,
                serde_json::json!({ "label": "longer" }),
            ),
            (RpcMethod::ClientTokenList, serde_json::Value::Null),
            (
                RpcMethod::ClientTokenRevoke,
                serde_json::json!({ "label": "laptop" }),
            ),
        ] {
            let refused = call(&mut remote, method, params).await.unwrap();
            assert_eq!(
                refused.error_code,
                Some(ProtocolErrorCode::PermissionDenied),
                "{method}"
            );
        }

        // The listing shows when it was used, never the secret.
        let listed = call(
            &mut admin,
            RpcMethod::ClientTokenList,
            serde_json::Value::Null,
        )
        .await
        .unwrap();
        let listed_text = listed.result.as_ref().unwrap().to_string();
        assert!(
            listed_text.contains("last_used_at_unix_ms"),
            "{listed_text}"
        );
        assert!(!listed_text.contains(issued.token.rsplit('_').next().unwrap()));

        // Revoking closes the open connection at once, and the token is refused.
        let revoked = call(
            &mut admin,
            RpcMethod::ClientTokenRevoke,
            serde_json::json!({ "label": "laptop" }),
        )
        .await
        .unwrap();
        assert!(revoked.error.is_none(), "{:?}", revoked.error);
        let next = tokio::time::timeout(Duration::from_secs(1), frame::recv_frame(&mut remote));
        assert!(
            matches!(next.await, Ok(Ok(None) | Err(_))),
            "a revoked token's connection stays open"
        );
        let mut again = TcpStream::connect(address).await.unwrap();
        let refused = call(
            &mut again,
            RpcMethod::Authenticate,
            authenticate(issued.token),
        )
        .await
        .unwrap();
        assert_eq!(
            refused.error_code,
            Some(ProtocolErrorCode::PermissionDenied)
        );
        // The per-start connection is untouched.
        let status = call(&mut admin, RpcMethod::DaemonStatus, serde_json::Value::Null)
            .await
            .unwrap();
        assert!(status.error.is_none(), "{:?}", status.error);

        shutdown_tx.send(true).unwrap();
        server.abort();
        runtime.shutdown().await.unwrap();
    }

    #[tokio::test]
    async fn an_expired_client_token_is_refused_and_its_connection_closes() {
        let (_project_root, runtime, application) = test_support::daemon().await;
        let home = tempfile::tempdir().unwrap();
        let clients =
            crate::client_tokens::ClientTokens::new(Some(home.path().join("clients.json")));
        let issued = clients
            .issue(
                "short",
                Some(Duration::from_secs(1)),
                crate::client_tokens::now_unix_ms(),
            )
            .unwrap();
        let authenticator = test_support::authenticator_with(clients);
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let (shutdown_tx, shutdown_rx) = watch::channel(false);
        let server = tokio::spawn({
            let application = application.clone();
            async move {
                let mut connections = tokio::task::JoinSet::new();
                while let Ok((stream, _)) = listener.accept().await {
                    connections.spawn(handle_connection(
                        stream,
                        application.clone(),
                        authenticator.clone(),
                        shutdown_rx.clone(),
                        slot(),
                    ));
                }
            }
        });
        let authenticate = RequestEnvelope::new(
            0,
            RpcMethod::Authenticate.to_string(),
            serde_json::json!({ "token": issued.token }),
        );

        let mut client = TcpStream::connect(address).await.unwrap();
        frame::send_frame(&mut client, &authenticate).await.unwrap();
        let accepted: ResponseEnvelope =
            serde_json::from_value(frame::recv_frame(&mut client).await.unwrap().unwrap()).unwrap();
        assert!(accepted.error.is_none(), "{:?}", accepted.error);
        // Within one revalidation period after the expiry, it closes.
        let next = tokio::time::timeout(
            Duration::from_secs(1) + REVALIDATE_EVERY * 2,
            frame::recv_frame(&mut client),
        );
        assert!(matches!(next.await, Ok(Ok(None) | Err(_))));

        let mut late = TcpStream::connect(address).await.unwrap();
        frame::send_frame(&mut late, &authenticate).await.unwrap();
        let refused: ResponseEnvelope =
            serde_json::from_value(frame::recv_frame(&mut late).await.unwrap().unwrap()).unwrap();
        assert_eq!(
            refused.error_code,
            Some(ProtocolErrorCode::PermissionDenied)
        );
        assert!(
            refused
                .error
                .as_deref()
                .unwrap_or_default()
                .contains("expired"),
            "{:?}",
            refused.error
        );

        shutdown_tx.send(true).unwrap();
        server.abort();
        runtime.shutdown().await.unwrap();
    }

    #[tokio::test]
    async fn subscription_ack_precedes_cursor_bearing_events() {
        let (_project_root, runtime, application) = test_support::coding_daemon().await;
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let (shutdown_tx, shutdown_rx) = watch::channel(false);
        let connection = tokio::spawn({
            let application = application.clone();
            async move {
                let (stream, _) = listener.accept().await.unwrap();
                handle_connection(
                    stream,
                    application,
                    test_support::authenticator(),
                    shutdown_rx,
                    slot(),
                )
                .await;
            }
        });
        let mut client = TcpStream::connect(address).await.unwrap();
        test_support::authenticate(&mut client).await;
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
            .create_test_task(koteli_application::daemon::TaskRequest::new(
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
        let mut endpoint = DaemonEndpoint::loopback(listener.local_addr().unwrap().port());
        endpoint.auth_token = Some(koteli_protocol::ClientToken::new(test_support::TEST_TOKEN));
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
                        test_support::authenticator(),
                        shutdown_rx.clone(),
                        slot(),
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
        assert!(binding.elapsed_ms.is_some(), "a late client's only clock");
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
