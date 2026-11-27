//! Loopback HTTP controller backed by the same application services as TCP.

use std::convert::Infallible;
use std::net::IpAddr;
use std::sync::Arc;
use std::time::Duration;

use axum::extract::rejection::JsonRejection;
use axum::{
    Json, Router,
    extract::{Path, Query, Request, State},
    http::{
        HeaderMap, HeaderValue, StatusCode, Uri,
        header::{AUTHORIZATION, COOKIE, HOST, LOCATION, ORIGIN, SET_COOKIE},
        uri::Authority,
    },
    middleware::{self, Next},
    response::{
        Html, IntoResponse, Response,
        sse::{Event as SseEvent, KeepAlive, Sse},
    },
    routing::{get, post},
};
use futures::stream::{self, Stream};
use koteli_application::daemon::{
    DaemonApplication, DaemonApplicationError, EventServiceError, EventStream, EventStreamFilter,
};
use koteli_protocol::{
    AgentSteeredResult, DaemonStatusResult, EventFrame, EventGap, GraphNodeDetail,
    GraphSnapshotResult, ProtocolErrorCode, TASKS_COME_FROM_AGENTS, TaskCancelledResult,
    TaskRetriedResult, TaskSummary,
};
use koteli_shared::id::{AgentId, TaskId};
use koteli_shared::message::AgentSteer;
use serde::{Deserialize, Serialize};
use tokio::net::TcpListener;
use tokio::sync::watch;
use tracing::error;

use crate::auth::AuthToken;
use crate::waiting::{
    Connections, DEFAULT_WAITING_CONNECTIONS, SlotRelease, WaitingListener, WaitingStream,
};

/// Name prefix of the cookie a browser holds after opening a dashboard login
/// link; the daemon's HTTP port completes it.
const SESSION_COOKIE_PREFIX: &str = "koteli_session_";

/// The dashboard's session cookie: its name and the secret it carries.
///
/// WHY its own name and secret: browsers scope cookies by host, not port.
/// Every daemon on 127.0.0.1 shared one `koteli_session` cookie, so a second
/// dashboard's login logged the first one out, and every local HTTP server
/// the browser visited received it — while its value was the daemon token,
/// which also opens the TCP API. A per-port name keeps daemons apart, and a
/// secret drawn at each start confines a leaked cookie to this dashboard.
#[derive(Clone)]
struct SessionCookie {
    name: String,
    secret: AuthToken,
}

impl SessionCookie {
    fn for_port(port: u16) -> std::io::Result<Self> {
        Ok(Self {
            name: format!("{SESSION_COOKIE_PREFIX}{port}"),
            secret: AuthToken::generate().map_err(std::io::Error::other)?,
        })
    }

    fn header(&self) -> String {
        format!(
            "{}={}; HttpOnly; SameSite=Strict; Path=/",
            self.name,
            self.secret.as_str()
        )
    }
}

#[derive(Clone)]
struct HttpState {
    application: Arc<DaemonApplication>,
    token: AuthToken,
    cookie: SessionCookie,
    shutdown: watch::Receiver<bool>,
    /// Both listeners' waiting connections, for `GET /metrics`.
    connections: Connections,
}

/// What a request knows of its connection: the handle that takes it out of
/// the HTTP waiting set once one of its requests authenticates.
#[derive(Clone)]
struct HttpConnection(SlotRelease);

impl axum::extract::connect_info::Connected<axum::serve::IncomingStream<'_, WaitingListener>>
    for HttpConnection
{
    fn connect_info(stream: axum::serve::IncomingStream<'_, WaitingListener>) -> Self {
        Self(WaitingStream::release_handle(stream.io()))
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct ApiErrorBody {
    pub code: ProtocolErrorCode,
    pub message: String,
}

#[derive(Debug)]
struct ApiError {
    status: StatusCode,
    body: ApiErrorBody,
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        (self.status, Json(self.body)).into_response()
    }
}

#[derive(Debug, Default, Deserialize)]
struct EventQuery {
    cursor: Option<u64>,
}

#[derive(Debug, Default, Deserialize)]
struct GraphNodeQuery {
    min_cursor: Option<u64>,
}

enum SseSource {
    Events(EventStream),
    Gap(Option<EventGap>),
    Done,
}

pub async fn serve_http(
    listener: TcpListener,
    application: Arc<DaemonApplication>,
    token: AuthToken,
    shutdown: watch::Receiver<bool>,
) -> std::io::Result<()> {
    let connections = Connections::new(DEFAULT_WAITING_CONNECTIONS);
    serve_http_with(listener, application, token, shutdown, connections).await
}

/// [`serve_http`], bounding its connections by `connections.http` and
/// reporting both listeners' sets on `GET /metrics`.
pub async fn serve_http_with(
    listener: TcpListener,
    application: Arc<DaemonApplication>,
    token: AuthToken,
    shutdown: watch::Receiver<bool>,
    connections: Connections,
) -> std::io::Result<()> {
    let cookie = SessionCookie::for_port(listener.local_addr()?.port())?;
    let state = HttpState {
        application,
        token,
        cookie,
        shutdown: shutdown.clone(),
        connections: connections.clone(),
    };
    // WHY a waiting listener: hyper never closes a connection that sends no
    // request, so unbounded idle sockets exhausted the daemon's descriptors.
    let listener = WaitingListener::new(listener, connections.http);
    axum::serve(
        listener,
        router(state).into_make_service_with_connect_info::<HttpConnection>(),
    )
    .with_graceful_shutdown(wait_for_shutdown(shutdown))
    .await
}

fn router(state: HttpState) -> Router {
    Router::new()
        .route("/", get(root_handler))
        .route("/graph.js", get(graph_script_handler))
        .route("/healthz", get(health_handler))
        .route("/api/openapi.json", get(openapi_handler))
        .route("/api/tasks", get(list_tasks).post(task_creation_removed))
        .route("/api/tasks/{id}", get(get_task))
        .route("/api/tasks/{id}/cancel", post(cancel_task))
        .route("/api/tasks/{id}/retry", post(retry_task))
        .route("/api/agents/{id}/steer", post(steer_agent))
        .route("/api/graph", get(graph_snapshot))
        .route("/api/graph/nodes/{id}", get(graph_node))
        .route("/api/status", get(status_handler))
        .route("/api/events", get(event_stream_handler))
        .route("/metrics", get(metrics_handler))
        // WHY this order: the last layer runs first, so a foreign origin is
        // refused before any credential is looked at.
        .layer(middleware::from_fn_with_state(
            state.clone(),
            require_session,
        ))
        .layer(middleware::from_fn(same_origin_only))
        .with_state(state)
}

/// What a request proves about its caller.
#[derive(Debug, PartialEq, Eq)]
enum Session {
    /// A valid session cookie or bearer token.
    Valid,
    /// A dashboard login link carrying the right token.
    Login,
    /// Nothing valid.
    Missing,
}

/// Admit requests that carry the daemon's token, turning a dashboard login
/// link into a session cookie.
///
/// WHY a cookie: `fetch` and `EventSource` send it on their own, so the
/// dashboard needs no token handling; `HttpOnly` keeps it out of page
/// scripts and `SameSite=Strict` off other sites' requests.
async fn require_session(State(state): State<HttpState>, request: Request, next: Next) -> Response {
    // WHY open: supervisors and scripts probe liveness without the token,
    // and the answer reveals nothing else.
    if request.uri().path() == HEALTH_PATH {
        return next.run(request).await;
    }
    match session(
        request.uri(),
        request.headers(),
        &state.token,
        &state.cookie,
    ) {
        Session::Valid => {
            release_waiting(&request);
            next.run(request).await
        }
        Session::Login => {
            release_waiting(&request);
            let cookie = state.cookie.header();
            let mut response = StatusCode::SEE_OTHER.into_response();
            let headers = response.headers_mut();
            headers.insert(LOCATION, HeaderValue::from_static("/"));
            match HeaderValue::from_str(&cookie) {
                Ok(cookie) => {
                    headers.insert(SET_COOKIE, cookie);
                }
                Err(_) => return ApiError::unauthorized().into_response(),
            }
            response
        }
        Session::Missing if request.uri().path() == "/" => {
            (StatusCode::UNAUTHORIZED, Html(LOGIN_HELP)).into_response()
        }
        Session::Missing => ApiError::unauthorized().into_response(),
    }
}

const LOGIN_HELP: &str = "<!doctype html><title>koteli</title>\
<p>This dashboard needs a login link. Run <code>koteli-cli dashboard</code> and \
open the link it prints.</p>";

fn session(uri: &Uri, headers: &HeaderMap, token: &AuthToken, cookie: &SessionCookie) -> Session {
    if uri.path() == "/"
        && let Some(candidate) = uri.query().and_then(|query| query_value(query, "token"))
    {
        return if token.matches(candidate) {
            Session::Login
        } else {
            Session::Missing
        };
    }
    let bearer = headers
        .get(AUTHORIZATION)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.strip_prefix("Bearer "));
    let session_cookie = headers
        .get_all(COOKIE)
        .iter()
        .filter_map(|value| value.to_str().ok())
        .flat_map(|value| value.split(';'))
        .filter_map(|pair| pair.trim().split_once('='))
        .filter(|(name, _)| *name == cookie.name)
        .any(|(_, value)| cookie.secret.matches(value));
    if session_cookie || bearer.is_some_and(|candidate| token.matches(candidate)) {
        Session::Valid
    } else {
        Session::Missing
    }
}

