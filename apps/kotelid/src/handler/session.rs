//! TCP adaptation for `session.*` and the names it replaced: both are
//! answered by one handler, renaming only what its Rust types do not already
//! say (`koteli_protocol::session_wire`). A session's own types speak
//! `session.*`; a run's types speak the old shape until the old names go.

use std::collections::HashSet;
use std::sync::{Mutex, OnceLock};

use koteli_application::daemon::DaemonApplication;
use koteli_protocol::session_wire::{
    addresses_a_run, request_from_legacy, request_is_session_shaped, request_to_legacy,
    result_from_legacy, result_is_session_shaped, result_to_legacy, session_method,
};
use koteli_protocol::{ProtocolErrorCode, RequestEnvelope, ResponseEnvelope, RpcMethod};
use serde_json::Value;
use tracing::warn;

use super::chat::{self, session_error_response};
use super::response::into_response;
use super::{SharedWriter, dispatch};

/// Answer `session.*` `method` through the method it replaces.
pub(super) async fn respond(
    method: RpcMethod,
    request: &RequestEnvelope,
    state: &DaemonApplication,
    writer: &SharedWriter,
    client: &str,
) -> ResponseEnvelope {
    let mut params = request.params.clone();
    if addresses_a_run(method) && params.get("run_id").is_none() {
        // WHY resolved here: a client that holds only the session (a new
        // one, or one that never saw the run start) answers or follows its
        // newest run, the one `session.run` would name.
        let Some(session_id) = params.get("session_id").and_then(Value::as_str) else {
            return invalid(request, "names neither `run_id` nor `session_id`");
        };
        match state.chat().resolve_session(session_id).await {
            Ok(run) => params["run_id"] = Value::String(run.session_id),
            Err(error) => return session_error_response(request.id, error),
        }
    }
    let Some((legacy, legacy_params)) = request_to_legacy(method, params) else {
        return invalid(request, "is not a session request");
    };
    // WHY the request as sent for a session's own method: its handler's
    // type speaks the `session.*` shape already. INVARIANT: such a method
    // addresses no run, so nothing above changed its params.
    let params = if request_is_session_shaped(legacy) {
        debug_assert!(!addresses_a_run(method));
        request.params.clone()
    } else {
        legacy_params
    };
    let forwarded = forwarded(request, legacy, params);
    let mut response = if legacy == RpcMethod::ChatSessionAttach {
        into_response(chat::attach_session(&forwarded, state.chat(), writer, true).await)
    } else {
        dispatch::dispatch(legacy, &forwarded, state, client).await
    };
    if !result_is_session_shaped(legacy) {
        response.result = response
            .result
            .take()
            .map(|result| result_from_legacy(legacy, result));
    }
    response
}

/// Answer `legacy`, a name `session.*` replaced whose handler's types
/// speak the `session.*` shape: its request is renamed in, and its answer
/// back out, so a client of that name reads what it always read.
pub(super) async fn respond_legacy(
    legacy: RpcMethod,
    request: &RequestEnvelope,
    state: &DaemonApplication,
    client: &str,
) -> ResponseEnvelope {
    let params = match request_from_legacy(legacy, request.params.clone()) {
        Some((_, params)) => params,
        None => request.params.clone(),
    };
    let forwarded = forwarded(request, legacy, params);
    let mut response = dispatch::dispatch(legacy, &forwarded, state, client).await;
    if result_is_session_shaped(legacy) {
        response.result = response
            .result
            .take()
            .map(|result| result_to_legacy(legacy, result));
    }
    response
}

/// `request` as a `method` request with `params`.
///
/// WHY not a clone of `request`: its params are replaced anyway, and a
/// `session.import` carries a whole transcript.
fn forwarded(request: &RequestEnvelope, method: RpcMethod, params: Value) -> RequestEnvelope {
    RequestEnvelope {
        id: request.id,
        method: method.to_string(),
        params,
        protocol_version: request.protocol_version,
        idempotency_key: request.idempotency_key.clone(),
    }
}

fn invalid(request: &RequestEnvelope, why: &str) -> ResponseEnvelope {
    ResponseEnvelope::coded_err(
        request.id,
        ProtocolErrorCode::InvalidRequest,
        format!("{} {why}", request.method),
    )
}

/// Log, once per method in this daemon's life, that a client still calls a
/// method `session.*` replaced.
///
/// WHY once: a client that predates the rename calls the method on every
/// turn, and the line exists to name it, not to count it.
pub(super) fn note_legacy_call(method: RpcMethod, client: &str) {
    let Some(current) = session_method(method) else {
        return;
    };
    static NOTED: OnceLock<Mutex<HashSet<RpcMethod>>> = OnceLock::new();
    let first = NOTED
        .get_or_init(|| Mutex::new(HashSet::new()))
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .insert(method);
    if first {
        warn!(
            %client,
            method = method.as_str(),
            use_instead = current.as_str(),
            "a client called a method renamed to session.*; the old name is answered for one \
             migration release (docs/migrations/2026-12-session-namespace.md)"
        );
    }
}
