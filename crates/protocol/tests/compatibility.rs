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
    // WHY through the translation: the old name keeps the old shape on the
    // wire; the Rust type speaks `session.*` (S3d).
    let (_, current) = koteli_protocol::session_wire::request_from_legacy(
        RpcMethod::ConversationSend,
        request.params,
    )
    .unwrap();
    let params: koteli_protocol::SessionSendParams = serde_json::from_value(current).unwrap();

    assert_eq!(params.session_id, "c-stored");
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
    use koteli_protocol::session_wire::{
        request_from_legacy, request_to_legacy, result_from_legacy, result_to_legacy,
    };
    let (_, current) =
        request_from_legacy(RpcMethod::ConversationCompact, request.params.clone()).unwrap();
    let params: koteli_protocol::SessionCompactParams = serde_json::from_value(current).unwrap();
    assert_eq!(params.session_id, "c-stored");
    assert_eq!(params.target_tokens, Some(4000));
    assert_eq!(params.context_window, Some(128_000));
    assert_eq!(params.expected_message_count, Some(12));
    assert_eq!(
        request_to_legacy(
            RpcMethod::SessionCompact,
            serde_json::to_value(&params).unwrap()
        )
        .map(|(_, legacy)| legacy),
        Some(request.params)
    );

    let result: koteli_protocol::SessionCompactResult = serde_json::from_value(result_from_legacy(
        RpcMethod::ConversationCompact,
        pinned["result"].clone(),
    ))
    .unwrap();
    assert_eq!(result.summary.session_id, "c-stored");
    assert_eq!(result.removed_messages, 8);
    assert_eq!(result.method.as_deref(), Some("llm"));
    assert!(result.reason.is_none());
    assert_eq!(
        result_to_legacy(
            RpcMethod::ConversationCompact,
            serde_json::to_value(&result).unwrap()
        ),
        pinned["result"]
    );

    // Only the id is required.
    let minimal: koteli_protocol::SessionCompactParams =
        serde_json::from_value(serde_json::json!({"session_id": "c"})).unwrap();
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
    use koteli_protocol::session_wire::{result_from_legacy, result_to_legacy};
    let pinned: serde_json::Value = serde_json::from_str(CONVERSATION_LIST_RESULT).unwrap();
    let listed: koteli_protocol::SessionListResult = serde_json::from_value(result_from_legacy(
        RpcMethod::ConversationList,
        pinned.clone(),
    ))
    .unwrap();

    let summary = &listed.sessions[0];
    assert_eq!(summary.session_id, "c-stored");
    assert_eq!(
        summary.last_outcome,
        Some(koteli_protocol::SessionOutcome::Interrupted)
    );
    assert!(summary.retry_available);
    assert!(summary.unattended.is_none());
    assert_eq!(summary.size_bytes, 2048);
    // An older daemon sends no `awaiting`: nothing waits.
    assert!(summary.awaiting.is_none());
    let waiting = &listed.sessions[1];
    assert_eq!(waiting.awaiting.as_deref(), Some("write_file"));
    assert_eq!(
        waiting.unattended,
        Some(koteli_protocol::UnattendedMode::Wait)
    );
    assert_eq!(listed.unreadable[0].session_id, "c-future");
    // Re-encoding for the old name keeps every spelling the fixture pins.
    let again = result_to_legacy(
        RpcMethod::ConversationList,
        serde_json::to_value(&listed).unwrap(),
    );
    assert_eq!(again, pinned);
    // And the type itself speaks the `session.*` fixture.
    let session: serde_json::Value = serde_json::from_str(SESSION_LIST_RESULT).unwrap();
    assert_eq!(serde_json::to_value(&listed).unwrap(), session);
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

const SESSION_LIST_RESULT: &str = include_str!("fixtures/session-list-result.json");
const SESSION_SEND: &str = include_str!("fixtures/session-send.json");
const SESSION_RUN_IDS: &str = include_str!("fixtures/session-run-ids.json");