/// Takes the request's connection out of the HTTP waiting set: it
/// authenticated, so a flood can no longer evict it. Requests served without
/// a connection (router tests) carry no handle.
fn release_waiting(request: &Request) {
    if let Some(axum::extract::ConnectInfo(connection)) = request
        .extensions()
        .get::<axum::extract::ConnectInfo<HttpConnection>>(
    ) {
        connection.0.release();
    }
}

fn query_value<'a>(query: &'a str, name: &str) -> Option<&'a str> {
    query
        .split('&')
        .find_map(|pair| pair.strip_prefix(name)?.strip_prefix('='))
}

/// Rejects requests that a web page on another origin could have sent.
async fn same_origin_only(request: Request, next: Next) -> Response {
    match check_origin(request.headers()) {
        Ok(()) => next.run(request).await,
        Err(error) => error.into_response(),
    }
}

// WHY: the API is unauthenticated and a submitted or retried task runs
// model-written code through validation, so no other site may drive it. A
// loopback bind alone does not stop a browser: a page can POST body-less
// routes cross-site without a preflight, and DNS rebinding makes a hostile
// name resolve to 127.0.0.1. Requiring a loopback `Host` defeats rebinding;
// requiring any `Origin` to be this daemon's own defeats cross-site
// requests. Clients that send no `Origin` (CLI, curl, same-origin GETs,
// EventSource) are not browsers acting for another site.
fn check_origin(headers: &HeaderMap) -> Result<(), ApiError> {
    let host = headers
        .get(HOST)
        .and_then(|value| value.to_str().ok())
        .ok_or_else(|| ApiError::forbidden("missing or unreadable Host header"))?;
    if !is_loopback_authority(host) {
        return Err(ApiError::forbidden(format!(
            "Host `{host}` is not a loopback address"
        )));
    }
    let Some(origin) = headers.get(ORIGIN) else {
        return Ok(());
    };
    let origin = origin
        .to_str()
        .map_err(|_| ApiError::forbidden("unreadable Origin header"))?;
    if origin.eq_ignore_ascii_case(&format!("http://{host}")) {
        Ok(())
    } else {
        Err(ApiError::forbidden(format!(
            "cross-origin request from `{origin}` refused"
        )))
    }
}

fn is_loopback_authority(authority: &str) -> bool {
    let Ok(authority) = authority.parse::<Authority>() else {
        return false;
    };
    let host = authority.host();
    let host = host
        .strip_prefix('[')
        .and_then(|host| host.strip_suffix(']'))
        .unwrap_or(host);
    host.eq_ignore_ascii_case("localhost")
        || host.parse::<IpAddr>().is_ok_and(|ip| ip.is_loopback())
}

async fn root_handler() -> Html<&'static str> {
    Html(include_str!("../web/index.html"))
}

/// The dashboard's agent graph model, a script of its own so `bun test` can
/// load it.
const GRAPH_SCRIPT: &str = include_str!("../web/graph.js");

async fn graph_script_handler() -> impl IntoResponse {
    (
        [(axum::http::header::CONTENT_TYPE, "text/javascript")],
        GRAPH_SCRIPT,
    )
}

/// The one route that needs no token.
pub(crate) const HEALTH_PATH: &str = "/healthz";

async fn health_handler() -> &'static str {
    "ok"
}

/// The OpenAPI document of this API, kept beside the dashboard page.
const OPENAPI: &str = include_str!("../web/openapi.json");

async fn openapi_handler() -> impl IntoResponse {
    (
        [(axum::http::header::CONTENT_TYPE, "application/json")],
        OPENAPI,
    )
}

async fn list_tasks(State(state): State<HttpState>) -> Result<Json<Vec<TaskSummary>>, ApiError> {
    state
        .application
        .tasks()
        .list_tasks()
        .await
        .map(Json)
        .map_err(ApiError::application)
}

/// `POST /api/tasks` was removed: only agents create tasks (ADR-0012). Old
/// callers learn what to do instead for one migration release; after that
/// the route answers like any other unsupported method.
async fn task_creation_removed() -> Response {
    (
        StatusCode::METHOD_NOT_ALLOWED,
        [(axum::http::header::ALLOW, "GET")],
        Json(ApiErrorBody {
            code: ProtocolErrorCode::MethodNotFound,
            message: format!("POST /api/tasks was removed: {TASKS_COME_FROM_AGENTS}"),
        }),
    )
        .into_response()
}

async fn get_task(
    State(state): State<HttpState>,
    Path(id): Path<String>,
) -> Result<Json<TaskSummary>, ApiError> {
    let task_id = parse_task_id(&id)?;
    state
        .application
        .tasks()
        .get_task(task_id)
        .await
        .map(Json)
        .map_err(ApiError::application)
}

async fn cancel_task(
    State(state): State<HttpState>,
    Path(id): Path<String>,
) -> Result<Json<TaskCancelledResult>, ApiError> {
    let task_id = parse_task_id(&id)?;
    state
        .application
        .tasks()
        .cancel_task(task_id)
        .await
        .map(|()| {
            Json(TaskCancelledResult {
                cancelled: task_id.to_string(),
            })
        })
        .map_err(ApiError::application)
}

