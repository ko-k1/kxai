---
title: Testing Strategy
tags: [testing, quality, ci, validation]
related: [../core/workflow.md, ../agents/agent-model.md, ../vision/roadmap.md]
glossary: [Testing Strategy, Mock LLM, Validation Pipeline, CI Pipeline, Integration Test]
priority: required
reading_order: 7
---

# Testing Strategy

Status: **Current — repository policy** as of 2026-12-25.

## Design Principle

Two levels: **deterministic core and adapters** (runtime, scheduler,
repositories, validation, process policy, protocol, controllers — exact
unit/integration assertions) and **model integration** (provider wire behavior
via local HTTP fixtures and test-only sampling fakes; real-provider output
quality is never a deterministic CI assertion). Production `OfflineBackend`
gives deterministic offline operation; scripted/error fakes live under
`#[cfg(test)]` or `test_support` and are unreachable from production
composition.

## Testing Levels

### Level 1: Unit Tests (Deterministic Core)

| Component | What to Test |
|-----------|-------------|
| Task system | State transitions, dependency resolution, priority ordering |
| Event bus | Cursor ordering, bounded retention, replay races, recoverable lag, terminal gaps |
| Agent runtime | Lifecycle (spawn → ready → complete → destroy), mailbox delivery |
| Code worker | Context validation, permission-specific tools/context, limits, cancellation, provider failure, deterministic changes |
| Coordinator | Multi-file decomposition, child ownership/outcomes, sibling cleanup, parent shutdown, capacity yielding |
| Repository | Read/write/snapshot/commit/rollback correctness, isolation |
| Scheduler | Priority/aging selection, DAG validation, dependency release/failure, global concurrency |
| Validation pipeline | Each check in isolation, pass/fail logic |
| Capability enforcement | Allow/deny across resource patterns |
| Protocol | Versioned fixtures, frame limits, typed methods, coded errors |
| Daemon client/discovery | Endpoint retention, candidate order/diagnostics, strict response IDs/types, reconnect checkpoints, legacy endpoint files |
| Provider adapters | Wire variants, retry metadata, idle/size limits, redaction |
| Daemon controllers | TCP/HTTP conformance, stable error mapping, SSE/TCP cursors, shutdown ownership |

### Level 2: Integration Tests (Test-Only Sampling Fakes)

Tests inject a core `SamplingBackend`; programmable fakes (e.g. a scripted
response queue) are behavior-named and test-only. Agent tests build complete
`CodeWorkerInput` via `CodeBehaviorFactory` (malformed shapes fail at
construction, never as half-built agents); coordinator tests use runtime query
snapshots and deliberately omit observation events to prove broadcast loss
cannot strand a parent.

Daemon tests bootstrap the offline runtime, run TCP and HTTP against one
facade, compare typed results, force lag past journal retention, and hold
connections open through shutdown — asserting subscription counts return to
zero and every supervised task terminates on deadline. Client fixtures bind
real local listeners (including `127.0.0.2`) and prove endpoint preservation
across request/chat/subscribe/reconnect/resume, deterministic discovery
policies, frame-violation fixtures, and atomic instance-safe `daemon.json`
writes that still decode legacy files.

Covered scenarios: dispatch→execute→validate→merge; hard and retry-exhausted
failures; model/wall-clock budget failure; missing/duplicate/self/cyclic
dependencies rejected without partial mutation; exactly-once release on
dependency success and cascade on terminal failure; out-of-scope path
rejection; global concurrency under parallel tasks; lag repaired or reported
as terminal gap; exact proposed bytes materialized and hash-bound. Model/human
escalation, semantic-conflict arbitration, resource domains, and deadlock
detection are not current integration contracts.

The validation corpus (`crates/infrastructure/tests/validation_corpus.rs`)
runs the real `CommandValidationPipeline` with real cargo on a fixture crate
with no dependencies, so it builds offline in seconds. Each scenario pins a
`TypeCheck` and `Tests` verdict: a valid change, a compile error, a failing
unit test, a deleted test file, a renamed module, a module deleted while still
declared, and a build script change. The last four would pass or fail wrongly
if a build reused stale files or outputs, so any faster validation path must
keep every verdict. `-- --nocapture` prints each check's duration.

### Linked tests

A unit test proves a function; a linked test proves the functions are wired
to each other along a user's path. `apps/cli/tests/end_to_end/` (I-082 S1)
runs the real `kotelid` and `koteli-cli` processes. A scripted
OpenAI-compatible fixture model (`fixture_model.rs`, the Rust twin of the
[live-check stub](../../.agents/skills/live-check-delegation/SKILL.md)) is
the only fake. Each scenario owns a temporary directory holding a Cargo
fixture project, an isolated `HOME`, the fixture model on an OS-assigned
port, and a daemon on two free ports. The daemon is built once per run with
the same cargo and profile, because Cargo gives an integration test only its
own package's binaries.