/// The `session.*` spelling of a list is the legacy list renamed, both
/// ways, field for field (`docs/migrations/2026-12-session-namespace.md`).
#[test]
fn a_session_list_is_the_conversation_list_renamed() {
    use koteli_protocol::session_wire::{result_from_legacy, result_to_legacy};
    let legacy: serde_json::Value = serde_json::from_str(CONVERSATION_LIST_RESULT).unwrap();
    let session: serde_json::Value = serde_json::from_str(SESSION_LIST_RESULT).unwrap();

    assert_eq!(
        result_from_legacy(RpcMethod::ConversationList, legacy.clone()),
        session
    );
    assert_eq!(
        result_to_legacy(RpcMethod::ConversationList, session),
        legacy
    );
}

/// `session.send` is `conversation.send` with the session named
/// `session_id`; the envelope is unchanged.
#[test]
fn a_session_send_is_the_conversation_send_renamed() {
    use koteli_protocol::session_wire::{request_from_legacy, request_to_legacy};
    let legacy: RequestEnvelope = serde_json::from_str(CONVERSATION_SEND).unwrap();
    let session: RequestEnvelope = serde_json::from_str(SESSION_SEND).unwrap();

    let (method, params) =
        request_from_legacy(RpcMethod::ConversationSend, legacy.params.clone()).unwrap();
    assert_eq!(method.as_str(), session.method);
    assert_eq!(params, session.params);
    assert_eq!(
        request_to_legacy(RpcMethod::SessionSend, session.params),
        Some((RpcMethod::ConversationSend, legacy.params))
    );
}

/// Where a request or answer names a run, the legacy `session_id` is
/// `run_id`, and a session is `session_id`.
#[test]
fn a_run_is_run_id_and_a_session_is_session_id() {
    use koteli_protocol::session_wire::{
        delta_frame_from_legacy, delta_frame_to_legacy, request_from_legacy, request_to_legacy,
        result_from_legacy, result_to_legacy,
    };
    let pinned: serde_json::Value = serde_json::from_str(SESSION_RUN_IDS).unwrap();
    for (name, legacy_method) in [
        ("undo", RpcMethod::ChatAgentUndo),
        ("confirm", RpcMethod::ChatAgentConfirm),
    ] {
        let legacy = &pinned[name]["legacy"];
        let session = &pinned[name]["session"];
        let (method, params) =
            request_from_legacy(legacy_method, legacy["params"].clone()).unwrap();
        assert_eq!(method.as_str(), session["method"], "{name}");
        assert_eq!(params, session["params"], "{name}");
        assert_eq!(
            request_to_legacy(method, params),
            Some((legacy_method, legacy["params"].clone())),
            "{name}"
        );
    }
    let started = &pinned["started"];
    assert_eq!(
        result_from_legacy(RpcMethod::ConversationSend, started["legacy"].clone()),
        started["session"]
    );
    assert_eq!(
        result_to_legacy(RpcMethod::ConversationSend, started["session"].clone()),
        started["legacy"]
    );
    let frame = &pinned["frame"];
    assert_eq!(
        delta_frame_from_legacy(frame["legacy"].clone()),
        frame["session"]
    );
    assert_eq!(
        delta_frame_to_legacy(frame["session"].clone()),
        frame["legacy"]
    );
}

const SESSION_FORK_AND_SIDE_QUESTION: &str =
    include_str!("fixtures/session-fork-and-side-question.json");

/// I-094: `session.fork` and `session.side_question` keep their wire
/// spellings and field names; a fork's title and a side question's
/// history are optional, and a field a later client adds is ignored.
#[test]
fn a_fork_and_a_side_question_keep_their_field_names() {
    use koteli_protocol::{
        ChatCompletionDelta, SessionForkParams, SessionSideQuestionParams,
        SessionSideQuestionResult, SideQuestionExchange,
    };
    let fixture: serde_json::Value = serde_json::from_str(SESSION_FORK_AND_SIDE_QUESTION).unwrap();
    let request =
        |name: &str| -> RequestEnvelope { serde_json::from_value(fixture[name].clone()).unwrap() };

    let fork = request("fork");
    assert_eq!(
        fork.method.parse::<RpcMethod>().unwrap(),
        RpcMethod::SessionFork
    );
    let params: SessionForkParams = serde_json::from_value(fork.params.clone()).unwrap();
    assert_eq!(params.session_id, "c-stored");
    assert_eq!(params.title.as_deref(), Some("try it with a map"));
    assert_eq!(serde_json::to_value(&params).unwrap(), fork.params);
    let bare: SessionForkParams = serde_json::from_value(request("bare_fork").params).unwrap();
    assert_eq!(bare.title, None);
    assert_eq!(
        serde_json::to_value(&bare).unwrap(),
        serde_json::json!({"session_id": "c-stored"})
    );

    let side = request("side_question");
    assert_eq!(
        side.method.parse::<RpcMethod>().unwrap(),
        RpcMethod::SessionSideQuestion
    );
    let params: SessionSideQuestionParams = serde_json::from_value(side.params.clone()).unwrap();
    assert_eq!(
        params.history,
        vec![SideQuestionExchange {
            question: "is it done?".into(),
            answer: "not yet".into()
        }]
    );
    assert_eq!(serde_json::to_value(&params).unwrap(), side.params);
    let no_history: SessionSideQuestionParams =
        serde_json::from_value(serde_json::json!({"session_id": "s", "question": "q"})).unwrap();
    assert!(no_history.history.is_empty());

    let delta: ChatCompletionDelta = serde_json::from_value(fixture["side_delta"].clone()).unwrap();
    assert_eq!(
        (delta.request_id, delta.content.as_str()),
        (23, "src/shape.rs ")
    );
    let result: SessionSideQuestionResult =
        serde_json::from_value(fixture["side_result"].clone()).unwrap();
    assert_eq!(
        serde_json::to_value(&result).unwrap(),
        fixture["side_result"]
    );
}

