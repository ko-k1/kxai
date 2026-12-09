//! koteli's own MCP client over stdio (I-096 S2, ADR-0021 decisions 3 and 5).
//!
//! WHY its own: a stdio client of tools needs a handful of JSON-RPC
//! messages (`initialize`, `tools/list`, `tools/call`, a cancellation), and
//! the official SDK would be a new production dependency for them.

use std::collections::{BTreeMap, HashMap};
use std::path::Path;
use std::process::Stdio;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::Duration;

use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncRead, AsyncWriteExt, BufReader};
use tokio::process::{Child, ChildStdin, Command};
use tokio::sync::{Mutex, oneshot};

/// The protocol revision koteli asks for; a server may answer another.
pub const PROTOCOL_VERSION: &str = "2025-06-18";
/// The most a single message from a server may hold.
const MAX_MESSAGE_BYTES: usize = 8 * 1024 * 1024;
/// The most pages of `tools/list` read before giving up on a server.
const MAX_TOOL_PAGES: usize = 50;
/// The variables a server gets from the daemon's environment: enough to find
/// programs and write files, and never the daemon's own credentials.
const PASSED_ENV: &[&str] = &[
    "PATH",
    "HOME",
    "USER",
    "LANG",
    "LC_ALL",
    "LC_CTYPE",
    "TZ",
    "TMPDIR",
    "SYSTEMROOT",
    "USERPROFILE",
];

/// One tool a server offers.
#[derive(Debug, Clone, PartialEq)]
pub struct McpToolInfo {
    pub name: String,
    pub description: String,
    pub input_schema: Value,
}

/// What a `tools/call` returned: its text and whether the server marked it
/// an error.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct McpCallOutcome {
    pub text: String,
    pub is_error: bool,
}

type Pending = Arc<std::sync::Mutex<HashMap<u64, oneshot::Sender<Result<Value, String>>>>>;

/// A running server, spoken to over its stdin and stdout.
pub struct McpClient {
    name: String,
    stdin: Arc<Mutex<ChildStdin>>,
    pending: Pending,
    next_id: AtomicU64,
    closed: Arc<AtomicBool>,
    tools_changed: Arc<AtomicBool>,
    // WHY kept: dropping it kills the process (`kill_on_drop`).
    _child: Mutex<Child>,
}

impl std::fmt::Debug for McpClient {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("McpClient")
            .field("name", &self.name)
            .field("alive", &self.is_alive())
            .finish()
    }
}

