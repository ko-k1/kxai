---
title: "Plan: Complete bash tool + add webfetch"
tags: [plan, bash, process, webfetch, proposal]
related: [../agents/worker-agent.md, ../core/workflow.md]
priority: optional
reading_order: 10
---

# Plan: Complete bash tool + add webfetch

Status: **Partial — historical plan** as of 2026-10-13. The web tools shipped
(`web_fetch`/`web_search`, see [web tools](../core/web-tools.md)); background
`bash` execution has not. Originally a Future proposal dated 2026-07-26.

## Context

The `bash` tool has basic execution + sandbox, but lacks features every major coding
assistant provides (background execution, streaming, process groups, higher output limits)
plus a `webfetch` tool for URL content retrieval.

## Scope

| # | Feature | Files touched | Complexity |
|---|---------|--------------|------------|
| 1 | Increase output limit 4K → 30K | `run_shell.rs` | Trivial |
| 2 | Process group management | `process.rs` | Medium |
| 3 | Background execution + `read_bash` tool | `run_shell.rs`, `tools/mod.rs`, `chat_tools/mod.rs`, `process.rs` | High |
| 4 | Streaming tool output | `tool.rs`, `tool_loop.rs`, `chat.rs`, `process.rs`, `run_shell.rs`, TUI `events.rs` + `entry.rs` + `tool_calls.rs` | High |
| 5 | WebFetch tool | New `webfetch.rs`, `tools/mod.rs`, `chat_tools/mod.rs` | Medium |

## Phase 1: Quick wins

### 1a. Output limit (`run_shell.rs:106`)

Change `truncate_output(&..., 4000)` → `truncate_output(&..., 30_000)` in both the
non-sandboxed and sandboxed paths. Matches Claude Code's 30K char limit.

### 1b. Process group management (`process.rs`)

Replace `kill_on_drop(true)` with proper process-group lifecycle:

- On Unix: use `Command::process_group(0)` to create a new PGID. On timeout,
  `nix::sys::signal::killpg(pgid, SIGKILL)` to kill the entire tree.
- On Windows: use `CREATE_NEW_PROCESS_GROUP` flag. On timeout, `TerminateJobObject`.
- Remove `kill_on_drop(true)` since we manage the lifecycle explicitly.

Add `nix` dependency (Unix-only, behind `cfg(unix)`) for `killpg`.

```rust
// process.rs — new helper
#[cfg(unix)]
fn kill_process_group(child: &tokio::process::Child) {
    use nix::sys::signal::{killpg, Signal};
    use nix::unistd::Pid;
    if let Some(pid) = child.id() {
        let pgid = Pid::from_raw(-(pid as i32)); // negative = process group
        let _ = killpg(pgid, Signal::SIGKILL);
    }
}
```

On Windows, use `windows-sys` or just rely on `child.kill()` which kills the tree
when `CREATE_NEW_PROCESS_GROUP` is used.

## Phase 2: Background execution

### 2a. Background session store

Add to `process.rs`:

```rust
use std::sync::Arc;
use tokio::sync::Mutex;

pub type BackgroundStore = Arc<Mutex<HashMap<String, BackgroundSession>>>;

pub struct BackgroundSession {
    pub command: String,
    pub started_at: Instant,
    pub child: Option<tokio::process::Child>,
    pub stdout: Vec<u8>,
    pub stderr: Vec<u8>,
    pub exit_code: Option<i32>,  // None = still running
}
```

### 2b. `Bash` tool changes

Add `run_in_background` param to schema. When true:
1. Spawn process in a background task that collects stdout/stderr
2. Store in `BackgroundStore`
3. Return `ToolResult::Text("Background session started: {id}")`

The `Bash` struct gains an `Arc<Mutex<HashMap<String, BackgroundSession>>>` field.

### 2c. New `ReadBash` tool

```rust
pub struct ReadBash {
    store: BackgroundStore,
}

// Schema: { session_id: string, delay_ms?: number }
// Returns: stdout/stderr so far, exit_code if finished
// If still running: "Still running... (N seconds elapsed)"
// If finished: full output + exit code, removes from store
```

### 2d. Registration

