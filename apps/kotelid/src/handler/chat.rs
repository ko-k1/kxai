//! TCP adaptation for application-owned chat use cases.

use koteli_application::daemon::{ChatService, ChatSessionError};
use koteli_protocol::{
    ChatAgentConfirmParams, ChatAgentInputParams, ChatAgentStartParams, ChatAgentUndoParams,
    ChatCompletionParams, ChatSessionAttachParams, ChatSessionCancelParams, ChatSessionDeltaFrame,
    ChatSessionIdParams, ChatSessionResolveParams, ProtocolErrorCode, RequestEnvelope,
    ResponseEnvelope,
};
use tokio::sync::mpsc;
use tracing::warn;

use super::SharedWriter;
use super::response::{parse_params, parse_params_or_reply, send_message, serialized_response};

const STREAM_BUFFER_CAPACITY: usize = 64;

pub(super) async fn complete(request: &RequestEnvelope, service: &ChatService) -> ResponseEnvelope {
    let params: ChatCompletionParams = match parse_chat_params(request) {
        Ok(params) => params,
        Err(response) => return *response,
    };
    match service.complete(params).await {
        Ok(result) => serialized_response(request.id, result),
        Err(failure) => ResponseEnvelope::chat_err(request.id, failure),
    }
}

pub(super) async fn complete_stream(
    request: &RequestEnvelope,
    service: &ChatService,
    writer: &SharedWriter,
) -> ResponseEnvelope {
    let params: ChatCompletionParams = match parse_chat_params(request) {
        Ok(params) => params,
        Err(response) => return *response,
    };
    let (output, mut deltas) = mpsc::channel(STREAM_BUFFER_CAPACITY);
    let completion = service.complete_stream(request.id, params, output);
    let forward = async {
        while let Some(delta) = deltas.recv().await {
            if let Err(error) = send_message(writer, &delta).await {
                warn!(
                    request_id = request.id,
                    %error,
                    "failed to forward chat stream delta"
                );
                break;
            }
        }
    };
    let (result, ()) = tokio::join!(completion, forward);

    match result {
        Ok(result) => serialized_response(request.id, result),
        Err(failure) => ResponseEnvelope::chat_err(request.id, failure),
    }
}

pub(super) async fn start_session(
    request: &RequestEnvelope,
    service: &ChatService,
) -> ResponseEnvelope {
    let params: ChatCompletionParams = match parse_chat_params(request) {
        Ok(params) => params,
        Err(response) => return *response,
    };
    match service.start_session(params).await {
        Ok(result) => serialized_response(request.id, result),
        Err(error) => session_error_response(request.id, error),
    }
}

pub(super) async fn start_agent_turn(
    request: &RequestEnvelope,
    service: &ChatService,
    client: &str,
) -> ResponseEnvelope {
    let params: ChatAgentStartParams = match parse_params_or_reply(request) {
        Ok(params) => params,
        Err(reply) => return *reply,
    };
    match service.start_agent_turn_from(params, client).await {
        Ok(result) => serialized_response(request.id, result),
        Err(error) => session_error_response(request.id, error),
    }
}

pub(super) async fn confirm_agent_tool(
    request: &RequestEnvelope,
    service: &ChatService,
    client: &str,
) -> ResponseEnvelope {
    let params: ChatAgentConfirmParams = match parse_params_or_reply(request) {
        Ok(params) => params,
        Err(reply) => return *reply,
    };
    serialized_response(
        request.id,
        service.confirm_agent_tool_from(params, client).await,
    )
}

/// Deliver one line of input to a running interactive `bash` call.
pub(super) async fn input_agent_tool(
    request: &RequestEnvelope,
    service: &ChatService,
) -> ResponseEnvelope {
    let params: ChatAgentInputParams = match parse_params_or_reply(request) {
        Ok(params) => params,
        Err(reply) => return *reply,
    };
    serialized_response(request.id, service.input_agent_tool(params).await)
}

pub(super) async fn undo_agent_turn(
    request: &RequestEnvelope,
    service: &ChatService,
) -> ResponseEnvelope {
    let params: ChatAgentUndoParams = match parse_params_or_reply(request) {
        Ok(params) => params,
        Err(reply) => return *reply,
    };
    match service.undo_agent_turn(params).await {
        Ok(result) => serialized_response(request.id, result),
        // Every refusal is a state the client can wait out or resolve: a
        // running turn, a later turn to undo first, or a file edited since.
        Err(error) => {
            ResponseEnvelope::coded_err(request.id, ProtocolErrorCode::Conflict, error.to_string())
        }
    }
}

