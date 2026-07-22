use std::collections::HashMap;
use std::sync::Arc;

use kxai_client::transport;
use kxai_core::chat::{ChatBackend, ChatResponse};
use kxai_core::runtime::RuntimeCommand;
use kxai_infrastructure::chat::SamplingChatBackend;
use kxai_shared::error::LLMError;
use kxai_shared::id::{AgentId, TaskId};
use kxai_shared::protocol::{
    AgentProfileEntry, ChatCompletionDelta, ChatCompletionParams, ChatFailure, ChatStreamDelta,
    EventFrame, RequestEnvelope, ResponseEnvelope, SubscribeFilter,
};
use tokio::io::BufReader;
use tokio::net::TcpStream;
use tokio::sync::{Mutex, oneshot};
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
    let mut connection_subscriptions = Vec::new();

    loop {
        match transport::recv_frame_stream(&mut buf_reader).await {
            Ok(Some(val)) => {
                let req: RequestEnvelope = match serde_json::from_value(val) {
                    Ok(r) => r,
                    Err(e) => {
                        let resp = ResponseEnvelope::err(0, format!("invalid request: {e}"));
                        if send_response(&writer, &resp).await.is_err() {
                            break;
                        }
                        continue;
                    }
                };
                if req.method == "subscribe" {
                    let (resp, activate_forwarder) =
                        handle_subscribe(&req, &state.subs, &writer).await;
                    if let Some(subscription_id) = resp
                        .result
                        .as_ref()
                        .and_then(|result| result.get("subscription_id"))
                        .and_then(serde_json::Value::as_u64)
                    {
                        connection_subscriptions.push(subscription_id);
                    }
                    if send_response(&writer, &resp).await.is_err() {
                        break;
                    }
                    if let Some(activate_forwarder) = activate_forwarder {
                        let _ = activate_forwarder.send(());
                    }
                    continue;
                }
                if req.method == "chat_completion_stream" {
                    let resp = handle_chat_completion_stream(
                        &req,
                        &state.behavior_factory,
                        writer.clone(),
                    )
                    .await;
                    if send_response(&writer, &resp).await.is_err() {
                        break;
                    }
                    continue;
                }

                let resp = dispatch(&req, &state).await;
                if req.method == "unsubscribe"
                    && let Some(subscription_id) = req.params["subscription_id"].as_u64()
                {
                    connection_subscriptions.retain(|id| *id != subscription_id);
                }
                if send_response(&writer, &resp).await.is_err() {
                    break;
                }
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

    for subscription_id in connection_subscriptions {
        state.subs.unregister(subscription_id).await;
    }
}

async fn send_response(
    writer: &Arc<Mutex<tokio::io::WriteHalf<TcpStream>>>,
    resp: &ResponseEnvelope,
) -> Result<(), kxai_client::ClientError> {
    let mut w = writer.lock().await;
    transport::send_frame_raw(&mut *w, resp)
        .await
        .map_err(|error| {
            error!("failed to send response: {error}");
            error
        })
}

async fn dispatch(req: &RequestEnvelope, state: &DaemonState) -> ResponseEnvelope {
    match req.method.as_str() {
        "submit_task" => handle_submit_task(req, state).await,
        "list_tasks" => handle_list_tasks(req, state).await,
        "get_task" => handle_get_task(req, state).await,
        "cancel_task" => handle_cancel_task(req, state).await,
        "retry_task" => handle_retry_task(req, state).await,
        "list_agents" => handle_list_agents(req, &state.running_agents).await,
        "kill_agent" => handle_kill_agent(req, state).await,
        "chat_completion" => handle_chat_completion(req, &state.behavior_factory).await,
        "daemon_status" => handle_daemon_status(req, state).await,
        "subscribe" => ResponseEnvelope::err(req.id, "subscription setup unavailable"),
        "unsubscribe" => handle_unsubscribe(req, &state.subs).await,
        "get_agent_profiles" => handle_get_agent_profiles(req, state).await,
        _ => ResponseEnvelope::err(req.id, format!("unknown method: {}", req.method)),
    }
}

async fn handle_chat_completion(
    req: &RequestEnvelope,
    behavior_factory: &kxai_agents::factory::AppBehaviorFactory,
) -> ResponseEnvelope {
    match run_chat_completion(req, behavior_factory, None).await {
        Ok(response) => {
            ResponseEnvelope::ok(req.id, serde_json::to_value(response).unwrap_or_default())
        }
        Err(error) => ResponseEnvelope::chat_err(req.id, error),
    }
}

async fn run_chat_completion(
    req: &RequestEnvelope,
    behavior_factory: &kxai_agents::factory::AppBehaviorFactory,
    stream_tx: Option<tokio::sync::mpsc::UnboundedSender<ChatStreamDelta>>,
) -> Result<ChatResponse, ChatFailure> {
    let params: ChatCompletionParams = match serde_json::from_value(req.params.clone()) {
        Ok(params) => params,
        Err(error) => {
            return Err(ChatFailure::invalid(format!(
                "invalid chat parameters: {error}"
            )));
        }
    };
    let (backend, _model, profile_prompt, context_window) = match behavior_factory
        .resolve_chat_backend(params.profile_name.as_deref())
        .await
    {
        Ok(resolved) => resolved,
        Err(error) => {
            return Err(ChatFailure::from(LLMError::InvalidResponse {
                reason: error.to_string(),
            }));
        }
    };
    let system_prompt = profile_prompt
        .as_deref()
        .filter(|prompt| !prompt.trim().is_empty())
        .or(params.system_prompt.as_deref());
    let chat_backend = SamplingChatBackend(backend);
    let mut request_context = params.request_context;
    request_context.context_window = context_window;
    match stream_tx {
        Some(stream_tx) => {
            chat_backend
                .chat_with_context_stream(
                    &params.messages,
                    system_prompt,
                    &params.tools,
                    &request_context,
                    stream_tx,
                )
                .await
        }
        None => {
            chat_backend
                .chat_with_context(
                    &params.messages,
                    system_prompt,
                    &params.tools,
                    &request_context,
                )
                .await
        }
    }
}

async fn handle_chat_completion_stream(
    req: &RequestEnvelope,
    behavior_factory: &kxai_agents::factory::AppBehaviorFactory,
    writer: Arc<Mutex<tokio::io::WriteHalf<TcpStream>>>,
) -> ResponseEnvelope {
    let (stream_tx, mut stream_rx) = tokio::sync::mpsc::unbounded_channel::<ChatStreamDelta>();
    let request_id = req.id;
    let forwarder = tokio::spawn(async move {
        while let Some(delta) = stream_rx.recv().await {
            let mut writer = writer.lock().await;
            if transport::send_frame_raw(
                &mut *writer,
                &ChatCompletionDelta {
                    request_id,
                    reasoning: delta.reasoning,
                    content: delta.content,
                    retry: delta.retry,
                },
            )
            .await
            .is_err()
            {
                break;
            }
        }
    });
    let result = run_chat_completion(req, behavior_factory, Some(stream_tx)).await;
    let _ = forwarder.await;
    match result {
        Ok(response) => {
            ResponseEnvelope::ok(req.id, serde_json::to_value(response).unwrap_or_default())
        }
        Err(error) => ResponseEnvelope::chat_err(req.id, error),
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
) -> (ResponseEnvelope, Option<oneshot::Sender<()>>) {
    let Some(filter_value) = req.params.get("filter") else {
        return (
            ResponseEnvelope::err(req.id, "missing subscription filter"),
            None,
        );
    };
    let filter: SubscribeFilter = match serde_json::from_value(filter_value.clone()) {
        Ok(filter) => filter,
        Err(error) => {
            return (
                ResponseEnvelope::err(req.id, format!("invalid subscription filter: {error}")),
                None,
            );
        }
    };
    if let Err(error) = filter.validate() {
        return (ResponseEnvelope::err(req.id, error), None);
    }
    let (sub_id, mut rx) = subs.register(filter).await;
    let (activate_tx, activate_rx) = oneshot::channel();

    let fwd_writer = writer.clone();
    let fwd_subs = subs.clone();
    tokio::spawn(async move {
        if activate_rx.await.is_err() {
            fwd_subs.unregister(sub_id).await;
            return;
        }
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
        fwd_subs.unregister(sub_id).await;
    });

    (
        ResponseEnvelope::ok(req.id, serde_json::json!({ "subscription_id": sub_id })),
        Some(activate_tx),
    )
}

async fn handle_unsubscribe(
    req: &RequestEnvelope,
    subs: &Arc<SubscriberRegistry>,
) -> ResponseEnvelope {
    let Some(sub_id) = req.params["subscription_id"].as_u64() else {
        return ResponseEnvelope::err(req.id, "missing or invalid subscription_id");
    };
    subs.unregister(sub_id).await;
    ResponseEnvelope::ok(req.id, serde_json::json!({ "unsubscribed": sub_id }))
}

async fn handle_get_agent_profiles(req: &RequestEnvelope, state: &DaemonState) -> ResponseEnvelope {
    let profiles = state.behavior_factory.profiles();
    let entries: HashMap<String, AgentProfileEntry> = profiles
        .iter()
        .map(|(name, ap)| {
            (
                name.clone(),
                AgentProfileEntry {
                    name: ap.name.clone(),
                    description: ap.description.clone(),
                    provider: ap.provider.clone(),
                    model: ap.model.clone(),
                    // Profile metadata is useful to clients, but resolved credentials
                    // must remain inside the daemon process.
                    api_key: String::new(),
                    base_url: ap.base_url.clone(),
                    temperature: ap.temperature,
                    context_window: ap.context_window,
                    prompt: ap.prompt.clone(),
                    tool_permissions: ap.tool_permissions,
                },
            )
        })
        .collect();
    ResponseEnvelope::ok(req.id, serde_json::to_value(entries).unwrap_or_default())
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;
    use std::sync::{Arc, Mutex as StdMutex};
    use std::time::Duration;

    use async_trait::async_trait;
    use kxai_agents::factory::AppBehaviorFactory;
    use kxai_client::transport;
    use kxai_core::agent::AgentProfile;
    use kxai_core::event::EventBus;
    use kxai_infrastructure::llm::{Conversation, Response, SamplingBackend};
    use kxai_infrastructure::repository::MockRepository;
    use kxai_shared::event::Event;
    use kxai_shared::protocol::{
        ChatCompletionParams, ChatMessage, EventFrame, RequestEnvelope, ResponseEnvelope,
        SubscribeFilter,
    };
    use kxai_shared::task::ToolPermissions;
    use tokio::io::BufReader;
    use tokio::net::{TcpListener, TcpStream};
    use tokio::sync::Mutex;

    use super::{handle_chat_completion, handle_subscribe, send_response};
    use crate::subscriber::SubscriberRegistry;

    struct RecordingBackend(Arc<StdMutex<Option<String>>>);

    #[async_trait]
    impl SamplingBackend for RecordingBackend {
        async fn think(
            &self,
            conversation: Conversation,
        ) -> Result<Response, kxai_shared::error::LLMError> {
            *self.0.lock().unwrap() = conversation.system_prompt;
            Ok(Response {
                content: "daemon response".into(),
                reasoning: String::new(),
                reasoning_signature: None,
                provider_state: None,
                token_usage: 7,
                usage: kxai_shared::context::LlmUsage {
                    status: kxai_shared::context::LlmUsageStatus::Exact,
                    total_tokens: Some(7),
                    ..Default::default()
                },
                tool_calls: Vec::new(),
            })
        }
    }

    #[tokio::test]
    async fn chat_completion_fails_closed_for_invalid_profile_backend() {
        let seen_prompt = Arc::new(StdMutex::new(None));
        let profile = AgentProfile {
            name: "build".into(),
            description: "build".into(),
            provider: "invalid-provider-for-fallback".into(),
            model: "configured-model".into(),
            api_key: String::new(),
            base_url: None,
            temperature: Some(0.7),
            context_window: Some(100_000),
            prompt: "daemon profile prompt".into(),
            tool_permissions: ToolPermissions::default(),
        };
        let factory = AppBehaviorFactory::with_profiles(
            Arc::new(RecordingBackend(seen_prompt.clone())),
            Arc::new(MockRepository::new()),
            "default-model".into(),
            "mock".into(),
            None,
            HashMap::from([("build".into(), profile)]),
        );
        let params = ChatCompletionParams {
            profile_name: Some("build".into()),
            messages: vec![ChatMessage::user("hello")],
            system_prompt: Some("client fallback prompt".into()),
            tools: Vec::new(),
            request_context: Default::default(),
        };
        let request = RequestEnvelope {
            id: 9,
            method: "chat_completion".into(),
            params: serde_json::to_value(params).unwrap(),
        };

        let response = handle_chat_completion(&request, &factory).await;
        assert!(response.result.is_none());
        assert!(
            response
                .error
                .as_deref()
                .unwrap_or_default()
                .contains("backend creation failed")
        );
        assert!(response.error_details.is_some());
        assert!(seen_prompt.lock().unwrap().is_none());
    }

    #[tokio::test]
    async fn subscription_forwarding_waits_for_response_acknowledgement() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let client_connect =
            tokio::spawn(async move { TcpStream::connect(address).await.unwrap() });
        let (server, _) = listener.accept().await.unwrap();
        let client = client_connect.await.unwrap();
        let (_reader, writer) = tokio::io::split(server);
        let writer = Arc::new(Mutex::new(writer));
        let mut client_reader = BufReader::new(client);
        let bus = Arc::new(EventBus::new());
        let registry = Arc::new(SubscriberRegistry::new());
        registry.spawn_fan_out(&bus);
        let request = RequestEnvelope {
            id: 7,
            method: "subscribe".into(),
            params: serde_json::json!({ "filter": SubscribeFilter::all() }),
        };

        let (response, activate) = handle_subscribe(&request, &registry, &writer).await;
        bus.publish(Event::Tick, None, None, None).await.unwrap();
        tokio::task::yield_now().await;

        assert!(
            tokio::time::timeout(
                Duration::from_millis(20),
                transport::recv_frame_stream(&mut client_reader),
            )
            .await
            .is_err()
        );

        send_response(&writer, &response).await.unwrap();
        activate.unwrap().send(()).unwrap();

        let response_value = transport::recv_frame_stream(&mut client_reader)
            .await
            .unwrap()
            .unwrap();
        let response: ResponseEnvelope = serde_json::from_value(response_value).unwrap();
        assert_eq!(response.id, 7);

        let event_value = transport::recv_frame_stream(&mut client_reader)
            .await
            .unwrap()
            .unwrap();
        let event: EventFrame = serde_json::from_value(event_value).unwrap();
        assert!(matches!(event.event.event, Event::Tick));
    }
}
