//! `koteli-cli pair` and `koteli-cli clients`: client tokens another machine
//! connects with (ADR-0016).

use std::io::Write;

use clap::{Args, Subcommand};
use koteli_protocol::{ClientTokenIssueParams, ClientTokenIssueResult, ClientTokenSummary};

use crate::error::{CliError, CliResult};
use crate::gateway::DaemonGateway;
use crate::output::format::{OutputFormat, write_json_line};

#[derive(Args)]
pub struct PairCommand {
    /// The name the token is listed, revoked, and shown by (A-Z a-z 0-9 . _ -)
    #[arg(long)]
    pub name: String,

    /// How long the token lasts: a number with s, m, h, or d (default 30d, at most 365d)
    #[arg(long, value_parser = parse_duration)]
    pub expires: Option<u64>,

    /// Issue it for a peer daemon (I-059): labelled `peer-<name>`, printed
    /// with this node's id and public key for `koteli-cli peer add`
    #[arg(long)]
    pub peer: bool,
}

#[derive(Args)]
pub struct ClientsCommand {
    #[command(subcommand)]
    pub command: Option<ClientsSubcommand>,
}

#[derive(Subcommand)]
pub enum ClientsSubcommand {
    /// List the client tokens (the default), never their secrets
    List,
    /// Revoke a client token: it is refused from now on, and its open
    /// connections close
    Revoke {
        /// The token's name, as `pair --name` gave it
        name: String,
    },
}

pub async fn handle_pair(command: PairCommand, output: OutputFormat) -> CliResult<()> {
    let mut gateway = DaemonGateway::connect_current_dir().await?;
    let label = if command.peer {
        format!("peer-{}", command.name)
    } else {
        command.name
    };
    let issued = gateway
        .issue_client_token(ClientTokenIssueParams {
            label,
            expires_in_secs: command.expires,
        })
        .await?;
    let mut stdout = std::io::stdout().lock();
    print_issued(&issued, output, &mut stdout)?;
    if command.peer && output == OutputFormat::Text {
        use crate::gateway::StatusGateway;
        let status = gateway.status().await?;
        write!(
            stdout,
            "{}",
            peer_add_line(
                &issued,
                status.node_id.as_deref().unwrap_or_default(),
                status.node_public_key.as_deref().unwrap_or_default()
            )
        )
        .map_err(CliError::internal)?;
    }
    Ok(())
}

pub async fn handle_clients(command: ClientsCommand, output: OutputFormat) -> CliResult<()> {
    let mut gateway = DaemonGateway::connect_current_dir().await?;
    let mut stdout = std::io::stdout().lock();
    match command.command.unwrap_or(ClientsSubcommand::List) {
        ClientsSubcommand::List => {
            let tokens = gateway.list_client_tokens().await?;
            print_tokens(&tokens, now_unix_ms(), output, &mut stdout)
        }
        ClientsSubcommand::Revoke { name } => {
            let revoked = gateway.revoke_client_token(&name).await?;
            match output {
                OutputFormat::Json => write_json_line(&mut stdout, &revoked),
                OutputFormat::Text => writeln!(
                    stdout,
                    "Revoked client token `{}`; its open connections are closed.",
                    revoked.label
                )
                .map_err(CliError::internal),
            }
        }
    }
}

/// Seconds in `value`: a whole number followed by `s`, `m`, `h`, or `d`.
fn parse_duration(value: &str) -> Result<u64, String> {
    let invalid = || format!("`{value}` is not a duration such as 90s, 45m, 12h, or 30d");
    let unit = value.chars().last().ok_or_else(invalid)?;
    let scale = match unit {
        's' => 1,
        'm' => 60,
        'h' => 3_600,
        'd' => 86_400,
        _ => return Err(invalid()),
    };
    let number: u64 = value[..value.len() - 1].parse().map_err(|_| invalid())?;
    number.checked_mul(scale).ok_or_else(invalid)
}

