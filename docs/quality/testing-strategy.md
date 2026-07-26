---
title: Testing Strategy
tags: [testing, quality, ci, validation]
related: [../core/workflow.md, ../agents/agent-model.md, ../vision/roadmap.md]
glossary: [Testing Strategy, Mock LLM, Validation Pipeline, CI Pipeline, Integration Test]
priority: required
reading_order: 7
---

# Testing Strategy

Status: **Current repository policy** as of 2026-07-26.

## Design Principle

The current repository is tested at two levels:

1. **Deterministic core and adapters** — Runtime, scheduler, repositories,
   validation, process policy, protocol, and controllers use unit/integration
   tests with exact assertions.
2. **Model integration** — Provider wire behavior is tested with local HTTP
   fixtures and test-only sampling fakes. Real-provider output quality is not a
   deterministic CI assertion.

Production `OfflineBackend` supports deterministic offline operation. More
specialized scripted/error-producing fakes belong below `#[cfg(test)]` or in a
`test_support` module and cannot be selected by production composition.

## Testing Levels

### Level 1: Unit Tests (Deterministic Core)

Every deterministic component is unit-tested with standard methodology.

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
| Capability enforcement | Allow/deny for various resource patterns |
| Protocol | Versioned fixtures, frame limits, typed methods, coded errors |
| Daemon client/discovery | Endpoint retention, candidate order/diagnostics, strict response IDs/types, reconnect checkpoints, legacy endpoint files |
| Provider adapters | Wire variants, retry metadata, idle/size limits, redaction |
| Daemon controllers | TCP/HTTP conformance, stable error mapping, SSE/TCP cursors, shutdown ownership |

### Level 2: Integration Tests (Test-Only Sampling Fakes)

Tests inject a core `SamplingBackend` implementation. Programmable fakes are
named for their behavior and remain test-only:

```rust
#[cfg(test)]
struct ScriptedBackend {
    responses: std::sync::Mutex<std::collections::VecDeque<
        Result<Response, LLMError>,
    >>,
}

#[async_trait::async_trait]
impl SamplingBackend for ScriptedBackend {
    async fn think(&self, _conversation: Conversation) -> Result<Response, LLMError> {
        self.responses.lock().unwrap().pop_front().unwrap()
    }
}
```

Agent integration tests construct complete `CodeWorkerInput` values through
`CodeBehaviorFactory`; malformed task shapes are tested as construction
failures rather than by creating partially valid agents. Coordinator tests use
runtime query snapshots for correctness and deliberately omit observation
events to prove that broadcast loss cannot strand a parent.

Daemon integration tests bootstrap the offline application runtime, run the
TCP and HTTP adapters against the same facade, compare typed task/status
results, force broadcast lag beyond journal retention, and keep TCP/SSE
connections open during shutdown. These tests assert that subscription counts
return to zero and every supervised server/runtime task terminates within its
deadline.

Client integration fixtures bind real local TCP listeners—including
`127.0.0.2`—and assert that request, chat, subscription, reconnect, and resume
operations preserve the complete endpoint. Deterministic endpoint policies
cover nearest/parent project state, user-wide state, the default fallback,
duplicates, malformed files, and stale candidates. Frame fixtures cover
mismatched IDs, wrong shapes, invalid typed results, unsupported versions,
malformed/oversized bodies, disconnects, unsubscribe ordering, and terminal
gaps. Legacy `daemon.json` fixtures must keep decoding while current writes
remain atomic and instance-safe.

#### Current integration scenarios

- successful task dispatch, agent execution, validation, and merge;
- hard validation failure and retryable failure through retry exhaustion;
- model/request and wall-clock budget failure;
- missing, duplicate, self, and cyclic dependencies rejected without partial
  scheduler mutation;
- dependency success releasing a task exactly once and terminal dependency
  failure cascading to dependents;
- out-of-scope repository and process paths rejected;
- concurrent independent tasks honoring the one global concurrency limit;
- event lag repaired from retained history or reported as a terminal gap;
- exact proposed bytes materialized for validation and hash-bound to commit.

Model escalation, human escalation, semantic-conflict arbitration, resource
domains, and deadlock detection are not current integration contracts.

### Level 3: AI Quality Evaluation (Manual / Not in CI)

Real-provider quality evaluation is a future/manual activity. It is not
currently a checked-in automated suite and must not be cited as release
evidence.

Such evaluation would record the runtime task-kind string, model, attempts,
validation pass rate, token and latency distributions, human review score, and
observed failure modes. No `AIQualityReport` API currently exists.

Quality tests focus on:
- **Compilation rate** — What % of AI-generated code compiles on first try?
- **Test pass rate** — What % passes existing tests?
- **Token efficiency** — How many tokens per valid line of code?
- **Regression rate** — Does the change introduce new bugs?