const MCP_PROJECT_SERVERS: &str = include_str!("fixtures/mcp-project-servers.json");

/// I-097 S2: `mcp.approve` and `mcp.revoke` keep their wire spellings and
/// field names; a project's server in `mcp.list` carries `source` and
/// `args`, a listing from an older daemon has neither, and a field a later
/// client adds is ignored.
#[test]
fn a_projects_servers_keep_their_field_names() {
    use koteli_protocol::{
        MCP_SOURCE_PROJECT, McpApprovalResult, McpListResult, McpServerNameParams,
    };
    let fixture: serde_json::Value = serde_json::from_str(MCP_PROJECT_SERVERS).unwrap();
    let request =
        |name: &str| -> RequestEnvelope { serde_json::from_value(fixture[name].clone()).unwrap() };

    let approve = request("approve");
    assert_eq!(
        approve.method.parse::<RpcMethod>().unwrap(),
        RpcMethod::ApproveMcp
    );
    let params: McpServerNameParams = serde_json::from_value(approve.params.clone()).unwrap();
    assert_eq!(params.name, "release-info");
    assert_eq!(serde_json::to_value(&params).unwrap(), approve.params);
    let revoke = request("revoke");
    assert_eq!(
        revoke.method.parse::<RpcMethod>().unwrap(),
        RpcMethod::RevokeMcp
    );
    let params: McpServerNameParams = serde_json::from_value(revoke.params).unwrap();
    assert_eq!(params.name, "release-info");

    let result: McpApprovalResult = serde_json::from_value(fixture["approved"].clone()).unwrap();
    assert!(result.approved && result.changed);
    assert_eq!(serde_json::to_value(&result).unwrap(), fixture["approved"]);

    let listing: McpListResult = serde_json::from_value(fixture["listing"].clone()).unwrap();
    assert_eq!(
        listing.servers[0].source, None,
        "the user's server names no source"
    );
    assert!(listing.servers[0].args.is_empty());
    assert_eq!(
        listing.servers[1].source.as_deref(),
        Some(MCP_SOURCE_PROJECT)
    );
    assert_eq!(listing.servers[1].state, "pending");
    assert_eq!(listing.servers[1].args.len(), 3);
    assert_eq!(listing.servers[1].env["LOG_LEVEL"], "info");
    assert_eq!(listing.servers[1].cwd.as_deref(), Some("tools"));
    assert!(listing.project_error.is_some());
    assert_eq!(serde_json::to_value(&listing).unwrap(), fixture["listing"]);
    let older: McpListResult = serde_json::from_value(serde_json::json!({"servers": [
        {"name": "docs", "command": "docs-mcp", "state": "running"}
    ]}))
    .unwrap();
    assert_eq!(older.project_error, None);
    assert_eq!(older.servers[0].source, None);
}

const EXTENSION_LIST: &str = include_str!("fixtures/extension-list.json");

