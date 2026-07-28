use serde::{Deserialize, Serialize};
use serde_json::Value;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WorkspaceOpenParams {
    pub task_id: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WorkspaceToolDef {
    pub name: String,
    pub description: String,
    pub input_schema: Value,
    pub is_destructive: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WorkspaceOpenResult {
    pub workspace_id: String,
    pub tools: Vec<WorkspaceToolDef>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WorkspaceCallParams {
    pub workspace_id: String,
    pub tool: String,
    pub arguments: Value,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WorkspaceCallResult {
    pub success: bool,
    pub output: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WorkspaceIdParams {
    pub workspace_id: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WorkspaceClosedResult {
    pub closed: bool,
}
