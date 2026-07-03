---
title: Conversational Agent
tags: [architecture, agent, conversational, tool-use, interactive]
---

# Conversational Agent

## Overview

The conversational agent is an interactive AI assistant that lets users drive kxai through natural language. Unlike the existing batch-task pipeline (submit a task, wait for result), the conversational agent runs in a **REPL loop** where the user types messages and the AI responds — optionally using **tools** to search files, read/write code, run commands, or spawn coding child agents.

```
User Input ──► Chat UI ──► ConversationalAgent ──► SamplingBackend ──► LLM
                              │                         (think_with_tools)
                              │
                              └──► Tool Router ──► search_files
                                                   grep_code
                                                   read_file
                                                   write_file (destructive ⇢ confirm)
                                                   run_command (destructive ⇢ confirm)
                                                   ask_llm
                                                   run_coding_task (sandboxed, child agent)
```

## Core Principles

1. **Conversation-first, not task-first** — The primary interaction is a dialogue. Coding tasks are one tool among many, not the entire interface.
2. **Tool-use as reasoning** — The LLM decides when to use tools. It calls them mid-conversation, sees the result, and continues reasoning. This is the ReAct pattern.
3. **Provider-agnostic tool calling** — Tools are defined once (JSON schema). Each `SamplingBackend` renders them into its native format: Anthropic `tool_use`, Gemini `functionCall`, OpenAI `tool_calls`.
4. **Safety by default** — Destructive operations (`write_file`, `run_command`) require user confirmation. Can be disabled per-session with `--allow-destructive`.
5. **Sandboxed coding tasks** — When the user asks to "implement feature X", the conversational agent spawns a child `WorkerAgent` through the existing task pipeline. That child operates in a sandbox; its changes do not touch the conversational agent's state.

## Architecture

### Tool Trait

```rust
// crates/core/src/tool.rs

pub struct ToolDef {
    pub name: String,          // "search_files"
    pub description: String,   // "Search for files matching a glob pattern"
    pub input_schema: Value,   // JSON Schema object
}

pub struct ToolCall {
    pub id: String,    // correlation ID (provider-generated or synthetic)
    pub name: String,
    pub args: Value,   // deserialized per ToolDef.input_schema
}

pub enum ToolResult {
    Text(String),              // tool returned text
    Error(String),             // tool failed
}

#[async_trait]
pub trait Tool: Send + Sync {
    fn def(&self) -> ToolDef;
    async fn call(&self, args: Value) -> ToolResult;
}
```

### ChatEvent Stream

The conversational agent emits a stream of `ChatEvent` values. Each UI layer (CLI, TUI, GUI) renders these differently.

Markdown presentation is a UI concern: the TUI may render assistant text as rich markdown, but providers and tools exchange plain protocol events only.

```rust
// crates/core/src/chat.rs

pub enum ChatEvent {
    /// A single token of LLM response text
    Token(String),

    /// The LLM requested a tool call
    ToolCallMade {
        id: String,
        name: String,
        args: Value,
    },

    /// A tool completed successfully
    ToolSuccess {
        id: String,
        summary: String,  // one-line summary for collapsed display
    },

    /// A tool failed
    ToolError {
        id: String,
        error: String,
    },

    /// Tool requires user confirmation before execution
    /// Emitted only when allow_destructive = false
    ConfirmRequest {
        id: String,
        name: String,       // tool name
        details: String,    // what the tool wants to do
    },

    /// The conversation turn is complete
    Done,
}
```

### ChatConfig

```rust
// crates/core/src/chat.rs

pub struct ChatConfig {
    /// If false, destructive tools (write_file, run_command) emit
    /// ConfirmRequest before executing. User can accept or deny.
    pub allow_destructive: bool,

    /// Maximum conversation turns before forcing a break
    pub max_turns: u32,

    /// Number of automatic continuation chunks after the first max_turns chunk
    pub max_turn_continuations: u32,

    /// Soft token budget tracked by the chat UI/session
    pub max_tokens: u64,

    /// System prompt prepended to every conversation
    pub system_prompt: String,
}
```