Add `ReadBash` to `per_agent_tools()` and `tools_with_daemon_agent()` when
`permissions.bash` is true.

## Phase 3: Streaming tool output

### 3a. Extend `ToolLoopObserver`

Add to `tool_loop.rs`:

```rust
async fn on_tool_output_chunk(&mut self, _call: &ToolCall, _chunk: &str) {}
```

### 3b. Extend `ChatEvent`

Add to `chat.rs`:

```rust
ChatEvent::ToolOutputChunk {
    id: String,
    chunk: String,
}
```

### 3c. Process streaming

Modify `process.rs` to support streaming reads. Instead of collecting all output
then returning, read stdout/stderr line by line and send chunks through a channel.

Add a new method:

```rust
pub async fn run_shell_streaming(
    &self,
    command: &str,
    workdir: Option<&Path>,
    requested_timeout: Duration,
    output_tx: mpsc::UnboundedSender<ToolOutputChunk>,
) -> Result<ProcessOutput, ProcessError>
```

This reads from stdout/stderr streams in real-time, forwarding chunks via `output_tx`
while still collecting the full output for the final `ProcessOutput`.

### 3d. Wire through tool loop

In `execute_tool_call()` (`tool_loop.rs:339`), after getting the observer, pass a
channel to the bash tool. The bash tool sends chunks during execution.

This requires changing the `Tool::call()` signature or using a side-channel.
Approach: add `call_streaming()` with a default impl that falls back to `call()`:

```rust
async fn call_streaming(&self, args: Value, output_tx: Option<mpsc::UnboundedSender<String>>) -> ToolResult {
    self.call(args).await  // default: no streaming
}
```

### 3e. TUI rendering

In `events.rs`, handle `ChatEvent::ToolOutputChunk` by appending to the running
tool action's output buffer and marking the entry for re-render.

## Phase 4: WebFetch tool

### 4a. New file `crates/infrastructure/src/tools/webfetch.rs`

```rust
pub struct WebFetch {
    client: reqwest::Client,
}

// Schema: { url: string, format?: "text" | "markdown" | "html", timeout_secs?: number }
// Fetches URL, converts HTML to readable text/markdown
// Returns: content string
```

Uses `reqwest` (already a dependency). For HTML→text conversion, use `html2text`
or a simple regex-based stripper (add `html2text` dependency).

### 4b. Registration

Add `WebFetch` to `builtin_tools()` (read-only, no permission gate needed).
Add to `per_agent_tools()` when `permissions.read` is true.

## File change summary

| File | Changes |
|------|---------|
| `crates/infrastructure/src/process.rs` | Process groups, streaming runner, `BackgroundStore` |
| `crates/infrastructure/src/tools/run_shell.rs` | Output limit, background param, streaming |
| `crates/infrastructure/src/tools/webfetch.rs` | **New** — WebFetch tool |
| `crates/infrastructure/src/tools/mod.rs` | Export `WebFetch`, `ReadBash` |
| `crates/infrastructure/Cargo.toml` | Add `nix` (unix), `html2text` |
| `crates/core/src/tool.rs` | Add `call_streaming()` to `Tool` trait |
| `crates/core/src/tool_loop.rs` | `on_tool_output_chunk()`, streaming dispatch |
| `crates/core/src/chat.rs` | `ChatEvent::ToolOutputChunk` |
| `crates/application/src/chat_tools/mod.rs` | Register `ReadBash`, `WebFetch` |
| `apps/tui/src/model/chat/events.rs` | Handle `ToolOutputChunk` |
| `apps/tui/src/model/chat/entry.rs` | Streaming output buffer |
| `apps/tui/src/view/chat/tool_calls.rs` | Render `webfetch` heading |

## Order of execution

1. Phase 1a (output limit) — 1 line change
2. Phase 1b (process groups) — medium, standalone
3. Phase 4 (webfetch) — independent, can be done in parallel with 2
4. Phase 2 (background) — depends on process groups
5. Phase 3 (streaming) — most complex, do last

## Verification

- `cargo test --workspace` after each phase
- `cargo clippy --workspace` for lint
- Manual TUI testing for streaming rendering

## Related documents

- [Worker Agent](../agents/worker-agent.md)
- [Workflow](../core/workflow.md)
