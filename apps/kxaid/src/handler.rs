use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Instant;

use kxai_client::transport;
use kxai_core::runtime::RuntimeCommand;
use kxai_core::scheduler::Scheduler;
use kxai_infrastructure::agent_profiles::load_agent_profiles;
use kxai_shared::id::{AgentId, TaskId};
use kxai_shared::protocol::{
    AgentProfileEntry, DaemonStatusResult, EventFrame, RequestEnvelope, ResponseEnvelope,
    SubscribeFilter, TaskSummary,
};
use kxai_shared::task::Task;
use kxai_shared::task::TaskState;
use tokio::io::BufReader;
use tokio::net::TcpStream;
use tokio::sync::{Mutex, RwLock, mpsc};
use tracing::{error, info, warn};

use crate::subscriber::SubscriberRegistry;

pub struct DaemonState {
    pub cmd_tx: mpsc::Sender<RuntimeCommand>,
    pub running_agents: Arc<RwLock<HashMap<AgentId, TaskId>>>,
    pub tasks: Arc<RwLock<HashMap<TaskId, Task>>>,
    pub scheduler: Arc<RwLock<Scheduler>>,
    pub event_bus: Arc<kxai_core::event::EventBus>,
    pub subs: Arc<SubscriberRegistry>,
    pub start_time: Instant,
    pub project_root: PathBuf,
    pub llm_provider: String,
    pub llm_api_key: Option<String>,
    pub llm_model: Option<String>,
    pub llm_base_url: Option<String>,
    pub llm_temperature: f64,
}

pub async fn handle_connection(stream: TcpStream, state: &DaemonState) {
    let (reader, writer) = tokio::io::split(stream);
    let writer = Arc::new(Mutex::new(writer));
    let mut buf_reader = BufReader::new(reader);

    loop {
        match transport::recv_frame_stream(&mut buf_reader).await {
            Ok(Some(val)) => {
                let req: RequestEnvelope = match serde_json::from_value(val) {
                    Ok(r) => r,
                    Err(e) => {
                        let resp = ResponseEnvelope::err(0, format!("invalid request: {e}"));
                        send_response(&writer, &resp).await;
                        continue;
                    }
                };
                let resp = dispatch(&req, state, &writer).await;
                send_response(&writer, &resp).await;
            }
            Ok(None) => {
                info!("client disconnected");
                break;
            }
            Err(e) => {
                warn!("recv error: {e}");
                break;
            }
        }
    }
}

async fn send_response(
    writer: &Arc<Mutex<tokio::io::WriteHalf<TcpStream>>>,
    resp: &ResponseEnvelope,
) {
    let mut w = writer.lock().await;
    if let Err(e) = transport::send_frame_raw(&mut *w, resp).await {
        error!("failed to send response: {e}");
    }
}

async fn dispatch(
    req: &RequestEnvelope,
    state: &DaemonState,
    writer: &Arc<Mutex<tokio::io::WriteHalf<TcpStream>>>,
) -> ResponseEnvelope {
    match req.method.as_str() {
        "submit_task" => handle_submit_task(req, &state.cmd_tx).await,
        "list_tasks" => handle_list_tasks(req, &state.tasks).await,
        "get_task" => handle_get_task(req, &state.tasks).await,
        "cancel_task" => handle_cancel_task(req, &state.cmd_tx).await,
        "retry_task" => handle_retry_task(req, &state.cmd_tx, &state.tasks).await,
        "list_agents" => handle_list_agents(req, &state.running_agents).await,
        "kill_agent" => handle_kill_agent(req, &state.cmd_tx, &state.running_agents).await,
        "daemon_status" => handle_daemon_status(req, state).await,
        "subscribe" => handle_subscribe(req, &state.subs, &state.event_bus, writer).await,
        "unsubscribe" => handle_unsubscribe(req, &state.subs).await,
        "get_agent_profiles" => handle_get_agent_profiles(req, &state.project_root).await,
        _ => ResponseEnvelope::err(req.id, format!("unknown method: {}", req.method)),
    }
}

