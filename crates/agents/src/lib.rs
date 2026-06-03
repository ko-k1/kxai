use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;

use async_trait::async_trait;
use kxai_core::agent::{AgentBehavior, AgentOutput};
use kxai_core::event::EventBus;
use kxai_core::message::Mailbox;
use kxai_core::tool::{ToolCall, ToolDef};
use kxai_infrastructure::llm::{Conversation, Message, SamplingBackend};
use kxai_infrastructure::repository::Repository;
use kxai_shared::error::AgentError;
use kxai_shared::event::{ChangeType, Event, FileChange};
use kxai_shared::id::AgentId;
use kxai_shared::message::Message as MailboxMessage;
use kxai_shared::task::Task;
use serde_json::json;
use tracing::{error, info, warn};

const MAX_TOOL_TURNS: u32 = 25;

fn worker_tool_defs() -> Vec<ToolDef> {
    vec![
        ToolDef {
            name: "read_file".into(),
            description: "Read the contents of a file and return it as text.".into(),
            input_schema: json!({
                "type": "object",
                "properties": {
                    "path": { "type": "string", "description": "Relative path to the file" },
                },
                "required": ["path"]
            }),
            is_destructive: false,
        },
        ToolDef {
            name: "write_file".into(),
            description: "Write content to a file, creating parent directories if needed. WARNING: overwrites existing files.".into(),
            input_schema: json!({
                "type": "object",
                "properties": {
                    "path": { "type": "string", "description": "Relative path to the file" },
                    "content": { "type": "string", "description": "Content to write" },
                },
                "required": ["path", "content"]
            }),
            is_destructive: true,
        },
        ToolDef {
            name: "search_files".into(),
            description: "Search for files matching a glob pattern. Use ** for recursive matching.".into(),
            input_schema: json!({
                "type": "object",
                "properties": {
                    "pattern": { "type": "string", "description": "Glob pattern (e.g. **/*.rs)" },
                },
                "required": ["pattern"]
            }),
            is_destructive: false,
        },
        ToolDef {
            name: "grep_code".into(),
            description: "Search file contents for a regex pattern, optionally filtered by a file glob.".into(),
            input_schema: json!({
                "type": "object",
                "properties": {
                    "pattern": { "type": "string", "description": "Regex pattern" },
                    "include": { "type": "string", "description": "Optional file glob filter" },
                },
                "required": ["pattern"]
            }),
            is_destructive: false,
        },
    ]
}

fn is_binary_target(path: &std::path::Path) -> bool {
    let name = path.to_string_lossy();
    name.ends_with("main.rs") || name.contains("/bin/") || name == "main.rs"
}

fn build_system_prompt(target_paths: &[std::path::PathBuf]) -> String {
    let mut parts: Vec<String> = vec![
        "You are a helpful AI assistant integrated into a development tool. \
You can have conversations, answer questions about code, and write or edit files as needed."
            .into(),
    ];

    let has_binary = target_paths.iter().any(|p| is_binary_target(p));

    if has_binary {
        parts.push(
            "IMPORTANT: Some of the files you are editing are Rust binary crate entry points \
(files named `main.rs` or inside `src/bin/`). \
A binary crate MUST define a `fn main()` function — the project will NOT compile without it. \
Never omit `fn main()` or replace it with a test harness. \
If you are generating a new binary crate, always include a working `main` function."
                .into(),
        );
    }

    parts.push(
        "When writing code:
- Follow the project's existing style and conventions.
- Use standard, idiomatic patterns for the language.
- Make sure the code would compile or run correctly given the project's setup."
            .into(),
    );

    parts.join("\n\n")
}

pub mod coordinator;
pub mod factory;

pub struct MockWorkerAgent {
    task: Task,
    agent_id: AgentId,
    backend: Arc<dyn SamplingBackend>,
    repo: Arc<dyn Repository>,
    model_name: String,
    prompt: Option<String>,
}

