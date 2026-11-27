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
    /// Ask a paired peer to run a coding task on its project, and print its report
    Run {
        name: String,
        /// A file the task changes, in the peer's project (repeat for more)
        #[arg(long = "target", required = true)]
        targets: Vec<String>,
        /// An acceptance criterion (repeat for more)
        #[arg(long = "criterion")]
        criteria: Vec<String>,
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
        PeerCommand::Run {
            name,
            targets,
            criteria,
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
    }
}
