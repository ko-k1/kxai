use koteli_protocol::{
    CURRENT_ENDPOINT_VERSION, CURRENT_PROTOCOL_VERSION, DaemonEndpoint, LEGACY_ENDPOINT_VERSION,
    LEGACY_PROTOCOL_VERSION, ProtocolErrorCode, RequestEnvelope, ResponseEnvelope, RpcMethod,
};
use serde::Deserialize;

const LEGACY_REQUEST: &str = include_str!("fixtures/legacy-request.json");
const LEGACY_RESPONSE: &str = include_str!("fixtures/legacy-response.json");
const UNKNOWN_OPTIONAL_FIELDS: &str = include_str!("fixtures/unknown-optional-fields.json");
const CURRENT_ERROR_RESPONSE: &str = include_str!("fixtures/current-error-response.json");
const LEGACY_DAEMON_ENDPOINT: &str = include_str!("fixtures/legacy-daemon-endpoint.json");
const CURRENT_DAEMON_ENDPOINT: &str = include_str!("fixtures/current-daemon-endpoint.json");

#[derive(Debug, Deserialize)]
struct LegacyRequest {
    id: u64,
    method: String,
    params: serde_json::Value,
}

#[derive(Debug, Deserialize)]
struct LegacyResponse {
    id: u64,
    result: Option<serde_json::Value>,
    error: Option<String>,
}

#[derive(Debug, Deserialize)]
struct LegacyDaemonEndpoint {
    pid: u32,
    port: u16,
    version: String,
}

#[test]
fn legacy_request_fixture_decodes_as_version_zero() {
    let request: RequestEnvelope = serde_json::from_str(LEGACY_REQUEST).unwrap();

    assert_eq!(request.id, 7);
    assert_eq!(request.method, RpcMethod::DaemonStatus.as_str());
    assert!(request.params.is_null());
    assert_eq!(request.protocol_version, LEGACY_PROTOCOL_VERSION);
    assert!(request.is_supported());
}

#[test]
fn legacy_response_fixture_decodes_without_new_metadata() {
    let response: ResponseEnvelope = serde_json::from_str(LEGACY_RESPONSE).unwrap();

    assert_eq!(response.id, 7);
    assert!(response.result.is_some());
    assert!(response.error.is_none());
    assert_eq!(response.protocol_version, LEGACY_PROTOCOL_VERSION);
    assert!(response.error_code.is_none());
}

#[test]
fn current_decoder_ignores_unknown_optional_request_fields() {
    let request: RequestEnvelope = serde_json::from_str(UNKNOWN_OPTIONAL_FIELDS).unwrap();

    assert_eq!(request.id, 8);
    assert_eq!(request.method, RpcMethod::DaemonStatus.as_str());
    assert_eq!(request.protocol_version, CURRENT_PROTOCOL_VERSION);
    assert!(request.is_supported());
}

#[test]
fn legacy_shape_ignores_current_envelope_metadata() {
    let response: ResponseEnvelope = serde_json::from_str(CURRENT_ERROR_RESPONSE).unwrap();
    assert_eq!(response.error_code, Some(ProtocolErrorCode::MethodNotFound));
    assert_eq!(response.protocol_version, CURRENT_PROTOCOL_VERSION);

    let legacy: LegacyResponse = serde_json::from_str(CURRENT_ERROR_RESPONSE).unwrap();
    assert_eq!(legacy.id, response.id);
    assert!(legacy.result.is_none());
    assert_eq!(legacy.error, response.error);

    let current_request = RequestEnvelope::new(
        10,
        RpcMethod::ListTasks.to_string(),
        serde_json::Value::Null,
    );
    let legacy_request: LegacyRequest =
        serde_json::from_value(serde_json::to_value(current_request).unwrap()).unwrap();
    assert_eq!(legacy_request.id, 10);
    assert_eq!(legacy_request.method, RpcMethod::ListTasks.as_str());
    assert!(legacy_request.params.is_null());
}