Default values:
- `allow_destructive`: `false`
- `max_turns`: `50` model turns per tool-loop chunk
- `max_turn_continuations`: `4`, allowing up to `50 * (4 + 1) = 250` model turns before the final guard trips
- `max_tokens`: `200000`
- `system_prompt`: `"You are kxai, a helpful AI assistant integrated with a codebase. You can search files, read and write code, run commands, and spawn coding tasks. Always explain what you are doing."`

`max_turns` is a per-chunk safety limit, not the total turn budget when continuations are enabled. At each chunk boundary the shared tool loop continues automatically without appending the user-visible maximum-turn message. The message `Reached maximum turn limit.` is appended and streamed only after all configured continuation chunks are exhausted.

### ConversationalAgent

The core agent loop:

```rust
pub struct ConversationalAgent {
    backend: Arc<dyn SamplingBackend>,
    tools: Vec<Arc<dyn Tool>>,
    config: ChatConfig,
    conversation: Conversation,
}

impl ConversationalAgent {
    pub async fn process_turn(
        &mut self,
        user_input: String,
    ) -> impl Stream<Item = ChatEvent> { ... }
}
```

#### Process Turn Algorithm

```
1. Append user_input as User message to conversation

2. Loop (up to `max_turns * (max_turn_continuations + 1)` model turns):
   a. Call backend.think_with_tools_stream(conversation, tool_defs)
      → Returns Stream<Item = ChatEvent>
      → Forward all events to caller

   b. If the LLM produced a ToolCallMade:
      - Look up tool by name
      - If tool.destructive AND !config.allow_destructive:
          emit ConfirmRequest
          wait for user response (accept/deny)
          if denied: emit ToolError("denied by user"), push result, continue loop
      - Call tool.call(args)
      - Push ToolCallMade + ToolResult to conversation as assistant messages
      - Continue loop (let LLM process the result)

   c. If the LLM produced Token events + Done:
      - Append assistant content to conversation
      - Break loop

3. Return (conversation updated in place)
```

### Built-in Tools

| Tool | Args | Returns | Destructive | Description |
|------|------|---------|-------------|-------------|
| `search_files` | `{ pattern: "**/*.rs", path?: "src/" }` | List of matching paths | No | Glob file search |
| `grep_code` | `{ pattern: "fn foo", path?: "src/", max_results?: 20 }` | Matching lines with context | No | Regex content search |
| `read_file` | `{ path: "src/main.rs", max_lines?: 100 }` | File content (truncated) | No | Read file from disk |
| `write_file` | `{ path, content, overwrite: bool }` | Success message | **Yes** | Write content to file. Saves backup for undo. |
| `run_command` | `{ cmd: "cargo test", workdir?: ".", timeout?: 60 }` | stdout + stderr | **Yes** | Execute shell command |
| `ask_llm` | `{ question: "What is the capital of France?" }` | LLM answer | No | Direct LLM call (no tools, no context) |
| `run_coding_task` | `{ description, files: [...], kind: "Implement" }` | Task result + diff | **Yes** | Spawns child WorkerAgent through existing pipeline |

### Visibility Levels (CLI / TUI / GUI)

Each UI layer renders `ChatEvent` values at different detail levels:

| Event | CLI | TUI (collapsed) | TUI (expanded) |
|-------|-----|-----------------|----------------|
| `Token(...)` | Streamed inline | Streamed in conversation pane | Same |
| `ToolCallMade` | `🔍 Searching files...` | Icon + one-line summary | Full args JSON |
| `ToolSuccess` | `✓ found 3 files` | Green check + summary | Full result |
| `ToolError` | `✗ grep failed: ...` | Red X + error | Full error + trace |
| `ConfirmRequest` | `📝 Write src/foo.rs? [Y/n] ` | Modal overlay | Shows diff |
| `Done` | (newline) | (pulse stops) | — |