impl McpClient {
    /// Start `command` in `cwd` and open the session; refused when the
    /// program does not start or does not answer `initialize` within
    /// `timeout`.
    pub async fn start(
        name: &str,
        command: &str,
        args: &[String],
        env: &BTreeMap<String, String>,
        cwd: &Path,
        timeout: Duration,
    ) -> Result<Self, String> {
        let mut process = Command::new(command);
        process.args(args).current_dir(cwd).env_clear();
        for key in PASSED_ENV {
            if let Some(value) = std::env::var_os(key) {
                process.env(key, value);
            }
        }
        process
            .envs(env)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);
        let mut child = process
            .spawn()
            .map_err(|error| format!("`{command}` did not start: {error}"))?;
        let stdin = Arc::new(Mutex::new(child.stdin.take().ok_or("no stdin")?));
        let stdout = child.stdout.take().ok_or("no stdout")?;
        if let Some(stderr) = child.stderr.take() {
            tokio::spawn(log_stderr(name.to_owned(), stderr));
        }
        let pending: Pending = Arc::default();
        let closed = Arc::new(AtomicBool::new(false));
        let tools_changed = Arc::new(AtomicBool::new(false));
        tokio::spawn(read_messages(
            stdout,
            stdin.clone(),
            pending.clone(),
            closed.clone(),
            tools_changed.clone(),
        ));
        let client = Self {
            name: name.to_owned(),
            stdin,
            pending,
            next_id: AtomicU64::new(1),
            closed,
            tools_changed,
            _child: Mutex::new(child),
        };
        let opened = client
            .request(
                "initialize",
                json!({
                    "protocolVersion": PROTOCOL_VERSION,
                    "capabilities": {},
                    "clientInfo": {"name": "koteli", "version": env!("CARGO_PKG_VERSION")},
                }),
                timeout,
            )
            .await?;
        if opened
            .get("protocolVersion")
            .and_then(Value::as_str)
            .is_none()
        {
            return Err("its initialize answer names no protocol version".into());
        }
        client
            .notify("notifications/initialized", json!({}))
            .await?;
        Ok(client)
    }

    /// Whether the process is still answering.
    pub fn is_alive(&self) -> bool {
        !self.closed.load(Ordering::SeqCst)
    }

    /// Whether the server said its tools changed since they were last
    /// listed.
    pub fn tools_changed(&self) -> bool {
        self.tools_changed.load(Ordering::SeqCst)
    }

    /// Every tool, through all the pages of `tools/list`.
    pub async fn list_tools(&self, timeout: Duration) -> Result<Vec<McpToolInfo>, String> {
        self.tools_changed.store(false, Ordering::SeqCst);
        let mut tools = Vec::new();
        let mut cursor: Option<String> = None;
        for _ in 0..MAX_TOOL_PAGES {
            let params = match &cursor {
                Some(cursor) => json!({"cursor": cursor}),
                None => json!({}),
            };
            let page = self.request("tools/list", params, timeout).await?;
            for tool in page
                .get("tools")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
            {
                let Some(name) = tool.get("name").and_then(Value::as_str) else {
                    continue;
                };
                let input_schema = match tool.get("inputSchema") {
                    Some(schema) if schema.is_object() => schema.clone(),
                    _ => json!({"type": "object"}),
                };
                tools.push(McpToolInfo {
                    name: name.to_owned(),
                    description: tool
                        .get("description")
                        .and_then(Value::as_str)
                        .unwrap_or_default()
                        .to_owned(),
                    input_schema,
                });
            }
            cursor = page
                .get("nextCursor")
                .and_then(Value::as_str)
                .map(str::to_owned);
            if cursor.is_none() {
                return Ok(tools);
            }
        }
        Err(format!("its tool list ran past {MAX_TOOL_PAGES} pages"))
    }

    /// Call `tool` with `arguments`; a call past `timeout`, or one whose
    /// caller stops waiting, is cancelled at the server.
    pub async fn call_tool(
        &self,
        tool: &str,
        arguments: Value,
        timeout: Duration,
    ) -> Result<McpCallOutcome, String> {
        let result = self
            .request(
                "tools/call",
                json!({"name": tool, "arguments": arguments}),
                timeout,
            )
            .await?;
        Ok(outcome(&result))
    }

    async fn request(
        &self,
        method: &str,
        params: Value,
        timeout: Duration,
    ) -> Result<Value, String> {
        if !self.is_alive() {
            return Err("the server exited".into());
        }
        let id = self.next_id.fetch_add(1, Ordering::SeqCst);
        let (sender, receiver) = oneshot::channel();
        lock(&self.pending).insert(id, sender);
        // WHY a guard: a turn that is interrupted drops this future, and the
        // server should stop the work too.
        let mut guard = CancelOnDrop {
            id,
            stdin: self.stdin.clone(),
            pending: self.pending.clone(),
            armed: true,
        };
        write(
            &self.stdin,
            &self.closed,
            &json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params}),
        )
        .await?;
        let answer = tokio::time::timeout(timeout, receiver).await;
        match answer {
            Ok(Ok(result)) => {
                guard.armed = false;
                result
            }
            Ok(Err(_)) => {
                guard.armed = false;
                Err("the server exited".into())
            }
            Err(_) => Err(format!("no answer within {} s", timeout.as_secs())),
        }
    }

    async fn notify(&self, method: &str, params: Value) -> Result<(), String> {
        write(
            &self.stdin,
            &self.closed,
            &json!({"jsonrpc": "2.0", "method": method, "params": params}),
        )
        .await
    }
}

