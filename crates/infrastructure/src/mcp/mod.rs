//! The Model Context Protocol client (I-096, ADR-0021): servers the user
//! configures in `[mcp_servers]`, spoken to over stdio, and their tools in a
//! turn.
//!
//! Not [MCP architecture](../../../../docs/mcp/architecture.md), the design
//! of koteli's own distributed nodes: this is a client of the tool protocol
//! the reference harnesses speak.

mod client;
mod config;
mod servers;

pub use client::{McpCallOutcome, McpClient, McpToolInfo, PROTOCOL_VERSION};
pub use config::{McpServerConfig, McpServerEntry, mcp_server_entries};
pub use servers::{McpServerState, McpServers, McpTool, tool_name};
