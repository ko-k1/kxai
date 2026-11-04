//! The daemon's agent graph (ADR-0012): every agent the event bus announced,
//! folded for the daemon's whole life, so a client starts from the same
//! graph whenever it connects instead of rebuilding it from the bounded
//! event journal.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use koteli_graph::AgentGraph;
use koteli_protocol::{GraphNodeDetail, GraphSnapshotResult};
use koteli_shared::id::AgentId;
use serde::{Deserialize, Serialize};
use tokio::sync::watch;
use tokio::task::JoinHandle;
use tracing::{info, warn};

use super::{
    DaemonApplicationError, EventService, EventServiceError, EventStreamFilter, TaskService,
};

/// How long a node request waits for the graph to reach its `min_cursor`.
const MIN_CURSOR_WAIT: Duration = Duration::from_secs(2);

/// How long a save waits for the graph to fold the events published before
/// it, such as the stop's own cancellations.
const SAVE_FOLD_WAIT: Duration = Duration::from_secs(1);

/// The stored graph's layout version.
const STORED_GRAPH_VERSION: u32 = 1;

/// The graph as a daemon keeps it between runs ([`AgentGraph::to_stored`]):
/// history only, so a file that cannot be read is ignored, never migrated.
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct StoredGraph {
    version: u32,
    snapshot: GraphSnapshotResult,
    details: Vec<GraphNodeDetail>,
}

/// The graph and how far into the event stream it reaches.
#[derive(Default)]
struct Folded {
    graph: AgentGraph,
    /// The first cursor not folded in yet.
    next_cursor: u64,
    /// False once the fold missed events.
    complete: bool,
}

pub struct GraphService {
    folded: Arc<Mutex<Folded>>,
    /// [`Folded::next_cursor`], for requests that wait for it.
    folded_to: watch::Receiver<u64>,
    tasks: TaskService,
    events: EventService,
    /// Where the graph is kept between daemon runs, when it is.
    store: Option<PathBuf>,
    fold: JoinHandle<()>,
}

impl GraphService {
    /// Starts folding every event from the oldest the journal keeps, on top
    /// of the graph stored at `store` by the previous run, when there is
    /// one; the fold stops when the service is dropped.
    pub(crate) fn start(events: EventService, tasks: TaskService, store: Option<PathBuf>) -> Self {
        let graph = store.as_deref().and_then(load_graph).unwrap_or_default();
        let folded = Arc::new(Mutex::new(Folded {
            graph,
            complete: true,
            ..Folded::default()
        }));
        let (folded_tx, folded_to) = watch::channel(0);
        let fold = tokio::spawn(fold_events(events.clone(), folded.clone(), folded_tx));
        Self {
            folded,
            folded_to,
            tasks,
            events,
            store,
            fold,
        }
    }

    /// Keep the graph for the next daemon run, once it has folded the events
    /// published so far (waiting at most a second).
    ///
    /// WHY only at shutdown: the graph changes with every event, and a
    /// daemon that is killed instead loses only this history.
    pub async fn save(&self) {
        let Some(path) = self.store.clone() else {
            return;
        };
        let head = self.events.next_cursor().await;
        let mut folded_to = self.folded_to.clone();
        let _ = tokio::time::timeout(SAVE_FOLD_WAIT, folded_to.wait_for(|cursor| *cursor >= head))
            .await;
        let (snapshot, details) = self.lock().graph.to_stored();
        let stored = StoredGraph {
            version: STORED_GRAPH_VERSION,
            snapshot,
            details,
        };
        let shown = path.display().to_string();
        let written = match serde_json::to_vec(&stored) {
            Ok(bytes) => {
                tokio::task::spawn_blocking(move || crate::atomic_file::write(&path, &bytes))
                    .await
                    .map_err(|error| error.to_string())
                    .and_then(|written| written.map_err(|error| error.to_string()))
            }
            Err(error) => Err(error.to_string()),
        };
        if let Err(error) = written {
            warn!(graph = %shown, %error, "the agent graph could not be stored");
        }
    }

    /// Every card and session, with the cursor to continue from.
    ///
    /// WHY the task list is read here: sessions and their titles come from
    /// it, and reading it per snapshot keeps the fold free of task polling.
    pub async fn snapshot(&self) -> Result<GraphSnapshotResult, DaemonApplicationError> {
        let tasks = self.tasks.list_tasks().await?;
        let mut folded = self.lock();
        folded.graph.set_tasks(&tasks);
        Ok(folded.graph.snapshot(folded.next_cursor, folded.complete))
    }

