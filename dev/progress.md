---
title: Project Progress
last_updated: 2026-07-16
---

# Project Progress

## Overview — New Direction: AI Orchestration Cluster

The project has shifted from "AI-assisted software development" to **general-purpose AI orchestration**. Key changes:

- **Chat-first UX**: `kxai` without arguments opens chat. CLI commands remain for power users.
- **Open task types**: `TaskKind` enum replaced with `String`. AI determines kind from context.
- **Node graph visualization**: New docs for live agent orchestration graph (TUI-first).
- **Any knowledge work**: Not just code. Research, OSINT, writing, analysis, creative work.

## By Work Stream

### Core Library (80%)

| Component | Status | Notes |
|-----------|--------|-------|
| `kxai-shared` — protocol, types, IDs | ✅ done | TaskKind replaced with String |
| `kxai-core` — EventBus, Runtime, Scheduler | ✅ done | Task lifecycle, command dispatch, event sourcing |
| `kxai-client` — DaemonClient, EventStream | ✅ done | transport, discovery, all RPC methods |
| `kxai-agents` — WorkerAgent | ✅ done | Shared tool-loop with private write overlay; compatibility alias remains for `MockWorkerAgent` |
| `crates/semantic` - tree-sitter stubs | parked | Stub source kept for future semantic work; not a workspace member |
| `kxai-infrastructure` — LLM adapters, repo | ✅ done | Transactional filesystem repository, verified content-addressed stores, capability enforcement, and provider adapters. 50 tests |

### Daemon — kxaid (60%)

| Component | Status | Notes |
|-----------|--------|-------|
| TCP listener + connection handler | ✅ done | Split-stream, dispatch by method name |
| Task submission via RPC | ✅ done | Creates Task, sends SubmitTask command |
| Task list / status / agent list RPCs | ✅ done | Reads from scheduler + tasks map |
| SubscriberRegistry | ✅ done | Wired to EventBus and fans records out to TCP subscribers |
| Event filtering | ✅ done | Applies task/agent filters before forwarding events |
| Cancel/retry via TCP | ✅ done | Sends real CancelTask / re-submit |
| Cancel/retry via HTTP | ✅ done | Sends real CancelTask / re-submit |
| SSE event stream | ✅ done | Bridges EventBus broadcast channel |
| SPA dashboard | ✅ done | Dark theme, task list + detail + submit |
| Real LLM agent execution | ✅ done | WorkerAgent uses configured `SamplingBackend`; `MockBackend` remains the default offline provider |
| Config loading | ✅ done | `.kxai/kxai.toml` + CLI overrides |
| Port file discovery | ✅ done | `.kxai/daemon.json` write/read/remove |

### CLI — kxai (55%)

| Component | Status | Notes |
|-----------|--------|-------|
| `kxai` (default — opens chat) | ✅ done | No args opens interactive chat with mock provider |
| `task create` (self-contained) | ✅ done | Full implementation with event streaming |
| `task create --connect` | ✅ done | Submits via DaemonClient + EventStream |
| `chat` (explicit) | ✅ done | Interactive readline session with tool calls |
| `start` (daemon mode) | ✅ done | Loop with heartbeat + ctrl-c |
| `task list` / `status` / `cancel` / `retry` | ⬜ stub | Auto-detect daemon but limited |
| `config` / `trace` / `agent` | ⬜ stub | Placeholder only |

### TUI — kxai-tui (70%)

| Component | Status | Notes |
|-----------|--------|-------|
| Daemon connect + subscribe | ✅ done | Async via mpsc channel |
| Task list view | ✅ done | Table with ID/desc/kind/state/created |
| Task detail view | ✅ done | Info pane + 100-event log |
| Chat mode | ✅ done | Conversation pane + collapsible tool log |
| Node graph view | 🟡 partial | Renders live agent nodes with task-scoped navigation |
| Keyboard navigation | ✅ done | j/k, Enter, Esc, r, c, t, q |
| Submit form | ⬜ stub | Not implemented |
| Auto-refresh | ✅ done | 5-second timer |

### Documentation (40%)

| Component | Status | Notes |
|-----------|--------|-------|
| Vision | ✅ rewritten | Broadened from software dev to general AI orchestration |
| Roadmap | ✅ rewritten | New phases: Foundation → Chat-First → Node Graph → Tools → Orchestration |
| Future Directions | ✅ rewritten | Swarm patterns, recursive agents, negotiation, CRDT |
| Node Graph | ✅ updated | Event types implemented and published. Renderers pending |
| Implementation Gaps | ✅ new | Comprehensive gaps analysis doc (`dev/gaps.md`) |
| README | ✅ updated | New tagline, chat-first positioning |
| Architecture | ✅ updated | Previously synced |
| Interaction Model | ✅ updated | Previously synced |
| Project Structure | ✅ updated | Previously synced |
| Configuration | ✅ updated | Previously synced |
| dev/ files | ✅ updated | Progress, status, tasks, gaps |

## Phase Completion (New Roadmap)

See [docs/vision/roadmap.md](docs/vision/roadmap.md) for the new phased plan.

| Phase | Status | Description |
|-------|--------|-------------|
| 0 — Foundation | ✅ Complete | Task system, event bus, agent lifecycle, LLM backends, chat |
| 1 — Chat-First | 🔶 Partial | TaskKind → String done. Agent generalization, decomposition, web tools pending |
| 2 — Node Graph | 🔶 Partial | Event types added and published. TUI graph view, web graph, GUI graph not yet built |
| 3 — General Tools | ❌ Not started | Web search, data analysis, research, creative tools |
| 4 — Orchestration | ❌ Not started | Recursive spawning, negotiation, persistent memory |

## Known Gaps

> See [`gaps.md`](gaps.md) for a comprehensive analysis of all gaps between
> aspirational docs and current implementation.

1. **GUI needs GPU deps** — compiles on macOS/Linux with Metal/X11 but not Windows
2. **No rate limiting** — kxaid TCP/HTTP handlers have no request throttling
3. **Chat agent missing `run_agent_task`** — sub-agent spawning not yet wired
4. **No node graph visualization** — Phase 2, TUI-first
5. **No undo system** — `/undo` command in chat not yet built
6. **Agent generalization** — system prompts still code-centric