fn print_issued(
    issued: &ClientTokenIssueResult,
    output_format: OutputFormat,
    output: &mut impl Write,
) -> CliResult<()> {
    match output_format {
        OutputFormat::Json => write_json_line(output, issued),
        OutputFormat::Text => {
            writeln!(
                output,
                "Client token `{}`, expires {}:\n\n  {}\n\n\
                 It is shown only now: the daemon keeps a hash of it. Anyone holding it can use \
                 this daemon as you can. Revoke it with `koteli-cli clients revoke {}`.",
                issued.summary.label,
                timestamp(issued.summary.expires_at_unix_ms),
                issued.token,
                issued.summary.label,
            )
            .map_err(CliError::internal)?;
            let port = issued
                .remote
                .as_ref()
                .and_then(|remote| remote.listen.parse::<std::net::SocketAddr>().ok())
                .map(|address| address.port());
            match (&issued.remote, port) {
                (Some(remote), Some(port)) => writeln!(
                    output,
                    "\nThe daemon's TLS listener is {} (certificate {}). On the other machine:\n\n  \
                     koteli-cli remote add <name> <this-machine>:{port} --fingerprint {} --token -",
                    remote.listen, remote.tls_fingerprint, remote.tls_fingerprint,
                ),
                _ => writeln!(
                    output,
                    "\nThis daemon has no TLS listener (`[remote] listen`). On the other machine, \
                     forward its port (`ssh -N -L 43137:127.0.0.1:<port> <this-machine>`), then:\n\n  \
                     koteli-cli remote add <name> 127.0.0.1:43137 --token -"
                ),
            }
            .map_err(CliError::internal)
        }
    }
}

/// What `pair --peer` tells the asking daemon's user to run: over the TLS
/// listener with its fingerprint when this daemon has one (I-064 S1), else
/// over its loopback port.
fn peer_add_line(
    issued: &koteli_protocol::ClientTokenIssueResult,
    node: &str,
    key: &str,
) -> String {
    let tls = issued.remote.as_ref().and_then(|remote| {
        let port = remote.listen.parse::<std::net::SocketAddr>().ok()?.port();
        Some(format!(
            "<this-machine>:{port} {} {node} {key} --fingerprint {}",
            issued.token, remote.tls_fingerprint
        ))
    });
    match tls {
        Some(rest) => {
            format!("On the asking daemon's machine, run:\n  koteli-cli peer add <name> {rest}\n")
        }
        None => format!(
            "On the asking daemon's machine (this one, or one with an `ssh -L` forward), run:\n  \
             koteli-cli peer add <name> <this host:port> {} {node} {key}\n",
            issued.token
        ),
    }
}

fn print_tokens(
    tokens: &[ClientTokenSummary],
    now_ms: u64,
    output_format: OutputFormat,
    output: &mut impl Write,
) -> CliResult<()> {
    match output_format {
        // One object per line, as `session list --output json` prints.
        OutputFormat::Json => {
            for token in tokens {
                write_json_line(output, token)?;
            }
        }
        // WHY no header for none: an empty list says `No <things>.` and its
        // hint, as every list does (I-101 M4).
        OutputFormat::Text if tokens.is_empty() => {
            writeln!(
                output,
                "No client tokens. Issue one with `koteli-cli pair --name <name>`."
            )
            .map_err(CliError::internal)?;
        }
        OutputFormat::Text => {
            writeln!(output, "Client tokens:").map_err(CliError::internal)?;
            for token in tokens {
                let expiry = if token.expires_at_unix_ms <= now_ms {
                    format!("expired {}", timestamp(token.expires_at_unix_ms))
                } else {
                    format!("expires {}", timestamp(token.expires_at_unix_ms))
                };
                let used = token.last_used_at_unix_ms.map_or_else(
                    || "never used".to_owned(),
                    |at| format!("last used {}", timestamp(at)),
                );
                writeln!(output, "  {}  ({expiry}, {used})", token.label)
                    .map_err(CliError::internal)?;
            }
        }
    }
    Ok(())
}

fn timestamp(unix_ms: u64) -> String {
    i64::try_from(unix_ms)
        .ok()
        .and_then(chrono::DateTime::from_timestamp_millis)
        .map_or_else(
            || format!("{unix_ms} ms"),
            |at| at.format("%Y-%m-%d %H:%M UTC").to_string(),
        )
}

