# Koteli package-by-package refactoring plan

Status: complete  
Audit date: 2026-07-25  
Completion date: 2026-07-26  
Scope: project-level architecture, every workspace package, the disconnected
`semantic` crate, code-writing style, tests, benchmarks, manual checks, and
documentation-to-code comparison  
Change policy: refactoring only; breaking changes are allowed only when they
remove a misleading or unsafe contract and include migration notes, tests, and
documentation

## Progress

- Phase 0 contract fixtures, characterization tests, benchmark harnesses, and
  baseline/current release evidence are complete. See
  `../../docs/quality/phase-12-performance-baseline.md`.
- Phase 1 runtime/scheduler implementation is green on the current Windows
  toolchain and its scheduler/event benchmark comparison is recorded in the
  Phase 0/12 evidence.
- Phase 2 workspace validation and capability-boundary implementation is
  complete on the current Windows toolchain as of 2026-07-25.
- Phase 2 verification: formatting, workspace all-target check, strict Clippy,
  423 workspace tests, and `koteli-gui` check pass. Cargo reports only the
  upstream future-incompatibility notice for `proc-macro-error2 v2.0.1`.
- Unix symlink branches are compiled but still require the normal Unix CI run;
  Windows reparse tests skip only when the host does not grant link creation.
- Phase 3 target-package-skeleton implementation is complete on the current
  Windows toolchain as of 2026-07-25. `koteli-protocol` and `koteli-application`
  are workspace members; infrastructure no longer depends on client, agents no
  longer depends on infrastructure, daemon framing comes from protocol, and
  TUI model/view code has no infrastructure imports.
- Phase 3 verification: the metadata/source dependency check, formatting,
  workspace all-target check, strict Clippy, 429 workspace tests, and
  `koteli-gui` check pass. Cargo reports only the upstream
  future-incompatibility notice for `proc-macro-error2 v2.0.1`.
- Phase 4 shared/protocol decomposition is complete on the current Windows
  toolchain as of 2026-07-25. Focused protocol modules, versions/coded errors,
  core chat ownership, explicit conversions, public-secret removal, fixtures,
  migration docs, and raw-method/import checks are in place.
- Phase 4 verification: formatting, dependency/source rules, workspace
  all-target check, strict Clippy, 443 workspace tests, protocol fixtures, and
  `koteli-gui` check pass. Cargo reports only the upstream
  future-incompatibility notice for `proc-macro-error2 v2.0.1`.
- Phase 5 infrastructure adapter decomposition is complete on the current
  Windows toolchain as of 2026-07-25. Concrete model/repository/tool adapters
  now have cohesive module ownership, production implementations use
  behavior-based names, provider DTOs/secrets stay private, process/provider
  buffers are bounded, and test fakes are test-only.
- Phase 5 verification: formatting, dependency/source rules, workspace
  all-target check, strict Clippy, 452 workspace tests, 113 focused
  infrastructure tests, `koteli-gui` check, and diff hygiene pass. Cargo reports
  only the upstream future-incompatibility notice for
  `proc-macro-error2 v2.0.1`.
- Phase 6 agent behavior decomposition is complete on the current Windows
  toolchain as of 2026-07-25. Application composition, validated immutable
  code-worker construction, reliable coordinator child reconciliation,
  bounded worker context/tools, and one-shot runtime installation are in
  place.
- Phase 6 verification: formatting, dependency/source rules, workspace
  all-target check, strict Clippy, 488 workspace tests, `koteli-gui` check, and
  diff hygiene pass. Cargo reports only the upstream future-incompatibility
  notice for `proc-macro-error2 v2.0.1`.
- Phase 7 daemon application services/controllers is complete on the current
  Windows toolchain as of 2026-07-25.
- Phase 7 verification: formatting, dependency/source rules, workspace
  all-target check, strict Clippy, 504 workspace tests, 55 focused
  application/daemon/client tests, `koteli-gui` check, and diff hygiene pass.
  Cargo reports only the upstream future-incompatibility notice for
  `proc-macro-error2 v2.0.1`.
- Phase 8 typed client/discovery is complete on the current Windows toolchain
  as of 2026-07-26. Complete endpoints, strict typed response interpretation,
  deterministic diagnostic discovery, atomic instance-safe endpoint records,
  and explicit disconnect/gap recovery are in place.
- Phase 8 verification: formatting, dependency/source rules, workspace
  all-target check, strict Clippy, 555 workspace tests, 274 focused
  client/daemon/TUI tests, changed-document link checks, `koteli-gui` check,
  and diff hygiene pass. Cargo reports only the upstream
  future-incompatibility notice for `proc-macro-error2 v2.0.1`.
- Phase 9 CLI command/application separation is complete on the current
  Windows toolchain as of 2026-07-26. Shared local/daemon gateways,
  application-owned bootstrap, one task use case, typed output/exit contracts,
  explicit unsupported behavior, and parser/fake/binary coverage are in place.
- Phase 9 verification: formatting, dependency/source rules, workspace
  all-target check, strict Clippy, 602 workspace tests across 16 suites,
  focused client/CLI tests, binary smoke tests, and diff hygiene pass. Cargo
  reports only the upstream future-incompatibility notice for
  `proc-macro-error2 v2.0.1`.
- Phase 10 TUI reducer, services, persistence, and prototype removal is
  complete on the current Windows toolchain. The reducer/effect seam, grouped
  state ownership, supervised daemon/connection/compaction work, bounded shell
  and cross-package chat delivery, versioned transactional session store,
  legacy fixtures, immutable render snapshots, render/domain separation,
  prototype removal, and the explicit ConPTY terminal matrix are complete.
- Phase 10 checkpoint verification: formatting, dependency/source rules,
  workspace all-target check, strict Clippy, 253 focused TUI tests, 624
  workspace tests across 26 suites, 3 ignored Windows acceptance tests passing
  when explicitly selected, and diff hygiene pass. GUI queue/history work was
  deferred to Phase 11 and is now complete.
- Phase 11 GUI isolation and semantic quarantine is complete on the current
  Windows toolchain as of 2026-07-26. The GUI now has a pure reducer/model,
  fakeable active-client gateway, bounded event/reasoning retention, shared
  text editing, typed disconnect/operation errors, and stale-connect
  rejection. `koteli-semantic` is a non-publishable workspace member whose
  unsupported analysis APIs return explicit errors and have no production
  consumers.
- Phase 11 verification: formatting, dependency/source rules, workspace
  all-target check, strict Clippy, 10 focused GUI tests, 6 semantic tests,
  640 workspace tests across 32 suites with 3 ignored terminal scenarios,
  `koteli-gui` all-target check, and diff hygiene pass. See
  `../../docs/migrations/phase-12-compatibility-release.md`.
- Phase 12 documentation, compatibility, generated dependency/link gates,
  release builds, repeatable benchmarks, and Windows terminal verification
  are complete. The final gate passed formatting, dependency/source rules,
  generated graph freshness, 209 local Markdown links, workspace all-target
  check, strict Clippy, 640 workspace tests across 32 suites, the three
  isolated ConPTY scenarios when explicitly selected, and the GUI check.
  Paired evidence compares commit
  `fb0b4738b914d0acf8aa97910e83a906630371c7` with 0.1.0.

## Executive verdict