| Scenario | Proves |
|---|---|
| a question is answered | a chat turn reaches the configured model and its answer reaches `ask`'s stdout, with no task made |
| a delegated change merges | `run_coding_task` → worker → validation → commit puts the bytes on disk; `task status`, `world entity`, and `memory list` agree on the task |
| a breaking change is rejected | a change failing the project's test is retried, ends `FAILED` with only `Tests` failed, `ask` exits 5, and the file is unchanged |

The last two run with `[subagents] run_coding_task = true`, as everything about
delegated tasks does. What a default daemon does is held by files of their own,
each named for its subject, whose first lines say what it proves:

| Subject | Files |
|---|---|
| what a default daemon starts, and what a turn sends its model | `default_daemon.rs`, `model_path.rs` |
| a turn's commands, writes, and `/undo`, in the project | `in_place.rs`, `stale_writes.rs` |
| what a turn reads, and what stays hidden from it | `search.rs`, `hidden_files.rs` |
| a turn that is stopped, fails, or repeats itself | `interruptions.rs`, `loop_guards.rs` |
| agents, and the project's own checks | `subagents.rs`, `project_checks.rs` |
| skills, MCP servers, extensions, and taught memory | `skills.rs`, `mcp.rs`, `extensions.rs`, `taught_memory.rs` |
| `/fork` and `/btw` | `forks.rs`, `side_questions.rs` |

