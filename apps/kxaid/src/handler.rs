use std::collections::HashMap;
use std::path::Path;
use std::sync::Arc;

use kxai_client::transport;
use kxai_core::runtime::RuntimeCommand;
use kxai_infrastructure::agent_profiles::load_agent_profiles;
use kxai_shared::id::{AgentId, TaskId};
use kxai_shared::protocol::{
    AgentProfileEntry, EventFrame, RequestEnvelope, ResponseEnvelope, SubscribeFilter,
};
use tokio::io::BufReader;
use tokio::net::TcpStream;
use tokio::sync::Mutex;
use tracing::{error, info, warn};

use crate::state::DaemonState;
use crate::subscriber::SubscriberRegistry;
use crate::task_service::{
    TaskService, daemon_status_snapshot, parse_task_id_param, response_error_message,
};

pub async fn handle_connection(stream: TcpStream, state: Arc<DaemonState>) {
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
                let resp = dispatch(&req, &state, Some(&writer)).await;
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
    writer: Option<&Arc<Mutex<tokio::io::WriteHalf<TcpStream>>>>,
) -> ResponseEnvelope {
    match req.method.as_str() {
        "submit_task" => handle_submit_task(req, state).await,
        "list_tasks" => handle_list_tasks(req, state).await,
        "get_task" => handle_get_task(req, state).await,
        "cancel_task" => handle_cancel_task(req, state).await,
        "retry_task" => handle_retry_task(req, state).await,
        "list_agents" => handle_list_agents(req, &state.running_agents).await,
        "kill_agent" => handle_kill_agent(req, state).await,
        "daemon_status" => handle_daemon_status(req, state).await,
        "subscribe" => match writer {
            Some(writer) => handle_subscribe(req, &state.subs, writer).await,
            None => ResponseEnvelope::err(req.id, "subscription writer unavailable"),
        },
        "unsubscribe" => handle_unsubscribe(req, &state.subs).await,
        "get_agent_profiles" => handle_get_agent_profiles(req, &state.project_root).await,
        _ => ResponseEnvelope::err(req.id, format!("unknown method: {}", req.method)),
    }
}

async fn handle_submit_task(req: &RequestEnvelope, state: &DaemonState) -> ResponseEnvelope {
    let service = TaskService::new(&state.cmd_tx, &state.tasks);
    match service.submit_task(&req.params).await {
        Ok(task_id) => ResponseEnvelope::ok(
            req.id,
            serde_json::json!({ "task_id": task_id.to_string() }),
        ),
        Err(error) => ResponseEnvelope::err(req.id, response_error_message(error)),
    }
}

async fn handle_list_tasks(req: &RequestEnvelope, state: &DaemonState) -> ResponseEnvelope {
    let service = TaskService::new(&state.cmd_tx, &state.tasks);
    let summaries = service.list_tasks().await;
    ResponseEnvelope::ok(req.id, serde_json::to_value(summaries).unwrap_or_default())
}

async fn handle_get_task(req: &RequestEnvelope, state: &DaemonState) -> ResponseEnvelope {
    let task_id = match parse_task_id_param(&req.params) {
        Ok(id) => id,
        Err(error) => return ResponseEnvelope::err(req.id, response_error_message(error)),
    };
    let service = TaskService::new(&state.cmd_tx, &state.tasks);
    match service.get_task_summary(task_id).await {
        Ok(summary) => {
            ResponseEnvelope::ok(req.id, serde_json::to_value(summary).unwrap_or_default())
        }
        Err(error) => ResponseEnvelope::err(req.id, response_error_message(error)),
    }
}

async fn handle_cancel_task(req: &RequestEnvelope, state: &DaemonState) -> ResponseEnvelope {
    let task_id = match parse_task_id_param(&req.params) {
        Ok(id) => id,
        Err(error) => return ResponseEnvelope::err(req.id, response_error_message(error)),
    };
    let service = TaskService::new(&state.cmd_tx, &state.tasks);
    match service.cancel_task(task_id).await {
        Ok(()) => ResponseEnvelope::ok(
            req.id,
            serde_json::json!({ "cancelled": task_id.to_string() }),
        ),
        Err(error) => ResponseEnvelope::err(req.id, response_error_message(error)),
    }
}

async fn handle_retry_task(req: &RequestEnvelope, state: &DaemonState) -> ResponseEnvelope {
    let task_id = match parse_task_id_param(&req.params) {
        Ok(id) => id,
        Err(error) => return ResponseEnvelope::err(req.id, response_error_message(error)),
    };
    let service = TaskService::new(&state.cmd_tx, &state.tasks);
    match service.retry_task(task_id).await {
        Ok(new_id) => ResponseEnvelope::ok(
            req.id,
            serde_json::json!({
                "retried": task_id.to_string(),
                "new_task_id": new_id.to_string(),
            }),
        ),
        Err(error) => ResponseEnvelope::err(req.id, response_error_message(error)),
    }
}

async fn handle_list_agents(
    req: &RequestEnvelope,
    running_agents: &Arc<tokio::sync::RwLock<HashMap<AgentId, TaskId>>>,
) -> ResponseEnvelope {
    let agents = running_agents.read().await;
    let ids: Vec<String> = agents.keys().map(|id| id.to_string()).collect();
    ResponseEnvelope::ok(req.id, serde_json::to_value(ids).unwrap_or_default())
}

async fn handle_kill_agent(req: &RequestEnvelope, state: &DaemonState) -> ResponseEnvelope {
    let agent_id_str = match req.params["agent_id"].as_str() {
        Some(s) if !s.is_empty() => s,
        _ => return ResponseEnvelope::err(req.id, "missing agent_id"),
    };
    let agent_id: AgentId = match agent_id_str.parse() {
        Ok(id) => id,
        Err(_) => return ResponseEnvelope::err(req.id, "invalid agent_id"),
    };
    let task_id = {
        let agents = state.running_agents.read().await;
        agents.get(&agent_id).copied()
    };
    let task_id = match task_id {
        Some(id) => id,
        None => return ResponseEnvelope::err(req.id, format!("agent {agent_id} not found")),
    };
    info!("daemon killing agent {agent_id} (task {task_id})");
    if let Err(e) = state.cmd_tx.send(RuntimeCommand::CancelTask(task_id)).await {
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

async fn handle_daemon_status(req: &RequestEnvelope, state: &DaemonState) -> ResponseEnvelope {
    let status = daemon_status_snapshot(state).await;
    ResponseEnvelope::ok(req.id, serde_json::to_value(status).unwrap_or_default())
}

async fn handle_subscribe(
    req: &RequestEnvelope,
    subs: &Arc<SubscriberRegistry>,
    writer: &Arc<Mutex<tokio::io::WriteHalf<TcpStream>>>,
) -> ResponseEnvelope {
    let filter: SubscribeFilter = serde_json::from_value(req.params["filter"].clone())
        .unwrap_or_else(|_| SubscribeFilter::all());
    let (sub_id, mut rx) = subs.register(filter).await;

    let fwd_writer = writer.clone();
    tokio::spawn(async move {
        while let Some(event) = rx.recv().await {
            let frame = EventFrame {
                subscription_id: sub_id,
                event,
            };
            let mut w = fwd_writer.lock().await;
            if let Err(e) = transport::send_frame_raw(&mut *w, &frame).await {
                warn!("event forwarder write error: {e}");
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

async fn handle_get_agent_profiles(req: &RequestEnvelope, project_root: &Path) -> ResponseEnvelope {
    let profiles = load_agent_profiles(project_root);
    let entries: HashMap<String, AgentProfileEntry> = profiles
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