The audit found that the project was refactorable, but a broad
package-by-package cleanup was **not safe as a simple sequence of file moves
and style edits**. The completed implementation repaired three correctness
boundaries before the ownership and style work:

1. runtime task state, retry, and dependency behavior;
2. exact proposed-workspace validation and hash-bound commit;
3. the shared capability-aware path/process boundary used by repository and
   interactive tools.

The remaining codebase was then refactored incrementally: characterization
tests and narrow interfaces were established, callers moved behind them, and
old paths were removed in the same phase. This avoided combining
state-machine, wire-protocol, persistence, and UI risks into one rewrite.

The refactoring should not add new product capabilities. Existing incomplete
capabilities must be either made honest and safe or explicitly quarantined.
For example, this plan does not build semantic indexing or a new compaction
system; it makes their current status explicit.

## Inputs and audit confidence

- Planning mode requested: project-level, with documentation comparison.
- Breaking changes: allowed when required for the refactor.
- Input readiness: 85/100. The code and documentation are available, and the
  current build is healthy, but product-level decisions for durable event
  retention and semantic indexing are not documented.
- The `all-plan` designer stage was performed by the primary audit.
- No inspiration or reviewer provider is configured or mounted in this
  workspace. Those stages are unavailable; this document does not invent an
  external review score or approval.

## Baseline that must be preserved

The workspace was green after the existing local edits:

- 371 tests passed.
- strict Clippy passed.
- `koteli-gui` compiled with `cargo check`.

Current size and test distribution:

| Package | Rust files | Lines | Tests | Audit risk |
|---|---:|---:|---:|---|
| `apps/tui` | 79 | 26,228 | 221 | Critical complexity |
| `crates/infrastructure` | 36 | 10,326 | 84 | Critical boundary |
| `crates/core` | 14 | 3,437 | 25 | Critical correctness |
| `apps/kotelid` | 11 | 2,287 | 17 | High |
| `crates/shared` | 9 | 1,949 | 10 | High public-contract risk |
| `apps/gui` | 4 | 1,809 | 0 | High test gap |
| `crates/agents` | 10 | 1,633 | 9 | High coupling |
| `apps/cli` | 12 | 1,486 | 0 | High test gap |
| `crates/client` | 5 | 662 | 5 | High wire risk |
| `crates/semantic` | 5 | 323 | 0 | Prototype, not in workspace |

Existing user changes in the following files are not part of this plan and
must not be discarded:

- `crates/core/src/event.rs`
- `crates/infrastructure/src/llm/http.rs`
- `apps/tui/src/app/chat.rs`
- `apps/tui/src/compaction/mod.rs`
- `apps/tui/src/model/chat/input.rs`
- `apps/tui/src/view/status_bar.rs`
- `apps/tui/src/view/theme.rs`

The pre-existing untracked `.rtk/` directory must also be left alone.

## Audit method

The audit compared:

- workspace manifests and actual crate imports;
- state-machine, scheduler, event, repository, validation, and capability
  paths;
- daemon TCP, HTTP, configuration, bootstrap, status, and subscription paths;
- client transport and discovery behavior;
- CLI self-contained and daemon-backed execution;
- TUI runtime, update, view, chat, compaction, daemon, and session boundaries;
- GUI state, effects, views, and platform code;
- all semantic crate implementations;
- required architecture, task, event, security, testing, self-contained,
  scheduler, project-structure, configuration, and roadmap documentation.

The initial audit was read-only except for this plan. Implementation evidence
added later claims runtime behavior only when observed in code, tests, or the
recorded manual/benchmark gates.

## Architecture findings

### Actual dependency skeleton

The documented dependency direction is not the implemented direction:

```text
shared ───────────────► core
   └──────────────────► client
shared/core/client ───► infrastructure
shared/core/infrastructure ─► agents
shared/core/client/infrastructure/agents ─► cli, kotelid
shared/core/client/infrastructure ─────────► tui
shared/client ─────────────────────────────► gui

semantic ─► shared, but semantic is not a workspace member
```

The most important inversions are:

- `infrastructure` depends on `client` because daemon-agent chat tools create a
  `DaemonClient`;
- `agents` depends on concrete repository and LLM types in `infrastructure`;
- TUI model and view code imports token estimation, thinking animation, and
  tools directly from `infrastructure`;
- `kotelid` depends on `client` to reuse server framing helpers.

This is not merely a diagram problem. It puts provider configuration, daemon
transport, process execution, repository ports, UI behavior, and application
composition into the same lower-layer crate.

### Target dependency skeleton

Use two narrowly justified new crates and keep all other responsibilities in
their natural layer:

```text
                         shared
                     ┌─────┴─────┐
                     ▼           ▼
                    core      protocol
                  ┌──┴──┐        │
                  ▼     ▼        ▼
               agents  infrastructure   client
                  └──────┬───────────────┘
                         ▼
                    application
                         ▼
               cli / kotelid / tui / gui

semantic (workspace member, publish = false, explicitly experimental)
```

Responsibilities:

- `shared`: IDs, small serializable domain value types, errors, and events that
  genuinely cross process/package boundaries.
- `core`: deterministic task/runtime domain and ports such as model,
  repository, validation, workflow, clock, and event journal. No concrete I/O.
- `protocol` (new): versioned RPC DTOs, method identifiers, envelopes, and the
  neutral frame codec used by both server and client.
- `client`: endpoint discovery and the typed daemon client. It depends on
  `protocol`, not the other way around.
- `infrastructure`: filesystem, HTTP provider, process, validation, and storage
  adapters implementing core ports. It does not depend on `client`.
- `agents`: worker/coordinator behavior using core ports. It does not construct
  providers or repositories.
- `application` (new): runtime assembly, profile/provider resolution, use cases,
  tool catalog composition, and adapters that coordinate client,
  infrastructure, and agents.
- executables: process/UI shells. They parse input, call application/client
  services, render output, and own no domain state.

Dependency rules must be checked from `cargo metadata` in CI. A diagram in a
document is not an enforceable boundary.

## Package audit

### `crates/shared`

Keep:

- strongly typed IDs;
- small task/event/context value types;
- Serde defaults that intentionally support compatible reads.

Refactor:

- `protocol.rs` is 826 lines and combines chat DTOs, RPC envelopes, task/status
  results, subscriptions, provider health, and agent profiles;
- RPC methods are duplicated raw strings in client and daemon;
- external chat messages overlap with infrastructure LLM conversation models;
- some status DTOs carry process-local configuration fields that are hidden
  with `skip_serializing`, making the type serve incompatible purposes.

Gate:

- split the wire types without changing serialized JSON first;
- add golden JSON fixtures before moving a public type;
- re-export old Rust paths for one migration release where practical.

### `crates/core`

Strengths:

- deterministic types are mostly independent of concrete providers;
- cancellation cleanup and task locking have direct tests;
- task, event, workflow, and validation ports already exist in partial form.

Correctness defects:

- retry exhaustion tries `Running -> RetryExhausted`, while the state machine
  only permits `Retry -> RetryExhausted`; the transition error is ignored;
- a task with dependencies is stored as `Pending` but is never enqueued when
  those dependencies complete;
- DAG edge/cycle errors are discarded by `Scheduler::enqueue`;
- `domain_limits` is stored but never enforced and `Task` has no defined domain
  field;
