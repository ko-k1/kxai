//! Typed request dispatch for non-streaming RPC methods.

use kxai_application::daemon::{DaemonApplication, DaemonApplicationError};
use kxai_application::workspace::WorkspaceCallOutput;
use kxai_protocol::{
    AgentIdParams, AgentKilledResult, RequestEnvelope, ResponseEnvelope, RpcMethod,
    SubmitTaskParams, TaskCancelledResult, TaskCreatedResult, TaskIdParams, TaskRetriedResult,
    WorkspaceCallParams, WorkspaceCallResult, WorkspaceClosedResult, WorkspaceIdParams,
    WorkspaceOpenParams, WorkspaceOpenResult, WorkspaceToolDef,
};
use kxai_shared::id::{AgentId, TaskId};

use super::chat;
use super::response::{
    method_not_found_response, params_error_response, parse_params, serialized_response,
    service_error_response,
};

pub(super) async fn dispatch(
    request: &RequestEnvelope,
    state: &DaemonApplication,
) -> ResponseEnvelope {
    match request.method.parse::<RpcMethod>() {
        Ok(RpcMethod::SubmitTask) => submit_task(request, state).await,
        Ok(RpcMethod::ListTasks) => list_tasks(request, state).await,
        Ok(RpcMethod::GetTask) => get_task(request, state).await,
        Ok(RpcMethod::CancelTask) => cancel_task(request, state).await,
        Ok(RpcMethod::RetryTask) => retry_task(request, state).await,
        Ok(RpcMethod::ListAgents) => list_agents(request, state).await,
        Ok(RpcMethod::KillAgent) => kill_agent(request, state).await,
        Ok(RpcMethod::GetAgentProfiles) => {
            serialized_response(request.id, state.agents().profiles())
        }
        Ok(RpcMethod::ChatCompletion) => chat::complete(request, state.chat()).await,
        Ok(RpcMethod::ChatSessionStart) => chat::start_session(request, state.chat()).await,
        Ok(RpcMethod::ChatSessionGet) => chat::get_session(request, state.chat()).await,
        Ok(RpcMethod::ChatSessionResolve) => chat::resolve_session(request, state.chat()).await,
        Ok(RpcMethod::ChatSessionCancel) => chat::cancel_session(request, state.chat()).await,
        Ok(RpcMethod::DaemonStatus) => match state.status().await {
            Ok(status) => serialized_response(request.id, status),
            Err(error) => service_error_response(request.id, error),
        },
        Ok(RpcMethod::WorkspaceOpen) => workspace_open(request, state).await,
        Ok(RpcMethod::WorkspaceCall) => workspace_call(request, state).await,
        Ok(RpcMethod::WorkspaceCommit) => workspace_commit(request, state).await,
        Ok(RpcMethod::WorkspaceRollback) => workspace_rollback(request, state).await,
        Ok(
            RpcMethod::Subscribe
            | RpcMethod::Unsubscribe
            | RpcMethod::ChatCompletionStream
            | RpcMethod::ChatSessionAttach,
        ) => ResponseEnvelope::coded_err(
            request.id,
            kxai_protocol::ProtocolErrorCode::Internal,
            "connection-scoped method reached regular dispatch",
        ),
        Err(_) => method_not_found_response(request),
    }
}

async fn workspace_open(request: &RequestEnvelope, state: &DaemonApplication) -> ResponseEnvelope {
    let params: WorkspaceOpenParams = match parse_params(request) {
        Ok(params) => params,
        Err(error) => return params_error_response(request, error),
    };
    let task_id = match params.task_id.parse::<TaskId>() {
        Ok(task_id) => task_id,
        Err(error) => {
            return service_error_response(
                request.id,
                DaemonApplicationError::InvalidInput(format!("invalid task_id: {error}")),
            );
        }
    };
    let task = match state.tasks().task_contract(task_id).await {
        Ok(task) => task,
        Err(error) => return service_error_response(request.id, error),
    };
    let agent_id = task.owner.unwrap_or_else(AgentId::new);
    match state.workspaces().open_task(&task, agent_id).await {
        Ok(opened) => serialized_response(
            request.id,
            WorkspaceOpenResult {
                workspace_id: opened.id.to_string(),
                tools: opened
                    .tools
                    .into_iter()
                    .map(|tool| WorkspaceToolDef {
                        name: tool.name,
                        description: tool.description,
                        input_schema: tool.input_schema,
                        is_destructive: tool.is_destructive,
                    })
                    .collect(),
            },
        ),
        Err(error) => service_error_response(
            request.id,
            DaemonApplicationError::InvalidInput(error.to_string()),
        ),
    }
}