impl MockWorkerAgent {
    pub fn new(
        task: Task,
        agent_id: AgentId,
        backend: Arc<dyn SamplingBackend>,
        repo: Arc<dyn Repository>,
        model_name: String,
    ) -> Result<Self, anyhow::Error> {
        Self::new_with_prompt(task, agent_id, backend, repo, model_name, None)
    }

    pub fn new_with_prompt(
        task: Task,
        agent_id: AgentId,
        backend: Arc<dyn SamplingBackend>,
        repo: Arc<dyn Repository>,
        model_name: String,
        prompt: Option<String>,
    ) -> Result<Self, anyhow::Error> {
        if model_name.trim().is_empty() {
            return Err(anyhow::anyhow!("model_name cannot be empty"));
        }
        Ok(Self {
            task,
            agent_id,
            backend,
            repo,
            model_name,
            prompt,
        })
    }
}

async fn execute_tool(
    tool: &ToolCall,
    repo: &dyn Repository,
    writable_paths: &[std::path::PathBuf],
) -> Result<String, String> {
    match tool.name.as_str() {
        "read_file" => {
            let path_val = tool.args.get("path").and_then(|v| v.as_str());
            let path = match path_val {
                Some(p) => std::path::PathBuf::from(p),
                None => return Err("missing 'path' argument".into()),
            };
            let data = repo
                .read_file(&path)
                .await
                .map_err(|e| format!("read_file error: {e}"))?;
            let text = String::from_utf8_lossy(&data).to_string();
            let preview = if text.len() > 80000 {
                format!("{}...\n[truncated {} bytes]", &text[..80000], text.len() - 80000)
            } else {
                text
            };
            Ok(preview)
        }
        "write_file" => {
            let path_val = tool.args.get("path").and_then(|v| v.as_str());
            let content_val = tool.args.get("content").and_then(|v| v.as_str());
            let (path, content) = match (path_val, content_val) {
                (Some(p), Some(c)) => (std::path::PathBuf::from(p), c.to_string()),
                (None, _) => return Err("missing 'path' argument".into()),
                (_, None) => return Err("missing 'content' argument".into()),
            };
            if !writable_paths.iter().any(|wp| wp == &path) {
                return Err(format!(
                    "path '{}' is not in the writable scope of this task",
                    path.display()
                ));
            }
            repo.write_file(&path, content.as_bytes())
                .await
                .map_err(|e| format!("write_file error: {e}"))?;
            let line_count = content.lines().count();
            Ok(format!("wrote {} lines to {}", line_count, path.display()))
        }
        "search_files" => {
            let pattern_val = tool.args.get("pattern").and_then(|v| v.as_str());
            let pattern = match pattern_val {
                Some(p) => p,
                None => return Err("missing 'pattern' argument".into()),
            };
            let paths = repo
                .glob(pattern)
                .await
                .map_err(|e| format!("search_files error: {e}"))?;
            let mut result = format!("{} matches for '{}':\n", paths.len(), pattern);
            for p in &paths {
                result.push_str(&format!("  {}\n", p.display()));
            }
            Ok(result)
        }
        "grep_code" => {
            let pattern_val = tool.args.get("pattern").and_then(|v| v.as_str());
            let pattern = match pattern_val {
                Some(p) => p,
                None => return Err("missing 'pattern' argument".into()),
            };
            let include = tool.args.get("include").and_then(|v| v.as_str());
            let include_glob = include.unwrap_or("**/*");
            let re = regex::Regex::new(pattern).map_err(|e| format!("invalid regex: {e}"))?;
            let paths = repo
                .glob(include_glob)
                .await
                .map_err(|e| format!("grep_code glob error: {e}"))?;
            let mut matches = Vec::new();
            for p in paths.iter().take(100) {
                if let Ok(data) = repo.read_file(p).await {
                    for (i, line) in data.split(|b| *b == b'\n').enumerate() {
                        if re.is_match(&String::from_utf8_lossy(line)) {
                            matches.push(format!("{}:{}: {}", p.display(), i + 1, String::from_utf8_lossy(line).trim()));
                        }
                    }
                }
            }
            let mut result = format!("{} matches for '{}' (glob: {}):\n", matches.len(), pattern, include_glob);
            for m in matches.iter().take(50) {
                result.push_str(&format!("  {}\n", m));
            }
            if matches.len() > 50 {
                result.push_str(&format!("  ... and {} more matches\n", matches.len() - 50));
            }
            Ok(result)
        }
        _ => Err(format!("unknown tool: '{}'", tool.name)),
    }
}

