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

use super::response::{Reply, parse_params_or_reply, reply, service_error_response};

pub(super) async fn open(request: &RequestEnvelope, state: &DaemonApplication) -> Reply {
    let params: WorkspaceOpenParams = parse_params_or_reply(request)?;
    let task_id = params
        .task_id
        .parse::<TaskId>()
        .map_err(|error| invalid(request.id, format!("invalid task_id: {error}")))?;
    let task = state
        .tasks()
        .task_contract(task_id)
        .await
        .map_err(|error| Box::new(service_error_response(request.id, error)))?;
    let agent_id = task.owner.unwrap_or_else(AgentId::new);
    let opened = state.workspaces().open_task(&task, agent_id).await;
    Ok(reply(
        request.id,
        opened
            .map(|opened| WorkspaceOpenResult {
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
            })
            .map_err(|error| DaemonApplicationError::InvalidInput(error.to_string())),
    ))
}

pub(super) async fn call(request: &RequestEnvelope, state: &DaemonApplication) -> Reply {
    let params: WorkspaceCallParams = parse_params_or_reply(request)?;
    let workspace_id = workspace_id(request.id, &params.workspace_id)?;
    let called = state
        .workspaces()
        .call(workspace_id, &params.tool, params.arguments)
        .await;
    Ok(reply(
        request.id,
        called
            .map(|output| match output {
                WorkspaceCallOutput::Success(output) => WorkspaceCallResult {
                    success: true,
                    output,
                },
                WorkspaceCallOutput::Error(output) => WorkspaceCallResult {
                    success: false,
                    output,
                },
            })
            .map_err(|error| DaemonApplicationError::InvalidInput(error.to_string())),
    ))
}

/// Close a workspace: `commit` its changes, or roll them back.
pub(super) async fn close(
    request: &RequestEnvelope,
    state: &DaemonApplication,
    commit: bool,
) -> Reply {
    let params: WorkspaceIdParams = parse_params_or_reply(request)?;
    let workspace_id = workspace_id(request.id, &params.workspace_id)?;
    let closed = if commit {
        state.workspaces().commit(workspace_id).await
    } else {
        state.workspaces().rollback(workspace_id).await
    };
    Ok(reply(
        request.id,
        closed
            .map(|()| WorkspaceClosedResult { closed: true })
            .map_err(|error| DaemonApplicationError::InvalidInput(error.to_string())),
    ))
}

fn workspace_id(request_id: u64, raw: &str) -> Result<WorkspaceId, Box<ResponseEnvelope>> {
    raw.parse()
        .map_err(|error| invalid(request_id, format!("invalid workspace_id: {error}")))
}

fn invalid(request_id: u64, message: String) -> Box<ResponseEnvelope> {
    Box::new(service_error_response(
        request_id,
        DaemonApplicationError::InvalidInput(message),
    ))
}