/// Sends `notifications/cancelled` for a request nobody waits for any more.
struct CancelOnDrop {
    id: u64,
    stdin: Arc<Mutex<ChildStdin>>,
    pending: Pending,
    armed: bool,
}

impl Drop for CancelOnDrop {
    fn drop(&mut self) {
        if !self.armed {
            return;
        }
        lock(&self.pending).remove(&self.id);
        let (id, stdin) = (self.id, self.stdin.clone());
        if let Ok(runtime) = tokio::runtime::Handle::try_current() {
            runtime.spawn(async move {
                let message = json!({
                    "jsonrpc": "2.0",
                    "method": "notifications/cancelled",
                    "params": {"requestId": id, "reason": "the turn stopped waiting"},
                });
                let mut stdin = stdin.lock().await;
                let _sent = stdin.write_all(format!("{message}\n").as_bytes()).await;
                let _flushed = stdin.flush().await;
            });
        }
    }
}

fn lock<T>(mutex: &std::sync::Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    // WHY recover: a panicking holder leaves the map itself intact.
    mutex
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

async fn write(
    stdin: &Mutex<ChildStdin>,
    closed: &AtomicBool,
    message: &Value,
) -> Result<(), String> {
    let mut stdin = stdin.lock().await;
    let written = async {
        stdin.write_all(format!("{message}\n").as_bytes()).await?;
        stdin.flush().await
    }
    .await;
    written.map_err(|error| {
        closed.store(true, Ordering::SeqCst);
        format!("the server stopped reading: {error}")
    })
}

/// Read the server's messages until it exits: answers go to their callers,
/// a list change is noted, and a request of the server's is answered.
async fn read_messages(
    stdout: impl AsyncRead + Unpin,
    stdin: Arc<Mutex<ChildStdin>>,
    pending: Pending,
    closed: Arc<AtomicBool>,
    tools_changed: Arc<AtomicBool>,
) {
    let mut reader = BufReader::new(stdout);
    let mut line = Vec::new();
    loop {
        line.clear();
        match read_bounded_line(&mut reader, &mut line).await {
            Ok(true) => {}
            Ok(false) | Err(_) => break,
        }
        let Ok(message) = serde_json::from_slice::<Value>(&line) else {
            continue;
        };
        let method = message.get("method").and_then(Value::as_str);
        let id = message.get("id").cloned();
        match (method, id) {
            (None, Some(id)) => {
                let Some(id) = id.as_u64() else { continue };
                let Some(sender) = lock(&pending).remove(&id) else {
                    continue;
                };
                let answer = match message.get("error") {
                    Some(error) => Err(error
                        .get("message")
                        .and_then(Value::as_str)
                        .unwrap_or("the server answered with an error")
                        .to_owned()),
                    None => Ok(message.get("result").cloned().unwrap_or(Value::Null)),
                };
                let _delivered = sender.send(answer);
            }
            (Some("notifications/tools/list_changed"), None) => {
                tools_changed.store(true, Ordering::SeqCst);
            }
            (Some(method), Some(id)) => {
                // WHY answered: a server waiting on its own request would
                // stall the call it serves; koteli offers no client feature
                // but `ping`.
                let reply = if method == "ping" {
                    json!({"jsonrpc": "2.0", "id": id, "result": {}})
                } else {
                    json!({"jsonrpc": "2.0", "id": id, "error": {"code": -32601, "message": "koteli does not offer this"}})
                };
                let _sent = write(&stdin, &closed, &reply).await;
            }
            _ => {}
        }
    }
    closed.store(true, Ordering::SeqCst);
    for (_, sender) in lock(&pending).drain() {
        let _delivered = sender.send(Err("the server exited".into()));
    }
}

/// One newline-terminated line into `line`, refusing one past
/// [`MAX_MESSAGE_BYTES`]; `false` at the end of the stream.
async fn read_bounded_line(
    reader: &mut (impl AsyncBufReadExt + Unpin),
    line: &mut Vec<u8>,
) -> std::io::Result<bool> {
    loop {
        let available = reader.fill_buf().await?;
        if available.is_empty() {
            return Ok(!line.is_empty());
        }
        let (take, done) = match available.iter().position(|byte| *byte == b'\n') {
            Some(at) => (at + 1, true),
            None => (available.len(), false),
        };
        line.extend_from_slice(&available[..take]);
        reader.consume(take);
        if line.len() > MAX_MESSAGE_BYTES {
            return Err(std::io::Error::other("a message past the limit"));
        }
        if done {
            return Ok(true);
        }
    }
}

async fn log_stderr(name: String, stderr: impl AsyncRead + Unpin) {
    let mut lines = BufReader::new(stderr).lines();
    while let Ok(Some(line)) = lines.next_line().await {
        let line: String = line.chars().take(500).collect();
        tracing::info!(server = %name, "mcp server: {line}");
    }
}

/// A `tools/call` result's text parts, joined; other parts are named, and
/// a result with no content shows its structured content.
fn outcome(result: &Value) -> McpCallOutcome {
    let is_error = result
        .get("isError")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let parts: Vec<String> = result
        .get("content")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .map(|part| {
            let kind = part
                .get("type")
                .and_then(Value::as_str)
                .unwrap_or("unknown");
            match kind {
                "text" => part
                    .get("text")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_owned(),
                "resource" => match part.pointer("/resource/text").and_then(Value::as_str) {
                    Some(text) => text.to_owned(),
                    None => "[a resource left out]".to_owned(),
                },
                "resource_link" => format!(
                    "[a link to {}]",
                    part.get("uri")
                        .and_then(Value::as_str)
                        .unwrap_or("a resource")
                ),
                other => format!("[a {other} part left out]"),
            }
        })
        .collect();
    let text = if parts.is_empty() {
        result
            .get("structuredContent")
            .map(Value::to_string)
            .unwrap_or_default()
    } else {
        parts.join("\n")
    };
    McpCallOutcome { text, is_error }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_results_text_parts_are_joined_and_others_named() {
        assert_eq!(
            outcome(&json!({"content": [
                {"type": "text", "text": "one"},
                {"type": "image", "data": "…", "mimeType": "image/png"},
                {"type": "resource", "resource": {"uri": "file:///a", "text": "two"}},
                {"type": "resource_link", "uri": "file:///b"},
            ]})),
            McpCallOutcome {
                text: "one\n[a image part left out]\ntwo\n[a link to file:///b]".into(),
                is_error: false
            }
        );
        assert_eq!(
            outcome(&json!({"content": [], "structuredContent": {"n": 1}, "isError": true})),
            McpCallOutcome {
                text: "{\"n\":1}".into(),
                is_error: true
            }
        );
    }

    #[tokio::test]
    async fn a_line_past_the_limit_is_refused_and_lines_split_on_newlines() {
        let data = b"{\"a\":1}\n{\"b\":2}".to_vec();
        let mut reader = BufReader::new(&data[..]);
        let mut line = Vec::new();
        assert!(read_bounded_line(&mut reader, &mut line).await.unwrap());
        assert_eq!(line, b"{\"a\":1}\n");
        line.clear();
        assert!(read_bounded_line(&mut reader, &mut line).await.unwrap());
        assert_eq!(line, b"{\"b\":2}");
        line.clear();
        assert!(!read_bounded_line(&mut reader, &mut line).await.unwrap());

        let long = vec![b'x'; MAX_MESSAGE_BYTES + 10];
        let mut reader = BufReader::new(&long[..]);
        let mut line = Vec::new();
        assert!(read_bounded_line(&mut reader, &mut line).await.is_err());
    }
}
