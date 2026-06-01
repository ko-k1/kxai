---
title: Roadmap
tags: [roadmap, planning, phases, milestones, orchestration]
related: [../vision/vision.md, ../architecture/architecture.md, ../operations/node-graph.md]
glossary: [Roadmap, Phase, Chat-First, Node Graph, Orchestration]
priority: required
reading_order: 1
---

# Roadmap

## Overview

The project follows a **docs-first, runtime-first, AI-last** approach. Each phase builds on the previous one.

```
Phase 0: Foundation      ████████████░░   (task system, event bus, agent lifecycle, LLM backends)
Phase 1: Chat-First      ██░░░░░░░░░░░░   (chat as default UX, open task types, AI decomposition)
Phase 2: Node Graph      ██░░░░░░░░░░░░   (TUI graph view, agent events, live visualization)
Phase 3: General Tools   ░░░░░░░░░░░░░░   (web search, data analysis, research, creative tools)
Phase 4: Orchestration   ░░░░░░░░░░░░░░   (recursive spawning, negotiation, persistent memory)
```

## Phase 0: Foundation (Complete)

**Goal:** Working single-process runtime with task system, event bus, agent lifecycle, and LLM integration.

### What Exists

- Core types: `Task`, `Event`, `AgentId`, `TaskId`, `SnapshotId`, `Message`
- Event bus with in-process publish/subscribe (Tokio broadcast channels)
- Event sourcing with append-only log
- Agent lifecycle (spawn, execute, complete, fail) via `MockWorkerAgent`
- Scheduler with priority queue, concurrency limiting, DAG dependency tracking
- Repository abstraction (read/write/snapshot/commit/rollback)
- ContentStore + TreeStore + SnapshotStore (content-addressed blob storage)
- LLM backends: Anthropic, Gemini, OpenAI-compatible, Mock (12 provider presets)
- Conversational agent with tool-use (search, grep, read, write, run commands)
- CLI (`kxai`), TUI (`kxai-tui`), daemon (`kxaid`), GUI stub (`kxai-gui`)
- HTTP REST API + SSE event stream + SPA dashboard
- TCP IPC protocol (length-prefixed JSON frames)
- Capability security model (CapabilityEnforcer wrapping Repository)

## Phase 1: Chat-First UX (Current)

**Goal:** Make natural chat the primary interface. Task types are open-ended. AI decomposes intent.

### 1.1 Open Task Types
- [x] `TaskKind` enum replaced with `String` — any kind of task, defined at runtime
- [ ] Remove code-specific assumptions from agent prompts and tools
- [ ] Add general-purpose tools: `web_search`, `web_fetch`, `data_analyze`

### 1.2 Chat as Default Entry Point
- [x] `kxai` without arguments opens chat session
- [ ] Task creation remains available via CLI for power users

### 1.3 AI-Driven Task Decomposition
- [ ] Wire `run_coding_task` → `run_agent_task` (generic sub-agent spawning)
- [ ] AI chat agent creates sub-tasks internally from user intent
- [ ] Sub-agent results stream back to conversation

### 1.4 Generalize Agent Behavior
- [ ] Remove code-specific system prompts (Cargo.toml, binary crate, etc.)
- [ ] Make tool selection data-driven rather than hardcoded
- [ ] Support non-code outputs (reports, analysis, research notes)

## Phase 2: Node Graph Visualization

**Goal:** Live orchestration visualization showing every agent as an inspectable node.

### 2.1 Agent Node Data Model
- [ ] Add `AgentNode` types (id, label, state, parent/children, thinking steps, tool calls, output)
- [ ] Publish agent node events from daemon: `AgentSpawned`, `AgentThinking`, `AgentToolCall`, `AgentOutput`
- [ ] SSE stream includes node graph data

### 2.2 TUI Graph View
- [ ] New `Mode::Graph` in `kxai-tui` — render agents as boxes in a canvas layout
- [ ] Arrow key navigation between nodes
- [ ] Expandable detail panels: thinking context, tool call history, output
- [ ] Color coding: green (done), yellow (running), red (failed), gray (waiting)
- [ ] Live update via SSE event stream

### 2.3 Web Dashboard Graph
- [ ] Enhance SPA with canvas/SVG node graph
- [ ] Click nodes to expand details panel
- [ ] Same event-driven live updates

## Phase 3: General-Purpose Tool Ecosystem

**Goal:** Make kxai useful for non-developers with a rich tool ecosystem.

### 3.1 Research & OSINT Tools
- [ ] `web_search` — Search web, return results
- [ ] `web_fetch` — Fetch URL, extract and summarize content
- [ ] `data_analyze` — Process CSV/JSON data, produce charts

### 3.2 Creative & Writing Tools
- [ ] `generate_document` — Produce structured markdown/text documents
- [ ] `create_image` — Generate or describe images
- [ ] `transform_content` — Rewrite, translate, summarize

### 3.3 Integration Tools
- [ ] `read_email` / `send_email` (optional, with auth)
- [ ] `read_calendar` / `schedule_event` (optional)
- [ ] Plugin system for custom tools (future)

## Phase 4: Advanced Orchestration

**Goal:** Recursive agent spawning, negotiation, persistent memory for complex multi-agent workflows.

### 4.1 Recursive Agent Spawning
- [ ] Agents can create sub-agents within their capability domain
- [ ] Bounded recursion depth (configurable)
- [ ] Parent responsible for sub-agent output
- [ ] Sub-agent lifecycle tied to parent

### 4.2 Agent Negotiation
- [ ] Agents can present proposals and evidence
- [ ] Voting and arbitration mechanisms
- [ ] Resolution strategies (priority, evidence, escalation)

### 4.3 Persistent Memory
- [ ] SQLite-backed memory storage
- [ ] Cross-session agent memory
- [ ] Semantic caching of agent outputs

### 4.4 Multi-User Support
- [ ] Shared workspaces
- [ ] Agent output sharing
- [ ] Collaborative orchestration

## Anti-Patterns to Avoid

- Adding real LLM integration before the runtime is stable (already complete)
- Building distributed features before the single-process version works
- Letting AI drive the runtime (AI is cognition, not infrastructure)
- Shared mutable state between agents
- Giving agents unrestricted access
- Making the system synchronous (blocking on AI responses)
- Premature optimization (start simple, measure, then optimize)
- Rigid task categories that limit what the system can do (TaskKind replaced with String)
- Forcing users through CLI commands when chat is more natural