CLI always shows tool calls inline (no expand/collapse needed in a terminal).

TUI and GUI default to collapsed. User can expand a tool call entry to see full args and results. Settings: `tool_visibility: "collapsed" | "expanded" | "hidden"`.

### Undo System

Destructive tools (`write_file`) save an undo backup before writing:

```
.kxai/undo/
  └── 2026-05-17T12-30-00Z_write_src_main.rs
       ├── original_content
       └── metadata.json  (path, timestamp, tool_call_id)
```

User can type `/undo` in the chat to revert the last destructive operation. The CLI reads the most recent undo file and restores the original content.

### Coding Task Tool (`run_coding_task`)

When the user asks to implement a feature:

1. The conversational agent decides to call `run_coding_task` with:
   - `description`: what the user wants
   - `files`: which files to modify (optional)
   - `kind`: `Implement` | `Refactor` | `Fix` | `Test` | etc.

2. The tool creates a `Task` via the existing scheduler, spawns a `WorkerAgent`, and waits for completion.

3. The child agent runs in a sandbox (snapshot → changes → validation → commit/rollback).

4. The tool returns the task result (diff, files changed, token usage).

5. The conversational agent explains the result to the user.

This path follows existing `docs/core/workflow.md` — the child agent has no direct access to the conversational agent's conversation state.

## UI Layers

### CLI (`apps/cli/src/commands/chat.rs`)

```
USAGE:
    kxai chat [OPTIONS]

OPTIONS:
    -p, --provider <PROVIDER>    LLM provider [default: mock]
    -m, --model <MODEL>          Model name [default: provider default]
    -s, --system <PROMPT>        System prompt
    -t, --temperature <TEMP>     Temperature [default: 0.7]
    --allow-destructive          Skip confirmation prompts
    --api-key <KEY>              API key
    --base-url <URL>             Base URL for provider

COMMANDS (in-chat):
    /exit        Exit chat
    /undo        Undo last destructive operation
    /clear       Clear conversation history
    /help        Show available commands
```

The CLI reads from stdin and writes tokens to stdout as they arrive. Tool calls are printed inline. When a `ConfirmRequest` is emitted, the CLI pauses and prompts the user.

### TUI (`apps/tui/src/chat_ui.rs`)

New `Mode::Chat` with two panes:
- **Conversation pane** (top, scrollable): user messages, assistant responses, tool call entries (collapsible)
- **Input pane** (bottom): text input, submit on Enter
- **Tool log** (right sidebar, collapsible): chronological list of all tool calls with expand/collapse per entry

### GUI (`apps/gui/src/`)

Same layout as TUI but with gpui widgets. Lower priority — implement after CLI and TUI.

## File Map

### New Files

| File | Purpose |
|------|---------|
| `crates/core/src/tool.rs` | `Tool` trait, `ToolDef`, `ToolCall`, `ToolResult` |
| `crates/core/src/chat.rs` | `ChatConfig`, `ChatEvent`, `ConversationalAgent` |
| `crates/core/src/chat_tools/mod.rs` | `builtin_tools()` factory |
| `crates/core/src/chat_tools/search.rs` | `SearchFiles` tool |
| `crates/core/src/chat_tools/grep.rs` | `GrepCode` tool |
| `crates/core/src/chat_tools/file_ops.rs` | `ReadFile`, `WriteFile` tools |
| `crates/core/src/chat_tools/command.rs` | `RunCommand` tool |
| `crates/core/src/chat_tools/coding_task.rs` | `RunCodingTask` tool |
| `apps/cli/src/commands/chat.rs` | CLI chat REPL |
| `apps/tui/src/chat_ui.rs` | TUI chat mode |

### Modified Files