#[test]
fn legacy_daemon_endpoint_defaults_new_identity_fields() {
    let endpoint: DaemonEndpoint = serde_json::from_str(LEGACY_DAEMON_ENDPOINT).unwrap();

    assert_eq!(endpoint.host, "127.0.0.1");
    assert_eq!(endpoint.port, 42137);
    assert_eq!(endpoint.pid, 1234);
    assert_eq!(endpoint.version, "0.1.0");
    assert_eq!(endpoint.endpoint_version, LEGACY_ENDPOINT_VERSION);
    assert!(endpoint.instance_id.is_none());
    assert!(endpoint.started_at_unix_ms.is_none());
    assert!(endpoint.project_root.is_none());
}

#[test]
fn current_daemon_endpoint_retains_legacy_reader_fields() {
    let endpoint: DaemonEndpoint = serde_json::from_str(CURRENT_DAEMON_ENDPOINT).unwrap();
    let legacy: LegacyDaemonEndpoint = serde_json::from_str(CURRENT_DAEMON_ENDPOINT).unwrap();

    assert_eq!(endpoint.endpoint_version, CURRENT_ENDPOINT_VERSION);
    assert_eq!(
        endpoint.instance_id.as_deref(),
        Some("01984a8d-7e00-7000-8000-000000000001")
    );
    assert_eq!(endpoint.project_root.as_deref(), Some("/workspace/project"));
    assert_eq!(legacy.pid, endpoint.pid);
    assert_eq!(legacy.port, endpoint.port);
    assert_eq!(legacy.version, endpoint.version);
}

const CHAT_AGENT_START_WITH_HISTORY: &str =
    include_str!("fixtures/chat-agent-start-with-history.json");
const CONVERSATION_SEND: &str = include_str!("fixtures/conversation-send.json");
const CONVERSATION_COMPACT: &str = include_str!("fixtures/conversation-compact.json");
const SHARED_STREAM_EVENTS: &str = include_str!("fixtures/shared-stream-events.json");
const CONVERSATION_LIST_RESULT: &str = include_str!("fixtures/conversation-list-result.json");

/// WHY pinned: `chat_agent.start` with `history` stays the import path for
/// one migration release (ADR-0015), so an older client's request must keep
/// decoding as it did.
#[test]
fn a_transcript_carrying_start_still_decodes() {
    let request: RequestEnvelope = serde_json::from_str(CHAT_AGENT_START_WITH_HISTORY).unwrap();
    assert_eq!(
        request.method.parse::<RpcMethod>().unwrap(),
        RpcMethod::ChatAgentStart
    );
    let params: koteli_protocol::ChatAgentStartParams =
        serde_json::from_value(request.params).unwrap();

    assert_eq!(params.conversation_id, "c-legacy");
    assert_eq!(params.history.len(), 2);
    assert_eq!(params.messages[0].content, "next question");
    assert_eq!(params.profile.as_deref(), Some("coder"));
    assert!(params.retry.is_none());
}

#[test]
fn a_send_names_only_the_new_messages() {
    let request: RequestEnvelope = serde_json::from_str(CONVERSATION_SEND).unwrap();
    assert_eq!(
        request.method.parse::<RpcMethod>().unwrap(),
        RpcMethod::ConversationSend
    );
    let params: koteli_protocol::ConversationSendParams =
        serde_json::from_value(request.params).unwrap();

    assert_eq!(params.conversation_id, "c-stored");
    assert_eq!(params.messages.len(), 1);
    assert!(!params.retry);
    assert_eq!(
        params.unattended,
        Some(koteli_protocol::UnattendedMode::Automate)
    );
}

