//! TCP adaptation for `conversation.*` (ADR-0015).

use koteli_application::daemon::{ChatService, ConversationError};
use koteli_protocol::{
    ConversationCreateParams, ConversationGetParams, ConversationIdParams,
    ConversationPermissionsParams, ConversationRenameParams, ConversationSendParams,
    ProtocolErrorCode, RequestEnvelope, ResponseEnvelope,
};

use super::chat::session_error_response;
use super::response::{parse_params_or_reply, serialized_response};

pub(super) async fn create(request: &RequestEnvelope, service: &ChatService) -> ResponseEnvelope {
    // WHY lenient: every field is optional, so `null` params create one too.
    let params = if request.params.is_null() {
        ConversationCreateParams::default()
    } else {
        match parse_params_or_reply(request) {
            Ok(params) => params,
            Err(reply) => return *reply,
        }
    };
    match service.create_conversation(params).await {
        Ok(summary) => serialized_response(request.id, summary),
        Err(error) => conversation_error_response(request.id, &error),
    }
}

pub(super) async fn list(request: &RequestEnvelope, service: &ChatService) -> ResponseEnvelope {
    match service.list_conversations().await {
        Ok(listed) => serialized_response(request.id, listed),
        Err(error) => conversation_error_response(request.id, &error),
    }
}

pub(super) async fn get(request: &RequestEnvelope, service: &ChatService) -> ResponseEnvelope {
    let params: ConversationGetParams = match parse_params_or_reply(request) {
        Ok(params) => params,
        Err(reply) => return *reply,
    };
    match service.get_conversation(params).await {
        Ok(page) => serialized_response(request.id, page),
        Err(error) => conversation_error_response(request.id, &error),
    }
}

pub(super) async fn send(
    request: &RequestEnvelope,
    service: &ChatService,
    client: &str,
) -> ResponseEnvelope {
    let params: ConversationSendParams = match parse_params_or_reply(request) {
        Ok(params) => params,
        Err(reply) => return *reply,
    };
    match service.send_to_conversation_from(params, client).await {
        Ok(started) => serialized_response(request.id, started),
        Err(error) => session_error_response(request.id, error),
    }
}

pub(super) async fn rename(request: &RequestEnvelope, service: &ChatService) -> ResponseEnvelope {
    let params: ConversationRenameParams = match parse_params_or_reply(request) {
        Ok(params) => params,
        Err(reply) => return *reply,
    };
    match service.rename_conversation(params).await {
        Ok(summary) => serialized_response(request.id, summary),
        Err(error) => conversation_error_response(request.id, &error),
    }
}

pub(super) async fn permissions(
    request: &RequestEnvelope,
    service: &ChatService,
) -> ResponseEnvelope {
    let params: ConversationPermissionsParams = match parse_params_or_reply(request) {
        Ok(params) => params,
        Err(reply) => return *reply,
    };
    match service.set_conversation_permissions(params).await {
        Ok(summary) => serialized_response(request.id, summary),
        Err(error) => conversation_error_response(request.id, &error),
    }
}

pub(super) async fn compact(request: &RequestEnvelope, service: &ChatService) -> ResponseEnvelope {
    let params: koteli_protocol::ConversationCompactParams = match parse_params_or_reply(request) {
        Ok(params) => params,
        Err(reply) => return *reply,
    };
    match service.compact_conversation(params).await {
        Ok(compacted) => serialized_response(request.id, compacted),
        Err(error) => conversation_error_response(request.id, &error),
    }
}

pub(super) async fn delete(request: &RequestEnvelope, service: &ChatService) -> ResponseEnvelope {
    let params: ConversationIdParams = match parse_params_or_reply(request) {
        Ok(params) => params,
        Err(reply) => return *reply,
    };
    match service.delete_conversation(params.conversation_id).await {
        Ok(deleted) => serialized_response(request.id, deleted),
        Err(error) => conversation_error_response(request.id, &error),
    }
}

/// Map a store refusal to the category a client acts on.
pub(super) fn conversation_error_response(
    request_id: u64,
    error: &ConversationError,
) -> ResponseEnvelope {
    let code = match error {
        ConversationError::NotFound(_) => ProtocolErrorCode::NotFound,
        ConversationError::InvalidId(_) | ConversationError::NoRetry { .. } => {
            ProtocolErrorCode::InvalidRequest
        }
        // A state the client can wait out or resolve by reading again.
        ConversationError::Changed { .. } | ConversationError::TurnInProgress { .. } => {
            ProtocolErrorCode::Conflict
        }
        ConversationError::UnsupportedVersion { .. }
        | ConversationError::Damaged { .. }
        | ConversationError::Task(_)
        | ConversationError::Io { .. } => ProtocolErrorCode::Internal,
    };
    ResponseEnvelope::coded_err(request_id, code, error.to_string())
}

#[cfg(test)]
mod tests {
    use koteli_protocol::{
        ChatSessionStartResult, ConversationDeletedResult, ConversationGetResult,
        ConversationListResult, ConversationSummary, RpcMethod,
    };
    use serde_json::json;

