//! `koteli-cli peer`: daemons this one asks to run tasks (I-059 S2).

use std::io::Write;

use clap::Subcommand;
use koteli_infrastructure::peers::{Peer, PeerStore};
use koteli_protocol::{PeerDelegateParams, PeerTaskBody, PeerTaskResult};

use crate::error::{CliError, CliResult};
use crate::gateway::DaemonGateway;
use crate::output::format::{OutputFormat, write_json_line};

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
        /// The peer's TLS certificate fingerprint (`sha256:…`, printed by its
        /// `pair --peer`); needed for a peer not on this machine
        #[arg(long)]
        fingerprint: Option<String>,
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
        /// Keep reading new records every 2 seconds until interrupted
        #[arg(long)]
        follow: bool,
        /// With `--follow`, stop after this many seconds
        #[arg(long, requires = "follow")]
        timeout: Option<u64>,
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
            fingerprint,
        } => {
            let fingerprint = checked_fingerprint(&address, fingerprint)?;
            let store = store()?;
            let mut file = store.load().map_err(CliError::InvalidInput)?;
            file.peers.retain(|peer| peer.name != name);
            file.peers.push(Peer {
                name: name.clone(),
                address,
                token,
                node_id,
                public_key,
                fingerprint,
            });
            store.save(&file).map_err(CliError::OperationFailed)?;
            writeln!(stdout, "Paired with peer `{name}`.").map_err(CliError::internal)
        }
        PeerCommand::List => {
            let file = store()?.load().map_err(CliError::InvalidInput)?;
            print_list(&file.peers, output, &mut stdout)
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
                OutputFormat::Json => write_json_line(&mut stdout, &summary),
                OutputFormat::Text => writeln!(
                    stdout,
                    "{} {}: {}",
                    summary.id, summary.state, summary.description
                )
                .map_err(CliError::internal),
            }
        }
        PeerCommand::Events {
            name,
            cursor,
            follow: true,
            timeout,
        } => {
            let mut gateway = DaemonGateway::connect_current_dir().await?;
            let until = timeout.map(|seconds| {
                tokio::time::Instant::now() + std::time::Duration::from_secs(seconds)
            });
            follow_events(
                &mut gateway,
                &name,
                cursor,
                FOLLOW_EVERY,
                until,
                output == OutputFormat::Json,
                &mut stdout,
            )
            .await
            .map(|_| ())
        }
        PeerCommand::Events { name, cursor, .. } => {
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
                OutputFormat::Json => write_json_line(&mut stdout, &events),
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
                    write_json_line(&mut stdout, &result)?;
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

/// `fingerprint` validated; refused for a peer not on this machine without
/// one, so its token never crosses the network in clear (ADR-0016).
fn checked_fingerprint(address: &str, fingerprint: Option<String>) -> CliResult<Option<String>> {
    let fingerprint = fingerprint
        .as_deref()
        .map(koteli_client::remotes::validate_fingerprint)
        .transpose()
        .map_err(|error| CliError::InvalidInput(error.to_string()))?;
    let host = address
        .rsplit_once(':')
        .map(|(host, _)| host.trim_start_matches('[').trim_end_matches(']'))
        .ok_or_else(|| CliError::InvalidInput(format!("`{address}` is not host:port")))?;
    if fingerprint.is_none() && !koteli_client::remotes::is_loopback(host) {
        return Err(CliError::InvalidInput(format!(
            "`{host}` is not a loopback address: give the peer's TLS fingerprint (`--fingerprint sha256:…`, \
             printed by its `pair --peer` when it has `[remote] listen`)"
        )));
    }
    Ok(fingerprint)
}

/// A paired peer as one `--output json` line: all but its token, as
/// `remote list` keeps a remote's token out of its lines.
#[derive(serde::Serialize)]
struct PeerLine<'a> {
    name: &'a str,
    address: &'a str,
    node_id: &'a str,
    public_key: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    fingerprint: Option<&'a str>,
}

