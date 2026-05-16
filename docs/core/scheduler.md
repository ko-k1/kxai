---
title: Scheduler
tags: [scheduling, orchestration, resource-management, dag]
related: [../core/task-system.md, ../core/consistency-model.md, ../core/event-system.md, ../core/workflow.md]
glossary: [Scheduler, Task Graph, Topological Sort, Parallelism Detection, Resource Allocation, Priority, Deadlock]
priority: required
reading_order: 6
---

# Scheduler

## Role

The scheduler is the system's execution planner. It determines **what runs, when, and on which resources**. It is entirely deterministic — no AI invocation in the scheduling path.

The scheduler treats the task graph like a database query planner: it analyzes the structure, estimates costs, and produces an optimal execution plan.

```
Task Queue (incoming)
    │
    ▼
┌────────────────────────────┐
│        Scheduler           │
│                            │
│  1. Dependency resolution  │
│  2. Topological sort       │
│  3. Parallelism detection  │
│  4. Resource allocation    │
│  5. Priority assignment    │
│  6. Deadlock detection     │
│  7. Execution plan output  │
└────────────────────────────┘
    │
    ▼
Agent Runtime (dispatch)
```

## Task Graph Processing

### 1. Dependency Resolution

The scheduler resolves the full transitive dependency graph for each incoming task:

```
Task: "Add OAuth to AuthService"
  ├── Resolved dependencies:
  │    ├── Schema: User table migration (task_a)
  │    ├── Trait: AuthService definition (task_b)
  │    └── Tests: Auth service tests (task_c)
  ├── Transitive dependencies:
  │    ├── task_a → db migration tooling (task_d)
  │    └── task_c → test framework config (task_e)
  └── Independent (no dependencies):
       └── task_f: Documentation updates
```

### 2. Topological Sort

Tasks are ordered so that all dependencies are completed before dependent tasks begin.

```
Before sort:
  task_e ──► task_c ──► main_task
  task_d ──► task_a ──┘
  task_b ────────────┘

After topological sort:
  Level 0: task_d, task_b       (parallel)
  Level 1: task_a, task_e       (parallel)
  Level 2: task_c               (depends on task_a)
  Level 3: main_task            (depends on task_b, task_c)
```

### 3. Parallelism Detection

Tasks at the same topological level with no conflicting resource requirements can run in parallel.

```rust
fn can_run_in_parallel(a: &Task, b: &Task, index: &SemanticIndex) -> bool {
    // Check resource conflicts
    let a_resources = index.affected_resources(&a);
    let b_resources = index.affected_resources(&b);

    // No semantic conflict → safe to parallelize
    !a_resources.conflicts_with(&b_resources)
}
```

### 4. Resource Allocation

The scheduler tracks resource usage and allocates accordingly:

```rust
struct ResourceState {
    max_concurrent_workers: u64,
    current_workers: u64,
    token_budget_remaining: u64,
    max_token_per_minute: u64,
    // Per-domain limits
    domain_limits: HashMap<DomainId, DomainResourceState>,
    // Locked resources
    locked_resources: HashSet<ResourceId>,
}
```

Allocation rules:
- Max concurrent workers per domain
- Global token budget per time window
- Lock-aware allocation (don't schedule if resource lock can't be acquired)
- Fairness: high-priority tasks don't starve low-priority indefinitely

### 5. Priority Assignment

Tasks are prioritized by a combination of factors:

```rust
fn calculate_priority(task: &Task, context: &SystemContext) -> u8 {
    let mut score = 0u8;

    // User-assigned priority (0-255)
    score += task.user_priority;

    // Criticality: blocked tasks increase
    if task.is_blocking_others() { score += 50; }

    // Urgency: approaching deadline
    if let Some(deadline) = task.deadline {
        let urgency = deadline - Utc::now();
        if urgency < Duration::minutes(30) { score += 100; }
        else if urgency < Duration::hours(2) { score += 50; }
    }

    // Dependency depth: deeper = higher priority
    score += (task.dependency_depth() * 10) as u8;

    // Human-requested tasks get priority boost
    if task.source == TaskSource::Human { score += 80; }

    score
}
```

Priority granularity:
```
0-50   Low priority  (background, maintenance)
51-150 Normal        (standard development tasks)
151-200 High         (blocking other work)
201-255 Critical     (build broken, production issue)
```

### 6. Scheduler Loop

```rust
async fn scheduler_loop() {
    loop {
        // Receive new events
        let event = event_bus.recv().await;

        match event {
            TaskCreated(task) => {
                // 1. Register task in graph
                task_graph.insert(task);

                // 2. Resolve dependencies
                let deps = dependency_resolver.resolve(&task);

                // 3. Dispatch runnable tasks
                let runnable = task_graph
                    .tasks_at_level(0)  // No dependencies
                    .filter(|t| resources.available(t))
                    .sorted_by(|a, b| b.priority.cmp(&a.priority));

                for task in runnable {
                    spawn_worker(task);
                }
            }

            TaskCompleted(task_id) => {
                // 1. Mark task complete
                task_graph.complete(task_id);

                // 2. Release locks
                consistency.release_locks_for(task_id);

                // 3. Dispatch newly runnable tasks
                let ready = task_graph.newly_runnable(task_id);
                let parallel = parallelism_detector
                    .filter_conflicting(&ready);

                for batch in parallel {
                    for task in batch {
                        spawn_worker(task);
                    }
                }
            }

            TaskFailed(task_id, error) => {
                // Handle failure: retry or fail dependents
                match error {
                    Error::Timeout => retry_task(task_id, RetryStrategy::EscalateTier),
                    Error::Validation => retry_task(task_id, RetryStrategy::NewWorker),
                    Error::Irrecoverable => cancel_dependents(task_id),
                }
            }

            ResourceAvailable => {
                // Dispatch next queued task
                if let Some(task) = task_queue.pop() {
                    spawn_worker(task);
                }
            }

            Tick => {
                // Periodic: check for deadlocks, stale tasks
                detect_deadlocks();
                timeout_stale_workers();
                report_metrics();
            }
        }
    }
}
```

## Scheduling as DBMS Query Planner

The scheduler consciously mirrors database query planning:

| DBMS Concept | Scheduler Equivalent |
|-------------|---------------------|
| Query plan | Execution plan (DAG of task assignments) |
| Table statistics | Task complexity / resource estimates |
| Join order | Task dependency ordering |
| Parallel scan | Parallel task execution |
| Index scan | Semantic index lookup |
| Query optimization | Dependency reduction / parallelization |
| Cost estimation | Token / time / resource budget |

## Anti-Patterns

- **Spawning all runnable tasks immediately** — Resource constraints exist, batch with care
- **Ignoring semantic locks** — Just because tasks are top-level doesn't mean they don't conflict
- **Fixed priority without promotion** — Starving tasks should get priority boost over time
- **Not handling deadlocks** — Two tasks holding locks each other needs → must detect and rollback one
- **Synchronous scheduling** — The scheduler must be async and event-driven, not polling

---

## Related Documents

| Document | Relationship |
|----------|-------------|
| [Task System](../core/task-system.md) | The tasks the scheduler processes |
| [Consistency Model](../core/consistency-model.md) | Lock-aware scheduling and conflict detection |
| [Event System](../core/event-system.md) | Events that drive the scheduler loop |
| [Workflow](../core/workflow.md) | How scheduling fits in end-to-end execution |
| [Glossary](glossary.md) | Scheduling-related terminology |
