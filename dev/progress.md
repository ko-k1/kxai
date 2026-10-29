---
title: Project Progress
last_updated: 2026-10-28
---

# Project Progress

## Overview — New Direction: AI Orchestration Cluster

The project has shifted from "AI-assisted software development" to **general-purpose AI orchestration**. Key changes:

- **Chat-first UX**: `koteli` without arguments opens chat. CLI commands remain for power users.
- **Open task types**: `TaskKind` enum replaced with `String`. AI determines kind from context.
- **Node graph visualization**: New docs for live agent orchestration graph (TUI-first).
- **Any knowledge work**: Not just code. Research, OSINT, writing, analysis, creative work.

## By Work Stream

### Core Library (80%)

| Component | Status | Notes |
|-----------|--------|-------|
| `koteli-shared` — protocol, types, IDs | ✅ done | TaskKind replaced with String |
| `koteli-core` — EventBus, Runtime, Scheduler | ✅ done | Task lifecycle, command dispatch, event sourcing |
| `koteli-protocol` — versioned daemon contract | ✅ done | Focused DTO modules, typed methods, bounded neutral framing, compatibility fixtures |
| `koteli-client` — DaemonClient, EventStream | ✅ done | Typed RPCs, strict private framing, complete endpoint retention, diagnostic discovery, checkpoints/resync |
| `koteli-agents` — code worker/coordinator | ✅ done | `CodeWorkerAgent` consumes a validated immutable context; `CoordinatorAgent` reconciles child runtime snapshots |
| `koteli-application` — composition | ✅ done | Profiles/providers, repository scope, behavior routing, daemon config/bootstrap, and typed daemon services |
| `crates/semantic` — syntactic code graph | ✅ done | tree-sitter extraction of Rust definitions and calls, `CodeIndex` with edge provenance; consumed only by `koteli-application`'s code-graph service (ADR-0007) |
| `koteli-infrastructure` — model/repository/process adapters | ✅ done | Transactional filesystem repository, verified content-addressed stores, capability enforcement, bounded provider/process adapters, and focused fault suites |

### Daemon — kotelid (80%)

| Component | Status | Notes |
|-----------|--------|-------|
| TCP listener + connection handler | ✅ done | Split-stream lifecycle with typed `RpcMethod` dispatch over `DaemonApplication` |
| Task submission via RPC | ⛔ removed | ADR-0012: only agents create tasks; the old `submit_task` answers with guidance for one release |
| Task list / status / agent list RPCs | ✅ done | Shared typed application services and coherent runtime snapshot |
| Cursor subscriptions | ✅ done | Connection-owned streams replay retained history and emit explicit terminal gaps |
| Event filtering | ✅ done | Application converts all/task/agent protocol filters once |
| Cancel/retry via TCP | ✅ done | Sends real CancelTask / re-submit |
| Cancel/retry via HTTP | ✅ done | Sends real CancelTask / re-submit |
| SSE event stream | ✅ done | Global cursor IDs, replay, `Last-Event-ID`, and explicit gap/resync |
| SPA dashboard | ✅ done | Dark theme, task list + detail, per-session agent graph |
| Real LLM agent execution | ✅ done | `CodeWorkerAgent` receives the profile-resolved `SamplingBackend`; the `mock` selector uses `OfflineBackend` |
| Config loading | ✅ done | Application-owned strict TOML, CLI precedence, `.env`, offline `mock` default |
| Endpoint discovery | ✅ done | Atomic diagnostic project/user records, legacy reads, precedence/fallback diagnostics, instance-safe cleanup |
| Shutdown ownership | ✅ done | TCP/HTTP/runtime tasks have graceful and abort-and-join deadlines; code-index builds stop between files |
| Daemon-owned chat turns | ✅ done | CLI and TUI turns run in the daemon, one turn per conversation at a time (ADR-0005) |
| Chat delegation (`run_coding_task`) | ✅ done | Turns granted write + bash hand scoped changes to the task pipeline and get the outcome back (ADR-0006) |
| Code graph for chat | ✅ done | `find_symbol`, `find_references`, `call_graph` over a tree-sitter index, warmed at daemon start (ADR-0007) |
| Worker code map | ✅ done | Workers get a ≤16 KiB map of their files' callers/callees; creation waits ≤1 s for the index (ADR-0008) |
| Web tools | ✅ done | `web_search` and `web_fetch` for chat turns granted `web` |
| HTTP origin guard | ✅ done | Non-loopback `Host` or foreign `Origin` refused with 403; no CORS headers |
| Client authentication | ✅ done | Per-start token in `~/.koteli/auth/<port>.token`; TCP `authenticate` first, HTTP bearer or session cookie via `koteli dashboard` (ADR-0009) |
| Worker graph tools | ✅ done | Workers granted `read` query the code graph over their private overlay |
| Background start + health | ✅ done | `kotelid --daemonize`, token-free `GET /healthz`, graceful `SIGTERM` on Unix |
| OpenAPI document | ✅ done | `apps/kotelid/web/openapi.json`, served at `/api/openapi.json`, kept equal to the routes by a test |