async fn retry_task(
    State(state): State<HttpState>,
    Path(id): Path<String>,
) -> Result<Json<TaskRetriedResult>, ApiError> {
    let task_id = parse_task_id(&id)?;
    state
        .application
        .tasks()
        .retry_task_with(task_id, false)
        .await
        .map(|retried| {
            Json(TaskRetriedResult {
                retried: task_id.to_string(),
                new_task_id: retried.task_id.to_string(),
                resume: retried.resume,
            })
        })
        .map_err(ApiError::application)
}

async fn steer_agent(
    State(state): State<HttpState>,
    Path(id): Path<String>,
    payload: Result<Json<AgentSteer>, JsonRejection>,
) -> Result<Json<AgentSteeredResult>, ApiError> {
    let Json(steer) = payload.map_err(ApiError::json)?;
    let agent_id = id.parse::<AgentId>().map_err(|error| {
        ApiError::application(DaemonApplicationError::InvalidInput(format!(
            "invalid agent id: {error}"
        )))
    })?;
    state
        .application
        .agents()
        .steer(agent_id, steer)
        .await
        .map(Json)
        .map_err(ApiError::application)
}

async fn graph_snapshot(
    State(state): State<HttpState>,
) -> Result<Json<GraphSnapshotResult>, ApiError> {
    state
        .application
        .graph()
        .snapshot()
        .await
        .map(Json)
        .map_err(ApiError::application)
}

async fn graph_node(
    State(state): State<HttpState>,
    Path(id): Path<String>,
    Query(query): Query<GraphNodeQuery>,
) -> Result<Json<GraphNodeDetail>, ApiError> {
    state
        .application
        .graph()
        .node(&id, query.min_cursor)
        .await
        .map(Json)
        .map_err(ApiError::application)
}

async fn status_handler(
    State(state): State<HttpState>,
) -> Result<Json<DaemonStatusResult>, ApiError> {
    state
        .application
        .status()
        .await
        .map(Json)
        .map_err(ApiError::application)
}

/// The daemon's numbers for a Prometheus scrape; like the API, it needs the
/// token, which a scrape sends as a bearer credential.
async fn metrics_handler(State(state): State<HttpState>) -> Result<Response, ApiError> {
    let application = &state.application;
    let status = application.status().await.map_err(ApiError::application)?;
    let tasks = application
        .tasks()
        .list_tasks()
        .await
        .map_err(ApiError::application)?;
    let graph = application
        .graph()
        .snapshot()
        .await
        .map_err(ApiError::application)?;
    Ok((
        [(
            axum::http::header::CONTENT_TYPE,
            crate::metrics::CONTENT_TYPE,
        )],
        crate::metrics::render(
            &status,
            &tasks,
            &graph,
            &application.chat().usage(),
            &application.chat().turn_times(),
        ) + &crate::metrics::render_connections(&state.connections.counts())
            + &crate::metrics::render_journal(application.journal_failed_appends())
            + &crate::metrics::render_traces(application.trace_span_counts()),
    )
        .into_response())
}

async fn event_stream_handler(
    State(state): State<HttpState>,
    Query(query): Query<EventQuery>,
    headers: HeaderMap,
) -> Result<Sse<impl Stream<Item = Result<SseEvent, Infallible>>>, ApiError> {
    let cursor = requested_cursor(query.cursor, &headers)?;
    let source = match state
        .application
        .events()
        .subscribe(EventStreamFilter::All, cursor)
        .await
    {
        Ok(events) => SseSource::Events(events),
        Err(EventServiceError::Gap(gap)) => SseSource::Gap(Some(gap)),
        Err(EventServiceError::Internal(message)) => {
            return Err(ApiError::application(DaemonApplicationError::Internal(
                format!("failed to open event stream: {message}"),
            )));
        }
    };
    Ok(Sse::new(event_stream(source, state.shutdown)).keep_alive(
        KeepAlive::new()
            .interval(Duration::from_secs(15))
            .text("keep-alive"),
    ))
}

fn event_stream(
    source: SseSource,
    shutdown: watch::Receiver<bool>,
) -> impl Stream<Item = Result<SseEvent, Infallible>> {
    stream::unfold(
        (source, shutdown),
        |(mut source, mut shutdown)| async move {
            loop {
                match &mut source {
                    SseSource::Gap(gap) => {
                        let gap = gap.take()?;
                        source = SseSource::Done;
                        return Some((Ok(sse_data("gap", None, &gap)), (source, shutdown)));
                    }
                    SseSource::Done => return None,
                    SseSource::Events(events) => {
                        let result = tokio::select! {
                            changed = shutdown.changed() => {
                                if changed.is_err() || *shutdown.borrow() {
                                    return None;
                                }
                                continue;
                            }
                            result = events.recv() => result,
                        };
                        match result {
                            Ok(Some(event)) => {
                                let frame = EventFrame {
                                    subscription_id: 0,
                                    cursor: event.cursor,
                                    event: event.record,
                                };
                                return Some((
                                    Ok(sse_data("event", Some(event.cursor), &frame)),
                                    (source, shutdown),
                                ));
                            }
                            Ok(None) => return None,
                            Err(EventServiceError::Gap(gap)) => {
                                source = SseSource::Done;
                                return Some((Ok(sse_data("gap", None, &gap)), (source, shutdown)));
                            }
                            Err(EventServiceError::Internal(message)) => {
                                error!(%message, "HTTP event stream failed");
                                return None;
                            }
                        }
                    }
                }
            }
        },
    )
}

fn sse_data(event_name: &'static str, cursor: Option<u64>, value: &impl Serialize) -> SseEvent {
    let data = match serde_json::to_string(value) {
        Ok(data) => data,
        Err(error) => {
            error!(%error, "failed to serialize SSE frame");
            "{\"message\":\"internal event serialization failure\"}".into()
        }
    };
    let event = SseEvent::default().event(event_name).data(data);
    match cursor {
        Some(cursor) => event.id(cursor.to_string()),
        None => event,
    }
}

fn requested_cursor(
    query_cursor: Option<u64>,
    headers: &HeaderMap,
) -> Result<Option<u64>, ApiError> {
    if query_cursor.is_some() {
        return Ok(query_cursor);
    }
    let Some(value) = headers.get("last-event-id") else {
        return Ok(None);
    };
    let value = value
        .to_str()
        .map_err(|error| ApiError::invalid(format!("invalid Last-Event-ID: {error}")))?;
    let last_delivered = value
        .parse::<u64>()
        .map_err(|error| ApiError::invalid(format!("invalid Last-Event-ID: {error}")))?;
    last_delivered
        .checked_add(1)
        .map(Some)
        .ok_or_else(|| ApiError::invalid("Last-Event-ID is out of range"))
}

fn parse_task_id(id: &str) -> Result<TaskId, ApiError> {
    koteli_application::daemon::parse_task_id(id).map_err(ApiError::application)
}

