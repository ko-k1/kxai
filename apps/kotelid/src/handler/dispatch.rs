//! Typed request dispatch for non-streaming RPC methods.

use koteli_application::daemon::{DaemonApplication, DaemonApplicationError, parse_task_id};
use koteli_protocol::{
    AgentIdParams, AgentKilledResult, AgentSteerParams, ApproveTaskParams, AuthenticateResult,
    GraphNodeParams, MemoryListParams, RequestEnvelope, ResponseEnvelope, RetryTaskParams,
    RpcMethod, TaskApprovedResult, TaskCancelledResult, TaskIdParams, TaskRetriedResult,
    WorldEntityParams,
};
use koteli_shared::id::{AgentId, TaskId};

use super::response::{
    method_not_found_response, params_error_response, parse_params, parse_params_or_reply,
    serialized_response, service_error_response,
};
use super::workspace::{workspace_call, workspace_commit, workspace_open, workspace_rollback};
use super::{chat, conversation};

/// Answer one request from the connection labelled `client`.
pub(super) async fn dispatch(
    request: &RequestEnvelope,
    state: &DaemonApplication,
    client: &str,
) -> ResponseEnvelope {
    match request.method.parse::<RpcMethod>() {
        // WHY: the connection authenticated before any dispatch; a repeat is
        // harmless and answered the same way.
        Ok(RpcMethod::Authenticate) => serialized_response(
            request.id,
            AuthenticateResult {
                authenticated: true,
            },
        ),
        // WHY refused here: the TCP handler answers these with the
        // connection's credential, which this dispatch does not know.
        Ok(
            RpcMethod::ClientTokenIssue | RpcMethod::ClientTokenList | RpcMethod::ClientTokenRevoke,
        ) => ResponseEnvelope::coded_err(
            request.id,
            koteli_protocol::ProtocolErrorCode::PermissionDenied,
            "client tokens are managed only over a TCP connection authenticated with the \
             per-start token",
        ),
        Ok(RpcMethod::ListTasks) => list_tasks(request, state).await,
        Ok(RpcMethod::GetTask) => get_task(request, state).await,
        Ok(RpcMethod::CancelTask) => cancel_task(request, state).await,
        Ok(RpcMethod::RetryTask) => retry_task(request, state).await,
        Ok(RpcMethod::ApproveTask) => approve_task(request, state),
        Ok(RpcMethod::ListMemory) => list_memory(request, state).await,
        // WHY refused here: a peer request needs the connection's token,
        // which the TCP handler checks; nothing else may run one.
        Ok(RpcMethod::PeerRunTask | RpcMethod::PeerTask | RpcMethod::PeerEvents) => {
            ResponseEnvelope::coded_err(
                request.id,
                koteli_protocol::ProtocolErrorCode::PermissionDenied,
                "peer requests are taken only on a TCP connection authenticated with a peer token",
            )
        }
        Ok(RpcMethod::PeerDelegate) => {
            match parse_params_or_reply::<koteli_protocol::PeerDelegateParams>(request) {
                Ok(params) => match state.peer_delegate(params).await {
                    Ok(result) => serialized_response(request.id, result),
                    Err(error) => service_error_response(request.id, error),
                },
                Err(reply) => *reply,
            }
        }
        Ok(method @ (RpcMethod::PeerTaskOf | RpcMethod::PeerEventsOf)) => {
            let ask = if method == RpcMethod::PeerTaskOf {
                RpcMethod::PeerTask
            } else {
                RpcMethod::PeerEvents
            };
            match parse_params_or_reply::<koteli_protocol::PeerReadParams>(request) {
                Ok(params) => match state.peer_read_of(ask, params).await {
                    Ok(result) => ResponseEnvelope::ok(request.id, result),
                    Err(error) => service_error_response(request.id, error),
                },
                Err(reply) => *reply,
            }
        }
        Ok(RpcMethod::GrantVerify) => {
            match parse_params_or_reply::<koteli_protocol::GrantVerifyParams>(request) {
                Ok(params) => match state.verify_grant(&params.token) {
                    Ok(result) => serialized_response(request.id, result),
                    Err(error) => service_error_response(request.id, error),
                },
                Err(reply) => *reply,
            }
        }
        Ok(RpcMethod::TaskWaits) => match state.tasks().waits().await {
            Ok(result) => serialized_response(request.id, result),
            Err(error) => service_error_response(request.id, error),
        },
        Ok(RpcMethod::WorldStatus) => match state.world_status().await {
            Ok(result) => serialized_response(request.id, result),
            Err(error) => service_error_response(request.id, error),
        },
        Ok(RpcMethod::WorldEntity) => world_entity(request, state).await,
        Ok(RpcMethod::WorldWhy) => world_why(request, state).await,
        Ok(RpcMethod::ModelList) => model_list(request, state).await,
        Ok(RpcMethod::ListAgents) => list_agents(request, state).await,
        Ok(RpcMethod::KillAgent) => kill_agent(request, state).await,
        Ok(RpcMethod::AgentSteer) => steer_agent(request, state).await,
        Ok(RpcMethod::GraphSnapshot) => match state.graph().snapshot().await {
            Ok(snapshot) => serialized_response(request.id, snapshot),
            Err(error) => service_error_response(request.id, error),
        },
        Ok(RpcMethod::GraphNode) => graph_node(request, state).await,
        Ok(RpcMethod::GetAgentProfiles) => {
            serialized_response(request.id, state.agents().profiles())
        }
        Ok(RpcMethod::ChatCompletion) => chat::complete(request, state.chat()).await,
        Ok(RpcMethod::ChatSessionStart) => chat::start_session(request, state.chat()).await,
        Ok(RpcMethod::ChatSessionGet) => chat::get_session(request, state.chat()).await,
        Ok(RpcMethod::ChatSessionResolve) => chat::resolve_session(request, state.chat()).await,
        Ok(RpcMethod::ChatSessionCancel) => chat::cancel_session(request, state.chat()).await,
        Ok(RpcMethod::ChatAgentStart) => {
            chat::start_agent_turn(request, state.chat(), client).await
        }
        Ok(RpcMethod::ChatAgentConfirm) => {
            chat::confirm_agent_tool(request, state.chat(), client).await
        }
        Ok(RpcMethod::ChatAgentInput) => chat::input_agent_tool(request, state.chat()).await,
        Ok(RpcMethod::ChatAgentUndo) => chat::undo_agent_turn(request, state.chat()).await,
        Ok(RpcMethod::ConversationCreate) => conversation::create(request, state.chat()).await,
        Ok(RpcMethod::ConversationList) => conversation::list(request, state.chat()).await,
        Ok(RpcMethod::ConversationGet) => conversation::get(request, state.chat()).await,
        Ok(RpcMethod::ConversationSend) => conversation::send(request, state.chat(), client).await,
        Ok(RpcMethod::ConversationCompact) => conversation::compact(request, state.chat()).await,
        Ok(RpcMethod::ConversationRename) => conversation::rename(request, state.chat()).await,
        Ok(RpcMethod::ConversationDelete) => conversation::delete(request, state.chat()).await,
        Ok(RpcMethod::ConversationPermissions) => {
            conversation::permissions(request, state.chat()).await
        }
        Ok(RpcMethod::DaemonStatus) => match state.status().await {
            Ok(status) => serialized_response(request.id, status),
            Err(error) => service_error_response(request.id, error),
        },
        Ok(RpcMethod::WorkspaceOpen) => workspace_open(request, state).await,
        Ok(RpcMethod::WorkspaceCall) => workspace_call(request, state).await,
        Ok(RpcMethod::WorkspaceCommit) => workspace_commit(request, state).await,
        Ok(RpcMethod::WorkspaceRollback) => workspace_rollback(request, state).await,
        // WHY routed before dispatch: `session.*` answers through the method
        // it replaces, and `session.attach` streams on the connection.
        Ok(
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
            | RpcMethod::SessionImport,
        ) => ResponseEnvelope::coded_err(
            request.id,
            koteli_protocol::ProtocolErrorCode::Internal,
            "connection-scoped method reached regular dispatch",
        ),
        Err(_) => method_not_found_response(request),
    }
}