async fn handle_submit_task(
    req: &RequestEnvelope,
    cmd_tx: &mpsc::Sender<RuntimeCommand>,
) -> ResponseEnvelope {
    let desc = req.params["description"]
        .as_str()
        .unwrap_or("untitled")
        .to_string();
    let kind_str = req.params["kind"].as_str().unwrap_or("implement");
    let targets: Vec<String> = req.params["targets"]
        .as_array()
        .map(|a| {
            a.iter()
                .filter_map(|v| v.as_str().map(String::from))
                .collect()
        })
        .unwrap_or_default();

    if targets.is_empty() {
        return ResponseEnvelope::err(req.id, "at least one target required");
    }

    let kind = match kind_str.to_lowercase().as_str() {
        "fix" => kxai_shared::task::TaskKind::Fix,
        "refactor" => kxai_shared::task::TaskKind::Refactor,
        "review" => kxai_shared::task::TaskKind::Review,
        "test" => kxai_shared::task::TaskKind::Test,
        _ => kxai_shared::task::TaskKind::Implement,
    };

    let agent_profile = req.params["llm_provider"]
        .as_str()
        .map(|s| s.to_string());

    let task = kxai_shared::task::Task {
        id: TaskId::new(),
        description: desc,
        kind,
        state: kxai_shared::task::TaskState::Pending,
        priority: 100,
        dependencies: vec![],
        owner: None,
        context_refs: targets
            .into_iter()
            .map(|t| kxai_shared::task::ContextRef {
                kind: kxai_shared::task::ContextKind::File,
                id: t,
                scope: kxai_shared::task::Scope::ReadWrite,
            })
            .collect(),
        budget: kxai_shared::task::TaskBudget::default(),
        created_at: chrono::Utc::now(),
        deadline: None,
        agent_profile,
        tool_permissions: kxai_shared::task::ToolPermissions::default(),
        retry_feedback: Vec::new(),
    };

    let task_id = task.id;
    info!("daemon submitting task: {task_id}");

    if let Err(e) = cmd_tx.send(RuntimeCommand::SubmitTask(task)).await {
        return ResponseEnvelope::err(req.id, format!("failed to submit task: {e}"));
    }

    ResponseEnvelope::ok(
        req.id,
        serde_json::json!({ "task_id": task_id.to_string() }),
    )
}

async fn handle_list_tasks(
    req: &RequestEnvelope,
    tasks: &Arc<RwLock<HashMap<TaskId, Task>>>,
) -> ResponseEnvelope {
    let tasks_lock = tasks.read().await;
    let summaries: Vec<TaskSummary> = tasks_lock
        .values()
        .map(|t| TaskSummary {
            id: t.id.to_string(),
            description: t.description.clone(),
            kind: format!("{:?}", t.kind),
            state: format!("{:?}", t.state),
            created_at: t.created_at.to_rfc3339(),
        })
        .collect();
    drop(tasks_lock);
    ResponseEnvelope::ok(req.id, serde_json::to_value(summaries).unwrap_or_default())
}

async fn handle_get_task(
    req: &RequestEnvelope,
    tasks: &Arc<RwLock<HashMap<TaskId, Task>>>,
) -> ResponseEnvelope {
    let task_id_str = match req.params["task_id"].as_str() {
        Some(s) if !s.is_empty() => s,
        _ => return ResponseEnvelope::err(req.id, "missing task_id"),
    };
    let task_id: TaskId = match task_id_str.parse() {
        Ok(id) => id,
        Err(_) => return ResponseEnvelope::err(req.id, "invalid task_id"),
    };
    let tasks_lock = tasks.read().await;
    match tasks_lock.get(&task_id) {
        Some(task) => {
            let summary = TaskSummary {
                id: task.id.to_string(),
                description: task.description.clone(),
                kind: format!("{:?}", task.kind),
                state: format!("{:?}", task.state),
                created_at: task.created_at.to_rfc3339(),
            };
            drop(tasks_lock);
            ResponseEnvelope::ok(req.id, serde_json::to_value(summary).unwrap_or_default())
        }
        None => {
            drop(tasks_lock);
            ResponseEnvelope::err(req.id, format!("task {task_id} not found"))
        }
    }
}

