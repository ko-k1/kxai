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
use kxai_shared::event::Event;
use kxai_shared::id::{AgentId, TaskId};
use kxai_shared::protocol::TaskSummary;
use tokio::sync::broadcast;
use tracing::info;

use crate::state::DaemonState;
use crate::task_service::{
    DaemonServiceError, TaskService, http_status_snapshot, response_error_message,
};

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
    let service = TaskService::new(&state.cmd_tx, &state.tasks);
    Json(service.list_tasks().await)
}

async fn submit_task(
    State(state): State<Arc<DaemonState>>,
    Json(payload): Json<serde_json::Value>,
) -> Result<Json<serde_json::Value>, (axum::http::StatusCode, String)> {
    let service = TaskService::new(&state.cmd_tx, &state.tasks);
    match service.submit_task(&payload).await {
        Ok(task_id) => Ok(Json(serde_json::json!({ "task_id": task_id.to_string() }))),
        Err(error) => Err(http_error(error)),
    }
}

async fn cancel_task(
    State(state): State<Arc<DaemonState>>,
    Path(id): Path<String>,
) -> Result<Json<serde_json::Value>, (axum::http::StatusCode, String)> {
    let task_id = parse_http_task_id(&id)?;

    let service = TaskService::new(&state.cmd_tx, &state.tasks);
    match service.cancel_task(task_id).await {
        Ok(()) => Ok(Json(
            serde_json::json!({ "cancelled": task_id.to_string() }),
        )),
        Err(error) => Err(http_error(error)),
    }
}

async fn retry_task(
    State(state): State<Arc<DaemonState>>,
    Path(id): Path<String>,
) -> Result<Json<serde_json::Value>, (axum::http::StatusCode, String)> {
    let task_id = parse_http_task_id(&id)?;

    let service = TaskService::new(&state.cmd_tx, &state.tasks);
    match service.retry_task(task_id).await {
        Ok(new_id) => Ok(Json(serde_json::json!({
            "retried": task_id.to_string(),
            "new_task_id": new_id.to_string(),
        }))),
        Err(error) => Err(http_error(error)),
    }
}

async fn status_handler(State(state): State<Arc<DaemonState>>) -> Json<serde_json::Value> {
    Json(http_status_snapshot(&state).await)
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

fn parse_http_task_id(id: &str) -> Result<TaskId, (axum::http::StatusCode, String)> {
    id.parse::<TaskId>().map_err(|e| {
        (
            axum::http::StatusCode::BAD_REQUEST,
            format!("invalid task id: {e}"),
        )
    })
}

fn http_error(error: DaemonServiceError) -> (axum::http::StatusCode, String) {
    let status = match error {
        DaemonServiceError::InvalidInput(_) => axum::http::StatusCode::BAD_REQUEST,
        DaemonServiceError::NotFound(_) => axum::http::StatusCode::NOT_FOUND,
        DaemonServiceError::Internal(_) => axum::http::StatusCode::INTERNAL_SERVER_ERROR,
    };
    (status, response_error_message(error))
}