- priority aging is computed only when a task is enqueued;
- runtime state mutation depends on a lossy broadcast receiver and silently
  ignores `RecvError::Lagged`;
- task completion is applied before publishing `TaskCompleted`, then attempted
  again in the event handler;
- runtime task and agent maps are exposed as mutable
  `Arc<RwLock<HashMap<...>>>` values;
- `EventBus::subscribe(agent_id)` ignores the ID, while pattern registration is
  not used by production subscribers;
- the in-memory event log is an unbounded `Vec`;
- duration, complexity, and deadline budget claims are not enforced in the
  runtime.

Direction:

- make the runtime the single writer of task/scheduler state;
- deliver worker outcomes over a reliable internal channel;
- treat broadcast events as observation, never as the mechanism that makes
  correctness transitions happen;
- make invalid task graphs and invalid transitions typed submission failures;
- remove the dormant domain-limit API until a domain model exists rather than
  retaining a misleading no-op.

### `crates/infrastructure`

Strengths:

- filesystem paths in `FilesystemRepository` receive substantially more
  defensive validation than paths in the chat tools;
- content/tree/snapshot stores and transactional recovery paths have useful
  tests;
- provider adapters share error and usage types;
- capability proposal authorization is tested.

Critical defects:

- workers write to a `WorkspaceRepository` overlay, but
  `CommandValidationPipeline` runs Cargo in the original repository path. It
  can approve the unchanged base tree instead of the proposed code;
- `WorkspaceRepository::snapshot` and `diff` delegate to the base and do not
  represent a complete overlay view;
- `ReadFile` and `WriteFile` build paths with `root.join(user_path)` without a
  shared traversal/symlink boundary;
- `RunCommand` accepts an arbitrary workdir and invokes a shell directly;
- `per_agent_tools` accepts `allow_command` but ignores it;
- the "Security" validator is a small forbidden-substring check, not the
  vulnerability scan described by documentation;
- missing Cargo checks are represented as passing rather than explicitly
  skipped or unavailable;
- `Repository` and `SamplingBackend` ports live beside their concrete adapters;
- chat tools include daemon/application orchestration, causing the
  `infrastructure -> client` dependency;
- `MockWorkflowDriver` is the production transactional workflow implementation;
  the name and ownership are misleading;
- the LLM model is duplicated across core/shared/protocol and infrastructure,
  with conversion logic in `chat.rs`.

Direction:

- validate an exact materialized workspace and commit those exact bytes only
  after validation;
- introduce one canonical project-path resolver used by every file and process
  adapter;
- separate core ports, production adapters, and test fakes;
- move daemon-agent tool composition to the application layer;
- rename production implementations according to behavior, not test history.

### `crates/agents`

Strengths:

- worker submodules already separate backend/context/change concerns;
- tool-loop exhaustion and out-of-scope writes have tests;
- the worker captures modifications from its private overlay.

Audit-baseline problems (the Phase 10 status block above records which items
have since been resolved):

- `AppBehaviorFactory` creates behavior, resolves profiles and secrets,
  constructs/caches providers, tracks health, owns runtime channels, and wires
  repositories;
- worker public types depend directly on infrastructure repository and LLM
  abstractions;
- provider configuration and secret lookup belong at the application
  composition boundary;
- multi-file coordinator behavior depends on runtime events whose delivery can
  lag;
- the generic name `WorkerAgent` hides that execution currently requires
  writable file scope.

Direction:

- keep a specifically named code worker and coordinator in this crate;
- inject core ports and an immutable `WorkerContext`;
- move provider/cache/health/bootstrap concerns to `application`;
- do not add a new general knowledge worker as part of this refactor;
- reject unsupported non-file tasks with a typed error instead of presenting
  the current code worker as general-purpose.

### `apps/kotelid`

Phase 7 result:

- application configuration, provider health, runtime bootstrap, and typed
  task/agent/chat/event/status services now live under
  `crates/application/src/daemon`;
- TCP connection lifecycle, typed dispatch, chat streaming, response mapping,
  and connection-local subscriptions are separate controller modules;
- TCP and HTTP task/status operations use the same typed application services
  and coherent runtime snapshots;
- cursor replay, live de-duplication, lag recovery, and terminal retention gaps
  use one application-owned stream contract;
- provider status and configuration diagnostics redact credentials;
- HTTP is documented and implemented as an always-on loopback listener;
- server listeners and connection tasks have bounded graceful joins followed by
  abort-and-join cleanup; runtime shutdown is explicitly requested and joined,
  with abort-on-drop as the final fallback;
- endpoint cleanup removes only files that still identify the stopping daemon.

Remaining boundary:

- transport clients still need Phase 8 endpoint identity, strict response
  matching, and centralized discovery compatibility;
- CLI self-contained composition remains Phase 9 work.

### `crates/client`

Strengths:

- frame-size limits are enforced before allocation;
- endpoint fallback and handshake timeout have tests;
- event subscriptions use a dedicated connection.

Problems:

- the client stores only a port, so a client opened with an arbitrary host
  reconnects subscriptions to hardcoded `127.0.0.1`;
- request matching silently discards mismatched frames instead of reporting a
  protocol violation;
- streaming similarly discards unrelated responses;
- `send_frame_tcp` and `send_frame_raw` only wrap `send_frame`;
- method names are duplicated strings;
- discovery writes endpoint files directly rather than with an atomic,
  recoverable replace;
- discovery intentionally uses user-wide endpoint state, contradicting the
  self-contained documentation;
- the endpoint file does not express enough connection identity for robust
  diagnostics.

Direction:

- retain a full typed `DaemonEndpoint`;
- make response-ID mismatch explicit on the single-request connection model;
- use protocol-owned method and frame types;
- keep discovery policy in one testable component;
- remove zero-value wrappers.

### `apps/cli`

Strengths:

- command modules exist and output concerns are partially separated;
- chat defaults to the offline mock provider;
- connected and self-contained task modes both exist.

Problems:

- there are no CLI tests;
- `commands/task.rs` is 615 lines and mixes parsing, daemon calls,
  self-contained runtime setup, event rendering, and waiting;
- daemon and CLI bootstrap/provider/config resolution can drift;
- some documented commands remain placeholders;
- errors, exit codes, and output formats are not protected by snapshots.

Direction:

- use the same application bootstrap/config resolver as `kotelid`;
- split task use cases from terminal rendering;
- test commands through fake gateways and process-level smoke tests;
- preserve the existing command set and aliases; do not add commands here.

### `apps/tui`

Strengths:

- it has the largest useful test suite;
- update, view, model, daemon, session, and shell directories provide a partial
  separation;
- live agent graph rendering is implemented;
- compaction persistence archives removed messages before moving the logical
  head.

Problems:

- `App` and especially `ChatModel` remain broad mutable aggregates;
- `ChatModel` owns input editing, render geometry/cache, provider/session
  state, telemetry, confirmations, tool execution, notifications, and
  background handles;
- `app/chat.rs`, `view/chat.rs`, `view/chat/overlays.rs`, and several model
  modules mix orchestration with presentation;
- render/update code polls async receivers and owns task lifecycle indirectly;
- unbounded channels exist in daemon/chat paths;
- root-level `allow(dead_code, unused_*)` hides prototype code;
- `PipelineOrchestrator` and most compaction algorithms have no production call
  site; the real session path calls `llm_extract` plus a local fallback
  directly;
