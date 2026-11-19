//! Test models shared by this crate's tests.

use async_trait::async_trait;
use koteli_core::model::{Conversation, MessageRole, Response, SamplingBackend, ToolCall};
use koteli_shared::context::LlmUsage;
use koteli_shared::error::LLMError;
use serde_json::json;

/// What the code worker's push-back starts with (I-025).
const PUSH_BACK: &str = "You have not written any file";

/// A model that first describes its change in prose, as a small model may,
/// and writes every target the worker's push-back names once pushed back.
///
/// WHY: the offline model writes nothing, and a worker that writes nothing
/// is refused (`files_written`), so a test that needs a merge through the
/// real worker needs a model that writes; this one also takes the
/// push-back's path.
pub(crate) struct WritesWhenPushedBack;

impl WritesWhenPushedBack {
    /// What it writes to each target.
    pub(crate) const CONTENT: &'static str = "written after the push-back\n";

    fn answer(content: &str, tool_calls: Vec<ToolCall>) -> Response {
        Response {
            content: content.into(),
            reasoning: String::new(),
            reasoning_signature: None,
            provider_state: None,
            token_usage: 10,
            usage: LlmUsage::default(),
            tool_calls,
        }
    }
}

#[async_trait]
impl SamplingBackend for WritesWhenPushedBack {
    async fn think(&self, conversation: Conversation) -> Result<Response, LLMError> {
        let Some(last) = conversation.messages.last() else {
            return Ok(Self::answer("the change is described here", Vec::new()));
        };
        if last.role == MessageRole::Tool {
            return Ok(Self::answer("written", Vec::new()));
        }
        let Some(targets) = last
            .content
            .strip_prefix(PUSH_BACK)
            .and_then(|rest| rest.split_once("targets ("))
            .and_then(|(_, rest)| rest.split_once(')'))
            .map(|(targets, _)| targets)
        else {
            return Ok(Self::answer("the change is described here", Vec::new()));
        };
        let calls = targets
            .split(", ")
            .enumerate()
            .map(|(index, path)| ToolCall {
                id: format!("call_{index}"),
                name: "write_file".into(),
                args: json!({"path": path, "content": Self::CONTENT}),
            })
            .collect();
        Ok(Self::answer("", calls))
    }
}

/// A local OTLP/HTTP receiver: answers every request with `status` and
/// keeps each request's JSON body.
///
/// WHY by hand on a socket: the crate has no HTTP server dependency, and a
/// receiver needs only to read one request per connection.
pub(crate) struct OtlpReceiver {
    pub(crate) url: String,
    pub(crate) bodies: std::sync::Arc<std::sync::Mutex<Vec<serde_json::Value>>>,
    accept: tokio::task::JoinHandle<()>,
}

impl Drop for OtlpReceiver {
    fn drop(&mut self) {
        self.accept.abort();
    }
}

impl OtlpReceiver {
    pub(crate) async fn start(status: u16) -> Self {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let bodies = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let kept = bodies.clone();
        let accept = tokio::spawn(async move {
            while let Ok((mut socket, _)) = listener.accept().await {
                let mut request = Vec::new();
                let mut chunk = [0_u8; 8192];
                let body = loop {
                    let Ok(read) = socket.read(&mut chunk).await else {
                        break None;
                    };
                    if read == 0 {
                        break None;
                    }
                    request.extend_from_slice(&chunk[..read]);
                    let Some(end) = request.windows(4).position(|w| w == b"\r\n\r\n") else {
                        continue;
                    };
                    let head = String::from_utf8_lossy(&request[..end]).to_ascii_lowercase();
                    let length = head
                        .lines()
                        .find_map(|line| line.strip_prefix("content-length:"))
                        .and_then(|value| value.trim().parse::<usize>().ok())
                        .unwrap_or(0);
                    if request.len() >= end + 4 + length {
                        break Some(request[end + 4..end + 4 + length].to_vec());
                    }
                };
                if let Some(body) = body
                    && let Ok(json) = serde_json::from_slice(&body)
                {
                    kept.lock().unwrap().push(json);
                }
                let reply = format!(
                    "HTTP/1.1 {status} X\r\ncontent-length: 2\r\nconnection: close\r\n\r\n{{}}"
                );
                let _ = socket.write_all(reply.as_bytes()).await;
            }
        });
        Self {
            url,
            bodies,
            accept,
        }
    }

    /// Every span received so far.
    pub(crate) fn spans(&self) -> Vec<serde_json::Value> {
        self.bodies
            .lock()
            .unwrap()
            .iter()
            .flat_map(|body| {
                body["resourceSpans"][0]["scopeSpans"][0]["spans"]
                    .as_array()
                    .cloned()
                    .unwrap_or_default()
            })
            .collect()
    }
}
