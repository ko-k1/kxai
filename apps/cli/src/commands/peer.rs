//! `koteli-cli peer`: daemons this one asks to run tasks (I-059 S2).

use std::io::Write;

use clap::Subcommand;
use koteli_infrastructure::peers::{Peer, PeerStore};
use koteli_protocol::{PeerDelegateParams, PeerTaskBody, PeerTaskResult};

use crate::error::{CliError, CliResult};
use crate::gateway::DaemonGateway;
use crate::output::format::OutputFormat;

#[derive(Subcommand)]
pub enum PeerCommand {
    /// Pair with a peer from what its `koteli-cli pair --peer` printed
    Add {
        name: String,
        /// The peer daemon's `host:port`
        address: String,
        token: String,
        /// The peer's node id
        node_id: String,
        /// The peer's public key
        public_key: String,
    },
    /// The paired peers (never their tokens)
    List,
    /// A task this daemon asked the peer for: its state and checks
    Task { name: String, task_id: String },
    /// The peer's journal about the tasks this daemon asked it for
    Events {
        name: String,
        /// Read from this cursor (default: the start)
        #[arg(long, default_value_t = 0)]
        cursor: u64,
    },
    /// Ask a paired peer to run a coding task on its project, and print its report
    Run {
        name: String,
        /// A file the task changes, in the peer's project (repeat for more)
        #[arg(long = "target", required = true)]
        targets: Vec<String>,
        /// An acceptance criterion (repeat for more)
        #[arg(long = "criterion")]
        criteria: Vec<String>,
        /// A key that makes a resend of this run answered with the first
        /// run's report instead of running again (1 to 128 of A-Z a-z 0-9 . _ : -)
        #[arg(long)]
        idempotency_key: Option<String>,
        /// What the task should do
        #[arg(last = true, required = true)]
        description: Vec<String>,
    },
}

fn store() -> CliResult<PeerStore> {
    let home = koteli_shared::config_dir::home().ok_or_else(|| {
        CliError::InvalidInput("no home directory for ~/.koteli/peers.json".into())
    })?;
    Ok(PeerStore::in_home(&home))
}

pub async fn handle_peer(command: PeerCommand, output: OutputFormat) -> CliResult<()> {
    let mut stdout = std::io::stdout().lock();
    match command {
        PeerCommand::Add {
            name,
            address,
            token,
            node_id,
            public_key,
        } => {
            let store = store()?;
            let mut file = store.load().map_err(CliError::InvalidInput)?;
            file.peers.retain(|peer| peer.name != name);
            file.peers.push(Peer {
                name: name.clone(),
                address,
                token,
                node_id,
                public_key,
            });
            store.save(&file).map_err(CliError::OperationFailed)?;
            writeln!(stdout, "Paired with peer `{name}`.").map_err(CliError::internal)
        }
        PeerCommand::List => {
            let file = store()?.load().map_err(CliError::InvalidInput)?;
            write!(stdout, "{}", list_text(&file.peers)).map_err(CliError::internal)
        }
        PeerCommand::Task { name, task_id } => {
            use crate::gateway::PeerGateway;
            let mut gateway = DaemonGateway::connect_current_dir().await?;
            let summary = gateway
                .peer_task_of(koteli_protocol::PeerReadParams {
                    peer: name,
                    task_id: Some(task_id),
                    cursor: 0,
                })
                .await?;
            match output {
                OutputFormat::Json => {
                    serde_json::to_writer(&mut stdout, &summary).map_err(CliError::internal)?;
                    writeln!(stdout).map_err(CliError::internal)
                }
                OutputFormat::Text => writeln!(
                    stdout,
                    "{} {}: {}",
                    summary.id, summary.state, summary.description
                )
                .map_err(CliError::internal),
            }
        }
        PeerCommand::Events { name, cursor } => {
            use crate::gateway::PeerGateway;
            let mut gateway = DaemonGateway::connect_current_dir().await?;
            let events = gateway
                .peer_events_of(koteli_protocol::PeerReadParams {
                    peer: name,
                    task_id: None,
                    cursor,
                })
                .await?;
            match output {
                OutputFormat::Json => {
                    serde_json::to_writer(&mut stdout, &events).map_err(CliError::internal)?;
                    writeln!(stdout).map_err(CliError::internal)
                }
                OutputFormat::Text => {
                    write!(stdout, "{}", events_text(&events)).map_err(CliError::internal)
                }
            }
        }
        PeerCommand::Run {
            name,
            targets,
            criteria,
            idempotency_key,
            description,
        } => {
            use crate::gateway::PeerGateway;
            let mut gateway = DaemonGateway::connect_current_dir().await?;
            let result = gateway
                .peer_delegate(PeerDelegateParams {
                    peer: name,
                    body: PeerTaskBody {
                        description: description.join(" "),
                        targets,
                        criteria,
                    },
                    idempotency_key,
                })
                .await?;
            match output {
                OutputFormat::Json => {
                    serde_json::to_writer(&mut stdout, &result).map_err(CliError::internal)?;
                    writeln!(stdout).map_err(CliError::internal)?;
                }
                OutputFormat::Text => {
                    write!(stdout, "{}", run_text(&result)).map_err(CliError::internal)?
                }
            }
            if result.succeeded {
                Ok(())
            } else {
                Err(CliError::OperationFailed(
                    "the peer's task did not succeed".into(),
                ))
            }
        }
    }
}

