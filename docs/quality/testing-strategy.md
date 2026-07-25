---
title: Testing Strategy
tags: [testing, quality, ci, validation]
related: [../core/workflow.md, ../agents/agent-model.md, ../vision/roadmap.md]
glossary: [Testing Strategy, Mock LLM, Validation Pipeline, CI Pipeline, Integration Test]
priority: required
reading_order: 7
---

# Testing Strategy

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
| Scheduler | Topological sort, resource allocation, deadlock detection |
| Validation pipeline | Each check in isolation, pass/fail logic |
| Capability enforcement | Allow/deny for various resource patterns |
| Protocol | Versioned fixtures, frame limits, typed methods, coded errors |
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

#### Test Scenarios

```
┌─────────────────────────────────────┐
│  Integration Test Scenarios          │
│                                     │
│  1. Happy path:                     │
│     Task → schedule → spawn →       │
│     mock AI → validate → merge      │
│                                     │
│  2. Validation failure:             │
│     mock AI returns broken code     │
│     → validation fails              │
│     → retry with escalated model    │
│                                     │
│  3. Timeout:                        │
│     mock AI hangs                   │
│     → timeout                       │
│     → retry                         │
│     → escalate to human             │
│                                     │
│  4. Capability violation:           │
│     mock AI returns path outside    │
│     agent's capability scope        │
│     → blocked by repository layer   │
│                                     │
│  5. Multiple workers:               │
│     Two independent tasks spawn     │
│     concurrently                    │
│     → both complete without         │
│       interfering                    │
│                                     │
│  6. Semantic conflict:              │
│     Two tasks modify same trait     │
│     → conflict detected             │
│     → one merged, one rejected      │
└─────────────────────────────────────┘
```

### Level 3: AI Quality Evaluation (Manual / Not in CI)

Real-provider quality evaluation is a future/manual activity. It is not
currently a checked-in automated suite and must not be cited as release
evidence.

These tests are **not pass/fail** — they measure **confidence scores** against quality criteria:

```rust
struct AIQualityReport {
    task_kind: TaskKind,
    model: String,
    attempts: u64,
    validation_pass_rate: f64,  // % of attempts that pass validation
    avg_tokens: u64,
    avg_latency: Duration,
    semantic_score: f64,        // Human review score (0-1)
    failure_modes: Vec<FailureMode>,
}
```

Quality tests focus on:
- **Compilation rate** — What % of AI-generated code compiles on first try?
- **Test pass rate** — What % passes existing tests?
- **Token efficiency** — How many tokens per valid line of code?
- **Regression rate** — Does the change introduce new bugs?

## Change-Based Coverage Policy

- Every behavior change needs a direct success or failure assertion.
- State transitions, project paths, protocol compatibility, and persisted
  schema migrations use exhaustive or table-driven coverage.
- Coverage reports may guide investigation, but the project does not claim an
  unmeasured global percentage.
- GUI, CLI, and the experimental semantic crate may not remain at zero
  meaningful tests by the end of the refactor.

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

```
CI Pipeline (per commit):
  1. cargo build (or equivalent)
  2. cargo test (unit + integration, excluding GUI on Linux CI)
  3. dependency/source boundary check
```

The refactoring phase gate additionally runs formatting, workspace all-target
checking, strict Clippy, all workspace tests, and a separate `kxai-gui` check.
Automated coverage thresholds, scheduled real-provider evaluation, and the
Phase 0 benchmark baseline are not currently configured.
