//! `client_token.*`: issue, list, and revoke client tokens (ADR-0016).

use std::time::Duration;

use koteli_application::daemon::DaemonApplication;
use koteli_application::peers::PEER_LABEL_PREFIX;
use koteli_protocol::{
    ClientTokenIssueParams, ClientTokenListResult, ClientTokenRevokeParams,
    ClientTokenRevokeResult, ProtocolErrorCode, RequestEnvelope, ResponseEnvelope, RpcMethod,
};

use super::Credential;
use super::response::{parse_params_or_reply, serialized_response, service_error_response};
use crate::client_tokens::{ClientTokenError, ClientTokens, now_unix_ms};

/// Answer a `client_token.*` request from a connection holding `credential`.
///
/// WHY only the per-start token: whoever can read the daemon user's token
/// file is that user on that machine. A client token must not mint itself a
/// longer life or revoke the user's other clients.
pub(super) fn respond(
    method: RpcMethod,
    request: &RequestEnvelope,
    credential: &Credential,
    clients: &ClientTokens,
    remote_listener: Option<&koteli_protocol::RemoteListenerInfo>,
    application: &DaemonApplication,
) -> ResponseEnvelope {
    if *credential != Credential::Daemon {
        return ResponseEnvelope::coded_err(
            request.id,
            ProtocolErrorCode::PermissionDenied,
            "client tokens cannot manage client tokens: run `koteli-cli pair` or \
             `koteli-cli clients` on the daemon's machine",
        );
    }
    let result = match method {
        RpcMethod::ClientTokenIssue => {
            let params: ClientTokenIssueParams = match parse_params_or_reply(request) {
                Ok(params) => params,
                Err(reply) => return *reply,
            };
            // WHY made here: a peer's pairing prints this daemon's node, and
            // a default daemon makes none before it (I-098 S5).
            if params.label.starts_with(PEER_LABEL_PREFIX)
                && let Err(error) = application.node_for_pairing()
            {
                return service_error_response(request.id, error);
            }
            clients
                .issue(
                    &params.label,
                    params.expires_in_secs.map(Duration::from_secs),
                    now_unix_ms(),
                )
                .map(|mut issued| {
                    issued.remote = remote_listener.cloned();
                    serialized_response(request.id, issued)
                })
        }
        RpcMethod::ClientTokenList => clients
            .list()
            .map(|tokens| serialized_response(request.id, ClientTokenListResult { tokens })),
        RpcMethod::ClientTokenRevoke => {
            let params: ClientTokenRevokeParams = match parse_params_or_reply(request) {
                Ok(params) => params,
                Err(reply) => return *reply,
            };
            clients
                .revoke(&params.label)
                .map(|revoked| serialized_response(request.id, ClientTokenRevokeResult { revoked }))
        }
        _ => unreachable_method(request),
    };
    result.unwrap_or_else(|error| error_response(request.id, &error))
}

fn unreachable_method(request: &RequestEnvelope) -> Result<ResponseEnvelope, ClientTokenError> {
    Ok(super::response::method_not_found_response(request))
}

fn error_response(request_id: u64, error: &ClientTokenError) -> ResponseEnvelope {
    let code = match error {
        ClientTokenError::InvalidRequest(_) => ProtocolErrorCode::InvalidRequest,
        ClientTokenError::LabelTaken(_) => ProtocolErrorCode::Conflict,
        ClientTokenError::NotFound(_) => ProtocolErrorCode::NotFound,
        ClientTokenError::Unavailable(_) => ProtocolErrorCode::Internal,
    };
    ResponseEnvelope::coded_err(request_id, code, error.to_string())
}
