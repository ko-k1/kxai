//! `koteli-cli mcp` and `/mcp`: the MCP servers the daemon runs (I-096 S3,
//! ADR-0021).

use std::io::Write;

use clap::Subcommand;
use koteli_protocol::McpListResult;

use crate::error::{CliError, CliResult};
use crate::gateway::{DaemonGateway, McpGateway};
use crate::output::format::{OutputFormat, write_json_line};

#[derive(Subcommand)]
pub enum McpCommand {
    /// List the MCP servers in [mcp_servers], each with its state and tools
    List,
}

pub async fn handle_mcp(command: McpCommand, output: OutputFormat) -> CliResult<()> {
    match command {
        McpCommand::List => {
            let gateway = DaemonGateway::connect_current_dir().await?.into_chat();
            let mut stdout = std::io::stdout().lock();
            print_mcp(&gateway, output, &mut stdout).await
        }
    }
}

async fn print_mcp(
    gateway: &impl McpGateway,
    format: OutputFormat,
    output: &mut impl Write,
) -> CliResult<()> {
    let listing = gateway.mcp().await?;
    match format {
        OutputFormat::Json => {
            for server in &listing.servers {
                write_json_line(output, server)?;
            }
        }
        OutputFormat::Text => {
            writeln!(output, "{}", render(&listing)).map_err(CliError::internal)?;
        }
    }
    Ok(())
}

/// The listing as `/mcp` and `koteli-cli mcp list` print it.
pub(crate) fn render(listing: &McpListResult) -> String {
    if listing.servers.is_empty() {
        return "No MCP servers. Add one as [mcp_servers.<name>] in ~/.koteli/koteli.toml.".into();
    }
    let mut lines = vec!["MCP servers:".to_owned()];
    for server in &listing.servers {
        let mut line = format!("  {} ({}): {}", server.name, server.state, server.command);
        if let Some(reason) = &server.reason {
            line.push_str(&format!(" — {reason}"));
        }
        lines.push(line);
        for tool in &server.tools {
            let mut line = format!("    {}", tool.turn_name);
            if !tool.description.trim().is_empty() {
                line.push_str(&format!(" — {}", tool.description.trim()));
            }
            if tool.allowed {
                line.push_str(" (runs unconfirmed)");
            }
            lines.push(line);
        }
    }
    lines.join("\n")
}

#[cfg(test)]
mod tests {
    use async_trait::async_trait;
    use koteli_protocol::{McpServerSummary, McpToolSummary};

    use super::*;

    fn listing() -> McpListResult {
        McpListResult {
            servers: vec![
                McpServerSummary {
                    name: "broken".into(),
                    command: "python3".into(),
                    state: "failed".into(),
                    tools: Vec::new(),
                    reason: Some("`python3` exited".into()),
                },
                McpServerSummary {
                    name: "release-info".into(),
                    command: "python3".into(),
                    state: "running".into(),
                    tools: vec![
                        McpToolSummary {
                            name: "release_codename".into(),
                            turn_name: "mcp__release_info__release_codename".into(),
                            description: "A release's codename.".into(),
                            allowed: true,
                        },
                        McpToolSummary {
                            name: "crash".into(),
                            turn_name: "mcp__release_info__crash".into(),
                            description: String::new(),
                            allowed: false,
                        },
                    ],
                    reason: None,
                },
                McpServerSummary {
                    name: "off".into(),
                    command: "/opt/off".into(),
                    state: "disabled".into(),
                    tools: Vec::new(),
                    reason: None,
                },
            ],
        }
    }

    struct Listing(McpListResult);

    #[async_trait]
    impl McpGateway for Listing {
        async fn mcp(&self) -> CliResult<McpListResult> {
            Ok(self.0.clone())
        }
    }

    #[test]
    fn the_listing_shows_each_servers_state_and_tools() {
        assert_eq!(
            render(&listing()),
            "MCP servers:\n\
             \x20 broken (failed): python3 — `python3` exited\n\
             \x20 release-info (running): python3\n\
             \x20   mcp__release_info__release_codename — A release's codename. (runs unconfirmed)\n\
             \x20   mcp__release_info__crash\n\
             \x20 off (disabled): /opt/off"
        );
        assert!(render(&McpListResult::default()).starts_with("No MCP servers. Add one"));
    }

    #[tokio::test]
    async fn json_prints_a_line_per_server() {
        let mut out = Vec::new();
        print_mcp(&Listing(listing()), OutputFormat::Json, &mut out)
            .await
            .unwrap();
        let lines: Vec<serde_json::Value> = String::from_utf8(out)
            .unwrap()
            .lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect();
        assert_eq!(lines.len(), 3);
        assert_eq!(
            lines[1]["tools"][0]["turn_name"],
            "mcp__release_info__release_codename"
        );
        assert_eq!(lines[0]["reason"], "`python3` exited");
    }
}