### CLI — koteli (90%)

| Component | Status | Notes |
|-----------|--------|-------|
| `koteli` (default — opens chat) | ✅ done | No args opens interactive chat with mock provider |
| `task create` | ⛔ removed | ADR-0012; old invocations print guidance and exit 2 for one release |
| `ask` | ✅ done | One daemon chat turn in a new session for scripts; reports the tasks it delegated and exits 5 when one failed |
| `chat` (explicit) | ✅ done | Interactive readline session with tool calls |
| `start` (daemon mode) | ✅ done | Loop with heartbeat + ctrl-c |
| `task list` / `status` / `cancel` / `retry` | ✅ done | Typed gateway operations with validated IDs and text/JSON output |
| `config` / `trace` / `log` / `metrics` | ✅ done | Strict config, typed status, text or JSON/NDJSON |
| `agent list` / `kill` | ✅ done | Typed daemon operations |
| `agent inspect` | ✅ done | Card and timeline from the daemon's graph (`graph.node`), text or JSON |
| CLI contract tests | ✅ done | Parser/help snapshot, fake gateways, config conformance, binary smoke tests, stable exit codes |

### TUI — koteli (85%)

| Component | Status | Notes |
|-----------|--------|-------|
| State and update ownership | ✅ done | Connection/task/chat/session/overlay/shell/render state plus pure reducer/effect tests |
| Daemon connect + subscribe | ✅ done | Bounded owned service; task, event, and chat paths retain the complete endpoint |
| Task list view | ✅ done | Table with ID/desc/kind/state/created |
| Task detail view | ✅ done | Info pane + 100-event log |
| Chat mode | ✅ done | Conversation pane + collapsible tool log |
| Node graph view | ✅ done | Per-session graph from the daemon's snapshot, rooted at the chat turn (`/graph`, Ctrl+G) |
| Keyboard navigation | ✅ done | j/k, Enter, Esc, r, c, t, q |
| Submit form | ⛔ removed | ADR-0012: only agents create tasks |
| Session persistence | ✅ done | Versioned index/messages/archives, transactional append/compaction, Windows startup recovery |
| Shell service | ✅ done | Bounded input and retained/joined PTY workers |
| Auto-refresh | ✅ done | 5-second typed service command |
| Chat/render boundaries | ✅ done | Bounded 256-event/64-stream delivery, render-owned caches/geometry, immutable session and shell snapshots |
| Chat turns in the daemon | ✅ done | `TurnLauncher` seam; production re-attaches a dropped stream from the oldest cursor |
| Phase 10 terminal gate | ✅ done | The three Windows ConPTY scenarios start on chat and pass again (2026-09-23); updating them surfaced and fixed two regressions (new-file tasks, chat context window) |

### Documentation (refactor scope complete)

