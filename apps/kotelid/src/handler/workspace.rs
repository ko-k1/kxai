//! TCP adaptation for application-owned workspace use cases.
//!
//! WHY: workspace open/call/commit/rollback is a coherent subdomain (task
//! contract + tool-call framing + close lifecycle) that dominated
//! `dispatch.rs`. Isolating it leaves `dispatch` as a thin router.

use koteli_application::daemon::{DaemonApplication, DaemonApplicationError};
use koteli_application::workspace::{WorkspaceCallOutput, WorkspaceId};
use koteli_protocol::{
    RequestEnvelope, ResponseEnvelope, WorkspaceCallParams, WorkspaceCallResult,
    WorkspaceClosedResult, WorkspaceIdParams, WorkspaceOpenParams, WorkspaceOpenResult,
    WorkspaceToolDef,
};
use koteli_shared::id::{AgentId, TaskId};

use super::response::{
    params_error_response, parse_params, serialized_response, service_error_response,
};

pub(super) async fn workspace_open(
    request: &RequestEnvelope,
    state: &DaemonApplication,
) -> ResponseEnvelope {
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

pub(super) async fn workspace_call(
    request: &RequestEnvelope,
    state: &DaemonApplication,
) -> ResponseEnvelope {
    let params: WorkspaceCallParams = match parse_params(request) {
        Ok(params) => params,
        Err(error) => return params_error_response(request, error),
    };
    let workspace_id = match parse_workspace_id(request.id, &params.workspace_id) {
        Ok(id) => id,
        Err(response) => return *response,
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

pub(super) async fn workspace_commit(
    request: &RequestEnvelope,
    state: &DaemonApplication,
) -> ResponseEnvelope {
    // WHY: commit/rollback stay explicit at the call site; the bool only
    // selects the already-resolved close path inside `close_inner`.
    close_inner(request, state, true).await
}

pub(super) async fn workspace_rollback(
    request: &RequestEnvelope,
    state: &DaemonApplication,
) -> ResponseEnvelope {
    close_inner(request, state, false).await
}

async fn close_inner(
    request: &RequestEnvelope,
    state: &DaemonApplication,
    commit: bool,
) -> ResponseEnvelope {
    let params: WorkspaceIdParams = match parse_params(request) {
        Ok(params) => params,
        Err(error) => return params_error_response(request, error),
    };
    let workspace_id = match parse_workspace_id(request.id, &params.workspace_id) {
        Ok(id) => id,
        Err(response) => return *response,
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

// Boxed: `ResponseEnvelope` is large enough to trip `clippy::result_large_err`.
fn parse_workspace_id(request_id: u64, raw: &str) -> Result<WorkspaceId, Box<ResponseEnvelope>> {
    raw.parse().map_err(|error| {
        Box::new(service_error_response(
            request_id,
            DaemonApplicationError::InvalidInput(format!("invalid workspace_id: {error}")),
        ))
    })
}