impl ApiError {
    fn application(error: DaemonApplicationError) -> Self {
        let status = match error {
            DaemonApplicationError::InvalidInput(_) => StatusCode::BAD_REQUEST,
            DaemonApplicationError::NotFound(_) => StatusCode::NOT_FOUND,
            DaemonApplicationError::Internal(_) => StatusCode::INTERNAL_SERVER_ERROR,
            DaemonApplicationError::PermissionDenied(_) => StatusCode::FORBIDDEN,
        };
        Self::new(status, error.protocol_code(), error.message().to_owned())
    }

    fn json(error: JsonRejection) -> Self {
        Self::invalid(format!("invalid JSON request body: {}", error.body_text()))
    }

    fn unauthorized() -> Self {
        Self::new(
            StatusCode::UNAUTHORIZED,
            ProtocolErrorCode::PermissionDenied,
            "authentication required: open the dashboard through `koteli-cli dashboard`, or send \
             `Authorization: Bearer <token>` with the token in ~/.koteli/auth/<port>.token"
                .into(),
        )
    }

    fn forbidden(message: impl Into<String>) -> Self {
        Self::new(
            StatusCode::FORBIDDEN,
            ProtocolErrorCode::PermissionDenied,
            message.into(),
        )
    }

    fn invalid(message: impl Into<String>) -> Self {
        Self::new(
            StatusCode::BAD_REQUEST,
            ProtocolErrorCode::InvalidRequest,
            message.into(),
        )
    }

    fn new(status: StatusCode, code: ProtocolErrorCode, message: String) -> Self {
        Self {
            status,
            body: ApiErrorBody { code, message },
        }
    }
}

async fn wait_for_shutdown(mut shutdown: watch::Receiver<bool>) {
    // WHY: single level-based helper shared with TCP/connection tasks;
    // a dropped sender counts as shutdown so no task outlives the supervisor.
    crate::shutdown::requested(&mut shutdown).await;
}

#[cfg(test)]
mod tests {
    use koteli_protocol::{RequestEnvelope, ResponseEnvelope, RpcMethod, TaskIdParams};

    use super::*;
    use crate::handler::dispatch_request;
    use crate::test_support;

    fn test_cookie() -> SessionCookie {
        SessionCookie {
            name: "koteli_session_42138".into(),
            secret: AuthToken::fixed("session-secret"),
        }
    }

    #[tokio::test]
    async fn tcp_and_http_controllers_share_typed_use_cases() {
        let (_project_root, runtime, application) = test_support::daemon().await;
        let (_shutdown_tx, shutdown) = watch::channel(false);
        let state = HttpState {
            application: application.clone(),
            token: test_support::token(),
            cookie: test_cookie(),
            shutdown,
            connections: Connections::new(DEFAULT_WAITING_CONNECTIONS),
        };

        let tcp_status = dispatch_request(
            &RequestEnvelope::new(
                1,
                RpcMethod::DaemonStatus.to_string(),
                serde_json::Value::Null,
            ),
            &application,
        )
        .await;
        let mut tcp_status: DaemonStatusResult = decode_result(tcp_status);
        let Json(mut http_status) = status_handler(State(state.clone())).await.unwrap();
        tcp_status.uptime_secs = 0;
        http_status.uptime_secs = 0;
        assert_eq!(tcp_status, http_status);

        let created = application
            .create_test_task(koteli_application::daemon::TaskRequest::new(
                "controller conformance",
                ["README.md"],
                "test",
            ))
            .await
            .unwrap()
            .to_string();
        let tcp_task = dispatch_request(
            &RequestEnvelope::new(
                2,
                RpcMethod::GetTask.to_string(),
                serde_json::to_value(TaskIdParams {
                    task_id: created.clone(),
                })
                .unwrap(),
            ),
            &application,
        )
        .await;
        let tcp_task: TaskSummary = decode_result(tcp_task);
        let Json(http_task) = get_task(State(state), Path(created.clone())).await.unwrap();
        assert_eq!(tcp_task.id, http_task.id);
        assert_eq!(tcp_task.description, http_task.description);
        assert_eq!(tcp_task.kind, http_task.kind);
        assert_eq!(tcp_task.created_at, http_task.created_at);

        runtime.shutdown().await.unwrap();
    }

    #[tokio::test]
    async fn tcp_and_http_serve_the_same_graph() {
        let (_project_root, runtime, application) = test_support::daemon().await;
        let (_shutdown_tx, shutdown) = watch::channel(false);
        let state = HttpState {
            application: application.clone(),
            token: test_support::token(),
            cookie: test_cookie(),
            shutdown,
            connections: Connections::new(DEFAULT_WAITING_CONNECTIONS),
        };
        let request = |id: u64, method: RpcMethod, params: serde_json::Value| {
            RequestEnvelope::new(id, method.to_string(), params)
        };

        let tcp = dispatch_request(
            &request(1, RpcMethod::GraphSnapshot, serde_json::Value::Null),
            &application,
        )
        .await;
        let tcp: koteli_protocol::GraphSnapshotResult = decode_result(tcp);
        let Json(http) = graph_snapshot(State(state.clone())).await.unwrap();
        assert_eq!(tcp, http);

        let missing = AgentId::new().to_string();
        let tcp = dispatch_request(
            &request(
                2,
                RpcMethod::GraphNode,
                serde_json::json!({ "id": missing }),
            ),
            &application,
        )
        .await;
        let http = graph_node(
            State(state),
            Path(missing),
            Query(GraphNodeQuery::default()),
        )
        .await
        .unwrap_err();
        assert_eq!(tcp.error_code, Some(ProtocolErrorCode::NotFound));
        assert_eq!(http.body.code, ProtocolErrorCode::NotFound);

        let no_id = dispatch_request(
            &request(3, RpcMethod::GraphNode, serde_json::json!({})),
            &application,
        )
        .await;
        assert_eq!(no_id.error_code, Some(ProtocolErrorCode::InvalidRequest));
        runtime.shutdown().await.unwrap();
    }

    #[tokio::test]
    async fn malformed_identifiers_have_the_same_error_category() {
        let (_project_root, runtime, application) = test_support::daemon().await;
        let (_shutdown_tx, shutdown) = watch::channel(false);
        let state = HttpState {
            application: application.clone(),
            token: test_support::token(),
            cookie: test_cookie(),
            shutdown,
            connections: Connections::new(DEFAULT_WAITING_CONNECTIONS),
        };
        let tcp = dispatch_request(
            &RequestEnvelope::new(
                3,
                RpcMethod::GetTask.to_string(),
                serde_json::to_value(TaskIdParams {
                    task_id: "not-a-task-id".into(),
                })
                .unwrap(),
            ),
            &application,
        )
        .await;
        let http = get_task(State(state), Path("not-a-task-id".into()))
            .await
            .unwrap_err();

        assert_eq!(tcp.error_code, Some(ProtocolErrorCode::InvalidRequest));
        assert_eq!(http.body.code, ProtocolErrorCode::InvalidRequest);
        runtime.shutdown().await.unwrap();
    }

    #[test]
    fn sse_resume_starts_after_last_delivered_cursor() {
        let mut headers = HeaderMap::new();
        headers.insert("last-event-id", "41".parse().unwrap());
        assert_eq!(requested_cursor(None, &headers).unwrap(), Some(42));
        assert_eq!(requested_cursor(Some(7), &headers).unwrap(), Some(7));

        headers.insert("last-event-id", "invalid".parse().unwrap());
        let error = requested_cursor(None, &headers).unwrap_err();
        assert_eq!(error.body.code, ProtocolErrorCode::InvalidRequest);
    }