fn list_text(peers: &[Peer]) -> String {
    if peers.is_empty() {
        return "No peers.\n".into();
    }
    peers
        .iter()
        .map(|peer| format!("{}  {}  {}\n", peer.name, peer.address, peer.node_id))
        .collect()
}

fn events_text(events: &koteli_protocol::PeerEventsResult) -> String {
    let mut text: String = events
        .records
        .iter()
        .map(|record| {
            // WHY the serde tag: it names the event without its payload
            // (a change's bytes, an error's text).
            let name = match serde_json::to_value(&record.event) {
                Ok(serde_json::Value::Object(map)) => {
                    map.keys().next().cloned().unwrap_or_default()
                }
                Ok(serde_json::Value::String(name)) => name,
                _ => "event".into(),
            };
            let task = record
                .event
                .task_id()
                .map(|task| format!(" {task}"))
                .unwrap_or_default();
            format!(
                "[{}] {name}{task}\n",
                record.timestamp.format("%Y-%m-%d %H:%M:%S")
            )
        })
        .collect();
    text.push_str(&format!("next cursor: {}\n", events.next_cursor));
    text
}

fn run_text(result: &PeerTaskResult) -> String {
    format!(
        "Peer {} ran {}:\n{}\n",
        result.node,
        result.task_id.as_deref().unwrap_or("a task"),
        result.report.trim_end()
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn peers_list_without_their_tokens_and_a_run_names_the_peer_s_task() {
        let peer = Peer {
            name: "b".into(),
            address: "127.0.0.1:47550".into(),
            token: "koteli_ct_secret".into(),
            node_id: "node-b".into(),
            public_key: "ab".into(),
        };
        let text = list_text(&[peer]);
        assert_eq!(text, "b  127.0.0.1:47550  node-b\n");
        assert!(!text.contains("secret"));
        assert_eq!(list_text(&[]), "No peers.\n");
        let result = PeerTaskResult {
            task_id: Some("task-1".into()),
            succeeded: true,
            report: "merged\n".into(),
            node: "node-b".into(),
        };
        assert_eq!(run_text(&result), "Peer node-b ran task-1:\nmerged\n");
        let task = koteli_shared::id::TaskId::new();
        let events = koteli_protocol::PeerEventsResult {
            records: vec![koteli_shared::event::EventRecord {
                id: koteli_shared::id::EventId::new(),
                timestamp: chrono::DateTime::parse_from_rfc3339("2026-11-27T10:00:00Z")
                    .unwrap()
                    .into(),
                agent_id: None,
                event: koteli_shared::event::Event::TaskStarted(task),
                reasoning: None,
                parent_id: None,
            }],
            next_cursor: 7,
        };
        assert_eq!(
            events_text(&events),
            format!("[2026-11-27 10:00:00] TaskStarted {task}\nnext cursor: 7\n")
        );
    }
}
