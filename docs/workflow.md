---
title: Workflow
tags: [execution, pipeline, validation, merge, human-checkpoint]
related: [vision.md, architecture.md, agent-model.md, task-system.md, testing-strategy.md]
glossary: [Validation Pipeline, Commit Proposal, Human Checkpoint, AI Invocation as Exception Handling, Observability]
priority: required
reading_order: 3
---

# Workflow

## End-to-End Execution Flow

The complete lifecycle of a change from task creation to merge:

```
                   ┌──────────────┐
                   │ Task Created │  Human, agent, or system event
                   └──────┬───────┘
                          ▼
                   ┌──────────────┐
                   │  Scheduler   │  Dependency analysis, priority, ordering
                   └──────┬───────┘
                          ▼
                   ┌──────────────┐
                   │ Worker Spawn │  Agent instantiation with context
                   └──────┬───────┘
                          ▼
                   ┌──────────────────┐
                   │RepositorySnapshot│  Isolated workspace creation
                   └──────┬───────────┘
                          ▼
                   ┌──────────────┐
                   │  AI Think    │  LLM inference (if needed)
                   └──────┬───────┘
                          ▼
                   ┌──────────────┐
                   │  Validation  │  AST, typecheck, lint, test, security
                   └──────┬───────┘
                          ▼
                   ┌────────────────┐
                   │Commit Proposal │  Change packaged for merge
                   └──────┬─────────┘
                          ▼
                   ┌──────────────┐
                   │  Merge/Reject│  Conflict detection, auto-merge or reject
                   └──────────────┘
```

## Detailed Step Breakdown

### 1. Task Creation

Task origin can be:
- **Human input** — Direct command or IDE integration
- **Agent decomposition** — Planner agent splits large tasks
- **System event** — Build failure triggers fix task, test failure triggers bug task

```
Event: TaskCreated
  ├── id: uuid
  ├── kind: Implement | Review | Refactor | Fix | Test | Plan
  ├── priority: 0-255
  ├── dependencies: Vec<TaskId>
  └── context_refs: Vec<ContextRef>
```

### 2. Scheduling

The scheduler evaluates the task DAG:

```
1. Resolve dependency order (topological sort)
2. Identify parallelization opportunities
3. Assign priority relative to queue
4. Check resource availability (worker slots, token budget, concurrency limits)
5. Queue or dispatch
```

### 3. Worker Spawn

An agent is instantiated for this task:

```
1. Select agent type based on task kind
2. Assign capabilities based on task scope
3. Inject context from memory hierarchy
4. Open mailbox for event communication
5. Set task budget (token limit, timeout, retry limit)
```

### 4. Repository Snapshot

An isolated workspace is created for the worker:

```
Method (in order of isolation strength):
  1. Temporary directory with copy of relevant files
  2. Git worktree (branch-isolated)
  3. Container sandbox (fully isolated)

The worker operates on this snapshot exclusively.
No other agent touches this workspace.
```

### 5. AI Think (Conditional)

AI is invoked only when the task requires **semantic reasoning**:

```
classic AI tasks:
  - "Implement this function" → code generation
  - "Why did this test fail?" → root cause analysis
  - "Refactor this module" → restructuring
  - "Review this change" → semantic review

tasks that skip AI:
  - "Run cargo check" → deterministic
  - "Format code" → deterministic
  - "Apply known fix pattern" → rule-based
  - "Update snapshot" → deterministic
```

The AI is called through the `Brain` trait:

```rust
trait Brain {
    async fn think(&self, input: Context) -> Response;
}
```

This abstraction allows:
- Mock LLM for testing (returns predefined responses)
- Model routing (cheap model first, escalate to expensive)
- Offline operation (fallback to cached responses)
- A/B comparison between models

### 6. Validation Pipeline

Every change must pass all deterministic checks **before** merge:

```
1. AST Validation     ── Syntax correctness
2. Type Check         ── cargo check / tsc
3. Lint               ── clippy / eslint
4. Security Policy    ── No forbidden patterns
5. Existing Tests     ── No regressions
6. Semantic Check     ── No broken interfaces (tree-sitter comparison)
```

