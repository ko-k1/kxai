//! Typed request dispatch for non-streaming RPC methods.

use koteli_application::daemon::{DaemonApplication, DaemonApplicationError, parse_task_id};
use koteli_protocol::{
    AgentIdParams, AgentSteerParams, ApproveTaskParams, AuthenticateResult, GraphNodeParams,
    MemoryListParams, ProtocolErrorCode, RequestEnvelope, ResponseEnvelope, RetryTaskParams,
    RpcMethod, TaskApprovedResult, TaskCancelledResult, TaskIdParams, TaskRetriedResult,
    WorldEntityParams,
};
use koteli_shared::id::{AgentId, TaskId};

use super::response::{
    Reply, into_response, parse_optional_params_or_reply, parse_params, parse_params_or_reply,
    reply, serialized_response, service_error_response,
};
use super::{chat, conversation, workspace};

/// Answer one `method` request from the connection labelled `client`.
pub(super) async fn dispatch(
    method: RpcMethod,
    request: &RequestEnvelope,
    state: &DaemonApplication,
    client: &str,
) -> ResponseEnvelope {
    into_response(answer(method, request, state, client).await)
}

async fn answer(
    method: RpcMethod,
    request: &RequestEnvelope,
    state: &DaemonApplication,
    client: &str,
) -> Reply {
    let id = request.id;
    let chat = state.chat();
    Ok(match method {
        // WHY: the connection authenticated before any dispatch; a repeat is
        // harmless and answered the same way.
        RpcMethod::Authenticate => serialized_response(
            id,
            AuthenticateResult {
                authenticated: true,
            },
        ),
        // WHY refused here: the TCP handler answers these with the
        // connection's credential, which this dispatch does not know.
        RpcMethod::ClientTokenIssue | RpcMethod::ClientTokenList | RpcMethod::ClientTokenRevoke => {
            ResponseEnvelope::coded_err(
                id,
                ProtocolErrorCode::PermissionDenied,
                "client tokens are managed only over a TCP connection authenticated with the \
                 per-start token",
            )
        }
        // WHY refused here: a peer request needs the connection's token,
        // which the TCP handler checks; nothing else may run one.
        RpcMethod::PeerRunTask | RpcMethod::PeerTask | RpcMethod::PeerEvents => {
            ResponseEnvelope::coded_err(
                id,
                ProtocolErrorCode::PermissionDenied,
                "peer requests are taken only on a TCP connection authenticated with a peer token",
            )
        }
        RpcMethod::ListTasks => reply(id, state.tasks().list_tasks().await),
        RpcMethod::GetTask => reply(id, state.tasks().get_task(task_id(request)?).await),
        RpcMethod::CancelTask => {
            let task_id = task_id(request)?;
            let cancelled = state.tasks().cancel_task(task_id).await;
            reply(
                id,
                cancelled.map(|()| TaskCancelledResult {
                    cancelled: task_id.to_string(),
                }),
            )
        }
        RpcMethod::RetryTask => {
            let task_id = task_id(request)?;
            // WHY lenient: older clients send only `task_id`, which `task_id`
            // already checked.
            let fresh = parse_params::<RetryTaskParams>(request).is_ok_and(|params| params.fresh);
            let retried = state.tasks().retry_task_with(task_id, fresh).await;
            reply(
                id,
                retried.map(|retried| TaskRetriedResult {
                    retried: task_id.to_string(),
                    new_task_id: retried.task_id.to_string(),
                    resume: retried.resume,
                }),
            )
        }
        RpcMethod::ApproveTask => {
            let params: ApproveTaskParams = parse_params_or_reply(request)?;
            let task_id = parse_task_id(&params.task_id).map_err(|error| refusal(id, error))?;
            let approved = chat.answer_task_approval(task_id, params.deny);
            reply(
                id,
                approved.map(|approved| TaskApprovedResult {
                    task_id: task_id.to_string(),
                    approved,
                }),
            )
        }
        RpcMethod::ListMemory => {
            let params: MemoryListParams = parse_optional_params_or_reply(request)?;
            let file = params.file.map(|file| file.replace('\\', "/"));
            reply(id, state.list_memory(file.as_deref()).await)
        }
        RpcMethod::ListSkills => reply(id, state.list_skills().await),
        RpcMethod::ListMcp => reply(id, state.list_mcp().await),
        RpcMethod::ApproveMcp => {
            let params: koteli_protocol::McpServerNameParams = parse_params_or_reply(request)?;
            reply(id, state.approve_mcp(&params.name).await)
        }
        RpcMethod::RevokeMcp => {
            let params: koteli_protocol::McpServerNameParams = parse_params_or_reply(request)?;
            reply(id, state.revoke_mcp(&params.name).await)
        }
        RpcMethod::ListExtensions => reply(id, state.list_extensions().await),
        RpcMethod::RemoveMemory => reply(
            id,
            state.remove_memory(parse_params_or_reply(request)?).await,
        ),
        RpcMethod::PeerDelegate => reply(
            id,
            state.peer_delegate(parse_params_or_reply(request)?).await,
        ),
        RpcMethod::PeerTaskOf | RpcMethod::PeerEventsOf => {
            let ask = if method == RpcMethod::PeerTaskOf {
                RpcMethod::PeerTask
            } else {
                RpcMethod::PeerEvents
            };
            let params = parse_params_or_reply(request)?;
            // WHY not `reply`: the answer is JSON already, sent as it is.
            match state.peer_read_of(ask, params).await {
                Ok(result) => ResponseEnvelope::ok(id, result),
                Err(error) => service_error_response(id, error),
            }
        }
        RpcMethod::GrantVerify => {
            let params: koteli_protocol::GrantVerifyParams = parse_params_or_reply(request)?;
            reply(id, state.verify_grant(&params.token))
        }
        RpcMethod::TaskWaits => reply(id, state.tasks().waits().await),
        RpcMethod::WorldStatus => reply(id, state.world_status().await),
        RpcMethod::WorldEntity => {
            let params: WorldEntityParams = parse_params_or_reply(request)?;
            reply(id, state.world_entity(&params.target).await)
        }
        RpcMethod::WorldWhy => {
            let params: koteli_protocol::WorldWhyParams = parse_params_or_reply(request)?;
            reply(id, state.world_why(&params.target, params.depth).await)
        }
        RpcMethod::ModelList => reply(
            id,
            state
                .models()
                .list(parse_optional_params_or_reply(request)?)
                .await,
        ),
        RpcMethod::ListAgents => reply(id, state.agents().list_agents().await),
        RpcMethod::KillAgent => {
            let params: AgentIdParams = parse_params_or_reply(request)?;
            let agent_id = agent_id(id, &params.agent_id)?;
            reply(id, state.agents().kill_agent(agent_id).await)
        }
        RpcMethod::AgentSteer => {
            let params: AgentSteerParams = parse_params_or_reply(request)?;
            let agent_id = agent_id(id, &params.agent_id)?;
            reply(id, state.agents().steer(agent_id, params.steer).await)
        }
        RpcMethod::GraphSnapshot => reply(id, state.graph().snapshot().await),
        RpcMethod::GraphNode => {
            let params: GraphNodeParams = parse_params_or_reply(request)?;
            reply(id, state.graph().node(&params.id, params.min_cursor).await)
        }
        RpcMethod::GetAgentProfiles => serialized_response(id, state.agents().profiles()),
        RpcMethod::DaemonStatus => reply(id, state.status().await),
        RpcMethod::ChatCompletion => chat::complete(request, chat).await?,
        RpcMethod::ChatSessionStart => chat::start_session(request, chat).await?,
        RpcMethod::ChatSessionGet => chat::get_session(request, chat).await?,
        RpcMethod::ChatSessionResolve => chat::resolve_session(request, chat).await?,
        RpcMethod::ChatSessionCancel => chat::cancel_session(request, chat).await?,
        RpcMethod::ChatAgentStart => chat::start_agent_turn(request, chat, client).await?,
        RpcMethod::ChatAgentConfirm => chat::confirm_agent_tool(request, chat, client).await?,
        RpcMethod::ChatAgentInput => chat::input_agent_tool(request, chat).await?,
        RpcMethod::ChatAgentUndo => chat::undo_agent_turn(request, chat).await?,
        RpcMethod::ConversationCreate => conversation::create(request, chat).await?,
        RpcMethod::ConversationList => conversation::list(request, chat).await,
        RpcMethod::ConversationGet => conversation::get(request, chat).await?,
        RpcMethod::ConversationSend => conversation::send(request, chat, client).await?,
        RpcMethod::ConversationCompact => conversation::compact(request, chat).await?,
        RpcMethod::ConversationRename => conversation::rename(request, chat).await?,
        RpcMethod::ConversationDelete => conversation::delete(request, chat).await?,
        RpcMethod::ConversationPermissions => conversation::permissions(request, chat).await?,
        RpcMethod::SessionFork => conversation::fork(request, chat).await?,
        RpcMethod::SessionSteer => conversation::steer(request, chat, client).await?,
        RpcMethod::WorkspaceOpen => workspace::open(request, state).await?,
        RpcMethod::WorkspaceCall => workspace::call(request, state).await?,
        RpcMethod::WorkspaceCommit => workspace::close(request, state, true).await?,
        RpcMethod::WorkspaceRollback => workspace::close(request, state, false).await?,
        // WHY routed before dispatch: `session.*` answers through the method
        // it replaces, and `session.attach` streams on the connection.
        RpcMethod::Subscribe
        | RpcMethod::Unsubscribe
        | RpcMethod::ChatCompletionStream
        | RpcMethod::ChatSessionAttach
        | RpcMethod::SessionCreate
        | RpcMethod::SessionList
        | RpcMethod::SessionMessages
        | RpcMethod::SessionSend
        | RpcMethod::SessionCompact
        | RpcMethod::SessionRename
        | RpcMethod::SessionDelete
        | RpcMethod::SessionPermissions
        | RpcMethod::SessionAttach
        | RpcMethod::SessionCancel
        | RpcMethod::SessionRun
        | RpcMethod::SessionConfirm
        | RpcMethod::SessionInput
        | RpcMethod::SessionUndo
        | RpcMethod::SessionImport
        | RpcMethod::SessionSideQuestion => ResponseEnvelope::coded_err(
            id,
            ProtocolErrorCode::Internal,
            "connection-scoped method reached regular dispatch",
        ),
    })
}