/// WHY pinned: compaction moved into the daemon (ADR-0015, I-045 S4a); a
/// client applies the result to its own copy, so every field it reads must
/// keep its spelling.
#[test]
fn a_compaction_keeps_its_field_names() {
    let pinned: serde_json::Value = serde_json::from_str(CONVERSATION_COMPACT).unwrap();
    let request: RequestEnvelope = serde_json::from_value(pinned["request"].clone()).unwrap();
    assert_eq!(
        request.method.parse::<RpcMethod>().unwrap(),
        RpcMethod::ConversationCompact
    );
    let params: koteli_protocol::ConversationCompactParams =
        serde_json::from_value(request.params.clone()).unwrap();
    assert_eq!(params.target_tokens, Some(4000));
    assert_eq!(params.context_window, Some(128_000));
    assert_eq!(params.expected_message_count, Some(12));
    assert_eq!(serde_json::to_value(&params).unwrap(), request.params);

    let result: koteli_protocol::ConversationCompactResult =
        serde_json::from_value(pinned["result"].clone()).unwrap();
    assert_eq!(result.removed_messages, 8);
    assert_eq!(result.method.as_deref(), Some("llm"));
    assert!(result.reason.is_none());
    assert_eq!(serde_json::to_value(&result).unwrap(), pinned["result"]);

    // Only the id is required.
    let minimal: koteli_protocol::ConversationCompactParams =
        serde_json::from_value(serde_json::json!({"conversation_id": "c"})).unwrap();
    assert_eq!(minimal.target_tokens, None);
}

/// WHY pinned: the events several clients on one conversation share
/// (ADR-0015 Decision 5, I-045 S4b), and the attach list that asks for them.
#[test]
fn the_shared_stream_events_keep_their_field_names() {
    use koteli_protocol::{
        ChatAgentEvent, ChatConfirmationAction, ChatSessionAttachParams, EVENT_PROMPT_RESOLVED,
        EVENT_USER_MESSAGE,
    };
    let pinned: serde_json::Value = serde_json::from_str(SHARED_STREAM_EVENTS).unwrap();

    let attach: ChatSessionAttachParams = serde_json::from_value(pinned["attach"].clone()).unwrap();
    // A name this side does not know is kept, and ignored by the daemon.
    assert_eq!(attach.events.len(), 3);
    assert_eq!(serde_json::to_value(&attach).unwrap(), pinned["attach"]);
    // An older client names none, and the field is left out.
    let older: ChatSessionAttachParams =
        serde_json::from_value(serde_json::json!({"session_id": "s1"})).unwrap();
    assert!(older.events.is_empty());
    assert!(
        serde_json::to_value(&older)
            .unwrap()
            .get("events")
            .is_none()
    );

    for (key, opt_in) in [
        ("user_message", EVENT_USER_MESSAGE),
        ("prompt_resolved", EVENT_PROMPT_RESOLVED),
        ("prompt_expired", EVENT_PROMPT_RESOLVED),
        ("prompt", koteli_protocol::EVENT_PROMPT),
    ] {
        let event: ChatAgentEvent = serde_json::from_value(pinned[key].clone()).unwrap();
        assert_eq!(event.opt_in_name(), Some(opt_in), "{key}");
        assert_eq!(serde_json::to_value(&event).unwrap(), pinned[key], "{key}");
    }
    let resolved: ChatAgentEvent =
        serde_json::from_value(pinned["prompt_resolved"].clone()).unwrap();
    let ChatAgentEvent::PromptResolved {
        answer, by_client, ..
    } = resolved
    else {
        panic!("not a resolution");
    };
    assert_eq!(answer, Some(ChatConfirmationAction::AllowOnce));
    assert_eq!(by_client.as_deref(), Some("client-3"));
    // Every event an older client already decodes needs no opt-in.
    assert_eq!(ChatAgentEvent::Done.opt_in_name(), None);
    let prompt: ChatAgentEvent = serde_json::from_value(pinned["prompt"].clone()).unwrap();
    let ChatAgentEvent::Prompt {
        kind,
        answers,
        accepts_text,
        ..
    } = prompt
    else {
        panic!("not a prompt");
    };
    assert_eq!(
        kind,
        koteli_protocol::PromptKind::WorkerQuestion {
            task_id: "task-1".into()
        }
    );
    assert_eq!(answers[1].action(), ChatConfirmationAction::Deny);
    assert!(accepts_text);
}