## Change-Based Coverage Policy

- Every behavior change needs a direct success or failure assertion.
- State transitions, project paths, protocol compatibility, and persisted
  schema migrations use exhaustive or table-driven coverage.
- Coverage reports guide investigation, but the project does not impose a
  vanity global threshold. The release evidence records measured line,
  function, and region coverage and the Windows LLVM branch-export limitation.
- GUI, CLI, and the experimental semantic crate have deterministic contract
  suites. GUI reducer/gateway behavior runs independently of GPUI, while the
  binary remains covered by the all-target compile gate.

## Deterministic-First Development Workflow

```
1. Write a regression test with a test-only sampling fake or local fixture
2. Implement the deterministic component
3. Test passes without a remote provider
4. Wire up real LLM
5. Verify end-to-end with real LLM
6. Add regression tests for any failures discovered
```

This workflow ensures:
- The runtime is always testable (no LLM dependency in tests)
- Regression tests catch runtime bugs regardless of AI behavior changes
- LLM provider swaps only affect the adapter layer, not the runtime tests

## What Not to Test

Don't write deterministic tests for:
- **LLM output quality** — Use scoring/heuristics, not pass/fail assertions
- **Specific code generation patterns** — Models change, patterns change
- **Latency of external APIs** — Test with timeouts, not exact timing

## Continuous Integration

### CLI adapter suite

The CLI package is tested at four layers:

1. parser surface and checked-in long-help snapshot;
2. pure argument mapping, table/JSON rendering, event filtering, and exit
   category tests;
3. fake task/agent/status/event gateway use-case tests, including terminal
   failure and closed-stream paths;
4. real-binary smoke tests for help, Clap invalid input, explicit unsupported
   behavior, config validation, and parseable JSON stdout.

Application config conformance tests prove CLI overrides enter the same
resolver used by the daemon. Client tests prove coded response failures retain
their `ProtocolErrorCode`; gateway tests prove availability, gaps, coded
rejections, and uncoded protocol failures map to the intended CLI category.
All of these use the offline provider or fakes and need no running daemon.

### TUI state, persistence, and backpressure suite

TUI reducer tests dispatch `Action` values into plain state and assert emitted
`Effect` values without constructing a terminal or daemon. View tests render
into ratatui test buffers and cover key hints, graph state, chat/tool/overlay
geometry, themes, shell snapshots, and narrow/expanded layouts. Render-only
caches and hit areas are asserted through `RenderState`, not domain models.

Session fixtures cover the legacy bare index, unversioned stored messages,
legacy role/content messages, raw compaction archives, version-1 envelopes,
future-version rejection, malformed non-empty lines, and Windows transaction
replay/cleanup. Migration assertions preserve visible messages, cumulative
usage, telemetry, compact head, per-session compaction override, and archived
raw history.

Bounded chat tests must run producers and receivers concurrently when a test
turn can exceed `CHAT_EVENT_CHANNEL_CAPACITY`; producing an entire turn and
only then receiving is invalid under backpressure. Provider-parser tests
assert that a full synchronous stream returns `ChatStreamSaturated` and that a
closed presentation receiver does not invalidate the final RPC result.

The Windows-only ignored
`apps/tui/tests/terminal_acceptance.rs` suite drives the real `kxai-tui`
binary through ConPTY and parses its VT output. One isolated real-daemon
scenario covers endpoint discovery/reconnect, task/graph/chat/session,
manual+automatic compaction, embedded shell, and resize behavior. A controlled
local OpenAI-compatible server holds worker/stream requests to prove positive
cancellation, destructive confirmation, and double-Escape interruption. Each
scenario gets isolated Windows app-data, uses an explicit Windows PowerShell
executable, and asserts alternate-screen entry and primary-screen restoration.

Run it explicitly after building the daemon:

```powershell
cargo build -p kxaid
cargo test -p kxai-tui --test terminal_acceptance -- --ignored --nocapture --test-threads=1
```

```
CI Pipeline (per commit):
  1. cargo build (or equivalent)
  2. cargo test (unit + integration, excluding GUI on Linux CI)
  3. dependency/source boundary check
```

The refactoring phase gate additionally runs formatting, workspace all-target
checking, strict Clippy, all workspace tests, a separate `kxai-gui` check,
dependency/source enforcement, generated dependency-graph freshness, and
repository-local Markdown links:

```powershell
python scripts/check_dependency_boundaries.py
python scripts/generate_dependency_graph.py --check
python scripts/check_markdown_links.py
```

The Phase 0/12 paired Criterion groups, release sizes, retained daemon memory,
and stable coverage comparison are recorded in the
[performance evidence](phase-12-performance-baseline.md). Automated percentage
thresholds and scheduled real-provider evaluation are not currently
configured.