fn now_unix_ms() -> u64 {
    u64::try_from(chrono::Utc::now().timestamp_millis()).unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn summary(label: &str, expires: u64, used: Option<u64>) -> ClientTokenSummary {
        ClientTokenSummary {
            id: format!("{label}-id"),
            label: label.into(),
            created_at_unix_ms: 0,
            expires_at_unix_ms: expires,
            last_used_at_unix_ms: used,
        }
    }

    #[test]
    fn durations_take_a_unit() {
        assert_eq!(parse_duration("90s"), Ok(90));
        assert_eq!(parse_duration("45m"), Ok(2_700));
        assert_eq!(parse_duration("12h"), Ok(43_200));
        assert_eq!(parse_duration("30d"), Ok(2_592_000));
        for invalid in ["", "30", "d", "1.5d", "-1d", "3w", "99999999999999999999d"] {
            assert!(parse_duration(invalid).is_err(), "{invalid}");
        }
    }

    #[test]
    fn the_list_says_what_expired_and_when_each_was_used() {
        let now = 1_764_000_000_000;
        let tokens = [
            summary("old", now - 1, Some(now - 10_000)),
            summary("laptop", now + 86_400_000, None),
        ];
        let mut text = Vec::new();
        print_tokens(&tokens, now, OutputFormat::Text, &mut text).unwrap();
        let text = String::from_utf8(text).unwrap();

        assert!(
            text.contains("  old  (expired 2025-11-24 15:59 UTC, last used 2025-11-24 15:59 UTC)"),
            "{text}"
        );
        assert!(
            text.contains("  laptop  (expires 2025-11-25 16:00 UTC, never used)"),
            "{text}"
        );

        let mut json = Vec::new();
        print_tokens(&tokens, now, OutputFormat::Json, &mut json).unwrap();
        let lines: Vec<serde_json::Value> = String::from_utf8(json)
            .unwrap()
            .lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect();
        assert_eq!(lines[1]["label"], "laptop");

        // I-101 M4: an empty list says `No <things>.` and its hint.
        let mut none = Vec::new();
        print_tokens(&[], now, OutputFormat::Text, &mut none).unwrap();
        assert_eq!(
            String::from_utf8(none).unwrap(),
            "No client tokens. Issue one with `koteli-cli pair --name <name>`.\n"
        );
    }

    #[test]
    fn pairing_prints_the_token_once_with_how_to_revoke_it() {
        let mut issued = ClientTokenIssueResult {
            token: "kt1_ab_cd".into(),
            summary: summary("laptop", 1_766_592_000_000, None),
            remote: None,
        };
        let mut text = Vec::new();
        print_issued(&issued, OutputFormat::Text, &mut text).unwrap();
        let text = String::from_utf8(text).unwrap();

        assert!(text.contains("\n  kt1_ab_cd\n"), "{text}");
        assert!(text.contains("koteli-cli clients revoke laptop"), "{text}");
        assert!(text.contains("ssh -N -L"), "{text}");
        issued.remote = Some(koteli_protocol::RemoteListenerInfo {
            listen: "0.0.0.0:42139".into(),
            tls_fingerprint: "sha256:ab".into(),
        });
        let mut text = Vec::new();
        print_issued(&issued, OutputFormat::Text, &mut text).unwrap();
        let text = String::from_utf8(text).unwrap();
        assert!(
            text.contains(
                "remote add <name> <this-machine>:42139 --fingerprint sha256:ab --token -"
            ),
            "{text}"
        );
        // A peer pairs over the TLS listener with its fingerprint (I-064 S1).
        assert_eq!(
            peer_add_line(&issued, "node-b", "key"),
            "On the asking daemon's machine, run:\n  koteli-cli peer add <name> <this-machine>:42139 kt1_ab_cd node-b key --fingerprint sha256:ab\n"
        );
        let mut loopback = issued.clone();
        loopback.remote = None;
        assert!(
            peer_add_line(&loopback, "node-b", "key")
                .contains("peer add <name> <this host:port> kt1_ab_cd node-b key\n")
        );
        let mut json = Vec::new();
        print_issued(&issued, OutputFormat::Json, &mut json).unwrap();
        let json: serde_json::Value = serde_json::from_slice(&json).unwrap();
        assert_eq!(json["token"], "kt1_ab_cd");
    }
}
