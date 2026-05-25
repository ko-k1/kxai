use std::convert::Infallible;
use std::sync::Arc;
use std::time::Duration;

use axum::{
    Router,
    extract::{Path, State},
    response::sse::{Event as SseEvent, KeepAlive, Sse},
    response::{Html, Json},
    routing::{get, post},
};
use futures::stream::{self, Stream};
use kxai_core::runtime::RuntimeCommand;
use kxai_shared::event::Event;
use kxai_shared::id::AgentId;
use kxai_shared::protocol::TaskSummary;
use tokio::sync::broadcast;
use tracing::info;

use crate::handler::DaemonState;

pub async fn start_http_server(state: Arc<DaemonState>, http_port: u16) -> anyhow::Result<()> {
    let app = Router::new()
        .route("/", get(root_handler))
        .route("/api/tasks", get(list_tasks).post(submit_task))
        .route("/api/tasks/{id}/cancel", post(cancel_task))
        .route("/api/tasks/{id}/retry", post(retry_task))
        .route("/api/status", get(status_handler))
        .route("/api/events", get(event_stream_handler))
        .layer(tower_http::cors::CorsLayer::permissive())
        .with_state(state);

    let addr = format!("127.0.0.1:{http_port}");
    let listener = tokio::net::TcpListener::bind(&addr).await?;
    info!("HTTP dashboard listening on http://{addr}");

    axum::serve(listener, app).await?;
    Ok(())
}

async fn root_handler() -> Html<&'static str> {
    Html(include_str!("../web/index.html"))
}

async fn list_tasks(State(state): State<Arc<DaemonState>>) -> Json<Vec<TaskSummary>> {
    let tasks = state.tasks.read().await;
    let summaries: Vec<TaskSummary> = tasks
        .values()
        .map(|t| TaskSummary {
            id: t.id.to_string(),
            description: t.description.clone(),
            kind: format!("{:?}", t.kind),
            state: format!("{:?}", t.state),
            created_at: t.created_at.to_rfc3339(),
        })
        .collect();
    drop(tasks);
    Json(summaries)
}

async fn submit_task(
    State(state): State<Arc<DaemonState>>,
    Json(payload): Json<serde_json::Value>,
) -> Result<Json<serde_json::Value>, (axum::http::StatusCode, String)> {
    let description = payload["description"]
        .as_str()
        .unwrap_or("untitled")
        .to_string();
    let kind_str = payload["kind"].as_str().unwrap_or("implement");
    let targets: Vec<String> = payload["targets"]
        .as_array()
        .map(|a| {
            a.iter()
                .filter_map(|v| v.as_str().map(String::from))
                .collect()
        })
        .unwrap_or_default();

    if targets.is_empty() {
        return Err((
            axum::http::StatusCode::BAD_REQUEST,
            "at least one target required".into(),
        ));
    }

    let kind = match kind_str.to_lowercase().as_str() {
        "fix" => kxai_shared::task::TaskKind::Fix,
        "refactor" => kxai_shared::task::TaskKind::Refactor,
        "review" => kxai_shared::task::TaskKind::Review,
        "test" => kxai_shared::task::TaskKind::Test,
        _ => kxai_shared::task::TaskKind::Implement,
    };

    let task = kxai_shared::task::Task {
        id: kxai_shared::id::TaskId::new(),
        description,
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
        agent_profile: None,
        tool_permissions: kxai_shared::task::ToolPermissions::default(),
        retry_feedback: Vec::new(),
    };

    let task_id = task.id;
    info!("HTTP: submitting task: {task_id}");

    if let Err(e) = state.cmd_tx.send(RuntimeCommand::SubmitTask(task)).await {
        return Err((
            axum::http::StatusCode::INTERNAL_SERVER_ERROR,
            format!("failed to submit task: {e}"),
        ));
    }

    Ok(Json(serde_json::json!({ "task_id": task_id.to_string() })))
}

