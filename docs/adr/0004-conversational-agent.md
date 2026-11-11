---
title: ADR-0004: Conversational Agent with Tool-Use
tags: [adr, decision, conversational-agent, tool-use, interactive]
related: [../agents/conversational-agent.md, ../architecture/architecture.md]
glossary: [Tool, ToolCall, ChatEvent, ConversationalAgent, ConfirmRequest, ToolResult]
priority: required
reading_order: 4
---

# ADR-0004: Conversational Agent with Tool-Use

Status: **Current — accepted decision (Phase 2)** as of 2026-09-21.

> Key Design Choice 2 below describes a loop owned by each UI. That half is
> superseded by [ADR-0005](0005-daemon-owned-agent-loop.md), which moves the
> loop and tool execution into the daemon — the migration this record's
> Alternatives Considered 3 deferred. The rest of this record stands.

**Date:** 2026-05-17

> Implementation note (2026-07-25): the provider-neutral tool-loop decision
> remains active, but the tool names and safety details below are historical.
> The current contract is documented in
> [`../agents/conversational-agent.md`](../agents/conversational-agent.md).
> There is no general chat undo store; child tasks use an overlay plus
> materialized validation, not an OS sandbox; and authorization/tool omission
> occurs before confirmation.

## Context

The original koteli design is a batch-task system: user describes a coding task, scheduler spawns an agent, agent produces file changes, validation pipeline approves or rejects. The user has no interactive access to the LLM — only task submission and status polling.

This limits koteli to code-modification workflows. Users cannot:
- Ask questions about the codebase and get immediate answers
- Explore files interactively
- Request changes with back-and-forth refinement
- Run commands and see results in the same conversation
- Search for code patterns without creating a task

The system already has all the infrastructure needed for an interactive mode: `SamplingBackend` (LLM abstraction), `Repository` (file access), `Scheduler` (task management). What's missing is the conversational glue.

## Decision

Build a **conversational agent** that runs an interactive LLM-powered loop with tool-use capability. The agent is a new component alongside the existing task pipeline, not a replacement for it.

### Key Design Choices

**1. Tool-Use over fixed commands**
- The LLM decides when to use tools (search, read, write, run) based on user intent
- Tools are defined as JSON schemas; the LLM emits structured tool calls mid-conversation
- Provider-native formats (Anthropic `tool_use`, Gemini `functionCall`, OpenAI `tool_calls`) render reliably across all supported backends

**2. Streaming events over callbacks**
- The agent emits a `ChatEvent` stream that each UI layer (CLI, TUI, GUI) renders differently
- `Token` events for real-time streaming text
- `ToolCallMade`/`ToolSuccess`/`ToolError` for tool execution visibility
- `ConfirmRequest` for destructive operation confirmation
- This decouples the agent from the UI — the same agent works in CLI, TUI, and future web UI

**3. Confirmation-first for destructive operations**
- `write_file` and `run_command` are flagged as destructive
- Unless `allow_destructive: true`, the agent emits `ConfirmRequest` and pauses
- User can accept, deny, or set `--allow-destructive` to skip prompts
- No general chat undo store is implemented; repository child-task commits use
  their own transaction/rollback boundary

**4. Coding tasks remain isolated from direct conversational writes**
- The accepted design routes an implementation request through the task
  pipeline to a file-scoped `CodeWorkerAgent`; interactive chat-to-child
  submission is not yet wired in every UI
- The child writes to its own in-memory overlay, then validates a materialized
  temporary workspace before repository commit
- Changes are not mingled with the conversational agent's state
- The existing validation pipeline (6 stages) still applies

## Rationale

- **Full provider compatibility**: Tool-use works identically across Anthropic, OpenAI, Gemini, and local models — no provider lock-in
- **Progressive disclosure**: Simple questions get direct answers. Complex tasks trigger tools. The user sees tool calls but doesn't need to understand them
- **Safety without friction**: Tool permissions decide availability; default
  confirm mode protects destructive operations that are present
- **Reuses existing infrastructure**: `SamplingBackend`, `Repository`,
  `Scheduler`, and `CodeWorkerAgent` — no new fundamental components
- **Future-proof**: Tools map directly to MCP protocol methods (planned M10). The `Tool` trait abstraction means adding MCP transport later changes nothing at the agent level

## Consequences

- Conversation history grows unboundedly (mitigation: sliding window, `max_turns` limit)
- Tool call round-trips add latency (mitigation: streaming tokens during LLM response, fast non-destructive tools)
- CLI REPL doesn't persist conversation across sessions (mitigation: planned for later — `/save` and `/load`)
- Destructive chat writes bypass task validation (mitigation: confirmation gates and capability-scoped tools)
- TUI/GUI chat mode adds UI complexity (mitigation: CLI first, TUI second, GUI last)

## Alternatives Considered

### 1. Extend the task system with a "Chat" task kind
- A `TaskKind::Chat` agent would produce text responses instead of file changes
- Problems: User must submit a task and poll for completion — no interactivity, no streaming, no mid-conversation tool calls

### 2. Direct LLM passthrough (no tools)
- Just pipe user input to the LLM and stream the response back
- Problems: Cannot search, read, write, or run — the user must manually provide all context. No integration with the codebase

### 3. Chat as a daemon endpoint
- The daemon exposes a `/chat` endpoint that clients connect to via WebSocket
- Problems: Requires daemon to be running. Adds significant complexity for the initial version. Can be done later as a migration (the conversational agent is daemon-agnostic)

## Implementation Plan

See [`../agents/conversational-agent.md`](../agents/conversational-agent.md) for the full implementation plan. High-level phases:

1. Core types (`Tool` trait, `ChatEvent`, `ChatConfig`, `ConversationalAgent`)
2. Backend tool support (`think`/`think_stream` on `SamplingBackend`)
3. Non-destructive tools (search, grep, read)
4. CLI chat command
5. Destructive tools (write, run, coding task)
6. Full provider coverage
7. TUI chat mode

## References

- [`../agents/conversational-agent.md`](../agents/conversational-agent.md) — Full architecture document
- [`../agents/agent-model.md`](../agents/agent-model.md) — Base agent model
- [`../core/workflow.md`](../core/workflow.md) — Task pipeline used by `run_agent_task`
- [`../mcp/architecture.md`](../mcp/architecture.md) — Future MCP tool protocol

## Related documents

- [Conversational Agent](../agents/conversational-agent.md)
- [Architecture](../architecture/architecture.md)