    use super::super::dispatch::dispatch;
    use super::*;
    use crate::test_support;

    async fn call(
        application: &koteli_application::daemon::DaemonApplication,
        method: RpcMethod,
        params: serde_json::Value,
    ) -> ResponseEnvelope {
        dispatch(
            &RequestEnvelope::new(1, method.as_str(), params),
            application,
            "client-test",
        )
        .await
    }

    fn result<T: serde::de::DeserializeOwned>(response: ResponseEnvelope) -> T {
        assert!(response.error.is_none(), "{:?}", response.error);
        serde_json::from_value(response.result.unwrap()).unwrap()
    }

    #[tokio::test]
    async fn every_conversation_method_is_served_over_the_wire() {
        let (project, _runtime, application) = test_support::daemon().await;

        let created: ConversationSummary =
            result(call(&application, RpcMethod::ConversationCreate, json!(null)).await);
        let id = created.conversation_id.clone();
        let started: ChatSessionStartResult = result(
            call(
                &application,
                RpcMethod::ConversationSend,
                json!({
                    "conversation_id": id,
                    "root": project.path(),
                    "messages": [{"role": "user", "content": "over the wire"}],
                }),
            )
            .await,
        );
        let (output, _deltas) = tokio::sync::mpsc::channel(1024);
        application
            .chat()
            .attach_session(&started.session_id, 0, output)
            .await
            .unwrap();
        let renamed: ConversationSummary = result(
            call(
                &application,
                RpcMethod::ConversationRename,
                json!({"conversation_id": id, "title": "Wire"}),
            )
            .await,
        );
        let permitted: ConversationSummary = result(
            call(
                &application,
                RpcMethod::ConversationPermissions,
                json!({"conversation_id": id, "destructive_allowed": true}),
            )
            .await,
        );
        let listed: ConversationListResult =
            result(call(&application, RpcMethod::ConversationList, json!(null)).await);
        let page: ConversationGetResult = result(
            call(
                &application,
                RpcMethod::ConversationGet,
                json!({"conversation_id": id, "offset": 1, "limit": 1}),
            )
            .await,
        );
        // One turn is nothing to compact; a stale count is refused.
        let compacted: koteli_protocol::ConversationCompactResult = result(
            call(
                &application,
                RpcMethod::ConversationCompact,
                json!({"conversation_id": id, "expected_message_count": 2}),
            )
            .await,
        );
        let stale = call(
            &application,
            RpcMethod::ConversationCompact,
            json!({"conversation_id": id, "expected_message_count": 9}),
        )
        .await;
        let deleted: ConversationDeletedResult = result(
            call(
                &application,
                RpcMethod::ConversationDelete,
                json!({"conversation_id": id}),
            )
            .await,
        );

        assert_eq!(renamed.title.as_deref(), Some("Wire"));
        assert!(permitted.destructive_allowed);
        assert_eq!(listed.conversations.len(), 1);
        assert!(
            listed.conversations[0].destructive_allowed,
            "the list shows it"
        );
        assert_eq!(listed.conversations[0].message_count, 2);
        assert_eq!(page.offset, 1);
        assert_eq!(page.messages.len(), 1);
        assert_eq!(compacted.removed_messages, 0);
        assert!(compacted.reason.is_some(), "{compacted:?}");
        assert_eq!(stale.error_code, Some(ProtocolErrorCode::Conflict));
        assert!(deleted.deleted);
    }

    #[tokio::test]
    async fn refusals_carry_the_category_a_client_acts_on() {
        let (project, _runtime, application) = test_support::daemon().await;

        let unknown = call(
            &application,
            RpcMethod::ConversationSend,
            json!({
                "conversation_id": "never-created",
                "root": project.path(),
                "messages": [{"role": "user", "content": "hi"}],
            }),
        )
        .await;
        let escaping = call(
            &application,
            RpcMethod::ConversationGet,
            json!({"conversation_id": "../x"}),
        )
        .await;
        let missing = call(
            &application,
            RpcMethod::ConversationDelete,
            json!({"conversation_id": "never-created"}),
        )
        .await;

        let unknown_permissions = call(
            &application,
            RpcMethod::ConversationPermissions,
            json!({"conversation_id": "never-created", "destructive_allowed": false}),
        )
        .await;
        assert_eq!(
            unknown_permissions.error_code,
            Some(ProtocolErrorCode::NotFound)
        );
        assert_eq!(unknown.error_code, Some(ProtocolErrorCode::NotFound));
        assert!(
            unknown.error.as_deref().unwrap().contains("never-created"),
            "{:?}",
            unknown.error
        );
        assert_eq!(escaping.error_code, Some(ProtocolErrorCode::InvalidRequest));
        // Deleting nothing is not an error: the conversation is gone either way.
        assert!(!result::<ConversationDeletedResult>(missing).deleted);
    }
}