| Component | Status | Notes |
|-----------|--------|-------|
| Vision | ✅ rewritten | Broadened from software dev to general AI orchestration |
| Roadmap | ✅ rewritten | New phases: Foundation → Chat-First → Node Graph → Tools → Orchestration |
| Future Directions | ✅ rewritten | Swarm patterns, recursive agents, negotiation, CRDT |
| Node Graph | ✅ updated | TUI renderer current; web and GUI renderers explicitly Future |
| Implementation Gaps | ✅ new | Comprehensive gaps analysis doc (`dev/gaps.md`) |
| README | ✅ updated | New tagline, chat-first positioning |
| Architecture | ✅ updated | Previously synced |
| Interaction Model | ✅ updated | Previously synced |
| Project Structure | ✅ updated | Previously synced |
| Configuration | ✅ updated | Previously synced |
| dev/ files | ✅ updated | Progress, status, tasks, gaps |
| Semantic World design | ✅ new | `docs/semantic/` (Future) and ADR-0010; architecture page maps it onto the runtime |

### Package refactor phases

| Phase | Status | Evidence |
|---|---|---|
| 7 — Daemon application services/controllers | ✅ complete | Shared typed services, thin TCP/HTTP controllers, owned shutdown, 504-test gate |
| 8 — Typed client and discovery | ✅ complete | Complete endpoints, strict framing, atomic discovery records, reconnect/resync coverage, 555-test workspace gate; consolidated in `docs/migrations/phase-12-compatibility-release.md` |
| 9 — CLI command/application separation | ✅ complete | Shared local/daemon gateways, one task flow, application bootstrap, text/JSON contracts, stable exits, 602-test gate; consolidated in `docs/migrations/phase-12-compatibility-release.md` |
| 10 — TUI reducer/services/persistence | ✅ complete | Reducer/effects, owned bounded services, transactional sessions, render/domain separation, prototype removal, and explicit Windows terminal matrix pass; consolidated in `docs/migrations/phase-12-compatibility-release.md` |
| 11 — GUI isolation/semantic quarantine | ✅ complete | Pure GUI reducer, active-client gateway, bounded history/forwarding, visible failures, 10 GUI tests, and explicit semantic unsupported contracts; consolidated in `docs/migrations/phase-12-compatibility-release.md` |
| 12 — Documentation/compatibility verification | ✅ complete | Generated dependency graph, consolidated 0.1.0 migration, local-link gate, repeatable benchmarks, release sizes, and signed Windows verification; see `docs/migrations/phase-12-compatibility-release.md` |

## Phase Completion (New Roadmap)

See [docs/vision/roadmap.md](../docs/vision/roadmap.md) for the new phased plan.

| Phase | Status | Description |
|-------|--------|-------------|
| 0 — Foundation | ✅ Complete | Task system, event bus, agent lifecycle, LLM backends, chat |
| 1 — Chat-First | ✅ Complete | TaskKind → String, chat default, chat-driven task delegation with live progress, web tools, agent generalization, and `data_analyze` |
| 2 — Node Graph | ✅ Complete | TUI, web, and GUI graphs per session from a daemon-owned graph |
| 3 — General Tools | 🔶 Partial | `web_search`/`web_fetch`, `data_analyze` summaries + text (Vega/SVG) charts, and `transform_content`/`generate_document` recipes, `describe_image`/`create_image`, and `[[command_tool]]` plugins done; email and calendar integrations pending |
| 4 — Orchestration | 🔶 Partial | Adaptive orchestration (ADR-0013) slices and bounded recursive spawning with `[orchestration]` limits done; negotiation and persistent memory pending |

## Known Gaps

> See [`gaps.md`](gaps.md) for a comprehensive analysis of all gaps between
> aspirational docs and current implementation.

1. **No rate limiting** — kotelid TCP/HTTP handlers have no request throttling
2. **Agent graph is volatile** — the daemon's graph and undo records are not
   persisted across a restart
3. **Undo is TUI-only and volatile** — `/undo` takes back daemon turns, but the
   CLI and GUI have none, and records do not survive a daemon restart
4. **General-purpose worker absent** — the implemented `CodeWorkerAgent` is
   intentionally file-scoped; non-code worker behavior remains future product
   work