/// `peer list` in `output`'s form: JSON prints one line per peer and
/// nothing for none, as the other lists do (I-101 J1).
fn print_list(peers: &[Peer], output: OutputFormat, out: &mut impl Write) -> CliResult<()> {
    match output {
        OutputFormat::Json => {
            for peer in peers {
                write_json_line(
                    out,
                    &PeerLine {
                        name: &peer.name,
                        address: &peer.address,
                        node_id: &peer.node_id,
                        public_key: &peer.public_key,
                        fingerprint: peer.fingerprint.as_deref(),
                    },
                )?;
            }
            Ok(())
        }
        OutputFormat::Text => write!(out, "{}", list_text(peers)).map_err(CliError::internal),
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

/// How often `peer events --follow` reads again.
const FOLLOW_EVERY: std::time::Duration = std::time::Duration::from_secs(2);

/// Print `peer`'s records about this node's tasks from `cursor`, then keep
/// reading from the last cursor every `every` until `until` (or forever),
/// printing only new ones (I-064 S2); the cursor it stopped at.
///
/// WHY polling: a peer read is a signed request per page, and following
/// needs no server stream of its own.
async fn follow_events<G: crate::gateway::PeerGateway>(
    gateway: &mut G,
    peer: &str,
    mut cursor: u64,
    every: std::time::Duration,
    until: Option<tokio::time::Instant>,
    json: bool,
    out: &mut impl Write,
) -> CliResult<u64> {
    loop {
        let page = gateway
            .peer_events_of(koteli_protocol::PeerReadParams {
                peer: peer.to_owned(),
                task_id: None,
                cursor,
            })
            .await?;
        for record in &page.records {
            if json {
                write_json_line(out, record)?;
            } else {
                write!(out, "{}", record_line(record)).map_err(CliError::internal)?;
            }
        }
        out.flush().map_err(CliError::internal)?;
        cursor = page.next_cursor;
        let now = tokio::time::Instant::now();
        if until.is_some_and(|until| now + every > until) {
            if !json {
                writeln!(out, "next cursor: {cursor}").map_err(CliError::internal)?;
            }
            return Ok(cursor);
        }
        tokio::time::sleep(every).await;
    }
}

fn record_line(record: &koteli_shared::event::EventRecord) -> String {
    events_text(&koteli_protocol::PeerEventsResult {
        records: vec![record.clone()],
        next_cursor: 0,
    })
    .lines()
    .next()
    .map(|line| format!("{line}\n"))
    .unwrap_or_default()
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

    /// Answers each `peer_events_of` with the next page, then empty pages.
    struct Pages(
        std::sync::Mutex<std::collections::VecDeque<koteli_protocol::PeerEventsResult>>,
        std::sync::Mutex<Vec<u64>>,
    );

    #[async_trait::async_trait]
    impl crate::gateway::PeerGateway for Pages {
        async fn peer_delegate(&mut self, _: PeerDelegateParams) -> CliResult<PeerTaskResult> {
            unreachable!()
        }
        async fn peer_task_of(
            &mut self,
            _: koteli_protocol::PeerReadParams,
        ) -> CliResult<koteli_protocol::TaskSummary> {
            unreachable!()
        }
        async fn peer_events_of(
            &mut self,
            params: koteli_protocol::PeerReadParams,
        ) -> CliResult<koteli_protocol::PeerEventsResult> {
            self.1.lock().unwrap().push(params.cursor);
            Ok(self
                .0
                .lock()
                .unwrap()
                .pop_front()
                .unwrap_or(koteli_protocol::PeerEventsResult {
                    records: Vec::new(),
                    next_cursor: params.cursor,
                }))
        }
    }

    fn started(task: koteli_shared::id::TaskId) -> koteli_shared::event::EventRecord {
        koteli_shared::event::EventRecord {
            id: koteli_shared::id::EventId::new(),
            timestamp: chrono::DateTime::parse_from_rfc3339("2026-11-28T10:00:00Z")
                .unwrap()
                .into(),
            agent_id: None,
            event: koteli_shared::event::Event::TaskStarted(task),
            reasoning: None,
            parent_id: None,
        }
    }

    #[tokio::test]
    async fn following_prints_each_new_record_once_from_the_last_cursor_until_the_timeout() {
        let (first, second) = (
            koteli_shared::id::TaskId::new(),
            koteli_shared::id::TaskId::new(),
        );
        let mut gateway = Pages(
            std::sync::Mutex::new(
                vec![
                    koteli_protocol::PeerEventsResult {
                        records: vec![started(first)],
                        next_cursor: 5,
                    },
                    koteli_protocol::PeerEventsResult {
                        records: vec![started(second)],
                        next_cursor: 9,
                    },
                ]
                .into(),
            ),
            std::sync::Mutex::new(Vec::new()),
        );
        let mut out = Vec::new();
        let every = std::time::Duration::from_millis(10);
        let until = tokio::time::Instant::now() + std::time::Duration::from_millis(45);

        let last = follow_events(&mut gateway, "b", 2, every, Some(until), false, &mut out)
            .await
            .unwrap();

        let text = String::from_utf8(out).unwrap();
        assert_eq!(last, 9);
        assert_eq!(text.matches(&first.to_string()).count(), 1, "{text}");
        assert_eq!(text.matches(&second.to_string()).count(), 1, "{text}");
        assert!(text.ends_with("next cursor: 9\n"), "{text}");
        let asked = gateway.1.lock().unwrap().clone();
        assert_eq!(
            &asked[..3],
            [2, 5, 9],
            "each read continues from the last cursor: {asked:?}"
        );
        assert!(asked.len() >= 3);
    }

    #[tokio::test]
    async fn following_as_json_prints_one_record_per_line_and_no_cursor_line() {
        let task = koteli_shared::id::TaskId::new();
        let mut gateway = Pages(
            std::sync::Mutex::new(
                vec![koteli_protocol::PeerEventsResult {
                    records: vec![started(task)],
                    next_cursor: 1,
                }]
                .into(),
            ),
            std::sync::Mutex::new(Vec::new()),
        );
        let mut out = Vec::new();
        let until = tokio::time::Instant::now() + std::time::Duration::from_millis(15);

        follow_events(
            &mut gateway,
            "b",
            0,
            std::time::Duration::from_millis(10),
            Some(until),
            true,
            &mut out,
        )
        .await
        .unwrap();

        let text = String::from_utf8(out).unwrap();
        let lines: Vec<&str> = text.lines().collect();
        assert_eq!(lines.len(), 1, "{text}");
        let record: serde_json::Value = serde_json::from_str(lines[0]).unwrap();
        assert!(record.get("event").is_some(), "{record}");
    }

    #[test]
    fn a_peer_off_this_machine_needs_a_valid_fingerprint() {
        let fingerprint = format!("sha256:{}", "a".repeat(64));
        assert_eq!(checked_fingerprint("127.0.0.1:42137", None).unwrap(), None);
        assert_eq!(
            checked_fingerprint(
                "10.0.0.5:42139",
                Some(fingerprint.to_uppercase().replace("SHA256", "sha256"))
            )
            .unwrap(),
            Some(fingerprint.clone()),
            "lower-cased"
        );
        let refused = checked_fingerprint("10.0.0.5:42139", None)
            .unwrap_err()
            .to_string();
        assert!(refused.contains("not a loopback address"), "{refused}");
        assert!(checked_fingerprint("10.0.0.5:42139", Some("sha256:nothex".into())).is_err());
    }

    fn peer_b() -> Peer {
        Peer {
            name: "b".into(),
            address: "127.0.0.1:47550".into(),
            token: "koteli_ct_secret".into(),
            node_id: "node-b".into(),
            public_key: "ab".into(),
            fingerprint: None,
        }
    }

    /// J1 (I-101): `--output json peer list` prints JSON lines, never a
    /// peer's token, and nothing for no peers, as `remote list` does.
    #[test]
    fn peers_list_without_their_tokens_and_a_run_names_the_peer_s_task() {
        let text = list_text(&[peer_b()]);
        assert_eq!(text, "b  127.0.0.1:47550  node-b\n");
        assert!(!text.contains("secret"));
        assert_eq!(list_text(&[]), "No peers.\n");
        let mut json = Vec::new();
        print_list(&[peer_b()], OutputFormat::Json, &mut json).unwrap();
        let json = String::from_utf8(json).unwrap();
        let line: serde_json::Value = serde_json::from_str(json.trim_end()).unwrap();
        assert_eq!(
            line,
            serde_json::json!({
                "name": "b",
                "address": "127.0.0.1:47550",
                "node_id": "node-b",
                "public_key": "ab"
            })
        );
        assert!(!json.contains("secret"), "{json}");
        let mut none = Vec::new();
        print_list(&[], OutputFormat::Json, &mut none).unwrap();
        assert!(none.is_empty(), "{}", String::from_utf8_lossy(&none));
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