- persistence sometimes swallows index/write errors;
- message append and index update are separate operations, and compaction can
  append replacements before a failed index update;
- the temporary-index rename needs a tested cross-platform replace contract;
- synchronous filesystem work occurs on the UI path;
- model and view modules import concrete infrastructure helpers;
- background tasks are frequently detached without a common cancellation
  owner.

Direction:

- introduce a pure reducer/effect boundary;
- split domain state from render-only state;
- place daemon, session, shell, and compaction I/O behind services;
- version and transactionally migrate session storage;
- remove unwired compaction prototypes from the production crate rather than
  wiring them as a new feature;
- eliminate the blanket lint allowances after prototype removal.

### `apps/gui`

Strengths:

- small surface;
- task list/detail/submit and daemon subscription paths exist;
- Windows-specific console support is present and the crate currently checks
  successfully on Windows.

Problems:

- there are no tests;
- `App` mixes UI state, client connection, event forwarding, task operations,
  form editing, and rendering;
- `do_submit_inner` opens a newly auto-discovered client instead of using the
  endpoint/client selected by manual connection;
- events are forwarded over an unbounded channel and accumulated in an
  unbounded vector;
- repeated connection and key-entry code obscures errors;
- several task operations ignore daemon errors;
- platform claims in docs conflict with actual Windows code.

Direction:

- extract a pure GUI model/reducer and daemon gateway;
- make every action use the active endpoint;
- bound event history and expose errors in state;
- unit-test the reducer/gateway independently of GPUI, then keep a small render
  shell.

### `crates/semantic`

Current behavior:

- parser methods return source copies;
- queries and impact analysis return empty results;
- cache serialization returns empty content;
- the crate is not a workspace member and has no tests.

Direction:

- do not complete semantic indexing in a refactor;
- add the crate to the workspace with `publish = false`;
- label it experimental in code and docs;
- replace false-success stubs with explicit unsupported errors;
- add contract tests proving it cannot be mistaken for a working index;
- keep production packages from depending on it.

## Documentation-to-code comparison

Each discrepancy is classified so implementation work is not confused with
copy editing.

| Document claim | Implementation evidence | Classification | Resolution |
|---|---|---|---|
| clients are stateless shells | TUI owns sessions, learnings, theme, shell and chat state; CLI can run a local runtime | Documentation defect | Say daemon owns batch runtime state; clients own presentation/session state |
| dependency direction is strict | infrastructure imports client; agents and TUI import infrastructure directly | Both | Enforce target graph in Phase 3, then regenerate docs |
| semantic is part of the crate stack | crate is outside workspace and returns empty/stub values | Both | Quarantine as experimental |
| repository has `delete_file`, `apply`, `file_exists`, and `list_files` | actual trait has `exists`, `glob`, `propose_change`, `diff`, and no listed methods | Documentation defect | Generate API list from actual public traits |
| HTTP is optional | daemon starts HTTP unconditionally | Documentation defect | Document always-on loopback behavior unless a separate product change adds a switch |
| mock provider is the daemon default and all config fields are optional | daemon resolution requires `llm_provider` | Both | Canonicalize default to `mock` |
| feature flags select storage/queue/providers | manifest defines none of the documented flags | Documentation defect | Remove aspirational TOML from current-architecture docs |
| task kinds are an enum | task kind is a runtime `String` | Documentation defect | Update task model |
| pending dependency tasks become runnable | runtime never enqueues them after dependency completion | Implementation defect | Phase 1 regression test and fix |
| scheduler performs topological planning, critical-path analysis, locks, domain limits, and deadlock detection | only a queue, DAG checks, global concurrency, and fixed enqueue score exist; DAG errors and domain limit are ignored | Both | Implement only required dependency ordering/aging; mark advanced planning future |
| priority documentation | task docs say 0 is highest; scheduler docs describe 201–255 as critical | Documentation defect | Choose and document 0 as highest, matching code/public API |
| all task budgets are enforced | duration, complexity, and deadline are not runtime gates | Implementation defect | Phase 1 defines and tests enforceable fields; remove fields that lack semantics |
| validation checks proposed code before merge | Cargo runs in base repository, not overlay | Implementation defect | Phase 2 exact-workspace validation |
| event delivery is at least once and events are not lost | Tokio broadcast reports lag; runtime ignores lag; slow TCP clients are dropped | Both | Internal reliable outcomes plus explicit observable stream gaps |
| event schema has a version | no envelope/event version exists | Implementation defect | Phase 4 versioned protocol with compatibility fixtures |
| event subscription patterns drive agents | pattern registry has no production consumer | Both | Remove dead pattern API or wire only after a real use case; this plan removes it |
| append-only event sourcing supports replay/rollback | log is unbounded process memory and disappears on restart | Documentation defect | Call it an in-memory observation journal; durable sourcing is future |
| capabilities are enforced at repository, runtime, network, and execution layers | repository wrapper exists; network/process policy does not; chat file/process tools bypass it | Implementation defect | Phase 2 path/process boundary |
| agents never receive raw shell access | `RunCommand` invokes `cmd /C` or `sh -c` | Documentation defect and security gap | Document confirmed shell execution and enforce explicit command capability/root |
| multi-file transitions are crash-atomic | sequential renames have recovery on returned errors, but a process crash can leave an interrupted transaction | Both | Add transaction manifest/recovery tests or state the weaker guarantee |
| zero platform guards | GUI has `cfg(windows)` and TUI has Windows dependencies/behavior | Documentation defect | Document platform adapters |
| no system-level state | client/daemon read and write a user-wide endpoint file | Documentation defect | Document exact platform paths and cleanup policy |
| no provider/config is required to run daemon | daemon currently requires a provider | Both | Use mock default |
| validation tests use no subprocesses | command validation probes and runs Cargo | Documentation defect | Separate pure unit tests from subprocess integration tests |
| test strategy covers every deterministic component | CLI, GUI, and semantic have zero tests; scheduler scenarios are absent | Implementation defect | Per-package gates below |
| Phase 0 foundation is complete | dependency scheduling, retry exhaustion, budget enforcement, and validation isolation are incomplete | Roadmap defect | Reopen foundation correctness until Phases 1–2 pass |
| TUI graph is not built | `Mode::Graph`, graph model, event handling, and renderer exist | Roadmap defect | Mark implemented and state remaining limitations |
| GUI is macOS/Linux-only or blocked on Windows | Windows subsystem/console code exists and Windows check passes | Documentation defect | Report only platforms continuously checked in CI |
| smart compaction pipeline is production behavior | actual chat session path uses split + LLM extraction + local fallback; most pipeline modules are uncalled | Documentation/prototype defect | Document the wired path and remove production dead code |

Required documents to update in the final phase:

- `README.md`
- `dev/status.md`, `dev/progress.md`, and any active task tracker
- `docs/architecture/architecture.md`
- `docs/architecture/project-structure.md`
- `docs/architecture/configuration.md`
- `docs/architecture/smart-compaction.md`
- `docs/core/task-system.md`
- `docs/core/scheduler.md`
- `docs/core/event-system.md`
- `docs/core/security-model.md`
- `docs/core/repository-model.md`
- `docs/core/consistency-model.md`
- `docs/quality/testing-strategy.md`
- `docs/operations/self-contained.md`
- `docs/operations/semantic-indexing.md`
- `docs/vision/roadmap.md`