async fn handle_cancel_task(
    req: &RequestEnvelope,
    cmd_tx: &mpsc::Sender<RuntimeCommand>,
) -> ResponseEnvelope {
    let task_id_str = match req.params["task_id"].as_str() {
        Some(s) if !s.is_empty() => s,
        _ => return ResponseEnvelope::err(req.id, "missing task_id"),
    };
    let task_id: TaskId = match task_id_str.parse() {
        Ok(id) => id,
        Err(_) => return ResponseEnvelope::err(req.id, "invalid task_id"),
    };
    info!("daemon cancelling task: {task_id}");
    if let Err(e) = cmd_tx.send(RuntimeCommand::CancelTask(task_id)).await {
        return ResponseEnvelope::err(req.id, format!("failed to cancel: {e}"));
    }
    ResponseEnvelope::ok(
        req.id,
        serde_json::json!({ "cancelled": task_id.to_string() }),
    )
}

async fn handle_retry_task(
    req: &RequestEnvelope,
    cmd_tx: &mpsc::Sender<RuntimeCommand>,
    tasks: &Arc<RwLock<HashMap<TaskId, Task>>>,
) -> ResponseEnvelope {
    let task_id_str = match req.params["task_id"].as_str() {
        Some(s) if !s.is_empty() => s,
        _ => return ResponseEnvelope::err(req.id, "missing task_id"),
    };
    let task_id: TaskId = match task_id_str.parse() {
        Ok(id) => id,
        Err(_) => return ResponseEnvelope::err(req.id, "invalid task_id"),
    };

    let orig = {
        let t = tasks.read().await;
        t.get(&task_id).cloned()
    };
    let orig = match orig {
        Some(task) => task,
        None => return ResponseEnvelope::err(req.id, format!("task {task_id} not found")),
    };

    let new_task = Task {
        id: TaskId::new(),
        description: orig.description,
        kind: orig.kind,
        state: TaskState::Pending,
        priority: orig.priority,
        dependencies: vec![],
        owner: None,
        context_refs: orig.context_refs,
        budget: orig.budget,
        created_at: chrono::Utc::now(),
        deadline: None,
        agent_profile: orig.agent_profile.clone(),
        tool_permissions: orig.tool_permissions,
        retry_feedback: Vec::new(),
    };
    let new_id = new_task.id;

    info!("daemon retrying task {task_id} as new task {new_id}");

    if let Err(e) = cmd_tx.send(RuntimeCommand::SubmitTask(new_task)).await {
        return ResponseEnvelope::err(req.id, format!("failed to retry: {e}"));
    }

    ResponseEnvelope::ok(
        req.id,
        serde_json::json!({
            "retried": task_id.to_string(),
            "new_task_id": new_id.to_string(),
        }),
    )
}

async fn handle_list_agents(
    req: &RequestEnvelope,
    running_agents: &Arc<RwLock<HashMap<AgentId, TaskId>>>,
) -> ResponseEnvelope {
    let agents = running_agents.read().await;
    let ids: Vec<String> = agents.keys().map(|id| id.to_string()).collect();
    drop(agents);
    ResponseEnvelope::ok(req.id, serde_json::to_value(ids).unwrap_or_default())
}

