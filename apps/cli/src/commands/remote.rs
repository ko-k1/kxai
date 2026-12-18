//! `koteli-cli remote`: name remote daemons that `--daemon <name>` connects
//! to, each with its client token (ADR-0016 Decision 3). Needs no daemon.

use std::io::{BufRead, Write};

use clap::{Args, Subcommand};
use koteli_client::remotes::{RemoteError, RemoteSummary, Remotes};

use crate::error::{CliError, CliResult};
use crate::output::format::{OutputFormat, write_json_line};

#[derive(Args)]
pub struct RemoteCommand {
    /// `list` when absent, as `koteli-cli clients` does.
    #[command(subcommand)]
    pub command: Option<RemoteSubcommand>,
}

#[derive(Subcommand)]
pub enum RemoteSubcommand {
    /// Store a remote daemon under a name, with the client token `koteli-cli pair` printed on
    /// its machine: its TLS listener with `--fingerprint`, or a local forward such as
    /// `ssh -L 43137:127.0.0.1:42137 <host>` without
    Add {
        /// The name `--daemon` takes (A-Z a-z 0-9 . _ -)
        name: String,
        /// host:port: the daemon's `[remote] listen` port with `--fingerprint`, else a
        /// loopback address (for example 127.0.0.1:43137)
        address: String,
        /// The client token, or `-` to read it from stdin (keeps it out of shell history)
        #[arg(long)]
        token: String,
        /// The daemon's TLS certificate fingerprint (`sha256:…`, printed by `koteli-cli pair`):
        /// connect over TLS and accept only that certificate
        #[arg(long)]
        fingerprint: Option<String>,
    },
    /// List the stored remote daemons, never their tokens
    List,
    /// Forget a remote daemon (its token stays valid until revoked with `koteli-cli clients
    /// revoke` on the daemon's machine)
    Remove {
        /// The remote's name
        name: String,
    },
}

pub fn handle_remote(command: RemoteCommand, output: OutputFormat) -> CliResult<()> {
    let remotes = Remotes::user();
    let mut stdout = std::io::stdout().lock();
    match command.command.unwrap_or(RemoteSubcommand::List) {
        RemoteSubcommand::Add {
            name,
            address,
            token,
            fingerprint,
        } => {
            let token = if token == "-" {
                read_token(std::io::stdin().lock())?
            } else {
                token
            };
            let added = remotes
                .add(&name, &address, &token, fingerprint.as_deref())
                .map_err(map_error)?;
            print_one(
                &added,
                output,
                &mut stdout,
                &format!(
                    "Added remote `{}` at {}; connect with `--daemon {}` or KOTELI_DAEMON={}.",
                    added.name, added.address, added.name, added.name
                ),
            )
        }
        RemoteSubcommand::List => {
            let listed = remotes.list().map_err(map_error)?;
            print_list(&listed, output, &mut stdout)
        }
        RemoteSubcommand::Remove { name } => {
            let removed = remotes.remove(&name).map_err(map_error)?;
            print_one(
                &removed,
                output,
                &mut stdout,
                &format!(
                    "Removed remote `{}`. Its token still opens the daemon until you run \
                     `koteli-cli clients revoke` on that machine.",
                    removed.name
                ),
            )
        }
    }
}

fn read_token(input: impl BufRead) -> CliResult<String> {
    let line = input
        .lines()
        .next()
        .transpose()
        .map_err(CliError::internal)?
        .unwrap_or_default();
    Ok(line.trim().to_owned())
}

fn map_error(error: RemoteError) -> CliError {
    match error {
        RemoteError::Invalid(_) | RemoteError::NotFound(_) => {
            CliError::InvalidInput(error.to_string())
        }
        RemoteError::NameTaken(_) => CliError::OperationFailed(error.to_string()),
        RemoteError::Unavailable(_) => CliError::internal(anyhow::anyhow!(error.to_string())),
    }
}

fn print_one(
    remote: &RemoteSummary,
    output_format: OutputFormat,
    output: &mut impl Write,
    text: &str,
) -> CliResult<()> {
    match output_format {
        OutputFormat::Json => write_json_line(output, remote),
        OutputFormat::Text => writeln!(output, "{text}").map_err(CliError::internal),
    }
}

fn print_list(
    listed: &[RemoteSummary],
    output_format: OutputFormat,
    output: &mut impl Write,
) -> CliResult<()> {
    match output_format {
        OutputFormat::Json => {
            for remote in listed {
                write_json_line(output, remote)?;
            }
        }
        // WHY no header for none: an empty list says `No <things>.` and its
        // hint, as every list does (I-101 M4).
        OutputFormat::Text if listed.is_empty() => {
            writeln!(
                output,
                "No remote daemons. Add one with `koteli-cli remote add <name> <host:port> --token -`."
            )
            .map_err(CliError::internal)?;
        }
        OutputFormat::Text => {
            writeln!(output, "Remote daemons:").map_err(CliError::internal)?;
            for remote in listed {
                let transport = match &remote.fingerprint {
                    Some(fingerprint) => format!("TLS {fingerprint}"),
                    None => "loopback forward".to_owned(),
                };
                writeln!(
                    output,
                    "  {}  {}  ({transport})",
                    remote.name, remote.address
                )
                .map_err(CliError::internal)?;
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_token_read_from_stdin_is_trimmed() {
        assert_eq!(read_token("kt1_ab_cd\n".as_bytes()).unwrap(), "kt1_ab_cd");
        assert_eq!(read_token("".as_bytes()).unwrap(), "");
    }

    #[test]
    fn the_list_names_each_remote_and_its_address() {
        let listed = [
            RemoteSummary {
                name: "home".into(),
                address: "127.0.0.1:43137".into(),
                fingerprint: None,
            },
            RemoteSummary {
                name: "away".into(),
                address: "192.168.1.5:42139".into(),
                fingerprint: Some("sha256:ab".into()),
            },
        ];
        let mut text = Vec::new();
        print_list(&listed, OutputFormat::Text, &mut text).unwrap();
        assert_eq!(
            String::from_utf8(text).unwrap(),
            "Remote daemons:\n  home  127.0.0.1:43137  (loopback forward)\n  away  192.168.1.5:42139  (TLS sha256:ab)\n"
        );
        let mut json = Vec::new();
        print_list(&listed, OutputFormat::Json, &mut json).unwrap();
        let lines: Vec<serde_json::Value> = String::from_utf8(json)
            .unwrap()
            .lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect();
        assert_eq!(lines[0]["address"], "127.0.0.1:43137");
        assert!(lines[0].get("fingerprint").is_none());
        assert_eq!(lines[1]["fingerprint"], "sha256:ab");

        // I-101 M4: an empty list says `No <things>.` and its hint.
        let mut none = Vec::new();
        print_list(&[], OutputFormat::Text, &mut none).unwrap();
        assert_eq!(
            String::from_utf8(none).unwrap(),
            "No remote daemons. Add one with `koteli-cli remote add <name> <host:port> --token -`.\n"
        );
    }

    #[test]
    fn a_missing_remote_is_invalid_input() {
        assert_eq!(
            map_error(RemoteError::NotFound("away".into())).exit_status(),
            CliError::InvalidInput(String::new()).exit_status()
        );
    }
}