Docs must label statements as one of `Current`, `Experimental`, or `Future`.
Required/current architecture pages may not describe future behavior in the
present tense.

## Code-writing standard for the refactor

These are review rules, not a demand to split files at arbitrary line counts.

### Responsibility and API shape

- One module should have one reason to change.
- A file over roughly 500 production lines or a function over roughly 80 lines
  triggers a cohesion review, not an automatic split.
- Public APIs return domain snapshots or handles, not mutable lock containers.
- `serde_json::Value` is allowed at the frame boundary only. Controllers
  deserialize immediately into typed inputs.
- Core/application ports live above adapters. A package may not define a port
  only to make its own concrete implementation callable.
- UI render functions receive prepared view data and do not perform I/O,
  reconnect clients, poll network streams, or mutate persistence.

### State and errors

- Every task state transition returns and propagates a typed result.
- No `let _ =` for state transitions, durable writes, protocol sends, or
  shutdown joins.
- `unwrap_or_default` must not turn serialization, config, status, or
  persistence failure into plausible empty data.
- `anyhow` is acceptable at executable boundaries. Reusable packages expose
  typed errors with stable categories and sources.
- `Skipped` is distinct from `Passed` for validation.
- Retriable versus terminal errors are explicit data, not inferred from error
  strings.

### Async and concurrency

- The runtime is the single writer of runtime state.
- Spawned tasks have an owner, cancellation path, and observed join result.
- Channels are bounded unless a documented upper bound exists outside the
  channel.
- Locks are not held across network, subprocess, or unrelated awaited work.
- Multi-field status is captured in one snapshot operation.
- Broadcast lag is handled explicitly; it cannot drive core state mutation.

### I/O and security

- All project-relative paths pass through one resolver that rejects absolute
  paths, parent traversal, repository-internal storage, and symlink/reparse
  escapes.
- Process workdirs pass through the same resolver.
- Shell execution requires an explicit execute capability and confirmation
  policy; read-only is not treated as non-destructive shell access.
- Secrets are redacted at logging/DTO boundaries and never stored in public
  profile DTOs.
- Durable replacements use a tested temporary-file, flush, sync, replace, and
  recovery sequence for Windows, macOS, and Linux.

### Serialization and compatibility

- RPC methods are typed identifiers with one canonical string representation.
- Protocol fixtures protect field names, enum representations, defaults, and
  unknown-field behavior.
- Persisted formats have a schema version and migration tests.
- Adding an optional field is preferred to changing/removing a wire field.
- Old Rust paths are temporarily re-exported when that avoids needless source
  breakage.

### Lints and comments

- No crate-root blanket `allow(dead_code, unused_*)`.
- Narrow lint exceptions include a reason and the smallest possible scope.
- Comments explain invariants and trade-offs, not a history that names no
  longer match.
- Production types may not retain `Mock` names.
- Logs use structured fields for task, agent, provider, endpoint, and path.

## Refactoring phases

Each phase can contain multiple small pull requests. Every pull request must be
green and leave only one supported execution path.

### Phase 0 — Contract freeze and safety characterization

Goal: make later movement measurable and prevent known unsafe behavior from
being normalized as a golden contract.

Status: complete on the current Windows toolchain as of 2026-07-26. Fixtures,
characterization tests, Criterion harnesses, baseline/current measurements,
coverage, binary sizes, daemon memory, and reproduction commands are recorded
in
[`phase-12-performance-baseline.md`](../../docs/quality/phase-12-performance-baseline.md).

Work:

1. Record the exact baseline commands, package counts, binary sizes, and
   benchmark machine/toolchain.
2. Add golden protocol fixtures for every RPC request, success, typed error,
   stream delta, subscription event, and status response.
3. Add CLI help/output/exit-code snapshots.
4. Add persisted TUI session fixtures for empty, active, compacted, legacy, and
   interrupted-write cases.
5. Add regression tests describing intended behavior for:
   - retry exhaustion;
   - dependency release and dependency failure;
   - invalid/cyclic DAG submission;
   - runtime broadcast lag;
   - overlay validation;
   - file path traversal, absolute paths, and symlink/reparse escapes;
   - command workdir escape and execute permission;
   - non-loopback client subscriptions;
   - GUI submission after manual connection;
   - session index/message partial failure.
6. Establish benchmark harnesses for scheduler selection, event publication,
   protocol encode/decode, repository snapshot/commit/rollback, session
   load/append/compaction, TUI markdown wrapping, and compaction helpers.
7. Mark current/experimental/future status at the top of misleading required
   docs as an interim warning; full rewriting waits for Phase 12.

Acceptance:

- existing green baseline remains green;
- golden fixtures are committed and readable;
- known-defect tests are either fixed in the same safety PR or explicitly
  ignored with a linked Phase 1/2 issue and a reason; no test blesses unsafe
  behavior;
- benchmark output is stored as a baseline, without optimization work.

### Phase 1 — Core runtime and scheduler correctness

Goal: one authoritative, deterministic task lifecycle independent of lossy
observation events.

Status: complete on the current Windows toolchain as of 2026-07-25. Reliable
outcomes, typed transitions/submission failures, bounded observation history,
dependency release/failure, retry exhaustion, cancellation, shutdown,
deadline, and budget behavior are directly tested.

Slices:

1. Introduce `RuntimeHandle` with command/query messages and immutable
   `RuntimeSnapshot`; migrate daemon/CLI reads off public maps.
2. Add a reliable bounded worker-outcome channel. Apply outcomes directly in
   the runtime loop, then publish observation events.
3. Centralize transition methods for submit, start, pass, merge, fail, retry,
   exhaust, suspend, resume, cancel, and dependency cascade.
4. Make completion idempotence explicit and remove the duplicate transition
   path.
5. Make scheduler enqueue fallible. Validate missing dependencies,
   self-dependencies, duplicates, and cycles before accepting a task.
6. Move satisfied pending tasks to queued on dependency completion. On terminal
   dependency failure/cancellation, move dependents to a defined terminal
   blocked/cancelled outcome.
7. Recompute aging when choosing work so queued tasks cannot starve.
8. Remove `domain_limits` until `Task` has a real domain contract.
9. Define budget behavior:
   - model request/token cap;
   - runtime wall-clock timeout;
   - retry count;
   - deadline handling.
   Remove or deprecate `complexity_limit` if it remains unmeasurable.
10. Replace the dead event pattern registry with the actual public subscription
    filter model.
11. Put event history behind an `EventJournal` interface. The initial in-memory
    journal has explicit retention and returns a history-gap error when replay
    starts before retained history.

Acceptance:

- transition table tests cover every allowed and forbidden edge;
- retry-exhausted tasks cannot remain `Running`;
- dependent tasks run exactly once after all dependencies merge;
- invalid graphs are rejected without partial scheduler mutation;
- a lagged observation subscriber cannot change runtime correctness;
- cancellation and shutdown leave no worker/mailbox/task registry leaks;
- core property tests generate task graphs and transition sequences;
- scheduler/event benchmarks show no unexplained regression over 10%.

Breaking migration:

- replace direct `tasks_arc`/`running_agents_arc` access with
  `RuntimeHandle::snapshot/query`;