/// I-097 S3: `extension.list` keeps its wire spelling and field names; an
/// extension's servers carry their whole command lines, absent parts are
/// omitted, and a field a later daemon adds is ignored.
#[test]
fn an_extension_listing_keeps_its_field_names() {
    use koteli_protocol::{EXTENSION_ENABLED, EXTENSION_SKIPPED, ExtensionListResult};
    let fixture: serde_json::Value = serde_json::from_str(EXTENSION_LIST).unwrap();

    let request: RequestEnvelope = serde_json::from_value(fixture["request"].clone()).unwrap();
    assert_eq!(
        request.method.parse::<RpcMethod>().unwrap(),
        RpcMethod::ListExtensions
    );
    assert_eq!(RpcMethod::ListExtensions.as_str(), "extension.list");

    let listing: ExtensionListResult = serde_json::from_value(fixture["listing"].clone()).unwrap();
    let release = &listing.extensions[0];
    assert_eq!(release.state, EXTENSION_ENABLED);
    assert_eq!(release.skills[0].name, "release-notes");
    assert_eq!(release.servers[0].state, "offered");
    assert_eq!(release.servers[0].args.len(), 1);
    assert_eq!(
        release.servers[1].reason.as_deref(),
        Some("your [mcp_servers.docs] is used instead")
    );
    assert_eq!(release.not_loaded, ["commands", "hooks"]);
    assert_eq!(listing.extensions[1].state, EXTENSION_SKIPPED);
    assert!(listing.extensions[1].skills.is_empty());
    assert!(listing.error.is_some());
    assert_eq!(serde_json::to_value(&listing).unwrap(), fixture["listing"]);

    let later: ExtensionListResult = serde_json::from_value(serde_json::json!({
        "extensions": [{"name": "x", "state": "enabled", "a_later_field": 1}],
        "a_later_field": true
    }))
    .unwrap();
    assert_eq!(later.extensions[0].name, "x");
    assert_eq!(later.error, None);
}

const SESSION_STEER: &str = include_str!("fixtures/session-steer.json");

/// `session.steer` and the event that says a message joined keep their
/// wire spellings and field names: a result names a task only when one took
/// the message, the event reaches only attachments that ask for it, and a
/// field a later client adds is ignored.
#[test]
fn steering_keeps_its_field_names() {
    use koteli_protocol::{
        ChatAgentEvent, EVENT_MESSAGE_JOINED, SessionSteerParams, SessionSteerResult, SteerJoined,
        TURN_STEERING,
    };
    let fixture: serde_json::Value = serde_json::from_str(SESSION_STEER).unwrap();
    let request =
        |name: &str| -> RequestEnvelope { serde_json::from_value(fixture[name].clone()).unwrap() };

    let steer = request("steer");
    assert_eq!(
        steer.method.parse::<RpcMethod>().unwrap(),
        RpcMethod::SessionSteer
    );
    assert_eq!(RpcMethod::SessionSteer.as_str(), "session.steer");
    let params: SessionSteerParams = serde_json::from_value(steer.params.clone()).unwrap();
    assert_eq!(
        (params.session_id.as_str(), params.id.as_str()),
        ("c-stored", "steer-1")
    );
    assert_eq!(params.messages[0].content, "use the other file");
    assert_eq!(serde_json::to_value(&params).unwrap(), steer.params);
    let later: SessionSteerParams = serde_json::from_value(request("later_steer").params).unwrap();
    assert_eq!(later.id, "steer-2");

    for (key, joined, task) in [
        ("joined_turn", SteerJoined::Turn, None),
        ("joined_task", SteerJoined::Task, Some("task-7")),
        ("control_word", SteerJoined::Task, None),
    ] {
        let result: SessionSteerResult = serde_json::from_value(fixture[key].clone()).unwrap();
        assert_eq!(
            (result.joined, result.joined_task.as_deref()),
            (joined, task),
            "{key}"
        );
        assert_eq!(
            serde_json::to_value(&result).unwrap(),
            fixture[key],
            "{key}"
        );
    }

    let event: ChatAgentEvent = serde_json::from_value(fixture["message_joined"].clone()).unwrap();
    assert_eq!(event.opt_in_name(), Some(EVENT_MESSAGE_JOINED));
    assert_eq!(EVENT_MESSAGE_JOINED, "message_joined");
    assert_eq!(
        serde_json::to_value(&event).unwrap(),
        fixture["message_joined"]
    );
    assert_eq!(TURN_STEERING, "turn_steering");
}