    #[test]
    fn origin_guard_admits_only_this_daemons_own_origin() {
        let cases: &[(Option<&str>, Option<&str>, bool)] = &[
            // Host, Origin, admitted
            (Some("127.0.0.1:42138"), None, true),
            (Some("localhost:42138"), None, true),
            (Some("[::1]:42138"), None, true),
            (Some("LOCALHOST"), None, true),
            (
                Some("127.0.0.1:42138"),
                Some("http://127.0.0.1:42138"),
                true,
            ),
            (Some("localhost:8080"), Some("http://localhost:8080"), true),
            (Some("127.0.0.1:42138"), Some("http://evil.example"), false),
            (
                Some("127.0.0.1:42138"),
                Some("http://localhost:42138"),
                false,
            ),
            (
                Some("127.0.0.1:42138"),
                Some("http://127.0.0.1:9999"),
                false,
            ),
            (
                Some("127.0.0.1:42138"),
                Some("https://127.0.0.1:42138"),
                false,
            ),
            (Some("127.0.0.1:42138"), Some("null"), false),
            (Some("evil.example:42138"), None, false),
            (Some("evil.example"), Some("http://evil.example"), false),
            (Some("127.0.0.1.evil.example"), None, false),
            (Some("[::2]:42138"), None, false),
            (Some("not a host"), None, false),
            (None, None, false),
        ];
        for &(host, origin, admitted) in cases {
            let mut headers = HeaderMap::new();
            if let Some(host) = host {
                headers.insert(HOST, host.parse().unwrap());
            }
            if let Some(origin) = origin {
                headers.insert(ORIGIN, origin.parse().unwrap());
            }
            match check_origin(&headers) {
                Ok(()) => assert!(admitted, "admitted {host:?} {origin:?}"),
                Err(error) => {
                    assert!(!admitted, "refused {host:?} {origin:?}");
                    assert_eq!(error.status, StatusCode::FORBIDDEN);
                    assert_eq!(error.body.code, ProtocolErrorCode::PermissionDenied);
                }
            }
        }
    }

    #[tokio::test]
    async fn served_routes_refuse_cross_origin_requests() {
        let (_project_root, runtime, application) = test_support::daemon().await;
        let (shutdown_tx, shutdown) = watch::channel(false);
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let server = tokio::spawn(serve_http(
            listener,
            application,
            test_support::token(),
            shutdown,
        ));

        // WHY: a body-less POST needs no preflight, so the guard itself must
        // refuse it before the handler runs, even with a valid token.
        let cross_site = raw_post(address, &["Origin: http://evil.example", BEARER]).await;
        assert!(cross_site.starts_with("HTTP/1.1 403"), "{cross_site}");
        assert!(cross_site.contains("permission_denied"), "{cross_site}");
        assert!(
            !cross_site
                .to_ascii_lowercase()
                .contains("access-control-allow-origin"),
            "{cross_site}"
        );

        // Without an Origin the request reaches the handler, which rejects
        // the malformed task id on its own terms.
        let local = raw_post(address, &[BEARER]).await;
        assert!(local.starts_with("HTTP/1.1 400"), "{local}");

        shutdown_tx.send(true).unwrap();
        server.await.unwrap().unwrap();
        runtime.shutdown().await.unwrap();
    }

    const BEARER: &str = "Authorization: Bearer test-token";

    async fn raw_post(address: std::net::SocketAddr, headers: &[&str]) -> String {
        raw_request(address, "POST", "/api/tasks/not-a-task-id/cancel", headers).await
    }

    async fn raw_request(
        address: std::net::SocketAddr,
        method: &str,
        path: &str,
        headers: &[&str],
    ) -> String {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};