- remove `Scheduler::set_domain_limit`; document global concurrency as the only
  current limit;
- return a typed error from enqueue/submit;
- version event replay cursor/gap behavior.

### Phase 2 — Exact workspace validation and capability boundary

Goal: validate and commit the same bytes while ensuring every interactive and
worker I/O path has the same project boundary.

Status: complete on the current Windows toolchain as of 2026-07-25. See
the [consolidated 0.1.0 migration guide](../../docs/migrations/phase-12-compatibility-release.md).

Slices:

1. Move `Repository` and validation/workflow ports to core.
2. Define a `WorkspaceView` that overlays create/modify/delete operations and
   can be materialized to an isolated directory.
3. Run validation commands in that materialized view, never in the unchanged
   base repository.
4. Hash the validated content and require commit to use the same hashes.
5. Represent validation as `Passed`, `Failed`, or `Skipped`; a required missing
   tool fails closed for a real repository.
6. Rename the substring check to an honest policy check. Do not call it a
   vulnerability scan.
7. Introduce one `ProjectPathResolver` and migrate repository tools, chat
   read/write/search/grep, learnings, and process workdirs.
8. Introduce `ProcessRunner` plus `CommandPolicy`; honor execute permission and
   keep confirmation separate from authorization.
9. Add cross-platform traversal, symlink, reparse-point, reserved `.koteli/store`,
   oversized file, and command-workdir tests.
10. Add fault injection around multi-file commit/rollback. Either implement a
    transaction manifest recovered on repository open or weaken the documented
    crash-atomic claim. The recommended implementation is manifest recovery.

Acceptance:

- a deliberately broken overlay fails `cargo check` even when the base tree is
  valid;
- a valid overlay passes and the committed hashes equal the validated hashes;
- validation failure leaves the base tree unchanged;
- no chat or worker tool can access outside the canonical project root;
- read-only/no-execute profiles do not receive write/process tools;
- interrupted repository transactions are recovered or reported without
  silently presenting a partial state.

Breaking migration:

- validation callers provide a workspace view rather than only a list of
  changes and a base path;
- process tools require a capability/policy object;
- validation consumers handle `Skipped`.

### Phase 3 — Enforce the target package skeleton

Goal: establish dependency direction before deeper package-local cleanup.

Status: complete on the current Windows toolchain as of 2026-07-25. See
the [consolidated 0.1.0 migration guide](../../docs/migrations/phase-12-compatibility-release.md).

Work:

1. Create `koteli-protocol` for wire DTOs, method IDs, and frame codec.
2. Create `koteli-application` for use cases, configuration resolution, runtime
   assembly, tool composition, provider/profile resolution, and health.
3. Move canonical model conversation/request/response ports into core; keep
   provider JSON DTOs private to infrastructure.
4. Make agents depend on core/shared ports, not infrastructure.
5. Move daemon-agent client tools out of infrastructure into application.
6. Make server and client use protocol framing independently.
7. Constrain UI imports: model/view code depends on local/application
   interfaces; concrete adapters are constructed only in app composition.
8. Add a CI dependency rule generated from `cargo metadata`.

Acceptance:

- `koteli-infrastructure` has no dependency on `koteli-client` or
  `koteli-protocol` unless implementing a specifically approved protocol adapter;
- `koteli-agents` has no dependency on `koteli-infrastructure`;
- `koteli-core` depends only on `koteli-shared` and general-purpose libraries;
- `kotelid` no longer imports framing from `koteli-client`;
- all protocol fixtures remain byte/JSON compatible.

### Phase 4 — Shared and protocol decomposition

Goal: small, versioned public contracts with no domain/transport duplication.

Status: complete on the current Windows toolchain as of 2026-07-25. See
the consolidated 0.1.0 migration guide in
`docs/migrations/phase-12-compatibility-release.md`.

Work:

1. Split protocol modules into envelope, method, task, chat, status,
   subscription, provider, and profile DTOs.
2. Add typed `RpcMethod` with the existing string spellings.
3. Add an envelope protocol version and optional stable error code while
   retaining old decoder support for one migration release.
4. Separate process-local provider configuration from public provider status.
5. Use one internal core conversation model. Convert only at protocol/provider
   adapter boundaries.
6. Keep compatibility re-exports from `koteli_shared::protocol` temporarily.
7. Add compile-fail/API tests for prohibited secret-bearing DTOs.

Acceptance:

- every old fixture decodes;
- new encoding does not rename or remove existing fields except the documented
  secret-bearing status/profile fields that cannot safely remain public;
- unknown optional fields are tolerated;
- credentials cannot serialize in status/profile results;
- no raw RPC method string exists outside the protocol method module or a
  golden fixture.

### Phase 5 — Infrastructure adapter decomposition

Goal: cohesive adapters with explicit failure and resource behavior.

Status: implementation complete on the current Windows toolchain as of
2026-07-25. See
`docs/migrations/phase-12-compatibility-release.md`. Performance comparison
remains part of the open Phase 0/final compatibility baseline.

Work:

1. Organize into `repository`, `model`, `validation`, `process`, `tools`, and
   `test_support`.
2. Keep filesystem/content/tree/snapshot adapters separate from core repository
   ports.
3. Rename `MockWorkflowDriver` to `TransactionalWorkflowDriver`; keep mocks only
   in test support.
4. Split provider registry/configuration from HTTP request/response mechanics.
5. Centralize provider error parsing, retry metadata, usage accounting, and
   secret redaction.
6. Remove transport/application chat tools and redundant wrapper functions.
7. Add bounded output handling for subprocess and HTTP streaming paths.
8. Add property/fault tests for repository store corruption, transaction
   recovery, provider response variants, cancellation, and timeout.

Acceptance:

- no production type is named `Mock`;
- adapter modules implement core ports without exposing provider-specific DTOs;
- subprocess and HTTP buffers have documented limits;
- repository and model adapter benchmarks remain within the recorded envelope;
- test fakes are available without being selectable accidentally in production
  composition.

### Phase 6 — Agent behavior decomposition

Goal: agents express behavior and depend only on stable ports.

Status: complete on the current Windows toolchain as of 2026-07-25. See
the consolidated 0.1.0 migration guide in
`docs/migrations/phase-12-compatibility-release.md`.

Work:

1. Replace `AppBehaviorFactory` with:
   - application-owned profile/provider resolver;
   - application-owned backend cache/health tracker;
   - agent-owned `CodeBehaviorFactory`;
   - immutable `WorkerContext`.
2. Inject repository workspace, model backend, tool catalog, budget, prompt,
   clock, and event sink explicitly.
3. Keep context preparation, tool loop, and change extraction as separate
   tested services.
4. Rename `WorkerAgent` to `CodeWorkerAgent` unless it is genuinely generalized
   in a separately approved feature.
5. Make coordinator child completion use reliable runtime queries/outcomes,
   not assumptions about lossless observation events.
6. Test multi-file decomposition, child failure/cancel, parent shutdown,
   capability propagation, and provider failure.

Acceptance:

- agents crate has no provider environment lookup, API key resolution, concrete
  filesystem type, or daemon client;
- code worker accepts only a complete, validated context;
- unsupported task shapes fail with a typed error;
- coordinator cannot hang because an observation event was dropped.

### Phase 7 — Daemon application services and controllers

Goal: a daemon whose transport surfaces are thin adapters over the same use
cases.

