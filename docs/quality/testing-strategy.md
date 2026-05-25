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

An AI orchestration system is tested at two levels:
1. **Deterministic core** — The runtime, scheduler, event bus, validation pipeline. Tested like any other software (unit + integration).
2. **AI integration** — The LLM interaction layer. Tested with mocks and confidence scoring, not deterministic assertions.

The key insight: **build and test the entire runtime with mock LLM responses before ever connecting a real model.** This ensures the system is stable and testable independently of AI behavior.

## Testing Levels

### Level 1: Unit Tests (Deterministic Core)

Every deterministic component is unit-tested with standard methodology.

| Component | What to Test |
|-----------|-------------|
| Task system | State transitions, dependency resolution, priority ordering |
| Event bus | Publish/subscribe, delivery guarantees, ordering |
| Agent runtime | Lifecycle (spawn → ready → complete → destroy), mailbox delivery |
| Repository | Read/write/snapshot/commit/rollback correctness, isolation |
| Scheduler | Topological sort, resource allocation, deadlock detection |
| Validation pipeline | Each check in isolation, pass/fail logic |
| Model router | Model selection logic, escalation chain |
| Capability enforcement | Allow/deny for various resource patterns |
| Semantic index | Symbol resolution, graph construction, impact analysis |

### Level 2: Integration Tests (Mock LLM)

The system is tested end-to-end with a mock LLM that returns deterministic responses.

```rust
/// Mock LLM that returns predefined responses based on input patterns
struct MockBrain {
    responses: HashMap<String, MockResponse>,
    default: MockResponse,
}

impl SamplingBackend for MockBackend {
    async fn think(&self, input: Context) -> Response {
        // Match input pattern to predefined response
        for (pattern, response) in &self.responses {
            if input.contains(pattern) {
                return response.clone();
            }
        }
        self.default.clone()
    }
}
```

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

### Level 3: AI Quality Tests (Real LLM)

Once the system works with mocks, test with real LLM integration.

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

## Phase-Based Testing

| Phase | Testing Focus | Coverage Target |
|-------|---------------|-----------------|
| 1 (Runtime Skeleton) | Unit tests for all deterministic components. Integration test with mock LLM. | 90%+ line coverage |
| 2 (Single Agent) | End-to-end with mock and real LLM. Validation pipeline correctness. | 85%+ line coverage |
| 3 (Semantic Indexing) | Symbol resolution accuracy vs compiler output. Graph correctness. | 90%+ line coverage |
| 4 (Multi-Agent) | Parallel execution tests. Conflict detection. Deadlock recovery. | 80%+ line coverage |
| 5 (Distributed) | Network partition tolerance. Message delivery guarantees. | 75%+ line coverage |

## Mock-First Development Workflow

```
1. Write test with mock LLM
2. Implement the deterministic component
3. Test passes with mock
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
  2. cargo test (unit + integration with mock LLM)
  3. cargo clippy (or equivalent linter)
  4. cargo tarpaulin (coverage check)

Weekly Pipeline:
  1. Full AI quality test suite (real LLM)
  2. Benchmark comparison (regression check)
  3. Token cost report
  4. Failure mode audit
```