#[async_trait]
impl AgentBehavior for MockWorkerAgent {
    async fn execute(
        &self,
        mailbox: &mut Mailbox,
        bus: &EventBus,
    ) -> Result<AgentOutput, AgentError> {
        let writable_paths = self.task.writable_paths();
        let target_paths = self.task.target_paths();
        if writable_paths.is_empty() {
            return Err(AgentError::SpawnFailed(
                "task has no writable file scope".into(),
            ));
        }

        info!(agent = %self.agent_id, task = %self.task.id, "agent snapshotting repository");
        let snapshot = self
            .repo
            .snapshot(&target_paths)
            .await
            .map_err(|e| AgentError::SpawnFailed(format!("snapshot failed: {e}")))?;
        if let Err(e) = bus
            .publish(
                Event::SnapshotCreated(snapshot.clone()),
                Some(self.agent_id),
                None,
                None,
            )
            .await
        {
            error!(agent = %self.agent_id, task = %self.task.id, "failed to publish snapshot created event: {e}");
        }

        if let Err(e) = bus
            .publish(
                Event::AIThinkStarted {
                    agent_id: self.agent_id,
                    task_id: self.task.id,
                    model: self.model_name.clone(),
                },
                Some(self.agent_id),
                None,
                None,
            )
            .await
        {
            error!(agent = %self.agent_id, task = %self.task.id, "failed to publish AIThinkStarted event: {e}");
        }

        let mut context_parts = vec![format!("task: {}", self.task.description)];
        for path in &target_paths {
            match self.repo.read_file(path).await {
                Ok(bytes) => {
                    let content = String::from_utf8_lossy(&bytes);
                    if is_binary_target(path) {
                        context_parts.push(format!(
                            "file: {} (binary crate entry point — requires fn main())\n{}",
                            path.display(),
                            content
                        ));
                    } else {
                        context_parts.push(format!("file: {}\n{}", path.display(), content));
                    }
                }
                Err(e) => {
                    tracing::warn!(
                        task = %self.task.id,
                        path = %path.display(),
                        "failed to read target file, skipping: {e} (target may be a directory or missing)"
                    );
                }
            }
        }

        // Include Cargo.toml so the agent knows crate structure (binary vs library)
        if let Ok(bytes) = self.repo.read_file(&PathBuf::from("Cargo.toml")).await {
            let content = String::from_utf8_lossy(&bytes);
            context_parts.push(format!("file: Cargo.toml\n{}", content));
        } else {
            tracing::debug!(task = %self.task.id, "no Cargo.toml found, agent may be working in a non-Rust project");
        }

        info!(agent = %self.agent_id, task = %self.task.id, "agent thinking");
        let started = std::time::Instant::now();
        let system_prompt = self
            .prompt
            .clone()
            .unwrap_or_else(|| build_system_prompt(&target_paths));

        let tools = worker_tool_defs();
        let mut conversation = Conversation {
            system_prompt: Some(system_prompt),
            messages: vec![Message::user(context_parts.join("\n\n"))],
            max_tokens: self.task.budget.max_tokens,
            tools,
        };

        // ── Tool-calling loop ──
        let mut mailbox_rx = mailbox.receiver();
        let mut accumulated_token = 0u64;
        let mut written_paths: HashMap<PathBuf, (Vec<u8>, bool)> = HashMap::new();
        let mut final_reasoning = String::new();

        for turn in 0..MAX_TOOL_TURNS {
            // Check mailbox for shutdown between turns
            if let Some(rx) = mailbox_rx.as_mut() {
                while let Ok(msg) = rx.try_recv() {
                    let msg: MailboxMessage = msg;
                    if matches!(msg, MailboxMessage::Shutdown) {
                        info!(agent = %self.agent_id, task = %self.task.id, "shutdown received, aborting tool loop");
                        return Err(AgentError::SpawnFailed(
                            "agent cancelled via shutdown message".into(),
                        ));
                    }
                }
            }

            info!(agent = %self.agent_id, task = %self.task.id, turn = turn, "agent think turn");
            let response = self
                .backend
                .think(conversation.clone())
                .await
                .map_err(|e| AgentError::SpawnFailed(format!("backend think error: {e}")))?;

            let _ = bus
                .publish(
                    Event::AgentNodeThinking {
                        id: self.agent_id,
                        step: response.content.clone(),
                    },
                    Some(self.agent_id),
                    None,
                    None,
                )
                .await;

            accumulated_token += response.token_usage;
            let has_tool_calls = !response.tool_calls.is_empty();

            if !has_tool_calls {
                final_reasoning = response.content;
                info!(agent = %self.agent_id, task = %self.task.id, tokens = accumulated_token, turns = turn + 1, "agent done, no more tool calls");
                break;
            }

            // Append assistant message with tool calls (for backends like Anthropic that need tool_use blocks)
            let mut assistant_msg = Message::assistant(&response.content);
            assistant_msg.tool_calls = response.tool_calls.clone();
            conversation.messages.push(assistant_msg);

            // Execute each tool call in sequence
            for tool_call in &response.tool_calls {
                let tool_call_name = tool_call.name.clone();
                let tool_id = tool_call.id.clone();
                let tool_result = execute_tool(tool_call, self.repo.as_ref(), &writable_paths).await;
                let result_text = match &tool_result {
                    Ok(t) => t.clone(),
                    Err(e) => format!("error: {e}"),
                };
                let _ = bus
                    .publish(
                        Event::AgentNodeToolCall {
                            id: self.agent_id,
                            tool: tool_call_name,
                            args: serde_json::to_string(&tool_call.args).unwrap_or_default(),
                            result: result_text.clone(),
                        },
                        Some(self.agent_id),
                        None,
                        None,
                    )
                    .await;
                match &tool_result {
                    Ok(_text) => {
                        info!(agent = %self.agent_id, tool = tool_call.name, "tool succeeded");
                        // Track written files
                        if tool_call.name == "write_file" {
                            if let Some(path_str) = tool_call.args.get("path").and_then(|v| v.as_str()) {
                                if let Some(content_str) = tool_call.args.get("content").and_then(|v| v.as_str()) {
                                    let path = PathBuf::from(path_str);
                                    let was_new = !written_paths.contains_key(&path);
                                    written_paths.insert(path, (content_str.as_bytes().to_vec(), was_new));
                                }
                            }
                        }
                    }
                    Err(e) => {
                        warn!(agent = %self.agent_id, tool = tool_call.name, error = %e, "tool failed");
                    }
                }
                let result_msg = Message::tool(tool_id, result_text);
                conversation.messages.push(result_msg);
            }
        }

        let latency_ms = started.elapsed().as_millis() as u64;

        // Build FileChanges from written_paths
        let mut changes: Vec<FileChange> = Vec::new();
        for (path, (content, _was_new)) in &written_paths {
            let change_type = match self.repo.exists(path).await {
                Ok(true) => ChangeType::Modify,
                Ok(false) => ChangeType::Create,
                Err(_) => ChangeType::Create,
            };
            changes.push(FileChange {
                path: path.to_string_lossy().to_string(),
                old_hash: None,
                new_content: content.clone(),
                change_type,
            });
        }

        info!(agent = %self.agent_id, task = %self.task.id, tokens = accumulated_token, changes = changes.len(), "agent done");
        Ok(AgentOutput {
            task_id: self.task.id,
            agent_id: self.agent_id,
            changes,
            reasoning: final_reasoning,
            token_usage: accumulated_token,
            latency_ms,
            model: self.model_name.clone(),
            snapshot_id: snapshot.id,
        })
    }
}