pub(super) async fn get_session(
    request: &RequestEnvelope,
    service: &ChatService,
) -> ResponseEnvelope {
    let params: ChatSessionIdParams = match parse_params_or_reply(request) {
        Ok(params) => params,
        Err(reply) => return *reply,
    };
    match service.get_session(&params.session_id).await {
        Ok(result) => serialized_response(request.id, result),
        Err(error) => session_error_response(request.id, error),
    }
}

pub(super) async fn cancel_session(
    request: &RequestEnvelope,
    service: &ChatService,
) -> ResponseEnvelope {
    let params: ChatSessionCancelParams = match parse_params_or_reply(request) {
        Ok(params) => params,
        Err(reply) => return *reply,
    };
    match service.cancel_session(&params.conversation_id).await {
        Ok(result) => serialized_response(request.id, result),
        Err(error) => session_error_response(request.id, error),
    }
}

pub(super) async fn resolve_session(
    request: &RequestEnvelope,
    service: &ChatService,
) -> ResponseEnvelope {
    let params: ChatSessionResolveParams = match parse_params_or_reply(request) {
        Ok(params) => params,
        Err(reply) => return *reply,
    };
    match service.resolve_session(&params.conversation_id).await {
        Ok(result) => serialized_response(request.id, result),
        Err(error) => session_error_response(request.id, error),
    }
}

/// Stream a run's deltas to `writer`; `run_id_frames` names the run
/// `run_id` in each frame, as `session.attach` does.
pub(super) async fn attach_session(
    request: &RequestEnvelope,
    service: &ChatService,
    writer: &SharedWriter,
    run_id_frames: bool,
) -> ResponseEnvelope {
    let params: ChatSessionAttachParams = match parse_params_or_reply(request) {
        Ok(params) => params,
        Err(reply) => return *reply,
    };
    let (output, mut deltas) = mpsc::channel(STREAM_BUFFER_CAPACITY);
    let completion = service.attach_session_accepting(
        &params.session_id,
        params.cursor.unwrap_or(0),
        output,
        &params.events,
    );
    let forward = async {
        while let Some(delta) = deltas.recv().await {
            let frame = ChatSessionDeltaFrame {
                request_id: request.id,
                delta,
            };
            let sent = if run_id_frames {
                match serde_json::to_value(&frame) {
                    Ok(frame) => {
                        let frame = koteli_protocol::session_wire::delta_frame_from_legacy(frame);
                        send_message(writer, &frame).await
                    }
                    Err(error) => {
                        warn!(request_id = request.id, %error, "could not encode a delta");
                        break;
                    }
                }
            } else {
                send_message(writer, &frame).await
            };
            if let Err(error) = sent {
                warn!(
                    request_id = request.id,
                    %error,
                    "failed to forward chat session delta"
                );
                break;
            }
        }
    };
    let (result, ()) = tokio::join!(completion, forward);
    match result {
        Ok(result) => serialized_response(request.id, result),
        Err(error) => session_error_response(request.id, error),
    }
}

fn parse_chat_params(
    request: &RequestEnvelope,
) -> Result<ChatCompletionParams, Box<ResponseEnvelope>> {
    parse_params(request).map_err(|error| {
        Box::new(ResponseEnvelope::chat_err(
            request.id,
            koteli_protocol::ChatFailure {
                error: koteli_shared::error::LLMError::InvalidResponse {
                    reason: error.message().to_owned(),
                },
                manifest: None,
            },
        ))
    })
}

pub(super) fn session_error_response(request_id: u64, error: ChatSessionError) -> ResponseEnvelope {
    match error {
        error @ ChatSessionError::NotFound => {
            ResponseEnvelope::coded_err(request_id, ProtocolErrorCode::NotFound, error.to_string())
        }
        error @ ChatSessionError::ReplayGap { .. } => {
            ResponseEnvelope::coded_err(request_id, ProtocolErrorCode::Conflict, error.to_string())
        }
        error @ ChatSessionError::CursorAhead { .. } => ResponseEnvelope::coded_err(
            request_id,
            ProtocolErrorCode::InvalidRequest,
            error.to_string(),
        ),
        error @ ChatSessionError::Detached => {
            ResponseEnvelope::coded_err(request_id, ProtocolErrorCode::Internal, error.to_string())
        }
        error @ (ChatSessionError::TurnInProgress | ChatSessionError::TaskNotWorking(_)) => {
            ResponseEnvelope::coded_err(request_id, ProtocolErrorCode::Conflict, error.to_string())
        }
        ChatSessionError::Provider(failure) => ResponseEnvelope::chat_err(request_id, failure),
        ChatSessionError::Conversation(error) => {
            super::conversation::conversation_error_response(request_id, &error)
        }
    }
}
