//! TCP adaptation for application-owned chat use cases.

use kxai_application::daemon::ChatService;
use kxai_protocol::{ChatCompletionParams, RequestEnvelope, ResponseEnvelope};
use tokio::sync::mpsc;
use tracing::warn;

use super::SharedWriter;
use super::response::{parse_params, send_message, serialized_response};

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

fn parse_chat_params(
    request: &RequestEnvelope,
) -> Result<ChatCompletionParams, Box<ResponseEnvelope>> {
    parse_params(request).map_err(|error| {
        Box::new(ResponseEnvelope::chat_err(
            request.id,
            kxai_protocol::ChatFailure {
                error: kxai_shared::error::LLMError::InvalidResponse {
                    reason: error.message().to_owned(),
                },
                manifest: None,
            },
        ))
    })
}
