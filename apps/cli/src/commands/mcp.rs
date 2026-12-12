//! `koteli-cli mcp` and `/mcp`: the MCP servers the daemon runs (I-096 S3,
//! ADR-0021), and a project's `.mcp.json` servers approved and revoked
//! (I-097 S2, ADR-0023).

use std::io::Write;

use clap::Subcommand;
use koteli_protocol::{MCP_SOURCE_PROJECT, McpApprovalResult, McpListResult, McpServerSummary};

use crate::error::{CliError, CliResult};
use crate::gateway::{DaemonGateway, McpGateway};
use crate::output::format::{OutputFormat, write_json_line};

#[derive(Subcommand)]
pub enum McpCommand {
    /// List the MCP servers: yours in [mcp_servers], then the project's .mcp.json ones
    List,
    /// Run a server of the project's .mcp.json, approving its command line as it is now
    Approve {
        /// The server's name, as `koteli-cli mcp list` shows it
        name: String,
    },
    /// Take back the approval of a project's server, stopping it
    Revoke {
        /// The server's name
        name: String,
    },
}

/// How `koteli-cli mcp list` says to approve a server.
const APPROVE_WITH: &str = "koteli-cli mcp approve <name>";

pub async fn handle_mcp(command: McpCommand, output: OutputFormat) -> CliResult<()> {
    let gateway = DaemonGateway::connect_current_dir().await?.into_chat();
    let mut stdout = std::io::stdout().lock();
    match command {
        McpCommand::List => print_mcp(&gateway, output, &mut stdout).await,
        McpCommand::Approve { name } => {
            let result = gateway.approve_mcp(&name).await?;
            print_approval(&result, output, &mut stdout)
        }
        McpCommand::Revoke { name } => {
            let result = gateway.revoke_mcp(&name).await?;
            print_approval(&result, output, &mut stdout)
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
            writeln!(output, "{}", render(&listing, APPROVE_WITH)).map_err(CliError::internal)?;
        }
    }
    Ok(())
}

fn print_approval(
    result: &McpApprovalResult,
    format: OutputFormat,
    output: &mut impl Write,
) -> CliResult<()> {
    match format {
        OutputFormat::Json => write_json_line(output, result),
        OutputFormat::Text => {
            writeln!(output, "{}", approval_line(result)).map_err(CliError::internal)
        }
    }
}

/// What approving or revoking did, in one line.
pub(crate) fn approval_line(result: &McpApprovalResult) -> String {
    let name = &result.name;
    match (result.approved, result.changed) {
        (true, true) => {
            format!("Approved {name}: its tools reach the next turn, and each call is confirmed.")
        }
        (true, false) => format!("{name} was approved already."),
        (false, true) => {
            format!("Revoked {name}: it is stopped, and waits for approval again.")
        }
        (false, false) => format!("{name} had no approval."),
    }
}

/// The listing as `/mcp` and `koteli-cli mcp list` print it; `approve_with`
/// is how to approve a pending project's server there.
pub(crate) fn render(listing: &McpListResult, approve_with: &str) -> String {
    let (project, user): (Vec<&McpServerSummary>, Vec<&McpServerSummary>) = listing
        .servers
        .iter()
        .partition(|server| server.source.as_deref() == Some(MCP_SOURCE_PROJECT));
    if user.is_empty() && project.is_empty() && listing.project_error.is_none() {
        return "No MCP servers. Add one as [mcp_servers.<name>] in ~/.koteli/koteli.toml.".into();
    }
    let mut lines = Vec::new();
    if !user.is_empty() {
        lines.push("MCP servers:".to_owned());
        for server in user {
            push_server(&mut lines, server, &server.command);
        }
    }
    if project.is_empty() && listing.project_error.is_none() {
        return lines.join("\n");
    }
    lines.push("This project's servers (.mcp.json):".to_owned());
    for server in &project {
        match server.state.as_str() {
            "skipped" => lines.push(format!(
                "  {} (skipped) — {}",
                server.name,
                server.reason.as_deref().unwrap_or("koteli cannot run it")
            )),
            // WHY the daemon's reason first: an extension's server can hold
            // the name too (I-097 S3); an older daemon gives none.
            "shadowed" => lines.push(match &server.reason {
                Some(reason) => format!("  {} (shadowed) — {reason}", server.name),
                None => format!(
                    "  {} (shadowed) — your [mcp_servers.{}] is used instead",
                    server.name, server.name
                ),
            }),
            _ => push_server(&mut lines, server, &server.command_line()),
        }
    }
    if let Some(error) = &listing.project_error {
        lines.push(format!("  not read: {error}"));
    }
    if project.iter().any(|server| server.state == "pending") {
        lines.push(format!(
            "  Run one with {approve_with}; each of its calls is still confirmed."
        ));
    }
    lines.join("\n")
}