async fn list_tasks(request: &RequestEnvelope, state: &DaemonApplication) -> ResponseEnvelope {
    match state.tasks().list_tasks().await {
        Ok(tasks) => serialized_response(request.id, tasks),
        Err(error) => service_error_response(request.id, error),
    }
}

async fn get_task(request: &RequestEnvelope, state: &DaemonApplication) -> ResponseEnvelope {
    let task_id = match task_id(request) {
        Ok(task_id) => task_id,
        Err(reply) => return *reply,
    };
    match state.tasks().get_task(task_id).await {
        Ok(task) => serialized_response(request.id, task),
        Err(error) => service_error_response(request.id, error),
    }
}

async fn cancel_task(request: &RequestEnvelope, state: &DaemonApplication) -> ResponseEnvelope {
    let task_id = match task_id(request) {
        Ok(task_id) => task_id,
        Err(reply) => return *reply,
    };
    match state.tasks().cancel_task(task_id).await {
        Ok(()) => serialized_response(
            request.id,
            TaskCancelledResult {
                cancelled: task_id.to_string(),
            },
        ),
        Err(error) => service_error_response(request.id, error),
    }
}

async fn retry_task(request: &RequestEnvelope, state: &DaemonApplication) -> ResponseEnvelope {
    let task_id = match task_id(request) {
        Ok(task_id) => task_id,
        Err(reply) => return *reply,
    };
    // WHY lenient: older clients send only `task_id`, which `task_id`
    // already checked.
    let fresh = parse_params::<RetryTaskParams>(request).is_ok_and(|params| params.fresh);
    match state.tasks().retry_task_with(task_id, fresh).await {
        Ok(retried) => serialized_response(
            request.id,
            TaskRetriedResult {
                retried: task_id.to_string(),
                new_task_id: retried.task_id.to_string(),
                resume: retried.resume,
            },
        ),
        Err(error) => service_error_response(request.id, error),
    }
}