async fn handle_kill_agent(
    req: &RequestEnvelope,
    cmd_tx: &mpsc::Sender<RuntimeCommand>,
    running_agents: &Arc<RwLock<HashMap<AgentId, TaskId>>>,
) -> ResponseEnvelope {
    let agent_id_str = match req.params["agent_id"].as_str() {
        Some(s) if !s.is_empty() => s,
        _ => return ResponseEnvelope::err(req.id, "missing agent_id"),
    };
    let agent_id: AgentId = match agent_id_str.parse() {
        Ok(id) => id,
        Err(_) => return ResponseEnvelope::err(req.id, "invalid agent_id"),
    };
    let task_id = {
        let agents = running_agents.read().await;
        agents.get(&agent_id).copied()
    };
    let task_id = match task_id {
        Some(id) => id,
        None => return ResponseEnvelope::err(req.id, format!("agent {agent_id} not found")),
    };
    info!("daemon killing agent {agent_id} (task {task_id})");
    if let Err(e) = cmd_tx.send(RuntimeCommand::CancelTask(task_id)).await {
        return ResponseEnvelope::err(req.id, format!("failed to kill agent: {e}"));
    }
    ResponseEnvelope::ok(
        req.id,
        serde_json::json!({
            "killed": agent_id.to_string(),
            "task_id": task_id.to_string(),
        }),
    )
}

async fn handle_daemon_status(
    req: &RequestEnvelope,
    state: &DaemonState,
) -> ResponseEnvelope {
    let running = state.scheduler.read().await.running_count();
    let queued = state.scheduler.read().await.queued_count();
    let total_events = state.event_bus.event_count().await;
    let uptime = state.start_time.elapsed().as_secs();
    let subscriber_count = state.subs.subscriber_count().await;

    let status = DaemonStatusResult {
        running_tasks: running,
        queued_tasks: queued,
        total_events,
        uptime_secs: uptime,
        subscriber_count,
        project_root: Some(state.project_root.to_string_lossy().to_string()),
        llm_provider: Some(state.llm_provider.clone()),
        llm_api_key: state.llm_api_key.clone(),
        llm_model: state.llm_model.clone(),
        llm_base_url: state.llm_base_url.clone(),
        llm_temperature: Some(state.llm_temperature),
    };
    ResponseEnvelope::ok(req.id, serde_json::to_value(status).unwrap_or_default())
}

async fn handle_subscribe(
    req: &RequestEnvelope,
    subs: &Arc<SubscriberRegistry>,
    _event_bus: &Arc<kxai_core::event::EventBus>,
    writer: &Arc<Mutex<tokio::io::WriteHalf<TcpStream>>>,
) -> ResponseEnvelope {
    let filter: SubscribeFilter = serde_json::from_value(req.params["filter"].clone())
        .unwrap_or_else(|_| SubscribeFilter::all());
    let (sub_id, mut rx) = subs.register(filter).await;

    // Spawn forwarder: reads from subscriber channel, writes events to client
    let fwd_writer = writer.clone();
    tokio::spawn(async move {
        while let Some(event) = rx.recv().await {
            let frame = EventFrame {
                subscription_id: sub_id,
                event,
            };
            let mut w = fwd_writer.lock().await;
            if let Err(e) = transport::send_frame_raw(&mut *w, &frame).await {
                error!("event forwarder write error: {e}");
                break;
            }
        }
    });

    ResponseEnvelope::ok(req.id, serde_json::json!({ "subscription_id": sub_id }))
}

async fn handle_unsubscribe(
    req: &RequestEnvelope,
    subs: &Arc<SubscriberRegistry>,
) -> ResponseEnvelope {
    let sub_id = req.params["subscription_id"].as_u64().unwrap_or(0);
    subs.unregister(sub_id).await;
    ResponseEnvelope::ok(req.id, serde_json::json!({ "unsubscribed": sub_id }))
}

async fn handle_get_agent_profiles(
    req: &RequestEnvelope,
    project_root: &PathBuf,
) -> ResponseEnvelope {
    let profiles = load_agent_profiles(project_root);
    let entries: std::collections::HashMap<String, AgentProfileEntry> = profiles
        .into_iter()
        .map(|(name, ap)| {
            (
                name,
                AgentProfileEntry {
                    name: ap.name,
                    description: ap.description,
                    provider: ap.provider,
                    model: ap.model,
                    api_key: ap.api_key,
                    base_url: ap.base_url,
                    temperature: ap.temperature,
                    prompt: ap.prompt,
                    tool_permissions: ap.tool_permissions,
                },
            )
        })
        .collect();
    ResponseEnvelope::ok(req.id, serde_json::to_value(entries).unwrap_or_default())
}