Status: complete on the current Windows toolchain as of 2026-07-25. See
the consolidated 0.1.0 migration guide in
`docs/migrations/phase-12-compatibility-release.md`.

Work:

1. Replace `DaemonState` mutable fields with application services and immutable
   snapshots.
2. Split TCP connection lifecycle, typed dispatch, chat streaming,
   subscriptions, and response mapping.
3. Make TCP and HTTP task/status operations call the same typed service.
4. Standardize event gap behavior:
   - report the last delivered cursor;
   - emit/return an explicit gap;
   - require the client to resync snapshots;
   - never silently continue as though delivery were complete.
5. Make subscriber registry lock time independent of socket writes.
6. Standardize provider default to `mock`, config precedence, malformed-config
   failure, and status reporting through application config.
7. Join/abort every owned server task during graceful shutdown and test stale
   endpoint cleanup.
8. Document HTTP as always-on loopback unless a separate product decision
   changes it.

Acceptance:

- one controller conformance suite runs against TCP and HTTP use cases;
- malformed input has stable error category/code;
- slow subscribers cannot block runtime or other subscribers;
- status is a coherent snapshot;
- Ctrl-C shutdown joins runtime/server tasks and conditionally removes only its
  own endpoint files;
- no credential appears in frames, logs, or status fixtures.

### Phase 8 — Typed client and discovery

Goal: strict, endpoint-correct daemon communication.

Status: complete on the current Windows toolchain as of 2026-07-26. See
the consolidated 0.1.0 migration guide in
`docs/migrations/phase-12-compatibility-release.md`.

Work:

1. Store `DaemonEndpoint` including host/address and port.
2. Use that endpoint for request, stream, and subscription connections.
3. Treat unexpected response IDs/types as protocol errors on the current
   single-flight connection model.
4. Replace raw method strings with typed protocol calls.
5. Remove `send_frame_tcp` and `send_frame_raw`.
6. Add explicit event gap/reconnect/resync behavior.
7. Make endpoint file writes atomic and include enough identity for diagnostics
   while retaining compatibility reads.
8. Test stale project and user endpoints, non-loopback endpoints, malformed
   frames, mismatched IDs, oversized frames, disconnects, and old endpoint
   files.

Acceptance:

- a client connected to a non-loopback host subscribes to that same host;
- no frame is silently discarded;
- discovery order and user-wide state are documented and tested;
- old endpoint files continue to load during the migration window.

### Phase 9 — CLI command/application separation

Goal: tested terminal adapters with no duplicated runtime assembly.

Status: **complete (2026-07-26)**. See
the [consolidated 0.1.0 migration guide](../../docs/migrations/phase-12-compatibility-release.md).

Work:

1. Use application config and bootstrap for self-contained mode.
2. Define task/chat/status gateways implemented by local application services
   and daemon client adapters.
3. Split task argument mapping, execution, waiting, and rendering.
4. Make output formats and exit codes explicit.
5. Replace placeholder success behavior with clear unsupported errors, without
   adding the planned feature.
6. Add parser/help snapshots, fake-gateway unit tests, and binary smoke tests.

Acceptance:

- CLI and daemon resolve the same config identically;
- connected and self-contained task flows share the same use-case tests;
- all commands have success, invalid-input, unavailable-daemon, and internal
  error coverage;
- existing command names/options remain or have documented aliases and
  migration text.

### Phase 10 — TUI reducer, services, persistence, and prototype removal

Goal: preserve the mature TUI behavior while making state/effects testable and
bounded.

Status: complete on the current Windows toolchain as of 2026-07-26. See
the [consolidated 0.1.0 migration guide](../../docs/migrations/phase-12-compatibility-release.md).

Slices:

1. Introduce `Action -> reducer -> Effect` flow.
2. Split `AppState` into connection, task/graph, chat workspace, session,
   overlay, shell, and render-only state.
3. Move geometry, cached lines, selection windows, and animation frames out of
   chat domain state.
4. Put daemon, session, shell, tool, and compaction I/O behind owned services.
5. Replace detached/unbounded background work with a task supervisor and
   bounded channels.
6. Version session/index/message/compaction formats. Implement transactional
   append/index updates, startup recovery, and fixture migrations.
7. Keep the production compaction path:
   whole-turn split, token estimate, LLM summary, shrink check, structured local
   fallback, archive, and transactional persist.
8. Delete or move out of the production crate the uncalled orchestrator,
   crusher, LTSC/LZW, CCR, auto-tune, offload, progressive, skeleton, and router
   prototypes. Do not wire them as a feature during refactoring.
9. Split large views by component and pass immutable view models.
10. Remove crate-root dead/unused lint allowances.
11. Eliminate infrastructure imports from model/view modules.

Acceptance:

- current keybindings, graph behavior, chat profiles, confirmation flow, shell
  behavior, and theme output have snapshots/tests;
- reducer tests require no terminal or daemon;
- session fixtures migrate without losing messages, usage, telemetry, compact
  head, or archived raw history;
- interrupted persistence recovers deterministically on Windows;
- leaving a chat tab or exiting cancels its owned background work;
- queues and retained UI histories have limits;
- production TUI contains no uncalled compaction subsystem.

Manual gate:

- connect/disconnect/reconnect;
- task list/detail/create/cancel/retry;
- graph navigation and live node updates;
- chat send/stream/interrupt/tool confirmation;
- session create/resume/search/delete;
- manual and automatic compaction;
- shell open/input/resize/exit;
- terminal resize, theme selection, and clean terminal restoration.

Signed off on Windows on 2026-07-26 by
`apps/tui/tests/terminal_acceptance.rs`: three ignored ConPTY scenarios cover
the matrix with isolated mock/control providers, real `kotelid` discovery and
reconnect, manual and automatic compaction, and alternate-screen restoration.
Run `cargo build -p kotelid` followed by
`cargo test -p koteli --test terminal_acceptance -- --ignored --nocapture
--test-threads=1`.

### Phase 11 — GUI isolation and semantic quarantine

Goal: close the two zero-test package gaps without expanding product scope.

Status: complete on the current Windows toolchain as of 2026-07-26. See
the [consolidated 0.1.0 migration guide](../../docs/migrations/phase-12-compatibility-release.md).

GUI work:

1. Extract pure model/actions/effects and a daemon gateway.
2. Use the active endpoint/client for every operation.
3. Bound event forwarding and retained event history.
4. Reuse input components instead of manual repeated key mutation.
5. Surface task and connection errors in model state.
6. Add reducer/gateway tests and a small GPUI compile/smoke test.

Semantic work:

1. Add it to the workspace with `publish = false`.
2. Mark every module experimental.
3. Return explicit `Unsupported`/`NotImplemented` errors instead of empty
   success.
4. Add tests for those contracts.
5. Keep it disconnected from production.

Acceptance:

- manual endpoint submission uses the manual endpoint;
- GUI event memory is bounded and disconnects are visible;
- GUI pure behavior has tests on all CI platforms where it compiles;
- semantic cannot return a false empty "analysis succeeded" result;
- no roadmap item is implemented as part of this phase.

Completed on Windows on 2026-07-26. The acceptance items are covered by the
explicit-endpoint gateway test, bounded reducer/event tests, disconnect/error
state tests, semantic unsupported-contract tests, and dependency-source
enforcement. See
the [consolidated 0.1.0 migration guide](../../docs/migrations/phase-12-compatibility-release.md).