fn approve_task(request: &RequestEnvelope, state: &DaemonApplication) -> ResponseEnvelope {
    let params: ApproveTaskParams = match parse_params_or_reply(request) {
        Ok(params) => params,
        Err(reply) => return *reply,
    };
    let task_id = match parse_task_id(&params.task_id) {
        Ok(task_id) => task_id,
        Err(error) => return service_error_response(request.id, error),
    };
    match state.chat().answer_task_approval(task_id, params.deny) {
        Ok(approved) => serialized_response(
            request.id,
            TaskApprovedResult {
                task_id: task_id.to_string(),
                approved,
            },
        ),
        Err(error) => service_error_response(request.id, error),
    }
}

async fn world_entity(request: &RequestEnvelope, state: &DaemonApplication) -> ResponseEnvelope {
    let params: WorldEntityParams = match parse_params_or_reply(request) {
        Ok(params) => params,
        Err(reply) => return *reply,
    };
    match state.world_entity(&params.target).await {
        Ok(result) => serialized_response(request.id, result),
        Err(error) => service_error_response(request.id, error),
    }
}

async fn world_why(request: &RequestEnvelope, state: &DaemonApplication) -> ResponseEnvelope {
    let params: koteli_protocol::WorldWhyParams = match parse_params_or_reply(request) {
        Ok(params) => params,
        Err(reply) => return *reply,
    };
    match state.world_why(&params.target, params.depth).await {
        Ok(result) => serialized_response(request.id, result),
        Err(error) => service_error_response(request.id, error),
    }
}

async fn model_list(request: &RequestEnvelope, state: &DaemonApplication) -> ResponseEnvelope {
    // WHY: every parameter is optional, so a request without any lists all.
    let params: koteli_protocol::ModelListParams = if request.params.is_null() {
        koteli_protocol::ModelListParams::default()
    } else {
        match parse_params_or_reply(request) {
            Ok(params) => params,
            Err(reply) => return *reply,
        }
    };
    match state.models().list(params).await {
        Ok(result) => serialized_response(request.id, result),
        Err(error) => service_error_response(request.id, error),
    }
}

async fn list_memory(request: &RequestEnvelope, state: &DaemonApplication) -> ResponseEnvelope {
    // WHY: every parameter is optional, so a request without any lists all.
    let params: MemoryListParams = if request.params.is_null() {
        MemoryListParams::default()
    } else {
        match parse_params_or_reply(request) {
            Ok(params) => params,
            Err(reply) => return *reply,
        }
    };
    let file = params.file.map(|file| file.replace('\\', "/"));
    match state.list_memory(file.as_deref()).await {
        Ok(result) => serialized_response(request.id, result),
        Err(error) => service_error_response(request.id, error),
    }
}

async fn list_agents(request: &RequestEnvelope, state: &DaemonApplication) -> ResponseEnvelope {
    match state.agents().list_agents().await {
        Ok(agents) => serialized_response(request.id, agents),
        Err(error) => service_error_response(request.id, error),
    }
}

async fn kill_agent(request: &RequestEnvelope, state: &DaemonApplication) -> ResponseEnvelope {
    let params: AgentIdParams = match parse_params(request) {
        Ok(params) => params,
        Err(error) => return params_error_response(request, error),
    };
    let agent_id = match params.agent_id.parse::<AgentId>() {
        Ok(agent_id) => agent_id,
        Err(error) => {
            return service_error_response(
                request.id,
                DaemonApplicationError::InvalidInput(format!("invalid agent_id: {error}")),
            );
        }
    };
    match state.agents().kill_agent(agent_id).await {
        Ok(AgentKilledResult { killed, task_id }) => {
            serialized_response(request.id, AgentKilledResult { killed, task_id })
        }
        Err(error) => service_error_response(request.id, error),
    }
}

async fn steer_agent(request: &RequestEnvelope, state: &DaemonApplication) -> ResponseEnvelope {
    let params: AgentSteerParams = match parse_params(request) {
        Ok(params) => params,
        Err(error) => return params_error_response(request, error),
    };
    let agent_id = match params.agent_id.parse::<AgentId>() {
        Ok(agent_id) => agent_id,
        Err(error) => {
            return service_error_response(
                request.id,
                DaemonApplicationError::InvalidInput(format!("invalid agent_id: {error}")),
            );
        }
    };
    match state.agents().steer(agent_id, params.steer).await {
        Ok(result) => serialized_response(request.id, result),
        Err(error) => service_error_response(request.id, error),
    }
}

async fn graph_node(request: &RequestEnvelope, state: &DaemonApplication) -> ResponseEnvelope {
    let params: GraphNodeParams = match parse_params_or_reply(request) {
        Ok(params) => params,
        Err(reply) => return *reply,
    };
    match state.graph().node(&params.id, params.min_cursor).await {
        Ok(detail) => serialized_response(request.id, detail),
        Err(error) => service_error_response(request.id, error),
    }
}

/// The request's `task_id`, or the invalid-request reply to send.
fn task_id(request: &RequestEnvelope) -> Result<TaskId, Box<ResponseEnvelope>> {
    let params: TaskIdParams = parse_params_or_reply(request)?;
    parse_task_id(&params.task_id)
        .map_err(|error| Box::new(service_error_response(request.id, error)))
}