Validation is always deterministic and runs on the system side, not through AI.

### 7. Commit Proposal

If validation passes, the change is packaged:

```rust
struct CommitProposal {
    task_id: TaskId,
    agent_id: AgentId,
    changes: Vec<FileChange>,
    snapshot_before: SnapshotId,
    snapshot_after: SnapshotId,
    reasoning: String,       // Why this change was made
    validation_results: Vec<ValidationResult>,
}
```

### 8. Merge or Reject

```
On success:
  1. Conflict detection (semantic + syntactic)
  2. If no conflict → auto-merge to main
  3. If conflict → attempt auto-resolve
  4. If unresolvable → reject with explanation
  5. Publish event: CommitAccepted / CommitRejected

On failure:
  1. Check retry count
  2. If retries remain → re-queue with incremented count
  3. If exhausted → escalate to human
  4. Publish event: TaskFailed
```

## AI Invocation as Exception Handling

The most important workflow pattern in kxai:

```
Normal flow:
  ┌──────────┐    ┌──────────┐    ┌──────────┐
  │ Pipeline │──►│ Validate │──►│  Merge   │
  └──────────┘    └──────────┘    └──────────┘
       │
       ▼ (on failure / ambiguity)
  ┌──────────┐
  │ AI Think │  ← invoked like catching an exception
  └──────────┘
       │
       ▼ (returns decision)
  ┌──────────┐
  │ Pipeline │  ← resumes deterministic flow
  └──────────┘
```

This means:
- AI does **not** drive the workflow
- AI is called **only** when deterministic logic can't proceed
- The system never blocks waiting for AI
- Multiple AI calls can be in-flight simultaneously

## Human Checkpoints

Certain operations require human approval:

```
Requires human approval:
  - Architecture changes (new modules, patterns)
  - Public API breaking changes
  - Security-sensitive modifications
  - Major dependency updates
  - Changes exceeding impact threshold
```

## Observability

Every step in the workflow is recorded:

```
Root
 └── Backend Lead
      ├── Worker #42 (Implement: AuthService OAuth)
      │    ├── Snapshot created
      │    ├── AI Think started (1.2s, 450 tokens)
      │    ├── Validation: all 6 checks passed
      │    └── CommitAccepted
      └── Worker #43 (Review: auth module)
           └── ...
```

This enables:
- Real-time progress tracking
- Failure root cause analysis
- Performance bottleneck detection
- Token and cost auditing
- Replay for debugging

## Workflow Decision Rules

```
ON TaskCreated(task):
    IF task.dependencies.any_unresolved() THEN
        task.state = Pending
        WAIT_FOR task.dependencies
    ELSE
        task.state = Queued
        scheduler.enqueue(task)
    END IF

ON WorkerSpawned(worker, task):
    worker.snapshot = repository.snapshot(task.scope)
    worker.context = context_assembler.assemble(task)
    worker.execute()

ON WorkerCompleted(worker, result):
    validation_results = validation_pipeline.run_all(result.changes)
    IF validation_results.all_passed() THEN
        proposal = CommitProposal {
            task: worker.task,
            changes: result.changes,
            validation: validation_results,
        }
        proposal_id = repository.propose_change(proposal)
        IF repository.conflict_check(proposal_id).none() THEN
            repository.commit(proposal_id)
            event_bus.publish(CommitAccepted(proposal_id))
        ELSE
            repository.reject(proposal_id)
            event_bus.publish(CommitRejected(proposal_id, conflict_report))
        END IF
    ELSE
        event_bus.publish(ValidationFailed(worker.task.id, validation_results))
        handle_task_failure(worker.task, validation_results)
    END IF
```

---

## Related Documents

| Document | Relationship |
|----------|-------------|
| [Vision](vision.md) | The "AI as exception handler" philosophy this implements |
| [Architecture](architecture.md) | The runtime structure that executes this workflow |
| [Agent Model](agent-model.md) | Agent lifecycle within the workflow |
| [Task System](task-system.md) | Task state machine driven by this workflow |
| [Testing Strategy](testing-strategy.md) | How to test this workflow end-to-end |
| [Glossary](glossary.md) | Workflow-related terminology |
