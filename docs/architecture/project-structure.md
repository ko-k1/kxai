---
title: Project structure
tags: [project, structure, crates, layout, dependencies]
related: [architecture.md, configuration.md, ../migrations/phase-12-compatibility-release.md]
glossary: [Project Structure, Dependency Direction, SamplingBackend, DaemonClient]
priority: required
reading_order: 3
---

# Project structure

Status: **Current** as of 2026-11-12.

This page describes the checked-in workspace. Future distributed workers,
storage backends, persisted or resolved semantic indexing, and feature flags
are not presented as current structure.

## Workspace packages

```text
koteli/
├── crates/
│   ├── shared/          cross-process/domain value types, IDs, errors, events
│   ├── core/            deterministic runtime domain and ports
│   ├── protocol/        RPC method IDs and neutral frame codec
│   ├── client/          daemon client and endpoint discovery
│   ├── graph/           pure agent graph model: kept by the daemon, drawn by the TUI and GUI
│   ├── infrastructure/  filesystem, model, process, validation adapters
│   ├── agents/          worker and coordinator behavior
│   ├── application/     provider/agent/tool composition
│   └── semantic/        pure syntactic code graph (tree-sitter)
├── apps/
│   ├── cli/             `koteli-cli` terminal commands and self-contained assembly
│   ├── kotelid/         daemon TCP and loopback HTTP servers
│   ├── tui/             `koteli` ratatui task/chat/session client
│   └── gui/             GPUI agent-chat and task client
└── scripts/
    ├── check_dependency_boundaries.py   CI: layer and symbol boundaries
    ├── generate_dependency_graph.py     CI: docs/generated/crate-dependencies.md
    ├── check_markdown_links.py          CI: repository-local links and the headings they name
    ├── check_docs.py                    CI: docs/ page skeleton and Status labels, the generated docs/INDEX.md, dev/gaps.md against the labels, the code's lists against their pages
    ├── check_agent_files.py             CI: agent instructions (AGENTS.md, .agents/)
    ├── tests/                           CI: tests for the check scripts and the self-improvement loop
    ├── measure_daemon_memory.ps1        manual: daemon memory baseline (Windows)
    └── seed_tui_markdown_session.py     manual: seed a TUI session for markdown rendering checks
```

## Enforced dependency direction

The authoritative direct workspace dependency table and diagram are generated
from `cargo metadata` in
[Workspace crate dependencies](../generated/crate-dependencies.md). Regenerate
that artifact after manifest changes and verify it is current with:

```text
python scripts/generate_dependency_graph.py --check
```

Executables are composition roots and may depend on application, client, and
concrete adapters. Their model and view modules should still depend on local
state or application/core interfaces rather than constructing adapters.

CI runs `scripts/check_dependency_boundaries.py`. It reads `cargo metadata` and
also checks the symbol-level boundaries that manifests cannot express:

- every package, executables included, declares the layers it may compose,
  and only production edges count (a dev-only edge is a test concern);
- executables do not implement system-owned ports such as `Repository`;
- infrastructure does not import client or protocol;
- agents do not import infrastructure;
- agents do not resolve provider credentials/backends or use removed Phase 6
  factory/worker symbols;
- daemon framing comes from protocol rather than client;
- wire DTOs are not reintroduced under `crates/shared`;
- TUI model/view code does not import infrastructure;
- TUI model/update/view code performs no production filesystem I/O;
- TUI views do not import session persistence or shell runtime types;
- TUI domain models do not own frame caches, geometry, or hover state;
- chat/event channels are bounded;
- GUI model/reducer code is GPUI- and runtime-independent;
- GUI task operations use the active client gateway rather than importing
  `koteli-client` in `app.rs`;
- `koteli-semantic` has no workspace dependency, only `koteli-application`
  depends on it, and its sources use no `std::fs`, `std::net`,
  `std::process`, or `tokio`;
- `koteli-graph` depends only on `koteli-shared` and `koteli-protocol`, and
  its sources use no I/O, async runtime, or UI toolkit (`gpui`, `ratatui`,
  `crossterm`).

## Package responsibilities

### `crates/shared`

Owns values that genuinely cross package or process boundaries:

- strongly typed identifiers;
- task/event/context/capability values;
- the agent lifecycle states (`lifecycle.rs`);
- shared error categories;
- the `.koteli` directory layout, including the daemon endpoint path that the
  daemon writes and clients read.

It does not own runtime behavior, concrete I/O, or wire DTOs; daemon protocol
contracts belong to `koteli-protocol`.

### `crates/core`

Owns deterministic domain behavior and ports:

```text
agent.rs       behavior/lifecycle ports
audit.rs       security decisions recorded on the event bus
authority.rs   an agent's role and typed grants, compiled from its plan
chat.rs        chat loop contracts
event.rs       observation bus and journal
execution/     durable execution: lifecycle, snapshots, checkpoints, task
               records, the usage log, and their store ports
handoff.rs, staging.rs
               files a parent handed to sub-tasks, and their staged changes
memory/        MemoryLayer/MemoryStore ports (trait only, no implementation)
message.rs     shared message values
model/         provider-neutral sampling conversation and context preparation
repository.rs  Repository port and worker overlay
runtime/       single-writer runtime and RuntimeHandle (lifecycle/submit/
               cancel/outcome/dispatch)
scheduler.rs   ready-queue and dependency scheduling
snapshot_pins.rs
               stable per-turn reads for task workers
task.rs        state transitions and dependency graph
task_risk.rs, task_complexity.rs, task_policy.rs, execution_plan.rs,
reference_coupling.rs, re_evaluation.rs
               adaptive orchestration: risk, complexity score and tier,
               execution mode, the compiled plan, coupling, re-planning
review.rs, dispute.rs, verification.rs, completion_gate.rs, state_delta.rs
               the independent review and its disputes, the verification
               state, the human gate, and the deltas a delegating chat hears
tool*.rs       tool contracts and deterministic tool loop
usage.rs, cost_report.rs
               per-attempt model usage and cost per task
validation.rs  validation port and result semantics
workflow.rs    validation/commit workflow port
```

Core has no provider, filesystem, client, protocol, daemon, or executable
dependency. Its `model::Message` is also exported as `tool::ChatMessage`; there
is no second transport-owned conversation model inside core.

### `crates/protocol`

Owns transport-neutral daemon protocol mechanics:

```text
error.rs   frame/JSON/I/O error categories
frame.rs   bounded four-byte-length-prefixed JSON codec
method.rs  typed RpcMethod and stable wire spellings
agent.rs, agent_loop.rs, auth.rs, chat.rs, envelope.rs, graph.rs,
profile.rs, provider.rs, status.rs, subscription.rs, task.rs, workspace.rs
           focused DTO definitions
task_stats.rs
           statistics computed over a task list (`koteli-cli task stats`)
```

This crate defines the wire DTOs; it does not forward them. They are declared
here and reuse `koteli-shared` IDs, events, errors, and context telemetry
through the existing one-way `protocol -> shared` edge. `koteli-shared` owns no
transport types, so a base-crate change cannot alter the wire format. A source
check rejects reintroducing a protocol module under `crates/shared`.

### `crates/client`

Owns daemon endpoint discovery and typed TCP client operations:

```text
client.rs        typed RPC/chat/subscription entry points
connection.rs    private strict request/response framing checks
discovery.rs     project/user/default candidates; reads endpoint records
subscription.rs  cursor checkpoints, reconnect, gap handling, and close
error.rs         transport, discovery, and protocol-violation errors
```

The client retains a complete `DaemonEndpoint`; all additional sockets reuse
its host and port. Framing remains owned by `koteli-protocol`, so there is no
public or private client `transport.rs` compatibility layer and server code
never depends on client mechanics.

The client only reads endpoint records; `kotelid` writes them. The two halves
agree through `koteli_shared::config_dir` for the path and `koteli-protocol`
for the record, so the daemon needs no dependency on the client. Reading is
the lenient half (legacy records resolve, malformed ones are diagnostics);
writing is the strict half (only complete current-schema records persist).

### `crates/infrastructure`

Implements core ports using concrete resources:

```text
model/         sampling/chat adapters, provider construction, bounded HTTP
repository/    in-memory/filesystem/working-tree adapters and
               content-addressed stores
tools/         project-scoped file, search, and structured-process adapters
agent_profiles.rs profile/prompt loading with size limits
event_journal.rs, secret_mask.rs
               the file-backed event journal and the masking before it
checkpoint_store.rs, execution_store.rs, task_record_store.rs,
usage_log.rs, undo_journal.rs
               file-backed stores under ~/.koteli/runtime/<project-hash>/
process.rs, process/
               command policy and execution; the OCI and PTY runners
project_path.rs canonical project path resolver
validation.rs  materialized-workspace Cargo validation
workflow.rs    transactional validation/commit adapter
test_support/  cfg(test)-only fakes and fault fixtures
```

Provider-neutral model types and repository/validation/workflow ports are
owned by core. Infrastructure exposes concrete adapters; provider wire DTOs
and credentials remain private to `model`.

### `crates/agents`

Owns behavior, not composition:

```text
ask_human.rs         the worker's `ask_human` tool (asks its delegating human)
check_change.rs      the worker's `check_change` tool
coordinator.rs       one child task per plan step, reconciled from snapshots
repository_tools.rs  repository-port-backed worker tools
task_shape.rs        shared file-context validation for worker and coordinator
worker/              validated context, factory, clock, prompt, observation,
                     deterministic change extraction, steering, and the
                     `spawn_subtask` and `dispute_review` tools
```

The crate accepts core ports and does not resolve provider environment
variables, instantiate filesystem repositories, or create daemon clients.

### `crates/application`

Owns cross-layer composition:

```text
agent/
  profile_resolver.rs named-profile selection and typed unknown-profile errors
  backend_registry.rs provider construction, cache, and profile health
  repository_scope.rs workspace capabilities and explicit tool catalog
  factory.rs          ApplicationBehaviorFactory behavior routing
  policy_gateway.rs   the routing policy's question to a model about coupling
  plan_log.rs         compiled plans, kept for the delegation report
  reviewer.rs         the independent review of risky changes
  resumes.rs          resuming an interrupted worker from its checkpoint
  spend.rs            what attempts spent, for profile budgets
atomic_file.rs       whole-file replacement for derived state
chat_undo.rs         undo records for daemon chat turns
chat_tools/          the interactive workspace runtime: one transactional tool
                     catalog whose repository adapter callers pick by intent
                     (`ChatWorkspaceStore`) instead of injecting a port, and
                     whose agent-ignore policy it loads itself
code_graph/          the daemon's per-project code index (`CodeGraphService`)
                     and the find_symbol/find_references/call_graph/
                     module_graph tools
daemon/
  application.rs     immutable task/agent/chat/event/status facade
  config.rs          file/override resolution and startup validation
  bootstrap.rs       runtime/provider/repository ownership
  error.rs           typed daemon errors
  events.rs          cursor replay, lag recovery, and terminal gaps
  tasks.rs           typed task use cases and validation
  agents.rs          typed running-agent use cases
  chat.rs            provider-neutral chat use cases
  chat/              the daemon-owned agent turn and `run_coding_task`
  graph.rs           the daemon's agent graph
  usage.rs           cost per task over the usage log
  provider_health.rs provider readiness tracking
project_context/       repository traversal, path containment, and the
                       byte-bounded file/directory reads an interactive client
                       attaches to a turn; returns plain entries and
                       attachments so no UI type crosses the boundary
protocol_conversion.rs explicit wire/core chat conversion boundary
workspace.rs           task-scoped transactional workspaces (`workspace.*`)
```

`ApplicationBehaviorFactory` owns routing and one-shot runtime installation.
It delegates code-worker construction to the agent-owned
`CodeBehaviorFactory`; provider lookup and concrete repository/capability
composition remain application concerns.

`DaemonApplication` exposes transport-independent services rather than
runtime locks or mutable maps. `DaemonRuntime` owns the runtime task and
provides explicit shutdown/join behavior with abort-on-drop as a final
fallback.

## Executable boundaries

- `apps/cli` is a library-backed terminal adapter. `main.rs` owns process
  concerns; `gateway/` adapts typed daemon and local application services;
  command modules orchestrate use cases; `output/format.rs` owns deterministic
  text/JSON contracts. Self-contained composition delegates to
  application-owned config/bootstrap.
- `apps/kotelid` owns thin TCP/HTTP controllers, listener/connection
  supervision, endpoint-file lifetime (`endpoint/file.rs` publishes and
  conditionally removes the record), and rendering the bundled dashboard.
  Runtime bootstrap and daemon use cases come from `koteli-application`; TCP
  framing comes directly from `koteli-protocol`. `koteli-client` is a
  dev-dependency only, for round-trip tests against the real client.
- `apps/tui` separates `app` composition/I/O, `model` state, `update`
  actions/reducer/effects, `session` persistence, owned `daemon`/`shell`
  services, and `view` rendering. `RenderState` owns transcript caches and
  frame geometry; views consume immutable session catalogs and shell
  snapshots. Repository mention traversal, attachment reads, configuration,
  and session mutation are application-side: `app/project_context.rs` only
  ranks and labels what `koteli_application::project_context` returns, so the
  TUI carries no `koteli-infrastructure` dependency.
- `apps/gui` is a client-facing GPUI executable with a pure model/reducer and
  an active-client daemon gateway. Agent turns run in the daemon
  (`chat_agent.start`); the GUI composes no agent or provider.

## Graph package

`crates/graph` is the agent graph the daemon keeps and the Rust clients draw
([ADR-0012](../adr/0012-sessions-own-orchestration.md)): agent nodes built
from the daemon's `AgentNode*` and task-end events (`AgentGraph::apply`),
the chat sessions the task list names, which cards a view shows and where
each hangs, and the tree placement in abstract slots (`tree_slots`). It is
pure; each client keeps its own selection, canvas geometry, and panes. Its
consumers are `koteli-application` (the daemon's graph), the TUI, and the
GUI. See [Node graph](../operations/node-graph.md).

## Semantic package

`crates/semantic` is a pure library: tree-sitter extraction of Rust
definitions and call sites, and a `CodeIndex` that answers lookups,
references, and call trees with each edge's provenance. It takes file
contents from its caller and never reads the filesystem. The daemon's
`code_graph` service in `koteli-application` is its only consumer. See
[Semantic indexing](../operations/semantic-indexing.md) and
[ADR-0007](../adr/0007-syntactic-code-graph.md).

## Verification

The package skeleton is checked with:

```text
python scripts/check_dependency_boundaries.py
cargo check --workspace --all-targets
```

See the [0.1.0 compatibility migration guide](../migrations/phase-12-compatibility-release.md)
for the consolidated package, protocol, adapter, agent, daemon, client, CLI,
TUI, GUI, endpoint, configuration, and session migration contract. The
per-phase guides (Phases 2–11) were retired after the 0.1.0 sign-off.

## Related documents

- [Architecture](architecture.md)
- [Configuration](configuration.md)
- [Phase 12 compatibility release migration](../migrations/phase-12-compatibility-release.md)