        let mut stream = tokio::net::TcpStream::connect(address).await.unwrap();
        let headers: String = headers
            .iter()
            .map(|header| format!("{header}\r\n"))
            .collect();
        let request = format!(
            "{method} {path} HTTP/1.1\r\nHost: {address}\r\n{headers}\
             Content-Length: 0\r\nConnection: close\r\n\r\n"
        );
        stream.write_all(request.as_bytes()).await.unwrap();
        let mut response = String::new();
        stream.read_to_string(&mut response).await.unwrap();
        response
    }

    #[tokio::test]
    async fn a_newer_http_connection_evicts_the_oldest_idle_one_but_never_an_authenticated_one() {
        let (_project_root, runtime, application) = test_support::daemon().await;
        let (shutdown_tx, shutdown) = watch::channel(false);
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let connections = Connections::new(1);
        let http = connections.http.clone();
        let server = tokio::spawn(serve_http_with(
            listener,
            application,
            test_support::token(),
            shutdown,
            connections,
        ));

        let mut idle = connect_waiting(address, &http, 1).await;
        let mut authenticated = tokio::net::TcpStream::connect(address).await.unwrap();
        assert!(
            closed(&mut idle).await,
            "the oldest idle connection is closed"
        );

        let status = keep_alive_get(&mut authenticated, address, "/api/status", &[BEARER]).await;
        assert!(status.starts_with("HTTP/1.1 200"), "{status}");
        wait_for_waiting(&http, 0).await;

        // WHY: `/healthz` needs no token, so a connection that made only
        // unauthenticated requests still waits and stays evictable.
        let mut probe = connect_waiting(address, &http, 1).await;
        let health = keep_alive_get(&mut probe, address, "/healthz", &[]).await;
        assert!(health.starts_with("HTTP/1.1 200"), "{health}");
        let _flood = tokio::net::TcpStream::connect(address).await.unwrap();
        assert!(
            closed(&mut probe).await,
            "an unauthenticated connection is closed"
        );
        let _more_flood = tokio::net::TcpStream::connect(address).await.unwrap();
        wait_for_evicted(&http, 3).await;

        let again = keep_alive_get(&mut authenticated, address, "/api/status", &[BEARER]).await;
        assert!(
            again.starts_with("HTTP/1.1 200"),
            "an authenticated connection survives the flood: {again}"
        );
        assert_eq!((http.waiting(), http.evicted()), (1, 3));

        shutdown_tx.send(true).unwrap();
        drop((authenticated, _flood, _more_flood));
        server.await.unwrap().unwrap();
        runtime.shutdown().await.unwrap();
    }

    async fn connect_waiting(
        address: std::net::SocketAddr,
        set: &crate::waiting::WaitingConnections,
        waiting: usize,
    ) -> tokio::net::TcpStream {
        let stream = tokio::net::TcpStream::connect(address).await.unwrap();
        wait_for_waiting(set, waiting).await;
        stream
    }

    async fn wait_for_waiting(set: &crate::waiting::WaitingConnections, count: usize) {
        for _ in 0..200 {
            if set.waiting() == count {
                return;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        panic!("expected {count} waiting, have {}", set.waiting());
    }

    async fn wait_for_evicted(set: &crate::waiting::WaitingConnections, count: u64) {
        for _ in 0..200 {
            if set.evicted() == count {
                return;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        panic!("expected {count} evicted, have {}", set.evicted());
    }

    /// Whether the server closed `stream` within a few seconds.
    async fn closed(stream: &mut tokio::net::TcpStream) -> bool {
        use tokio::io::AsyncReadExt;

        let mut byte = [0_u8; 1];
        match tokio::time::timeout(Duration::from_secs(5), stream.read(&mut byte)).await {
            Ok(Ok(0) | Err(_)) => true,
            Ok(Ok(_)) | Err(_) => false,
        }
    }

    /// One GET on a kept-alive connection; reads exactly its response.
    async fn keep_alive_get(
        stream: &mut tokio::net::TcpStream,
        address: std::net::SocketAddr,
        path: &str,
        headers: &[&str],
    ) -> String {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};

        let headers: String = headers
            .iter()
            .map(|header| format!("{header}\r\n"))
            .collect();
        let request = format!("GET {path} HTTP/1.1\r\nHost: {address}\r\n{headers}\r\n");
        if stream.write_all(request.as_bytes()).await.is_err() {
            return String::from("write failed");
        }
        let mut response = Vec::new();
        let mut chunk = [0_u8; 4096];
        loop {
            let read = tokio::time::timeout(Duration::from_secs(5), stream.read(&mut chunk)).await;
            match read {
                Ok(Ok(0)) | Ok(Err(_)) | Err(_) => break,
                Ok(Ok(n)) => response.extend_from_slice(&chunk[..n]),
            }
            let text = String::from_utf8_lossy(&response);
            if let Some((head, body)) = text.split_once("\r\n\r\n") {
                let length = head
                    .lines()
                    .find_map(|line| {
                        let (name, value) = line.split_once(':')?;
                        name.eq_ignore_ascii_case("content-length")
                            .then(|| value.trim().parse::<usize>().ok())?
                    })
                    .unwrap_or(0);
                if body.len() >= length {
                    break;
                }
            }
        }
        String::from_utf8_lossy(&response).into_owned()
    }

    async fn raw_json_post(address: std::net::SocketAddr, path: &str, body: &str) -> String {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};

        let mut stream = tokio::net::TcpStream::connect(address).await.unwrap();
        let request = format!(
            "POST {path} HTTP/1.1\r\nHost: {address}\r\n{BEARER}\r\n\
             Content-Type: application/json\r\nContent-Length: {}\r\n\
             Connection: close\r\n\r\n{body}",
            body.len()
        );
        stream.write_all(request.as_bytes()).await.unwrap();
        let mut response = String::new();
        stream.read_to_string(&mut response).await.unwrap();
        response
    }

    #[tokio::test]
    async fn creating_a_task_is_refused_with_guidance() {
        let (_project_root, runtime, application) = test_support::daemon().await;
        let (shutdown_tx, shutdown) = watch::channel(false);
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let server = tokio::spawn(serve_http(
            listener,
            application.clone(),
            test_support::token(),
            shutdown,
        ));

        let body = r#"{"description":"work","targets":["src/lib.rs"],"kind":"implement"}"#;
        let refused = raw_json_post(address, "/api/tasks", body).await;
        assert!(refused.starts_with("HTTP/1.1 405"), "{refused}");
        assert!(
            refused.to_ascii_lowercase().contains("allow: get"),
            "{refused}"
        );
        assert!(refused.contains("tasks are created by agents"), "{refused}");
        assert!(application.tasks().list_tasks().await.unwrap().is_empty());

        shutdown_tx.send(true).unwrap();
        server.await.unwrap().unwrap();
        runtime.shutdown().await.unwrap();
    }

    #[tokio::test]
    async fn steering_refuses_an_agent_that_is_not_running_and_bad_actions() {
        let (_project_root, runtime, application) = test_support::daemon().await;
        let (shutdown_tx, shutdown) = watch::channel(false);
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let server = tokio::spawn(serve_http(
            listener,
            application,
            test_support::token(),
            shutdown,
        ));
        let path = format!("/api/agents/{}/steer", AgentId::new());

        let absent = raw_json_post(address, &path, r#"{"action":"interrupt"}"#).await;
        assert!(absent.starts_with("HTTP/1.1 404"), "{absent}");
        assert!(absent.contains("is not running"), "{absent}");

        let empty_ask = raw_json_post(address, &path, r#"{"action":"ask","text":"  "}"#).await;
        assert!(empty_ask.starts_with("HTTP/1.1 400"), "{empty_ask}");

        let unknown = raw_json_post(address, &path, r#"{"action":"pause"}"#).await;
        assert!(unknown.starts_with("HTTP/1.1 4"), "{unknown}");
        assert!(!unknown.starts_with("HTTP/1.1 404"), "{unknown}");

        let bad_id =
            raw_json_post(address, "/api/agents/nope/steer", r#"{"action":"release"}"#).await;
        assert!(bad_id.starts_with("HTTP/1.1 400"), "{bad_id}");

        shutdown_tx.send(true).unwrap();
        server.await.unwrap().unwrap();
        runtime.shutdown().await.unwrap();
    }

    #[tokio::test]
    async fn the_graph_serves_its_cards_and_one_agents_timeline() {
        let (_project_root, runtime, application) = test_support::daemon().await;
        let (shutdown_tx, shutdown) = watch::channel(false);
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let server = tokio::spawn(serve_http(
            listener,
            application.clone(),
            test_support::token(),
            shutdown,
        ));
        let (agent, task) = (AgentId::new(), TaskId::new());
        application
            .events()
            .publish(koteli_shared::event::Event::AgentNodeSpawned {
                id: agent,
                parent_id: None,
                label: "implement".into(),
                task_id: task,
            })
            .await
            .unwrap();

        let body = |response: &str| -> serde_json::Value {
            serde_json::from_str(response.split("\r\n\r\n").nth(1).unwrap()).unwrap()
        };
        let snapshot = tokio::time::timeout(Duration::from_secs(5), async {
            loop {
                let response = raw_request(address, "GET", "/api/graph", &[BEARER]).await;
                assert!(response.starts_with("HTTP/1.1 200"), "{response}");
                let snapshot = body(&response);
                if !snapshot["nodes"].as_array().unwrap().is_empty() {
                    return snapshot;
                }
                tokio::task::yield_now().await;
            }
        })
        .await
        .expect("the graph folded the spawn");
        assert_eq!(snapshot["nodes"][0]["id"], agent.to_string());
        assert_eq!(snapshot["nodes"][0]["state"], "thinking");
        assert!(snapshot["next_cursor"].as_u64().unwrap() >= 1);

        let path = format!("/api/graph/nodes/{agent}");
        let detail = raw_request(address, "GET", &path, &[BEARER]).await;
        assert!(detail.starts_with("HTTP/1.1 200"), "{detail}");
        assert_eq!(body(&detail)["card"]["label"], "implement");
        assert_eq!(body(&detail)["timeline"], serde_json::json!([]));

        let path = format!("/api/graph/nodes/{}", AgentId::new());
        let missing = raw_request(address, "GET", &path, &[BEARER]).await;
        assert!(missing.starts_with("HTTP/1.1 404"), "{missing}");

        let anonymous = raw_request(address, "GET", "/api/graph", &[]).await;
        assert!(anonymous.starts_with("HTTP/1.1 401"), "{anonymous}");

        shutdown_tx.send(true).unwrap();
        server.await.unwrap().unwrap();
        runtime.shutdown().await.unwrap();
    }

    #[test]
    fn a_session_is_proven_by_the_token_alone() {
        let token = test_support::token();
        let headers = |pairs: &[(axum::http::HeaderName, &str)]| {
            let mut headers = HeaderMap::new();
            for (name, value) in pairs {
                headers.append(name, value.parse().unwrap());
            }
            headers
        };
        let uri = |uri: &str| uri.parse::<Uri>().unwrap();
        let cases: &[(&str, HeaderMap, Session)] = &[
            ("/api/tasks", headers(&[]), Session::Missing),
            (
                "/api/tasks",
                headers(&[(AUTHORIZATION, "Bearer test-token")]),
                Session::Valid,
            ),
            (
                "/api/tasks",
                headers(&[(AUTHORIZATION, "Bearer wrong")]),
                Session::Missing,
            ),
            (
                "/api/tasks",
                headers(&[(AUTHORIZATION, "test-token")]),
                Session::Missing,
            ),
            (
                "/api/tasks",
                headers(&[(COOKIE, "koteli_session_42138=session-secret")]),
                Session::Valid,
            ),
            (
                "/api/tasks",
                headers(&[(COOKIE, "theme=dark; koteli_session_42138=session-secret")]),
                Session::Valid,
            ),
            (
                "/api/tasks",
                headers(&[(COOKIE, "koteli_session_42138=wrong")]),
                Session::Missing,
            ),
            // The daemon token is not a session secret: a cookie never
            // carries what opens the TCP API.
            (
                "/api/tasks",
                headers(&[(COOKIE, "koteli_session_42138=test-token")]),
                Session::Missing,
            ),
            // Another daemon's (port's) cookie, or the old shared name.
            (
                "/api/tasks",
                headers(&[(COOKIE, "koteli_session_42999=session-secret")]),
                Session::Missing,
            ),
            (
                "/api/tasks",
                headers(&[(COOKIE, "koteli_session=session-secret")]),
                Session::Missing,
            ),
            (
                "/api/tasks",
                headers(&[(COOKIE, "other_session=test-token")]),
                Session::Missing,
            ),
            ("/", headers(&[]), Session::Missing),
            ("/?token=test-token", headers(&[]), Session::Login),
            ("/?x=1&token=test-token", headers(&[]), Session::Login),
            ("/?token=wrong", headers(&[]), Session::Missing),
            // A link only logs in at the dashboard's root.
            (
                "/api/tasks?token=test-token",
                headers(&[]),
                Session::Missing,
            ),
            (
                "/",
                headers(&[(COOKIE, "koteli_session_42138=session-secret")]),
                Session::Valid,
            ),
        ];
        let cookie = test_cookie();
        for (path, headers, expected) in cases {
            assert_eq!(
                &session(&uri(path), headers, &token, &cookie),
                expected,
                "{path} {headers:?}"
            );
        }
    }

    #[tokio::test]
    async fn the_dashboard_logs_in_through_a_token_link() {
        let (_project_root, runtime, application) = test_support::daemon().await;
        let (shutdown_tx, shutdown) = watch::channel(false);
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let server = tokio::spawn(serve_http(
            listener,
            application,
            test_support::token(),
            shutdown,
        ));

        let bare = raw_request(address, "GET", "/", &[]).await;
        assert!(bare.starts_with("HTTP/1.1 401"), "{bare}");
        assert!(bare.contains("koteli-cli dashboard"), "{bare}");

        let api = raw_request(address, "GET", "/api/status", &[]).await;
        assert!(api.starts_with("HTTP/1.1 401"), "{api}");
        assert!(api.contains("permission_denied"), "{api}");

        let wrong = raw_request(address, "GET", "/?token=wrong", &[]).await;
        assert!(wrong.starts_with("HTTP/1.1 401"), "{wrong}");

        let login = raw_request(address, "GET", "/?token=test-token", &[]).await;
        assert!(login.starts_with("HTTP/1.1 303"), "{login}");
        let lower = login.to_ascii_lowercase();
        assert!(lower.contains("location: /\r\n"), "{login}");
        let cookie = login
            .lines()
            .find(|line| line.to_ascii_lowercase().starts_with("set-cookie:"))
            .expect("the login sets a session cookie");
        let name = format!("koteli_session_{}=", address.port());
        for attribute in [name.as_str(), "HttpOnly", "SameSite=Strict", "Path=/"] {
            assert!(cookie.contains(attribute), "{cookie}");
        }
        assert!(
            !cookie.contains("test-token"),
            "the token must not be the cookie: {cookie}"
        );
        let pair = cookie
            .split_once(':')
            .and_then(|(_, value)| value.trim().split(';').next())
            .unwrap()
            .to_owned();

        let with_cookie =
            raw_request(address, "GET", "/api/status", &[&format!("Cookie: {pair}")]).await;
        assert!(with_cookie.starts_with("HTTP/1.1 200"), "{with_cookie}");
        let with_token_cookie = raw_request(
            address,
            "GET",
            "/api/status",
            &[&format!("Cookie: {name}test-token")],
        )
        .await;
        assert!(
            with_token_cookie.starts_with("HTTP/1.1 401"),
            "{with_token_cookie}"
        );

        shutdown_tx.send(true).unwrap();
        server.await.unwrap().unwrap();
        runtime.shutdown().await.unwrap();
    }

    #[tokio::test]
    async fn the_graph_script_needs_a_session_like_the_dashboard() {
        let (_project_root, runtime, application) = test_support::daemon().await;
        let (shutdown_tx, shutdown) = watch::channel(false);
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let server = tokio::spawn(serve_http(
            listener,
            application,
            test_support::token(),
            shutdown,
        ));

        let bare = raw_request(address, "GET", "/graph.js", &[]).await;
        assert!(bare.starts_with("HTTP/1.1 401"), "{bare}");

        let served = raw_request(address, "GET", "/graph.js", &[BEARER]).await;
        assert!(served.starts_with("HTTP/1.1 200"), "{served}");
        assert!(
            served
                .to_ascii_lowercase()
                .contains("content-type: text/javascript\r\n"),
            "{served}"
        );
        assert!(served.ends_with(GRAPH_SCRIPT), "{served}");

        shutdown_tx.send(true).unwrap();
        server.await.unwrap().unwrap();
        runtime.shutdown().await.unwrap();
    }

    /// The `(METHOD, path)` pairs `router()` declares, read from its source.
    ///
    /// WHY the source: a router cannot list its routes, and a copied list
    /// would drift from both the router and the spec.
    fn declared_routes() -> std::collections::BTreeSet<(String, String)> {
        let source = include_str!("http.rs");
        let body = &source[source.find("fn router(").unwrap()..];
        let body = &body[..body.find("\n}\n").unwrap_or(body.len())];
        body.lines()
            .filter_map(|line| line.trim().strip_prefix(".route(\""))
            .flat_map(|rest| {
                let (path, handlers) = rest.split_once('"').unwrap();
                ["get", "post", "put", "delete", "patch"]
                    .into_iter()
                    .filter(move |method| {
                        handlers.contains(&format!("{method}("))
                            || handlers.contains(&format!(".{method}("))
                    })
                    .map(move |method| (method.to_uppercase(), path.to_owned()))
            })
            .collect()
    }

    fn documented_routes() -> std::collections::BTreeSet<(String, String)> {
        let spec: serde_json::Value = serde_json::from_str(OPENAPI).unwrap();
        spec["paths"]
            .as_object()
            .unwrap()
            .iter()
            .flat_map(|(path, item)| {
                item.as_object()
                    .unwrap()
                    .keys()
                    .filter(|key| ["get", "post", "put", "delete", "patch"].contains(&key.as_str()))
                    .map(move |method| (method.to_uppercase(), path.clone()))
            })
            .collect()
    }

    /// Operations the document marks deprecated: removed routes that answer
    /// 405 with guidance for one migration release.
    fn removed_routes() -> std::collections::BTreeSet<(String, String)> {
        let spec: serde_json::Value = serde_json::from_str(OPENAPI).unwrap();
        documented_routes()
            .into_iter()
            .filter(|(method, path)| {
                spec["paths"][path][method.to_lowercase()]["deprecated"] == serde_json::json!(true)
            })
            .collect()
    }

    #[test]
    fn the_openapi_document_lists_exactly_the_served_routes() {
        let declared = declared_routes();
        assert!(declared.len() >= 10, "{declared:?}");
        assert_eq!(documented_routes(), declared);
    }

    /// The status line of one request, read without waiting for the body,
    /// which for the event stream never ends.
    async fn raw_status(
        address: std::net::SocketAddr,
        method: &str,
        path: &str,
        headers: &[&str],
    ) -> String {
        use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};

        let mut stream = tokio::net::TcpStream::connect(address).await.unwrap();
        let headers: String = headers
            .iter()
            .map(|header| format!("{header}\r\n"))
            .collect();
        let request = format!(
            "{method} {path} HTTP/1.1\r\nHost: {address}\r\n{headers}\
             Content-Length: 0\r\nConnection: close\r\n\r\n"
        );
        stream.write_all(request.as_bytes()).await.unwrap();
        let mut line = String::new();
        BufReader::new(stream).read_line(&mut line).await.unwrap();
        line
    }

    #[tokio::test]
    async fn metrics_need_the_token_and_use_the_text_format() {
        let (_project_root, runtime, application) = test_support::daemon().await;
        let (shutdown_tx, shutdown) = watch::channel(false);
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let server = tokio::spawn(serve_http(
            listener,
            application,
            test_support::token(),
            shutdown,
        ));

        let scraped = raw_request(address, "GET", "/metrics", &[BEARER]).await;
        assert!(scraped.starts_with("HTTP/1.1 200"), "{scraped}");
        assert!(
            scraped
                .to_ascii_lowercase()
                .contains("content-type: text/plain; version=0.0.4; charset=utf-8"),
            "{scraped}"
        );
        assert!(scraped.contains("# TYPE koteli_tasks gauge"), "{scraped}");
        assert!(
            scraped.contains("koteli_tasks{state=\"running\"} 0"),
            "{scraped}"
        );
        let anonymous = raw_request(address, "GET", "/metrics", &[]).await;
        assert!(anonymous.starts_with("HTTP/1.1 401"), "{anonymous}");

        shutdown_tx.send(true).unwrap();
        server.await.unwrap().unwrap();
        runtime.shutdown().await.unwrap();
    }

    #[tokio::test]
    async fn metrics_count_failed_journal_appends_only_with_a_durable_journal() {
        async fn scrape(application: Arc<DaemonApplication>) -> String {
            use tokio::io::{AsyncReadExt, AsyncWriteExt};

            let (shutdown_tx, shutdown) = watch::channel(false);
            let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let address = listener.local_addr().unwrap();
            let server = tokio::spawn(serve_http(
                listener,
                application,
                test_support::token(),
                shutdown,
            ));
            let mut stream = tokio::net::TcpStream::connect(address).await.unwrap();
            let request = format!(
                "GET /metrics HTTP/1.1\r\nHost: {address}\r\n{BEARER}\r\n\
                 Connection: close\r\n\r\n"
            );
            stream.write_all(request.as_bytes()).await.unwrap();
            let mut body = String::new();
            stream.read_to_string(&mut body).await.unwrap();
            shutdown_tx.send(true).unwrap();
            server.await.unwrap().unwrap();
            body
        }

        let (_project_root, _home, runtime, application) = test_support::daemon_with_home().await;
        let durable = scrape(application).await;
        assert!(
            durable.contains("# TYPE koteli_journal_failed_appends_total counter\n"),
            "{durable}"
        );
        assert!(
            durable.contains("\nkoteli_journal_failed_appends_total 0\n"),
            "{durable}"
        );
        runtime.shutdown().await.unwrap();

        let (_project_root, runtime, application) = test_support::daemon().await;
        let in_memory = scrape(application).await;
        assert!(in_memory.contains("koteli_tasks"), "{in_memory}");
        assert!(
            !in_memory.contains("koteli_journal_failed_appends_total"),
            "{in_memory}"
        );
        // With no OTLP endpoint no exporter runs, so it reports no counters.
        assert!(!in_memory.contains("koteli_trace_spans"), "{in_memory}");
        runtime.shutdown().await.unwrap();
    }

    #[tokio::test]
    async fn every_documented_operation_is_served_and_health_needs_no_token() {
        let (_project_root, runtime, application) = test_support::daemon().await;
        let (shutdown_tx, shutdown) = watch::channel(false);
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let server = tokio::spawn(serve_http(
            listener,
            application,
            test_support::token(),
            shutdown,
        ));

        let removed = removed_routes();
        assert!(removed.contains(&("POST".into(), "/api/tasks".into())));
        for (method, path) in documented_routes() {
            let is_removed = removed.contains(&(method.clone(), path.clone()));
            let path = path.replace("{id}", "not-a-task-id");
            let status = raw_status(address, &method, &path, &[BEARER]).await;
            assert!(
                status.starts_with("HTTP/1.1 "),
                "{method} {path}: {status:?}"
            );
            if is_removed {
                assert!(status.contains(" 405 "), "{method} {path}: {status}");
                continue;
            }
            assert!(
                !status.contains(" 404 ") && !status.contains(" 405 "),
                "{method} {path}: {status}"
            );
        }

        let served = raw_request(address, "GET", "/api/openapi.json", &[BEARER]).await;
        assert!(served.contains("\"openapi\": \"3.1.0\""), "{served}");

        let health = raw_request(address, "GET", HEALTH_PATH, &[]).await;
        assert!(health.starts_with("HTTP/1.1 200"), "{health}");
        assert!(health.ends_with("ok"), "{health}");
        // The origin guard still runs first.
        let foreign = raw_request(
            address,
            "GET",
            HEALTH_PATH,
            &["Origin: http://evil.example"],
        )
        .await;
        assert!(foreign.starts_with("HTTP/1.1 403"), "{foreign}");

        shutdown_tx.send(true).unwrap();
        server.await.unwrap().unwrap();
        runtime.shutdown().await.unwrap();
    }

    fn decode_result<T: serde::de::DeserializeOwned>(response: ResponseEnvelope) -> T {
        assert!(response.error.is_none(), "{:?}", response.error);
        serde_json::from_value(response.result.unwrap()).unwrap()
    }
}