/// A use case's error as a refusal `?` can return.
fn refusal(request_id: u64, error: DaemonApplicationError) -> Box<ResponseEnvelope> {
    Box::new(service_error_response(request_id, error))
}

/// The request's `task_id`, or the invalid-request reply to send.
fn task_id(request: &RequestEnvelope) -> Result<TaskId, Box<ResponseEnvelope>> {
    let params: TaskIdParams = parse_params_or_reply(request)?;
    parse_task_id(&params.task_id).map_err(|error| refusal(request.id, error))
}

/// `raw` as an agent id, or the invalid-request reply to send.
fn agent_id(request_id: u64, raw: &str) -> Result<AgentId, Box<ResponseEnvelope>> {
    raw.parse().map_err(|error| {
        refusal(
            request_id,
            DaemonApplicationError::InvalidInput(format!("invalid agent_id: {error}")),
        )
    })
}

#[cfg(test)]
mod tests {
    use koteli_protocol::{RequestEnvelope, RpcMethod};
    use serde_json::{Value, json};

    use crate::handler::dispatch_request;
    use crate::test_support;

    /// What dispatch answers to each request, error code and message, as a
    /// line; `ok` for a success. Pinned before the handlers were folded onto
    /// shared helpers, so the fold cannot change an answer unseen.
    #[tokio::test]
    async fn every_answer_keeps_its_code_and_message() {
        let (_project, runtime, application) = test_support::daemon().await;
        let cases: Vec<(&str, Value)> = vec![
            (RpcMethod::Authenticate.as_str(), Value::Null),
            (RpcMethod::GetTask.as_str(), json!({})),
            (RpcMethod::GetTask.as_str(), json!({"task_id": "nope"})),
            (RpcMethod::CancelTask.as_str(), json!({"task_id": "nope"})),
            (RpcMethod::RetryTask.as_str(), json!({"task_id": "nope"})),
            (RpcMethod::ApproveTask.as_str(), json!({})),
            (RpcMethod::ApproveTask.as_str(), json!({"task_id": "nope"})),
            (RpcMethod::KillAgent.as_str(), json!({})),
            (RpcMethod::KillAgent.as_str(), json!({"agent_id": "nope"})),
            (RpcMethod::AgentSteer.as_str(), json!({})),
            (RpcMethod::WorldEntity.as_str(), json!({})),
            (RpcMethod::WorldWhy.as_str(), json!({})),
            (RpcMethod::GraphNode.as_str(), json!({})),
            (RpcMethod::ListMemory.as_str(), json!({"file": 5})),
            (RpcMethod::RemoveMemory.as_str(), json!({"number": 1})),
            (RpcMethod::ApproveMcp.as_str(), json!({})),
            (RpcMethod::RevokeMcp.as_str(), json!({"name": 5})),
            (RpcMethod::ModelList.as_str(), json!(5)),
            (RpcMethod::ConversationCreate.as_str(), json!(5)),
            (RpcMethod::ConversationGet.as_str(), json!({})),
            (
                RpcMethod::ConversationDelete.as_str(),
                json!({"session_id": "nope"}),
            ),
            (RpcMethod::ConversationRename.as_str(), json!({})),
            (RpcMethod::ChatCompletion.as_str(), json!({})),
            (
                RpcMethod::ChatSessionGet.as_str(),
                json!({"session_id": "nope"}),
            ),
            (
                RpcMethod::ChatSessionResolve.as_str(),
                json!({"conversation_id": "nope"}),
            ),
            (RpcMethod::ChatAgentStart.as_str(), json!({})),
            (RpcMethod::ChatAgentUndo.as_str(), json!({})),
            (RpcMethod::PeerDelegate.as_str(), json!({})),
            (RpcMethod::GrantVerify.as_str(), json!({})),
            (
                RpcMethod::WorkspaceOpen.as_str(),
                json!({"task_id": "nope"}),
            ),
            // WHY keys in sorted order: the line prints `params`, and
            // serde_json keeps insertion order when a crate of the workspace
            // build turns on its `preserve_order`, and sorts the keys
            // otherwise; written sorted, both builds print the same line.
            (
                RpcMethod::WorkspaceCall.as_str(),
                json!({"arguments": {}, "tool": "read", "workspace_id": "nope"}),
            ),
            (
                RpcMethod::WorkspaceCommit.as_str(),
                json!({"workspace_id": "nope"}),
            ),
            (RpcMethod::WorkspaceRollback.as_str(), json!({})),
            (RpcMethod::ClientTokenIssue.as_str(), json!({})),
            (RpcMethod::PeerRunTask.as_str(), json!({})),
            (RpcMethod::Subscribe.as_str(), json!({})),
            ("nope", Value::Null),
        ];
        let mut answers = Vec::new();
        for (id, (method, params)) in cases.into_iter().enumerate() {
            let request = RequestEnvelope::new(id as u64, method, params.clone());
            let response = dispatch_request(&request, &application).await;
            assert_eq!(response.id, id as u64);
            answers.push(match (&response.error_code, &response.error) {
                (Some(code), Some(message)) => format!("{method} {params} => {code:?}: {message}"),
                _ => format!("{method} {params} => ok"),
            });
        }
        let expected = [
            "authenticate null => ok",
            "get_task {} => InvalidRequest: invalid get_task parameters: missing field `task_id`",
            "get_task {\"task_id\":\"nope\"} => InvalidRequest: invalid task id: invalid character: found `n` at 0",
            "cancel_task {\"task_id\":\"nope\"} => InvalidRequest: invalid task id: invalid character: found `n` at 0",
            "retry_task {\"task_id\":\"nope\"} => InvalidRequest: invalid task id: invalid character: found `n` at 0",
            "approve_task {} => InvalidRequest: invalid approve_task parameters: missing field `task_id`",
            "approve_task {\"task_id\":\"nope\"} => InvalidRequest: invalid task id: invalid character: found `n` at 0",
            "kill_agent {} => InvalidRequest: invalid kill_agent parameters: missing field `agent_id`",
            "kill_agent {\"agent_id\":\"nope\"} => InvalidRequest: invalid agent_id: invalid character: found `n` at 0",
            "agent.steer {} => InvalidRequest: invalid agent.steer parameters: missing field `agent_id`",
            "world.entity {} => InvalidRequest: invalid world.entity parameters: missing field `target`",
            "world.why {} => InvalidRequest: invalid world.why parameters: missing field `target`",
            "graph.node {} => InvalidRequest: invalid graph.node parameters: missing field `id`",
            "memory.list {\"file\":5} => InvalidRequest: invalid memory.list parameters: invalid type: integer `5`, expected a string",
            "memory.remove {\"number\":1} => InvalidRequest: invalid memory.remove parameters: missing field `text`",
            "mcp.approve {} => InvalidRequest: invalid mcp.approve parameters: missing field `name`",
            "mcp.revoke {\"name\":5} => InvalidRequest: invalid mcp.revoke parameters: invalid type: integer `5`, expected a string",
            "model.list 5 => InvalidRequest: invalid model.list parameters: invalid type: integer `5`, expected struct ModelListParams",
            "conversation.create 5 => InvalidRequest: invalid conversation.create parameters: invalid type: integer `5`, expected struct SessionCreateParams",
            "conversation.get {} => InvalidRequest: invalid conversation.get parameters: missing field `session_id`",
            "conversation.delete {\"session_id\":\"nope\"} => ok",
            "conversation.rename {} => InvalidRequest: invalid conversation.rename parameters: missing field `session_id`",
            "chat_completion {} => Provider: Invalid response: invalid chat_completion parameters: missing field `messages`",
            "chat_session.get {\"session_id\":\"nope\"} => NotFound: chat session is unavailable",
            "chat_session.resolve {\"conversation_id\":\"nope\"} => NotFound: chat session is unavailable",
            "chat_agent.start {} => InvalidRequest: invalid chat_agent.start parameters: missing field `conversation_id`",
            "chat_agent.undo {} => InvalidRequest: invalid chat_agent.undo parameters: missing field `conversation_id`",
            "peer.delegate {} => InvalidRequest: invalid peer.delegate parameters: missing field `peer`",
            "grant.verify {} => InvalidRequest: invalid grant.verify parameters: missing field `token`",
            "workspace.open {\"task_id\":\"nope\"} => InvalidRequest: invalid task_id: invalid character: found `n` at 0",
            "workspace.call {\"arguments\":{},\"tool\":\"read\",\"workspace_id\":\"nope\"} => InvalidRequest: invalid workspace_id: invalid character: found `n` at 0",
            "workspace.commit {\"workspace_id\":\"nope\"} => InvalidRequest: invalid workspace_id: invalid character: found `n` at 0",
            "workspace.rollback {} => InvalidRequest: invalid workspace.rollback parameters: missing field `workspace_id`",
            "client_token.issue {} => PermissionDenied: client tokens are managed only over a TCP connection authenticated with the per-start token",
            "peer.run_task {} => PermissionDenied: peer requests are taken only on a TCP connection authenticated with a peer token",
            "subscribe {} => Internal: connection-scoped method reached regular dispatch",
            "nope null => MethodNotFound: unknown method: nope",
        ];
        assert_eq!(answers, expected, "\n{}", answers.join("\n"));
        runtime.shutdown().await.unwrap();
    }
}