async fn cancel_task(
    State(state): State<Arc<DaemonState>>,
    Path(id): Path<String>,
) -> Result<Json<serde_json::Value>, (axum::http::StatusCode, String)> {
    let task_id = id.parse::<kxai_shared::id::TaskId>().map_err(|e| {
        (
            axum::http::StatusCode::BAD_REQUEST,
            format!("invalid task id: {e}"),
        )
    })?;

    info!("HTTP: cancelling task: {task_id}");

    if let Err(e) = state.cmd_tx.send(RuntimeCommand::CancelTask(task_id)).await {
        return Err((
            axum::http::StatusCode::INTERNAL_SERVER_ERROR,
            format!("failed to cancel: {e}"),
        ));
    }

    Ok(Json(
        serde_json::json!({ "cancelled": task_id.to_string() }),
    ))
}

async fn retry_task(
    State(state): State<Arc<DaemonState>>,
    Path(id): Path<String>,
) -> Result<Json<serde_json::Value>, (axum::http::StatusCode, String)> {
    let task_id = id.parse::<kxai_shared::id::TaskId>().map_err(|e| {
        (
            axum::http::StatusCode::BAD_REQUEST,
            format!("invalid task id: {e}"),
        )
    })?;

    // Look up the original task
    let orig = {
        let tasks = state.tasks.read().await;
        tasks.get(&task_id).cloned()
    };

    let orig = orig.ok_or_else(|| {
        (
            axum::http::StatusCode::NOT_FOUND,
            format!("task {task_id} not found"),
        )
    })?;

    // Create a new task with same description/kind/targets but fresh ID
    let new_task = kxai_shared::task::Task {
        id: kxai_shared::id::TaskId::new(),
        description: orig.description,
        kind: orig.kind,
        state: kxai_shared::task::TaskState::Pending,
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

    info!("HTTP: retrying task {task_id} as new task {new_id}");

    if let Err(e) = state
        .cmd_tx
        .send(RuntimeCommand::SubmitTask(new_task))
        .await
    {
        return Err((
            axum::http::StatusCode::INTERNAL_SERVER_ERROR,
            format!("failed to retry: {e}"),
        ));
    }

    Ok(Json(serde_json::json!({
        "retried": task_id.to_string(),
        "new_task_id": new_id.to_string(),
    })))
}

async fn status_handler(State(state): State<Arc<DaemonState>>) -> Json<serde_json::Value> {
    let running = state.scheduler.read().await.running_count();
    let queued = state.scheduler.read().await.queued_count();
    let total_events = state.event_bus.event_count().await;
    let uptime = state.start_time.elapsed().as_secs();
    let tasks_count = state.tasks.read().await.len();
    let subs = state.subs.subscriber_count().await;

    Json(serde_json::json!({
        "running_tasks": running,
        "queued_tasks": queued,
        "total_tasks": tasks_count,
        "total_events": total_events,
        "uptime_secs": uptime,
        "subscriber_count": subs,
    }))
}

async fn event_stream_handler(
    State(state): State<Arc<DaemonState>>,
) -> Sse<impl Stream<Item = Result<SseEvent, Infallible>>> {
    let rx = state.event_bus.subscribe(AgentId::new());
    let stream = event_stream(rx);
    Sse::new(stream).keep_alive(
        KeepAlive::new()
            .interval(Duration::from_secs(15))
            .text("keep-alive"),
    )
}

fn event_stream(
    rx: broadcast::Receiver<Event>,
) -> impl Stream<Item = Result<SseEvent, Infallible>> {
    stream::unfold((rx, 0u64), |(mut rx, seq)| async move {
        match rx.recv().await {
            Ok(event) => {
                let data = serde_json::to_string(&event).unwrap_or_default();
                let sse = SseEvent::default()
                    .id(seq.to_string())
                    .event("event")
                    .data(data);
                Some((Ok(sse), (rx, seq + 1)))
            }
            Err(broadcast::error::RecvError::Lagged(n)) => {
                let sse = SseEvent::default()
                    .event("lag")
                    .data(format!("dropped {} events", n));
                Some((Ok(sse), (rx, seq + 1)))
            }
            Err(broadcast::error::RecvError::Closed) => None,
        }
    })
}