    /// One agent with its whole timeline, by agent id with or without its
    /// `agent-` prefix. With `min_cursor`, it first waits (up to 2 s) until
    /// the graph has folded every event before that cursor; the detail's
    /// `next_cursor` says how far it got.
    pub async fn node(
        &self,
        id: &str,
        min_cursor: Option<u64>,
    ) -> Result<GraphNodeDetail, DaemonApplicationError> {
        let agent_id = id.parse::<AgentId>().map_err(|error| {
            DaemonApplicationError::InvalidInput(format!("invalid agent id: {error}"))
        })?;
        if let Some(min_cursor) = min_cursor {
            let mut folded_to = self.folded_to.clone();
            // WHY no error past the wait: the cursor in the answer tells the
            // caller it fell short, and the caller decides.
            let _ = tokio::time::timeout(
                MIN_CURSOR_WAIT,
                folded_to.wait_for(|cursor| *cursor >= min_cursor),
            )
            .await;
        }
        let tasks = self.tasks.list_tasks().await?;
        let mut folded = self.lock();
        folded.graph.set_tasks(&tasks);
        let next_cursor = folded.next_cursor;
        folded
            .graph
            .node_detail(&agent_id.to_string(), next_cursor)
            .ok_or_else(|| DaemonApplicationError::NotFound(format!("graph node {id} not found")))
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Folded> {
        self.folded.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

impl Drop for GraphService {
    fn drop(&mut self) {
        self.fold.abort();
    }
}

/// Applies each event in cursor order. When the journal no longer holds the
/// next event (the fold fell that far behind), it notes the graph as
/// incomplete and goes on from the oldest event kept.
async fn fold_events(
    events: EventService,
    folded: Arc<Mutex<Folded>>,
    folded_to: watch::Sender<u64>,
) {
    let mut from = 0;
    loop {
        let mut stream = match events
            .subscribe_internal(EventStreamFilter::All, Some(from))
            .await
        {
            Ok(stream) => stream,
            Err(EventServiceError::Gap(gap)) => {
                mark_incomplete(&folded);
                from = gap.oldest_available_cursor.max(from);
                continue;
            }
            Err(EventServiceError::Internal(message)) => {
                warn!(%message, "agent graph stopped: event stream failed");
                mark_incomplete(&folded);
                return;
            }
        };
        loop {
            match stream.recv().await {
                Ok(Some(event)) => {
                    {
                        let mut folded = folded.lock().unwrap_or_else(PoisonError::into_inner);
                        folded.graph.apply(&event.record.event);
                        folded.next_cursor = event.cursor + 1;
                        from = folded.next_cursor;
                    }
                    folded_to.send_replace(from);
                }
                Ok(None) => return,
                Err(EventServiceError::Gap(gap)) => {
                    mark_incomplete(&folded);
                    from = gap.oldest_available_cursor.max(from);
                    break;
                }
                Err(EventServiceError::Internal(message)) => {
                    warn!(%message, "agent graph stopped: event stream failed");
                    mark_incomplete(&folded);
                    return;
                }
            }
        }
    }
}

/// The graph the previous run stored at `path`, or none when there is none
/// or it cannot be used.
fn load_graph(path: &Path) -> Option<AgentGraph> {
    let bytes = match std::fs::read(path) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return None,
        Err(error) => {
            warn!(graph = %path.display(), %error, "the stored agent graph is ignored");
            return None;
        }
    };
    #[derive(Deserialize)]
    struct Version {
        version: u32,
    }
    let usable = serde_json::from_slice::<Version>(&bytes)
        .map_err(|error| error.to_string())
        .and_then(|found| {
            if found.version == STORED_GRAPH_VERSION {
                serde_json::from_slice::<StoredGraph>(&bytes).map_err(|error| error.to_string())
            } else {
                Err(format!(
                    "version {} is not {STORED_GRAPH_VERSION}",
                    found.version
                ))
            }
        });
    match usable {
        Ok(stored) => {
            let graph = AgentGraph::from_stored(&stored.snapshot, &stored.details);
            info!(graph = %path.display(), cards = graph.nodes.len(), "agent graph restored");
            Some(graph)
        }
        Err(error) => {
            warn!(graph = %path.display(), %error, "the stored agent graph is ignored");
            None
        }
    }
}

fn mark_incomplete(folded: &Mutex<Folded>) {
    folded
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .complete = false;
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use async_trait::async_trait;
    use koteli_core::event::EventBus;
    use koteli_core::runtime::RuntimeError;
    use koteli_shared::event::Event;
    use koteli_shared::id::{AgentId, TaskId};
    use koteli_shared::task::Task;

    use super::super::tasks::RuntimeTaskApi;
    use super::*;

    /// A runtime that has no tasks: graphs here need none.
    struct NoTasks;

    #[async_trait]
    impl RuntimeTaskApi for NoTasks {
        async fn submit_task(&self, task: Task) -> Result<TaskId, RuntimeError> {
            Ok(task.id)
        }

        async fn cancel_task(&self, task_id: TaskId) -> Result<(), RuntimeError> {
            Err(RuntimeError::TaskNotFound(task_id))
        }

        async fn tasks(&self) -> Result<Vec<Task>, RuntimeError> {
            Ok(Vec::new())
        }
    }

    fn service(bus: &Arc<EventBus>) -> GraphService {
        GraphService::start(
            EventService::new(bus.clone()),
            TaskService::with_runtime(Arc::new(NoTasks)),
            None,
        )
    }

    async fn publish(bus: &EventBus, event: Event) {
        bus.publish(event, None, None, None).await.unwrap();
    }

    fn spawned(id: AgentId, task: TaskId) -> Event {
        Event::AgentNodeSpawned {
            id,
            parent_id: None,
            label: "implement".into(),
            task_id: task,
        }
    }

    /// The snapshot once the fold has reached `cursor`.
    async fn snapshot_at(graph: &GraphService, cursor: u64) -> GraphSnapshotResult {
        tokio::time::timeout(Duration::from_secs(5), async {
            loop {
                let snapshot = graph.snapshot().await.unwrap();
                if snapshot.next_cursor >= cursor {
                    return snapshot;
                }
                tokio::task::yield_now().await;
            }
        })
        .await
        .expect("the fold reached the cursor")
    }

    #[tokio::test]
    async fn the_graph_holds_events_from_before_and_after_it_started() {
        let bus = Arc::new(EventBus::with_retention(64));
        let (early, late) = (AgentId::new(), AgentId::new());
        let task = TaskId::new();
        publish(&bus, spawned(early, task)).await;
        let graph = service(&bus);
        publish(&bus, spawned(late, task)).await;
        publish(
            &bus,
            Event::AgentNodeThinking {
                id: late,
                task_id: task,
                step: "reading".into(),
            },
        )
        .await;

        let snapshot = snapshot_at(&graph, 3).await;

        assert_eq!(snapshot.next_cursor, 3);
        assert!(snapshot.complete);
        let ids: Vec<_> = snapshot.nodes.iter().map(|card| card.id.clone()).collect();
        assert_eq!(ids, [early.to_string(), late.to_string()]);
        assert_eq!(snapshot.nodes[1].latest_line.as_deref(), Some("reading"));
    }

    #[tokio::test]
    async fn an_agent_outlives_the_journal_that_announced_it() {
        let bus = Arc::new(EventBus::with_retention(8));
        let graph = service(&bus);
        let agent = AgentId::new();
        let task = TaskId::new();
        publish(&bus, spawned(agent, task)).await;
        snapshot_at(&graph, 1).await;
        for index in 0..20 {
            publish(
                &bus,
                Event::AgentNodeThinking {
                    id: agent,
                    task_id: task,
                    step: format!("step {index}"),
                },
            )
            .await;
        }

        let snapshot = snapshot_at(&graph, 21).await;

        assert!(
            bus.oldest_cursor().await.value() > 0,
            "the journal dropped the spawn"
        );
        let [card] = snapshot.nodes.as_slice() else {
            panic!("{:?}", snapshot.nodes)
        };
        assert_eq!(card.id, agent.to_string());
        assert_eq!(card.latest_line.as_deref(), Some("step 19"));
        assert!(snapshot.complete);
        let detail = graph.node(&agent.to_string(), None).await.unwrap();
        assert_eq!(detail.timeline.len(), 20);
        let bare = agent.to_string().trim_start_matches("agent-").to_string();
        assert_eq!(graph.node(&bare, None).await.unwrap(), detail);
    }

    #[tokio::test]
    async fn a_graph_started_after_the_journal_rolled_over_is_incomplete() {
        let bus = Arc::new(EventBus::with_retention(4));
        let task = TaskId::new();
        for _ in 0..10 {
            publish(&bus, spawned(AgentId::new(), task)).await;
        }
        let graph = service(&bus);

        let snapshot = snapshot_at(&graph, 10).await;

        assert!(!snapshot.complete);
        assert_eq!(
            snapshot.nodes.len(),
            4,
            "only the agents still in the journal"
        );
    }

    #[tokio::test]
    async fn an_unknown_node_is_not_found_and_a_malformed_id_is_invalid() {
        let bus = Arc::new(EventBus::with_retention(8));
        let graph = service(&bus);
        let error = graph
            .node(&AgentId::new().to_string(), None)
            .await
            .unwrap_err();
        assert!(
            matches!(error, DaemonApplicationError::NotFound(_)),
            "{error}"
        );
        let error = graph.node("missing", None).await.unwrap_err();
        assert!(
            matches!(error, DaemonApplicationError::InvalidInput(_)),
            "{error}"
        );
    }

    #[tokio::test]
    async fn a_node_request_waits_for_the_graph_to_reach_its_cursor() {
        let bus = Arc::new(EventBus::with_retention(64));
        let graph = service(&bus);
        let (agent, task) = (AgentId::new(), TaskId::new());
        publish(&bus, spawned(agent, task)).await;
        publish(
            &bus,
            Event::AgentNodeThinking {
                id: agent,
                task_id: task,
                step: "reading".into(),
            },
        )
        .await;

        let detail = graph.node(&agent.to_string(), Some(2)).await.unwrap();

        assert!(detail.next_cursor >= 2, "{}", detail.next_cursor);
        assert_eq!(detail.timeline.len(), 1);
    }

    #[tokio::test]
    async fn the_fold_is_not_counted_as_a_client_subscriber() {
        let bus = Arc::new(EventBus::with_retention(8));
        let events = EventService::new(bus.clone());
        let graph = GraphService::start(
            events.clone(),
            TaskService::with_runtime(Arc::new(NoTasks)),
            None,
        );
        publish(&bus, spawned(AgentId::new(), TaskId::new())).await;
        snapshot_at(&graph, 1).await;
        assert_eq!(events.active_subscriber_count(), 0);
    }

    fn stored_service(bus: &Arc<EventBus>, store: &Path) -> GraphService {
        GraphService::start(
            EventService::new(bus.clone()),
            TaskService::with_runtime(Arc::new(NoTasks)),
            Some(store.to_path_buf()),
        )
    }

    #[tokio::test]
    async fn the_next_run_starts_from_the_stored_graph_with_its_agents_settled() {
        let home = tempfile::tempdir().unwrap();
        let store = home.path().join("runtime/p/agent-graph.json");
        let bus = Arc::new(EventBus::with_retention(64));
        let graph = stored_service(&bus, &store);
        let (agent, task) = (AgentId::new(), TaskId::new());
        publish(&bus, spawned(agent, task)).await;
        publish(
            &bus,
            Event::AgentNodeThinking {
                id: agent,
                task_id: task,
                step: "reading".into(),
            },
        )
        .await;

        // WHY no wait first: the save itself waits for the fold to catch up.
        graph.save().await;
        drop(graph);
        let next_bus = Arc::new(EventBus::with_retention(64));
        let restarted = stored_service(&next_bus, &store);

        let snapshot = restarted.snapshot().await.unwrap();
        let [card] = snapshot.nodes.as_slice() else {
            panic!("{:?}", snapshot.nodes)
        };
        assert_eq!(card.id, agent.to_string());
        assert_eq!(card.state, koteli_protocol::GraphNodeState::Failed);
        let detail = restarted.node(&agent.to_string(), None).await.unwrap();
        assert!(detail.timeline.iter().any(|entry| matches!(
            entry,
            koteli_protocol::GraphTimelineEntry::Thinking { text } if text == "reading"
        )));
        publish(&next_bus, spawned(AgentId::new(), TaskId::new())).await;
        assert_eq!(
            snapshot_at(&restarted, 1).await.nodes.len(),
            2,
            "the new run's agents join the stored ones"
        );
    }

    #[tokio::test]
    async fn a_stored_graph_of_another_version_or_damaged_is_ignored() {
        for stored in [
            r#"{"version":2,"snapshot":{},"details":[]}"#,
            "not json",
            r#"{"version":1,"snapshot":{"next_cursor":0},"details":[]}"#,
        ] {
            let home = tempfile::tempdir().unwrap();
            let store = home.path().join("agent-graph.json");
            std::fs::write(&store, stored).unwrap();
            let bus = Arc::new(EventBus::with_retention(8));

            let graph = stored_service(&bus, &store);

            assert!(graph.snapshot().await.unwrap().nodes.is_empty(), "{stored}");
        }
    }
}