fn push_server(lines: &mut Vec<String>, server: &McpServerSummary, command: &str) {
    let mut line = format!("  {} ({}): {command}", server.name, server.state);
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

/// The names of the project's servers waiting for approval, in `listing`.
pub(crate) fn pending_names(listing: &McpListResult) -> Vec<&str> {
    listing
        .servers
        .iter()
        .filter(|server| {
            server.source.as_deref() == Some(MCP_SOURCE_PROJECT) && server.state == "pending"
        })
        .map(|server| server.name.as_str())
        .collect()
}

/// The line a chat shows on its first turn when the project has servers
/// waiting for approval (ADR-0023 decision 5); none otherwise, and none
/// when the servers cannot be listed, the line being a hint.
pub(crate) async fn pending_line(gateway: &impl McpGateway) -> Option<String> {
    let listing = gateway.mcp().await.ok()?;
    let names = pending_names(&listing);
    if names.is_empty() {
        return None;
    }
    Some(format!(
        "This project's .mcp.json has servers waiting for your approval: {}. \
         /mcp shows their command lines.",
        names.join(", ")
    ))
}

/// The answer to a `/mcp` line in a chat: the listing, or an approval or
/// revocation; `None` for a line that is not `/mcp`.
pub(crate) async fn chat_answer(gateway: &impl McpGateway, input: &str) -> Option<String> {
    let rest = input.strip_prefix("/mcp")?;
    if !rest.is_empty() && !rest.starts_with(char::is_whitespace) {
        return None;
    }
    let words: Vec<&str> = rest.split_whitespace().collect();
    let answer = match words.as_slice() {
        [] => match gateway.mcp().await {
            Ok(listing) => render(&listing, "/mcp approve <name>"),
            Err(error) => format!("the MCP servers could not be listed: {error}"),
        },
        ["approve", name] => match gateway.approve_mcp(name).await {
            Ok(result) => approval_line(&result),
            Err(error) => format!("{name} was not approved: {error}"),
        },
        ["revoke", name] => match gateway.revoke_mcp(name).await {
            Ok(result) => approval_line(&result),
            Err(error) => format!("{name} was not revoked: {error}"),
        },
        _ => CHAT_USAGE.to_owned(),
    };
    Some(answer)
}

/// How `/mcp` is typed, for a line it cannot read.
pub(crate) const CHAT_USAGE: &str = "Usage: /mcp lists the servers; /mcp approve <name> runs a project's server; /mcp revoke <name> stops it.";

#[cfg(test)]
mod tests {
    use std::sync::Mutex;

    use async_trait::async_trait;
    use koteli_protocol::McpToolSummary;

    use super::*;

    fn server(name: &str, state: &str, command: &str) -> McpServerSummary {
        McpServerSummary {
            name: name.into(),
            command: command.into(),
            state: state.into(),
            source: None,
            args: Vec::new(),
            env: Default::default(),
            cwd: None,
            tools: Vec::new(),
            reason: None,
        }
    }

    fn project(name: &str, state: &str, args: &[&str]) -> McpServerSummary {
        McpServerSummary {
            source: Some(MCP_SOURCE_PROJECT.into()),
            args: args.iter().map(|arg| (*arg).to_owned()).collect(),
            ..server(name, state, "python3")
        }
    }

    fn listing() -> McpListResult {
        McpListResult {
            servers: vec![
                McpServerSummary {
                    reason: Some("`python3` exited".into()),
                    ..server("broken", "failed", "python3")
                },
                McpServerSummary {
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
                    ..server("release-info", "running", "python3")
                },
                server("off", "disabled", "/opt/off"),
            ],
            project_error: None,
        }
    }

    fn project_listing() -> McpListResult {
        McpListResult {
            servers: vec![
                server("docs", "running", "docs-mcp"),
                McpServerSummary {
                    env: [("LOG".to_owned(), "1".to_owned())].into(),
                    ..project("build-info", "pending", &["tools/build info.py"])
                },
                project("docs", "shadowed", &["x.py"]),
                McpServerSummary {
                    reason: Some(
                        "the extension `release-tools`'s server of that name is used instead"
                            .into(),
                    ),
                    ..project("notes", "shadowed", &["n.py"])
                },
                McpServerSummary {
                    tools: vec![McpToolSummary {
                        name: "codename".into(),
                        turn_name: "mcp__release_info__codename".into(),
                        description: "A release's codename.".into(),
                        allowed: false,
                    }],
                    ..project("release-info", "running", &["tools/release_info.py"])
                },
                McpServerSummary {
                    command: String::new(),
                    reason: Some("only a server started by a command (stdio) is run".into()),
                    ..project("web", "skipped", &[])
                },
            ],
            project_error: None,
        }
    }

    /// A daemon that lists `listing`, and approves and revokes by name,
    /// keeping what it was asked.
    struct Listing(McpListResult, Mutex<Vec<String>>);

    impl Listing {
        fn new(listing: McpListResult) -> Self {
            Self(listing, Mutex::default())
        }
    }

    #[async_trait]
    impl McpGateway for Listing {
        async fn mcp(&self) -> CliResult<McpListResult> {
            Ok(self.0.clone())
        }

        async fn approve_mcp(&self, name: &str) -> CliResult<McpApprovalResult> {
            self.1.lock().unwrap().push(format!("approve {name}"));
            if name == "docs" {
                return Err(CliError::InvalidInput(
                    "`docs` is the name of a server in your [mcp_servers], which is used instead"
                        .into(),
                ));
            }
            Ok(McpApprovalResult {
                name: name.into(),
                approved: true,
                changed: true,
            })
        }

        async fn revoke_mcp(&self, name: &str) -> CliResult<McpApprovalResult> {
            self.1.lock().unwrap().push(format!("revoke {name}"));
            Ok(McpApprovalResult {
                name: name.into(),
                approved: false,
                changed: false,
            })
        }
    }

    #[test]
    fn the_listing_shows_each_servers_state_and_tools() {
        assert_eq!(
            render(&listing(), APPROVE_WITH),
            "MCP servers:\n\
             \x20 broken (failed): python3 — `python3` exited\n\
             \x20 release-info (running): python3\n\
             \x20   mcp__release_info__release_codename — A release's codename. (runs unconfirmed)\n\
             \x20   mcp__release_info__crash\n\
             \x20 off (disabled): /opt/off"
        );
        assert!(
            render(&McpListResult::default(), APPROVE_WITH).starts_with("No MCP servers. Add one")
        );
    }

    #[test]
    fn the_projects_servers_are_listed_apart_a_pending_one_with_its_command_line() {
        assert_eq!(
            render(&project_listing(), "/mcp approve <name>"),
            "MCP servers:\n\
             \x20 docs (running): docs-mcp\n\
             This project's servers (.mcp.json):\n\
             \x20 build-info (pending): LOG=1 python3 \"tools/build info.py\"\n\
             \x20 docs (shadowed) — your [mcp_servers.docs] is used instead\n\
             \x20 notes (shadowed) — the extension `release-tools`'s server of that name is used instead\n\
             \x20 release-info (running): python3 tools/release_info.py\n\
             \x20   mcp__release_info__codename — A release's codename.\n\
             \x20 web (skipped) — only a server started by a command (stdio) is run\n\
             \x20 Run one with /mcp approve <name>; each of its calls is still confirmed."
        );

        let only_project = McpListResult {
            servers: vec![project("release-info", "running", &["a.py"])],
            project_error: Some("the approvals could not be read".into()),
        };
        assert_eq!(
            render(&only_project, APPROVE_WITH),
            "This project's servers (.mcp.json):\n\
             \x20 release-info (running): python3 a.py\n\
             \x20 not read: the approvals could not be read",
            "no pending server: no hint"
        );
    }

    #[test]
    fn an_approval_says_what_changed() {
        let line = |approved, changed| {
            approval_line(&McpApprovalResult {
                name: "release-info".into(),
                approved,
                changed,
            })
        };
        assert_eq!(
            line(true, true),
            "Approved release-info: its tools reach the next turn, and each call is confirmed."
        );
        assert_eq!(line(true, false), "release-info was approved already.");
        assert_eq!(
            line(false, true),
            "Revoked release-info: it is stopped, and waits for approval again."
        );
        assert_eq!(line(false, false), "release-info had no approval.");
    }

    #[tokio::test]
    async fn mcp_in_a_chat_lists_approves_and_revokes() {
        let daemon = Listing::new(project_listing());

        assert!(chat_answer(&daemon, "/mcpx").await.is_none());
        assert!(chat_answer(&daemon, "hello").await.is_none());
        assert!(
            chat_answer(&daemon, "/mcp")
                .await
                .unwrap()
                .contains("Run one with /mcp approve <name>")
        );
        assert_eq!(
            chat_answer(&daemon, "/mcp approve build-info")
                .await
                .unwrap(),
            "Approved build-info: its tools reach the next turn, and each call is confirmed."
        );
        assert_eq!(
            chat_answer(&daemon, "/mcp approve docs").await.unwrap(),
            "docs was not approved: `docs` is the name of a server in your [mcp_servers], which is used instead"
        );
        assert_eq!(
            chat_answer(&daemon, "/mcp revoke build-info")
                .await
                .unwrap(),
            "build-info had no approval."
        );
        for unread in ["/mcp approve", "/mcp approve a b", "/mcp remove x"] {
            assert_eq!(chat_answer(&daemon, unread).await.unwrap(), CHAT_USAGE);
        }
        assert_eq!(
            *daemon.1.lock().unwrap(),
            ["approve build-info", "approve docs", "revoke build-info"],
            "a line it cannot read asks nothing"
        );
    }

    #[tokio::test]
    async fn a_first_turn_names_the_servers_waiting_for_approval() {
        assert_eq!(
            pending_line(&Listing::new(project_listing()))
                .await
                .as_deref(),
            Some(
                "This project's .mcp.json has servers waiting for your approval: build-info. \
                 /mcp shows their command lines."
            )
        );
        assert_eq!(pending_line(&Listing::new(listing())).await, None);
    }

    #[tokio::test]
    async fn json_prints_a_line_per_server() {
        let mut out = Vec::new();
        print_mcp(&Listing::new(listing()), OutputFormat::Json, &mut out)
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