### Phase 12 — Documentation, compatibility release, and final verification

Goal: make the repository, generated diagrams, docs, migration guide, and
release evidence agree.

Status: complete on the current Windows toolchain as of 2026-07-26. See
[`phase-12-compatibility-release.md`](../../docs/migrations/phase-12-compatibility-release.md)
and the
[`Phase 0/12 performance evidence`](../../docs/quality/phase-12-performance-baseline.md).

Work:

1. Rewrite the documents listed above from the final code.
2. Generate/verify the crate dependency graph from `cargo metadata`.
3. Publish a migration guide covering Rust API paths, runtime handle, validation
   API, protocol version, endpoint file, config default, and session schema.
4. Update `CHANGELOG.md` and version according to the chosen compatibility
   release.
5. Run the complete test/lint/build/benchmark/manual matrix.
6. Search for stale old type paths, raw methods, `MockWorkflowDriver`, blanket
   allows, undocumented `cfg`, and aspirational present-tense claims.
7. Compare final benchmark/binary/memory results with Phase 0.

Acceptance:

- no required/current doc contains a known false claim;
- current versus future behavior is visually explicit;
- old wire and persisted fixtures either migrate or fail with a clear
  unsupported-version message;
- all global gates pass;
- all benchmark regressions above 10% are explained and accepted, fixed, or
  rolled back;
- final manual checklist is signed with platform/toolchain information.

Completed on Windows on 2026-07-26. Required/current documentation now carries
explicit Current, Experimental, Partial, or Future status; the workspace
dependency graph is generated from Cargo metadata; the consolidated 0.1.0
migration guide and first repeatable performance/binary baseline are recorded.
All global gates, 640 workspace tests across 32 suites, four benchmark groups,
the release workspace build, and three serial hermetic ConPTY scenarios pass.
The missing pre-refactor measurement artifact is documented rather than
inventing a regression comparison. See
[`phase-12-compatibility-release.md`](../../docs/migrations/phase-12-compatibility-release.md).

## Global verification gates

Run on every phase:

```text
cargo fmt --all -- --check
cargo check --workspace --all-targets
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
cargo check -p koteli-gui
```

Additional required suites:

- protocol golden compatibility;
- CLI parser/help/output snapshots;
- runtime graph/state property tests;
- repository/validation integration and fault-injection tests;
- path/capability security tests on Windows and Unix;
- daemon/client TCP and HTTP conformance tests;
- TUI reducer/session migration tests;
- GUI pure-model tests;
- semantic unsupported-contract tests;
- documentation link and dependency-graph checks.

Coverage policy:

- record line/branch coverage in Phase 0;
- do not impose a vanity global percentage;
- each changed behavior requires direct success and failure coverage;
- CLI, GUI, and semantic may not remain at zero tests;
- core state transitions, path resolver, wire compatibility, and session
  migrations require exhaustive/table-driven coverage.

Performance policy:

- compare distributions, not one timing sample;
- investigate a median or p95 regression above 10%;
- no unbounded growth test may show linear retained memory after consumers
  disconnect or history reaches its configured limit;
- optimization beyond restoring a regression is out of scope for this
  refactor.

## Breaking-change and migration policy

Breaking changes are permitted, but not casual.

A break is justified only if at least one is true:

- the old API exposes mutable state that defeats invariants;
- the old contract silently reports unsafe/incorrect success;
- preserving it would retain a dependency inversion;
- the old wire/persistence behavior cannot express a required error or version;
- the symbol is a proven uncalled prototype.

Every break must include:

1. a failing test or architectural rule that demonstrates why it is needed;
2. a migration mapping in the same phase;
3. compatibility reads or re-exports where they do not preserve the defect;
4. a clear error for unsupported old data/protocol;
5. documentation and changelog updates;
6. one full green phase before removing the compatibility bridge.

Specific migration rules:

- Rust paths: deprecated re-export for one migration release where safe.
- RPC: versioned envelope, old decoder during the migration release, golden
  fixtures for both.
- endpoint files: read old and new; write new atomically.
- TUI sessions: back up before first migration; fixture-tested, idempotent
  migration; never rewrite raw archives destructively.
- config: accept old keys with warnings; canonicalize provider default to mock.
- CLI: retain aliases for renamed options for one release when there is no
  safety reason to reject them.

## Risk register

| Risk | Likelihood | Impact | Primary mitigation | Gate |
|---|---|---|---|---|
| proposed code is not what validation checks | High | Critical | materialized workspace + hash binding | Phase 2 overlay integration test |
| task remains running or dependent task never runs | High | Critical | single-writer runtime and transition table | Phase 1 state/graph tests |
| chat tool escapes project root | High | Critical | canonical resolver and process policy | Phase 2 cross-platform security tests |
| event lag loses a correctness transition | Medium | Critical | reliable internal outcome channel | Phase 1 lag test |
| protocol refactor breaks old clients | Medium | High | golden fixtures, versioned dual read | Phase 4 compatibility suite |
| session refactor loses chat history | Medium | Critical | backup, transactional migration, recovery | Phase 10 fixture/fault tests |
| package moves create a long-lived dual path | High | High | branch-by-abstraction and remove old path in same slice | dependency and call-site search |
| provider behavior drifts between CLI and daemon | High | High | shared application bootstrap | Phase 7/9 config conformance |
| filesystem "atomic" behavior differs on Windows | Medium | High | platform replace/recovery implementation and CI | Phase 2/10 Windows fault tests |
| GUI remains untestable behind GPUI | Medium | Medium | pure reducer/gateway extraction | Phase 11 unit tests |
| semantic stub is accidentally treated as working | Medium | High | explicit unsupported errors, no production dependency | Phase 11 contract tests |
| style cleanup changes behavior without evidence | Medium | Medium | characterization first, small slices, snapshots | every phase |

## Definition of done

The refactor is complete only when:

- the enforced dependency graph matches the target skeleton;
- runtime correctness does not depend on broadcast delivery;
- task graph, retry, cancellation, timeout, and budget behavior is tested and
  documented;
- validation executes against and commits the exact proposed workspace;
- all file/process paths share one capability-aware project boundary;
- shared/protocol modules have narrow ownership and versioned fixtures;
- agents do not construct infrastructure;
- daemon controllers do not expose runtime locks;
- client connections retain their full endpoint and reject protocol mismatch;
- CLI, GUI, and semantic have meaningful tests;
- TUI state/effects/persistence are separated and uncalled compaction
  prototypes are absent from production;
- no production type is misleadingly named `Mock`;
- required docs describe current behavior accurately;
- tests, strict lint, all-target checks, GUI check, benchmarks, security tests,
  migration tests, and manual checks pass;
- breaking changes have a migration guide and compatibility evidence.

## Recommended first implementation slice

Start with Phase 0 fixtures plus the smallest Phase 1 runtime slice:

1. add retry-exhaustion and dependency-release regression tests;
2. add the reliable worker-outcome channel;
3. make the runtime apply each outcome exactly once;
4. make transitions typed and non-ignored;
5. keep the public event stream observational.

Do not begin TUI file splitting, protocol movement, or naming cleanup before
that slice is green. It establishes the invariant on which every daemon and UI
refactor depends.