async fn workspace_call(request: &RequestEnvelope, state: &DaemonApplication) -> ResponseEnvelope {
    let params: WorkspaceCallParams = match parse_params(request) {
        Ok(params) => params,
        Err(error) => return params_error_response(request, error),
    };
    let workspace_id = match params.workspace_id.parse() {
        Ok(id) => id,
        Err(error) => {
            return service_error_response(
                request.id,
                DaemonApplicationError::InvalidInput(format!("invalid workspace_id: {error}")),
            );
        }
    };
    match state
        .workspaces()
        .call(workspace_id, &params.tool, params.arguments)
        .await
    {
        Ok(WorkspaceCallOutput::Success(output)) => serialized_response(
            request.id,
            WorkspaceCallResult {
                success: true,
                output,
            },
        ),
        Ok(WorkspaceCallOutput::Error(output)) => serialized_response(
            request.id,
            WorkspaceCallResult {
                success: false,
                output,
            },
        ),
        Err(error) => service_error_response(
            request.id,
            DaemonApplicationError::InvalidInput(error.to_string()),
        ),
    }
}

async fn workspace_commit(
    request: &RequestEnvelope,
    state: &DaemonApplication,
) -> ResponseEnvelope {
    workspace_close(request, state, true).await
}

async fn workspace_rollback(
    request: &RequestEnvelope,
    state: &DaemonApplication,
) -> ResponseEnvelope {
    workspace_close(request, state, false).await
}

async fn workspace_close(
    request: &RequestEnvelope,
    state: &DaemonApplication,
    commit: bool,
) -> ResponseEnvelope {
    let params: WorkspaceIdParams = match parse_params(request) {
        Ok(params) => params,
        Err(error) => return params_error_response(request, error),
    };
    let workspace_id = match params.workspace_id.parse() {
        Ok(id) => id,
        Err(error) => {
            return service_error_response(
                request.id,
                DaemonApplicationError::InvalidInput(format!("invalid workspace_id: {error}")),
            );
        }
    };
    let result = if commit {
        state.workspaces().commit(workspace_id).await
    } else {
        state.workspaces().rollback(workspace_id).await
    };
    match result {
        Ok(()) => serialized_response(request.id, WorkspaceClosedResult { closed: true }),
        Err(error) => service_error_response(
            request.id,
            DaemonApplicationError::InvalidInput(error.to_string()),
        ),
    }
}

async fn submit_task(request: &RequestEnvelope, state: &DaemonApplication) -> ResponseEnvelope {
    let params: SubmitTaskParams = match parse_params(request) {
        Ok(params) => params,
        Err(error) => return params_error_response(request, error),
    };
    match state.tasks().submit_task(params).await {
        Ok(task_id) => serialized_response(
            request.id,
            TaskCreatedResult {
                task_id: task_id.to_string(),
            },
        ),
        Err(error) => service_error_response(request.id, error),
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
        Err(message) => {
            return service_error_response(
                request.id,
                DaemonApplicationError::InvalidInput(message),
            );
        }
    };
    match state.tasks().get_task(task_id).await {
        Ok(task) => serialized_response(request.id, task),
        Err(error) => service_error_response(request.id, error),
    }
}

async fn cancel_task(request: &RequestEnvelope, state: &DaemonApplication) -> ResponseEnvelope {
    let task_id = match task_id(request) {
        Ok(task_id) => task_id,
        Err(message) => {
            return service_error_response(
                request.id,
                DaemonApplicationError::InvalidInput(message),
            );
        }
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
        Err(message) => {
            return service_error_response(
                request.id,
                DaemonApplicationError::InvalidInput(message),
            );
        }
    };
    match state.tasks().retry_task(task_id).await {
        Ok(new_task_id) => serialized_response(
            request.id,
            TaskRetriedResult {
                retried: task_id.to_string(),
                new_task_id: new_task_id.to_string(),
            },
        ),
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

fn task_id(request: &RequestEnvelope) -> Result<TaskId, String> {
    let params: TaskIdParams = parse_params(request).map_err(|error| error.message().to_owned())?;
    params
        .task_id
        .parse::<TaskId>()
        .map_err(|error| format!("invalid task_id: {error}"))
}