#[test]
fn a_conversation_list_keeps_its_field_names() {
    let listed: koteli_protocol::ConversationListResult =
        serde_json::from_str(CONVERSATION_LIST_RESULT).unwrap();

    let summary = &listed.conversations[0];
    assert_eq!(summary.conversation_id, "c-stored");
    assert_eq!(
        summary.last_outcome,
        Some(koteli_protocol::ConversationOutcome::Interrupted)
    );
    assert!(summary.retry_available);
    assert!(summary.unattended.is_none());
    assert_eq!(summary.size_bytes, 2048);
    // An older daemon sends no `awaiting`: nothing waits.
    assert!(summary.awaiting.is_none());
    let waiting = &listed.conversations[1];
    assert_eq!(waiting.awaiting.as_deref(), Some("write_file"));
    assert_eq!(
        waiting.unattended,
        Some(koteli_protocol::UnattendedMode::Wait)
    );
    assert_eq!(listed.unreadable[0].conversation_id, "c-future");
    // Re-encoding keeps every spelling the fixture pins.
    let again = serde_json::to_value(&listed).unwrap();
    let pinned: serde_json::Value = serde_json::from_str(CONVERSATION_LIST_RESULT).unwrap();
    assert_eq!(again, pinned);
}

const CLIENT_TOKEN_RESULTS: &str = include_str!("fixtures/client-token-results.json");

#[test]
fn client_token_messages_keep_their_field_names() {
    use koteli_protocol::{
        ClientTokenIssueParams, ClientTokenIssueResult, ClientTokenListResult,
        ClientTokenRevokeParams, ClientTokenRevokeResult,
    };
    let pinned: serde_json::Value = serde_json::from_str(CLIENT_TOKEN_RESULTS).unwrap();

    let issue: ClientTokenIssueParams =
        serde_json::from_value(pinned["issue_params"].clone()).unwrap();
    assert_eq!(issue.label, "laptop");
    assert_eq!(issue.expires_in_secs, Some(2_592_000));
    // Without an expiry the daemon's default applies.
    let bare: ClientTokenIssueParams =
        serde_json::from_value(serde_json::json!({ "label": "laptop" })).unwrap();
    assert_eq!(bare.expires_in_secs, None);

    let issued: ClientTokenIssueResult =
        serde_json::from_value(pinned["issue_result"].clone()).unwrap();
    assert!(
        issued
            .token
            .starts_with(koteli_protocol::CLIENT_TOKEN_PREFIX)
    );
    // Never used yet: no `last_used_at_unix_ms`.
    assert_eq!(issued.summary.last_used_at_unix_ms, None);
    let listed: ClientTokenListResult =
        serde_json::from_value(pinned["list_result"].clone()).unwrap();
    assert_eq!(
        listed.tokens[0].last_used_at_unix_ms,
        Some(1_764_000_600_000)
    );
    let revoke: ClientTokenRevokeParams =
        serde_json::from_value(pinned["revoke_params"].clone()).unwrap();
    let revoked: ClientTokenRevokeResult =
        serde_json::from_value(pinned["revoke_result"].clone()).unwrap();
    assert_eq!(revoked.revoked.label, revoke.label);

    // Re-encoding keeps every spelling the fixture pins.
    assert_eq!(
        serde_json::to_value(&issue).unwrap(),
        pinned["issue_params"]
    );
    assert_eq!(
        serde_json::to_value(&issued).unwrap(),
        pinned["issue_result"]
    );
    assert_eq!(
        serde_json::to_value(&listed).unwrap(),
        pinned["list_result"]
    );
    assert_eq!(
        serde_json::to_value(&revoke).unwrap(),
        pinned["revoke_params"]
    );
    assert_eq!(
        serde_json::to_value(&revoked).unwrap(),
        pinned["revoke_result"]
    );
}
