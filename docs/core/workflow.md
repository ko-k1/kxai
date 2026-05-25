---
title: Workflow
tags: [execution, pipeline, validation, merge, human-checkpoint]
related: [../vision/vision.md, ../architecture/architecture.md, ../agents/agent-model.md, ../core/task-system.md, ../quality/testing-strategy.md]
glossary: [Validation Pipeline, Commit Proposal, Human Checkpoint, AI Invocation as Exception Handling, Observability]
priority: required
reading_order: 3
---

# Workflow

## End-to-End Execution Flow

Task Created → Scheduler → Worker Spawn → Repository Snapshot → AI Think (if needed) → Validation → Commit Proposal → Merge/Reject.

## Detailed Step Breakdown

### 1. Task Creation
- **Human input** — Direct command or IDE integration
- **Agent decomposition** — Planner agent splits large tasks
- **System event** — Build/test failure triggers fix task

### 2. Scheduling
Topological sort of task DAG, identify parallelization opportunities, assign priority, check resource availability, queue or dispatch.

### 3. Worker Spawn
Select agent type by task kind, assign capabilities by task scope, inject context from memory hierarchy, open mailbox, set task budget.

### 4. Repository Snapshot
Isolated workspace created for the worker. Isolation methods (by strength): temp dir with file copies, git worktree, container sandbox. Worker operates on this snapshot exclusively — no other agent touches it.

### 5. AI Think (Conditional)
AI invoked only for **semantic reasoning** (code gen, RCA, refactoring, review). Deterministic tasks (cargo check, format, known fix patterns) skip AI. Called through the `SamplingBackend` trait (see `crates/infrastructure/src/llm/mod.rs`). Enables mock LLM for testing, model routing, offline fallback, A/B comparison.

### 6. Validation Pipeline
Every change passes all deterministic checks before merge:

1. AST Validation — syntax correctness
2. Type Check — cargo check / tsc
3. Lint — clippy / eslint
4. Security Policy — no forbidden patterns
5. Existing Tests — no regressions
6. Semantic Check — no broken interfaces (tree-sitter)

Validation is always deterministic, runs on the system side, never through AI.

### 7. Commit Proposal
If validation passes, changes are packaged as a `CommitProposal` (see `crates/shared/src/event.rs`) with task_id, agent_id, changes, before/after snapshot IDs, reasoning, and validation results.

### 8. Merge or Reject
**On success:** conflict detection (semantic + syntactic) → auto-merge if clean → auto-resolve if conflict → reject with explanation if unresolvable. Publishes CommitAccepted / CommitRejected.

**On failure:** check retry count → re-queue if remaining → escalate to human if exhausted. Publishes TaskFailed.

## AI Invocation as Exception Handling

The core pattern: deterministic pipeline runs normally. On failure or ambiguity, AI is invoked like catching an exception — it resolves the issue, then deterministic flow resumes.

- AI does **not** drive the workflow
- AI is called **only** when deterministic logic can't proceed
- System never blocks waiting for AI
- Multiple AI calls in-flight simultaneously

## Human Checkpoints

Require human approval: architecture changes, public API breaking changes, security-sensitive modifications, major dependency updates, changes exceeding impact threshold.

## Observability

Every workflow step is recorded with agent ID, duration, token usage, and result. Enables real-time tracking, failure RCA, bottleneck detection, cost auditing, and replay for debugging.

---

## Related Documents

| Document | Relationship |
|----------|-------------|
| [Vision](../vision/vision.md) | The "AI as exception handler" philosophy this implements |
| [Architecture](../architecture/architecture.md) | The runtime structure that executes this workflow |
| [Agent Model](../agents/agent-model.md) | Agent lifecycle within the workflow |
| [Task System](../core/task-system.md) | Task state machine driven by this workflow |
| [Testing Strategy](../quality/testing-strategy.md) | How to test this workflow end-to-end |
| [Glossary](glossary.md) | Workflow-related terminology |
