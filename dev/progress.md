---
title: Project Progress
last_updated: 2026-05-15
---

# Project Progress

## Overall

```
Core Library (shared, core, client)    ████████████████░░░░  80%
Daemon (kxaid)                         ████████████░░░░░░░░  60%
CLI (kxai)                             ██████████░░░░░░░░░░  50%
TUI (kxai-tui)                         ██████████████░░░░░░  70%
GUI (kxai-gui)                         ████░░░░░░░░░░░░░░░░  20%  (blocked)
Docs                                   ██████░░░░░░░░░░░░░░  30%

Total                                  ██████████░░░░░░░░░░  50%
```

## By Work Stream

### Core Library (80%)

| Component | Status | Notes |
|-----------|--------|-------|
| `kxai-shared` — protocol types, IDs, event types | ✅ done | Serialize, task/agent IDs, `TaskId::FromStr` |
| `kxai-core` — EventBus, Runtime, Scheduler | ✅ done | Task lifecycle, command dispatch, event sourcing |
| `kxai-client` — DaemonClient, EventStream | ✅ done | transport, discovery, all RPC methods |
| `kxai-agents` — WorkerAgent | ⬜ stub | `MockWorkerAgent` completes instantly |
| `kxai-infrastructure` — LLM adapters, repo | ✅ done | OpenAI-compatible, Anthropic, Gemini, Mock |

### Daemon — kxaid (60%)

| Component | Status | Notes |
|-----------|--------|-------|
| TCP listener + connection handler | ✅ done | Split-stream, dispatch by method name |
| Task submission via RPC | ✅ done | Creates Task, sends SubmitTask command |
| Task list / status / agent list RPCs | ✅ done | Reads from scheduler + tasks map |
| SubscriberRegistry | ⬜ stub | Registered but not wired to EventBus |
| Event filtering | ⬜ stub | Filter parsed but ignored |
| Cancel/retry via TCP | ⬜ stub | Echoes IDs without sending commands |
| Cancel/retry via HTTP | ✅ done | Sends real CancelTask / re-submit |
| SSE event stream | ✅ done | Bridges EventBus broadcast channel |
| SPA dashboard | ✅ done | Dark theme, task list + detail + submit |
| Real LLM agent execution | ⬜ stub | MockBrain completes in ~8ms |
| Config loading | ✅ done | `.kxai/config.toml` + CLI overrides |
| Port file discovery | ✅ done | `.kxai/daemon.json` write/read/remove |

### CLI — kxai (50%)

| Component | Status | Notes |
|-----------|--------|-------|
| `task create` (self-contained) | ✅ done | Full implementation with event streaming |
| `task create --connect` | ✅ done | Submits via DaemonClient + EventStream |
| `start` (daemon mode) | ✅ done | Loop with heartbeat + ctrl-c |
| `task list` | ✅ done | Reads from scheduler |
| `cancel` / `retry` / `status` | ⬜ stub | Auto-detect daemon but no-op |
| `config` / `trace` / `agent` | ⬜ stub | Placeholder only |
| Output formatting | ✅ done | Table, JSON, key-value, SummaryBuilder |

### TUI — kxai-tui (70%)

| Component | Status | Notes |
|-----------|--------|-------|
| Daemon connect + subscribe | ✅ done | Async via mpsc channel |
| Task list view | ✅ done | Table with ID/desc/kind/state/created |
| Task detail view | ✅ done | Info pane + 100-event log |
| Keyboard navigation | ✅ done | j/k, Enter, Esc, r, c, t, q |
| Status bar + key hints | ✅ done | Connection indicator + mode hints |
| Submit form | ⬜ stub | `Submit` variant exists in Mode enum but form not implemented |
| Auto-refresh | ✅ done | 5-second timer |
| Disconnect splash | ✅ done | Centered message on connection loss |

### GUI — kxai-gui (20%, blocked)

| Component | Status | Notes |
|-----------|--------|-------|
| App model + DaemonState | ✅ done | Disconnected/Connecting/Connected states |
| WeakView callback pattern | ✅ done | `'static` closures via WeakView<App> |
| Theme (github-dark) | ✅ done | Defined in theme.rs |
| Views (list, detail, submit, splash) | ✅ done | Structurally complete |
| Build | ❌ blocked | Needs macOS/Linux with GPU drivers |

### Documentation (30%)

| Component | Status | Notes |
|-----------|--------|-------|
| Vision | ✅ done | Accurate, high-level philosophy |
| Architecture | ⬜ aspirational | Describes planned agent hierarchy, not current daemon |
| Interaction Model | ⬜ aspirational | Missing TUI/GUI, wrong API routes |
| Project Structure | ⬜ aspirational | Missing client crate, apps outdated |
| Configuration | ⬜ aspirational | Describes kxai.toml, not actual .kxai/config.toml |
| Roadmap | ⬜ aspirational | Describes future phases, not current progress |
| dev/ files | ✅ done | Tasks, status, progress, index |

## Phase Completion (Original Roadmap)

The original `docs/roadmap.md` defines 5 phases. Here's our actual vs planned progress:

| Phase | Planned | Actual | Notes |
|-------|---------|--------|-------|
| 1 — Runtime Skeleton | Task system, event bus, agent lifecycle, scheduler, repository, LLM adapter | ✅ Core types, EventBus, Runtime, Scheduler all exist. In-memory mock repo + MockBrain working | Docs describe tree-sitter etc. that don't exist yet |
| 2 — Single-Agent | Real LLM, validation pipeline, worker isolation, observability, memory persistence | ⬜ Mock LLM only, no real validation pipeline, no memory persistence | CLI + daemon produce end-to-end flow but with mock AI |
| 3 — Semantic Indexing | tree-sitter, symbol resolution, code graphs, impact analysis, semantic locking | ❌ Not started | Full phase ahead |
| 4 — Multi-Agent | Hierarchical agents, agent-to-agent comms, semantic consistency, planning/review agents | ❌ Not started | Full phase ahead |
| 5 — Distributed | NATS, PostgreSQL, distributed workers, tracing, cost-aware scheduling | ❌ Not started | Full phase ahead |

## Milestone Burndown

```
Tasks completed:  35  (daemon 9, cli 9, core 7, client 5, tui 3, gui 2)
Tasks remaining:  12  (active) + 4 (backlog) = 16
Total tracked:    51
```

## Legend

| Icon | Meaning |
|------|---------|
| ✅ done | Implemented and working |
| ⬜ stub | Placeholder exists, no real logic |
| ❌ blocked | Cannot proceed (environment, dependency) |
| ⬜ aspirational | Docs describe future state, not current |
