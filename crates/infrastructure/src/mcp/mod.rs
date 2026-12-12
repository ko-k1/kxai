//! The Model Context Protocol client (I-096, ADR-0021): servers the user
//! configures in `[mcp_servers]`, and those of a project's `.mcp.json` the
//! user approves (I-097, ADR-0023), spoken to over stdio, and their tools in
//! a turn.
//!
//! Not [MCP architecture](../../../../docs/mcp/architecture.md), the design
//! of koteli's own distributed nodes: this is a client of the tool protocol
//! the reference harnesses speak.

mod client;
mod config;
mod project;
mod servers;

pub use client::{McpCallOutcome, McpClient, McpToolInfo, PROTOCOL_VERSION};
pub use config::{McpServerConfig, McpServerEntry, mcp_server_entries};
pub use project::{
    APPROVALS_FILE, ApprovalStoreError, PLUGIN_ROOT, PROJECT_FILE, ProjectApprovals, ProjectFile,
    approval_key, parse_project_file, parse_server_file, read_project_file, read_server_file,
};
pub use servers::{
    McpApprovalError, McpServerState, McpServers, McpTool, ProjectServerState, ProjectServerView,
    ProjectServers, tool_name,
};
