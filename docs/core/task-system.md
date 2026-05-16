---
title: Task System
tags: [tasks, lifecycle, state-machine, dependencies, validation]
related: [../core/scheduler.md, ../core/workflow.md, ../core/consistency-model.md, ../quality/failure-mode.md]
glossary: [Task, TaskKind, TaskState, DAG, TaskBudget, Validation Pipeline]
priority: required
reading_order: 4
---

# Task System

## Core Model

The task system is the heart of the runtime. Tasks represent units of work that flow through the system, transitioning between deterministic states.

```rust
struct Task {
    id: TaskId,
    kind: TaskKind,
    state: TaskState,
    priority: u8,
    dependencies: Vec<TaskId>,
    owner: Option<AgentId>,
    context_refs: Vec<ContextRef>,
    created_at: DateTime<Utc>,
    deadline: Option<DateTime<Utc>>,
}
```

## Task Kind

```rust
enum TaskKind {
    // Code generation
    Implement,     // New feature implementation
    Refactor,      // Code restructuring
    Fix,           // Bug fix

    // Quality
    Review,        // Code review
    Test,          // Test generation
    Benchmark,     // Performance measurement

    // System
    Plan,          // Task decomposition
    Investigate,   // Root cause analysis
    Optimize,      // Performance optimization

    // Documentation
    Document,      // Documentation generation
}
```

## Task State Machine

```
              ┌──────────┐
              │  Pending │ ◄── Created with unmet dependencies
              └────┬─────┘
                   │ All dependencies resolved
                   ▼
              ┌──────────┐
              │  Queued   │ ◄── Waiting for available worker
              └────┬─────┘
                   │ Worker assigned
                   ▼
              ┌──────────┐
              │  Running  │ ◄── Worker is executing
              └────┬─────┘
                   │
          ┌────────┼────────┬──────────┐
          ▼        ▼        ▼          ▼
      ┌──────┐ ┌──────┐ ┌────────┐ ┌───────┐
      │Passed│ │Failed│ │ Retry  │ │Suspended│
      └──┬───┘ └──┬───┘ └───┬────┘ └───┬───┘
         │        │         │          │
         ▼        │         ▼          │
      ┌──────┐    │    ┌──────────┐    │
      │Merged│    │    │  Running  │    │
      └──────┘    │    └──────────┘    │
                  │                    │ (resume)
                  ▼                    │
              ┌──────────┐             │
              │ RetryExh │◄──── retries│ exhausted
              └────┬─────┘             │
                   │                   │
                   ▼                   ▼
              ┌──────────┐     ┌──────────┐
              │ Cancelled│     │ Suspended│
              └──────────┘     └──────────┘
```

```rust
enum TaskState {
    Pending,        // Dependencies not yet met
    Queued,         // Ready but no worker available
    Running,        // Worker is actively processing
    Passed,         // Validation passed, ready for merge
    Failed,         // Irrecoverable failure
    RetryExhausted, // All retry attempts consumed
    Suspended,      // Paused (resource contention, human review, dependency wait)
    Cancelled,      // Explicitly cancelled
    Merged,         // Change committed to main
}
```

### Retry State Machine Details

The retry mechanism guards against transient failures:

```
Running → ValidationFailed
   → if retries_remaining > 0:
       → state = Retry
       → retries_remaining -= 1
       → strategy: escalate model or adjust context
       → on next available slot → Running
   → else:
       → state = RetryExhausted
       → escalate to human
       → cancel dependents

Retry → Running (retry attempt)
   → Passed → Merged
   → Failed again → check retries_remaining again

Retry strategies:
  - Escalate model tier (fast → balanced → powerful)
  - Adjust context (expand scope, add error messages)
  - Different agent type (if available)
  - Optimistic: same config (for transient errors)
```

## Dependency Graph

Tasks form a Directed Acyclic Graph (DAG) where edges represent dependencies.

```
Schema Migration (task_a)
     │
     ▼
Backend API Change (task_b)
     │
     ├────────────────────┐
     ▼                    ▼
Frontend Update      Test Update
   (task_c)           (task_d)
     │                    │
     └────────┬───────────┘
              ▼
        Integration Test
           (task_e)
```

The scheduler traverses this DAG to determine:
- Execution order (topological sort)
- Parallelizable tasks (tasks_c and task_d can run concurrently)
- Critical path (overall minimum completion time)
- Blocked tasks (dependencies that are failing)

## Task Priority

```rust
// 0 = highest priority, 255 = lowest
priority: u8
```

Priority determines:
- Position in the queue
- Budget allocation (token, compute, time)
- Preemption behavior (higher priority can interrupt lower)
- Escalation path (high-priority failures alert human)

## Task Budget

Each task carries a budget that prevents resource runaway:

```rust
struct TaskBudget {
    max_tokens: u64,        // LLM token limit
    max_duration: Duration,  // Wall-clock timeout
    max_retries: u8,         // Max retry attempts
    complexity_limit: u8,    // Max complexity score
}
```

## Context References

Tasks reference the context they need, rather than embedding it:

```rust
struct ContextRef {
    kind: ContextKind,   // File, Symbol, Module, Schema
    id: String,          // e.g., "src/auth/service.rs"
    scope: Scope,        // ReadOnly, ReadWrite
}
```

This allows the system to:
- Lazy-load context only when needed
- Detect conflicting context access
- Create minimal snapshots for workers
- Cache context across related tasks

## Task Creation Flow

```
1. Task origin (human, agent, system event)
2. Task decomposition (planning agent splits into sub-tasks)
3. Dependency analysis (auto-detected from code graph)
4. Priority assignment (based on impact and urgency)
5. Scheduling (topological order + resource availability)
6. Execution (worker spawn, context assembly, processing)
7. Validation (deterministic checks pass/fail)
8. Merge or retry
```

## Deterministic Task Validation

After a worker completes a task, the system runs these checks **before** any merge:

1. **Syntax check** — AST-level validation
2. **Type check** — Compiler-level validation (e.g., `cargo check`)
3. **Lint** — Style and convention validation
4. **Security policy** — Capability and vulnerability scan
5. **Integration test** — Existing tests must pass
6. **Semantic consistency** — No broken interfaces or traits

---

## Related Documents

| Document | Relationship |
|----------|-------------|
| [Scheduler](../core/scheduler.md) | Consumes tasks, manages queue and dispatch |
| [Workflow](../core/workflow.md) | End-to-end orchestration using task lifecycle |
| [Consistency Model](../core/consistency-model.md) | Transaction semantics for task execution |
| [Failure Mode](../quality/failure-mode.md) | Task-level failure modes and recovery |
| [Glossary](glossary.md) | Task-related terminology |

## Task State Transition Rules

```
ALLOWED transitions:
  Pending    → Queued    (all dependencies resolved)
  Queued     → Running   (worker assigned)
  Running    → Passed    (validation succeeds)
  Running    → Failed    (irrecoverable error)
  Running    → Retry     (transient failure, retries remain)
  Running    → Suspended (resource contention, human review)
  Suspended  → Running   (resume trigger satisfied)
  Retry      → Running   (retry attempt dispatched)
  Passed     → Merged    (change committed)
  Retry      → RetryExhausted (all retries consumed)
  Failed     → Cancelled (explicit or dependency cascade)
  RetryExhausted → Cancelled

FORBIDDEN transitions:
  Pending    → Running   (dependencies not checked)
  Queued     → Passed    (no execution occurred)
  Failed     → Running   (must go through Retry with escalation)
  Merged     → any       (final state)
  Cancelled  → any       (final state)
```