Scenarios about one part of [Adaptive Orchestration](../core/adaptive-orchestration.md#responsibilities)
live in a file of that part's own, a child module of `main.rs` sharing its
harness: `semantic_world.rs` (I-082 S11) holds the Semantic World's.

| Semantic World scenario | Proves |
|---|---|
| a merged task is its file's cause | the task's commit advances the world; `world status`, `world entity`, and `world why` name the task |
| a chat turn's own write | a `write_file` in a named agent's turn advances the world with the chat session, not a task, as its maker |
| an edit outside koteli | a file edited on disk is recorded as an `outside` version before the next task on it reads it, and that task builds on it |
| a rejected change | no world version is made or credited to the task; its failed `Tests` check is kept as evidence at the version it read |

A defect fixed on a user path gets a linked scenario next to its unit test,
as a write over a changed or unread file has in `stale_writes.rs` (I-103
S12c, S12e, S14).
Each scenario in the first and third tables was seen failing under a sabotaged
daemon: stream text dropped,
committed bytes emptied, and the `Tests` check skipped; each Semantic World
scenario under the break it names: a task's commit, a chat session, or the
outside-edit observation left out of the world, and the `Tests` check
skipped. The gate's
`cargo test --workspace --all-targets` runs them, about 20 s on a warm build.

#### Live linked scenarios

`live_model.rs` runs the same harness against a real model on an
OpenAI-compatible server: the home logs in to `lm-studio` at
`KOTELI_LIVE_BASE_URL`, the daemon has no model of its own, and each turn picks
`lm-studio/<KOTELI_LIVE_MODEL>` with `ask --model`, as a user does. They are
`#[ignore]`, so the gate never needs the server; run them with
`cargo test -p koteli-cli --test end_to_end live_ -- --ignored --test-threads 1`
(about 6 minutes on LM Studio). They assert what the system
does with whatever the model answers, never the quality of its code.

| Live scenario | Proves |
|---|---|
| a question on the picked model | the picked model answers, with no model of the daemon's to fall back on, and no file changes |
| a change on the picked model | every attempt of the step that changes it runs on the picked model with no daemon restart (I-082 F21), and the exit code, the disk, and `world entity` agree with the task's end state, `helper` uncredited (F18) |
| a cancelled delegation | `task cancel` stops a running real-model task within a minute, it ends `Cancelled`, and the file is unchanged |

The change scenario was seen failing with F21 undone (its attempts ran on
`mock`).

The last two start a daemon with `[subagents] run_coding_task = true` and ask
for the tool by name, with two files that use nothing of each other, since a
default daemon makes no task and a change of one file is refused. All three
passed on 2026-12-26 on LM Studio's `unsloth/qwen4-35b-a3b`, set with
`KOTELI_LIVE_MODEL`; the default model did not load there. No gate step runs
them.

### Level 3: AI Quality Evaluation (Manual / Not in CI)

Real-provider quality is future/manual work, never checked-in automation or
release evidence (no `AIQualityReport` API exists). Track compilation rate,
test pass rate, tokens per valid line, and regression rate — via
scoring/heuristics, never deterministic assertions on output quality,
generation patterns, or external latency.

## Change-Based Coverage Policy

Every behavior change needs a direct success/failure assertion; state
transitions, project paths, protocol compat, and schema migrations use
exhaustive/table-driven coverage. Reports guide investigation — no vanity
global threshold; release evidence records measured line/function/region
coverage and the Windows LLVM branch-export limitation. GUI, CLI, and the
experimental semantic crate carry deterministic contract suites (GUI
reducer/gateway runs GPUI-free; binaries stay under the all-target compile
gate).

## Deterministic-First Development Workflow

1. Write a regression test with a test-only fake or local fixture.
2. Implement the deterministic component; it passes with no remote provider.
3. Wire up the real LLM; verify end-to-end; add regression tests for failures.

The runtime stays testable without an LLM, regressions are caught regardless
of AI behavior drift, and provider swaps touch only adapters.

## Continuous Integration

CLI suite (four layers): parser surface + long-help snapshot; argument
mapping, table/JSON rendering, event filtering, exit categories; fake
gateway use cases incl. terminal failure and closed streams; real-binary
smoke tests (help, Clap errors, unsupported ops, config validation, parseable
JSON). Config conformance proves CLI overrides enter the daemon's resolver;
coded daemon failures retain `ProtocolErrorCode` through gateway-to-category
mapping — all offline, no running daemon.

TUI suite: reducer tests dispatch `Action` → assert `Effect` with no terminal
or daemon; view tests render into ratatui buffers (key hints, graph, geometry,
themes, shell snapshots, layouts; render state via `RenderState` only).
Session fixtures cover legacy bare index, unversioned/legacy messages, raw
archives, version-1 envelopes, future-version rejection, malformed lines, and
Windows transaction replay/cleanup with full migration assertions. Bounded
chat tests produce + receive concurrently past `CHAT_EVENT_CHANNEL_CAPACITY`;
stream tests assert that a burst larger than the delta channel reaches the
consumer whole and that a closed receiver neither fails nor stalls the stream.

Windows-only ignored `apps/tui/tests/terminal_acceptance.rs` drives the real
binary through ConPTY (isolated daemon, a temporary project that doubles as
the child processes' home, loopback ports, explicit PowerShell, controlled
local OpenAI-compatible server for cancellation/confirmation/interruption
proofs, alternate-screen restoration). Each scenario starts on chat, the TUI's
start page, and reaches the task list with `/tasks`. Scenarios that merge a
task use a minimal Rust crate, because project-mode validation runs `cargo`
on the change; the automatic-compaction step prints the turn compaction ran
before, which the fixture's context window is chosen from:

```powershell
cargo build -p kotelid
cargo test -p koteli --test terminal_acceptance -- --ignored --nocapture --test-threads=1
```

Per-commit CI (`.github/workflows/rust.yml`, a self-hosted Linux x64 runner,
GUI excluded) runs the
[full gate](../../.agents/reference/commands.md): fmt, the boundary, graph,
link, docs, and agent-file scripts, the tests in `scripts/tests/`, all-target check,
the feature-gated benchmark check, strict Clippy, all-target tests, and
doctests. It uses the toolchain pinned in `rust-toolchain.toml` (Rust 1.100.0
with rustfmt and Clippy), which rustup installs on the runner; a job waits in
the queue while no runner with the labels `self-hosted`, `linux`, and `x64` is
online.
Criterion pairs, sizes, memory, and coverage are manual; their evidence lives
in [performance evidence](phase-12-performance-baseline.md).
No automated percentage thresholds or scheduled real-provider evaluation exist.

## What a Passing Check Proves

A passing check is evidence only for the code it executes. The levels above
organize the suites; this table says which claims a pass at each boundary
supports. How agents choose and report evidence:
[verify-change](../../.agents/skills/verify-change/SKILL.md).

| Boundary | A pass shows | Exercised here by |
|---|---|---|
| Static | Formatting, types, lints, crate layering | fmt, `cargo check`, strict Clippy, the `scripts/` checks |
| Unit | One component's logic and contract | Level 1 tests |
| Integration | The components and adapters one test wires together | Level 2 tests: the daemon on port-0 loopback listeners, the validation corpus on real cargo |
| Runtime | The real binaries across processes, wire, and files | the [linked tests](#linked-tests), CLI real-binary smoke tests, the [live delegation check](../../.agents/skills/live-check-delegation/SKILL.md), manual runs ([runtime](../../.agents/reference/runtime.md)) |
| Acceptance | A user's scenario end to end | `terminal_acceptance` (ConPTY, isolated daemon, controlled provider) |

A pass at a lower boundary is no evidence for behavior that lives at a higher
one. A client that must reconnect to a restarted daemon needs a real restart: a
test that injects the reconnected response exercises only the retry state, so
the reconnect stays unverified however much else passed.

## Related documents

- [Workflow](../core/workflow.md)
- [Agent Model](../agents/agent-model.md)
- [Roadmap](../vision/roadmap.md)
- [Verify a change](../../.agents/skills/verify-change/SKILL.md)