| File | Change |
|------|--------|
| `crates/core/src/lib.rs` | Add `pub mod tool; pub mod chat; pub mod chat_tools;` |
| `crates/infrastructure/src/llm/mod.rs` | Add `think_with_tools_stream` to `SamplingBackend` trait |
| `crates/infrastructure/src/llm/mock.rs` | Implement (regex-based tool call extraction) |
| `crates/infrastructure/src/llm/anthropic.rs` | Implement native `tool_use` |
| `crates/infrastructure/src/llm/gemini.rs` | Implement native `functionCall` |
| `crates/infrastructure/src/llm/opencode.rs` | Implement native tool format |
| `crates/infrastructure/src/llm/openai_compat.rs` | Implement native `tool_calls` |
| `apps/cli/src/commands/mod.rs` | Add `pub mod chat;` |
| `apps/cli/src/main.rs` | Add `Chat` subcommand |
| `apps/tui/src/app.rs` | Add `Mode::Chat` variant |
| `apps/tui/src/mod.rs` | Add `pub mod chat_ui;` |
| `dev/tasks.md` | Track implementation progress |

## Implementation Order

### Step 1 — Core Types
- `crates/core/src/tool.rs`: `ToolDef`, `ToolCall`, `ToolResult`, `Tool` trait
- `crates/core/src/chat.rs`: `ChatConfig`, `ChatEvent`, `ConversationalAgent` (loop skeleton)
- Wire into `crates/core/src/lib.rs`
- **Test**: Unit tests for ChatEvent ordering, Config defaults

### Step 2 — Backend Tool Support
- Add `think_with_tools_stream` default impl to `SamplingBackend` trait
- Default implementation: inject tool definitions into system prompt, parse `[[tool_call name(args)]]` from response
- Mock backend: simple regex extraction for testing
- Anthropic backend: native `tool_use` content blocks
- **Test**: `SamplingBackend::think_with_tools_stream` with mock backend

### Step 3 — Non-Destructive Tools
- `search_files`: wraps `glob` crate
- `grep_code`: wraps `ripgrep` or regex-based file search
- `read_file`: wraps `Repository::read_file`
- `ask_llm`: creates a temporary backend instance for a standalone question
- `builtin_tools()` factory in `chat_tools/mod.rs`
- **Test**: Each tool called individually with expected args

### Step 4 — CLI Chat REPL
- `apps/cli/src/commands/chat.rs`: stdin readline, event stream renderer, confirm prompt
- `apps/cli/src/commands/mod.rs`: register module
- `apps/cli/src/main.rs`: `Chat` subcommand with arg parsing
- **Manual test**: `cargo run -p kxai-cli -- chat --provider mock` → interactive session

### Step 5 — Destructive Tools
- `write_file`: saves undo backup, writes content, bypass or confirm based on `allow_destructive`
- `run_command`: spawns child process with timeout
- `run_coding_task`: creates `Task`, submits to scheduler, waits for completion
- **Test**: Tools with confirm flow; undo via `/undo`

### Step 6 — Full Provider Coverage
- Gemini `functionCall`
- OpencodeCompatible `tool_calls`
- OpenAI-compat `tool_calls`
- **Test**: All backends parse tool calls correctly from native format

### Step 7 — TUI Chat Mode
- `apps/tui/src/chat_ui.rs`: conversation pane, input pane, collapsible tool log
- `apps/tui/src/app.rs`: `Mode::Chat`, event routing
- **Manual test**: Full TUI chat experience

## Related Documents

- [`../glossary.md`](../glossary.md) — Terms: Tool, ToolCall, ChatEvent, ConversationalAgent, ConfirmRequest
- [`../INDEX.md`](../INDEX.md) — Doc index with conversational-agent entries
- [`../adr/0004-conversational-agent.md`](../adr/0004-conversational-agent.md) — ADR for this decision
- [`../architecture/architecture.md`](../architecture/architecture.md) — System architecture
- [`./agent-model.md`](./agent-model.md) — Base agent model (conversational agent extends this)
- [`../core/workflow.md`](../core/workflow.md) — Task pipeline (used by `run_coding_task`)
- [`../mcp/architecture.md`](../mcp/architecture.md) — Future: tools as MCP protocol methods
