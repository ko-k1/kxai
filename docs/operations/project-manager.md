---
title: Project Manager
tags: [project-management, workflow, planning, task-organization, handoff]
related: [../core/workflow.md, ../core/task-system.md, ../core/scheduler.md, ../agents/agent-model.md, ../quality/coding-restriction.md]
glossary: [Project Manager, Task Decomposition, Dependency Planning, Workflow State, Handoff Protocol, Human Escalation, Quality Gate, Decision Record]
priority: required
reading_order: 3
---

# Project Manager

Status: **Human/agent workflow guidance, not a Current automated project-manager
component** as of 2026-07-26. The task kinds and protocols below are suggested
strings and future conventions, not Rust enums or enforced runtime behavior.

## Role

The project manager is the set of conventions an AI agent follows to organize, track, and deliver work within the kxai system. It bridges the gap between a human's high-level goal and the system's task execution model.

An agent acting as project manager does not replace the kxai Runtime's scheduler or workflow driver. Instead, it provides the **reasoning layer** that decides:

- How to decompose a goal into concrete tasks
- What order to execute them in
- When to parallelize vs serialize
- What data to pass between tasks
- When to ask a human for input
- What to record for future agents

```
Human Goal ──► Project Manager ──► Task DAG ──► Scheduler ──► Workers
                  │                                                      
                  └── Progress Tracking ──► Event Log ──► Human Dashboard
```

## Task Decomposition

When given a goal, the agent must decompose it into discrete `Task` units following the kxai task model.

### Task Kind Selection

| Kind | When to Use | Example |
|------|-------------|---------|
| `Implement` | New feature, new file, new module | "Add OAuth login endpoint" |
| `Refactor` | Restructure without changing behavior | "Extract auth middleware" |
| `Fix` | Bug fix, regression repair | "Fix null pointer in login handler" |
| `Review` | Code review of another agent's output | "Review the OAuth implementation" |
| `Test` | Test generation for existing or new code | "Add unit tests for AuthService" |
| `Benchmark` | Performance measurement | "Benchmark login endpoint latency" |
| `Plan` | Decomposition of a larger goal | "Plan the auth system architecture" |
| `Investigate` | Root cause analysis | "Why did the CI pipeline fail?" |
| `Optimize` | Performance optimization | "Optimize database query in UserRepo" |
| `Document` | Documentation generation | "Document the auth API surface" |

### Decomposition Rules

```
WHEN decomposing a goal into tasks:
  1. Each task must be independently testable
  2. Each task should modify 10 files or fewer
  3. Each task should have a single clear objective
  4. Tasks must be ordered by dependency (what must exist first)
  5. Independent tasks identified immediately for parallelization
  6. Each task gets a clear scope (context_refs with file paths)
  7. Each task gets a reasonable budget based on complexity

IF a task would modify more than 10 files → split into sub-tasks
IF a task has ambiguous success criteria → add Plan task first
IF a task spans multiple domains → split per domain, add coordination
```

### Decomposition Example

```
Goal: "Add user profile feature with avatar upload"

Decomposition:
  Plan:
    Task A: Plan user profile architecture  [depends: none]
  Backend:
    Task B: Add UserProfile model + migration  [depends: A]
    Task C: Implement profile CRUD API  [depends: B]
    Task D: Add avatar upload + storage  [depends: B]
  Frontend:
    Task E: Build profile page UI  [depends: C, D]
    Task F: Add avatar upload widget  [depends: D]
  Quality:
    Task G: Write tests for profile API  [depends: C]
    Task H: Review all profile changes  [depends: E, F, G]
  Integration:
    Task I: Integration test for profile flow  [depends: E, F, G]

Parallel groups:
  [A]            → Plan (sequential)
  [B]            → Model (sequential)
  [C, D]         → API + Avatar (parallel — independent endpoints)
  [E, F, G]      → UI + Widget + Tests (parallel — different files)
  [H]            → Review (blocks merge)
  [I]            → Integration test (final gate)
```

## Dependency Planning

### Implicit Dependency Detection

Not all dependencies are explicit. The agent must detect implicit relationships:

```
IF Task B modifies a file that Task A is currently editing → B depends on A
IF Task C adds a test for a function in Task B's scope → C depends on B
IF Task D changes a trait that Task E implements → Task E depends on Task D
IF Task E changes a trait that Task D implements → Task D depends on Task E
IF Task F reads a schema that Task G modifies → F depends on G
```

### Dependency Declaration

Each task's `dependencies` field must contain only direct (not transitive) dependencies. The scheduler resolves transitive dependencies automatically.

```
Correct:
  Task_C.dependencies = [Task_B]  # direct
  Task_D.dependencies = [Task_B]  # direct

Incorrect:
  Task_D.dependencies = [Task_B, Task_A]  # A is transitive via B, don't include
```

### Parallelization Strategy

Tasks can run in parallel when:
1. They share no file-level write conflicts
2. They share no semantic lock conflicts (same trait, interface, schema)
3. They are at the same topological depth
4. Resource limits (worker slots, token budget) are not exceeded

```
CONSIDER parallelizing:
  - Backend + frontend tasks on unrelated features
  - Implementation + test generation for the same feature
  - Multiple independent refactors in different modules
  - Review tasks on unrelated change proposals

DO NOT parallelize:
  - Tasks modifying the same trait or interface
  - Tasks where output A is input for B
  - Schema changes + dependent model changes
  - Tasks exceeding available worker slots or token budget
```

## Workflow State Transitions

Each task flows through the kxai state machine. The agent must understand what each state means for project management.

```
Pending     → Task created, waiting for dependencies
Queued      → Ready to run, waiting for worker slot
Running     → Worker executing
Passed      → Validation passed, ready for merge
Failed      → Irrecoverable failure (retry exhausted)
Retry       → Failed transiently, will retry
RetryExhausted → All retries consumed, escalate to human
Suspended   → Paused (resource contention, human review, dependency wait)
Cancelled   → Explicitly cancelled (by human or dependency cascade)
Merged      → Change committed to main branch
```

### State Management Rules

```
WHEN a task enters Running:
  - Record the start time, agent ID, and snapshot ID in the event log
  - Update the task tree visualization

WHEN a task enters Passed:
  - Record validation results (all 6 gates must show passed)
  - Prepare for merge

WHEN a task enters Failed:
  - Check if dependent tasks need to be cancelled
  - Record failure reason for future episodic memory

WHEN a task enters Suspended:
  - Record suspension reason (resource contention / human review / dependency wait)
  - Check if suspension timeout will trigger cancellation

WHEN a task enters Merged:
  - Record commit ID
  - Check if dependent tasks can now proceed
  - Update progress tracker
```

## Handoff Protocol

When one agent completes work and another agent continues, the following data must be passed:

### Handoff Contract

```yaml
handoff:
  from_agent_id: <AgentId>
  to_agent_id: <AgentId>
  task_id: <TaskId>
  context:
    completed_work: <description of what was done>
    pending_decisions: <list of open questions>
    relevant_files: <paths to files touched>
    test_results: <pass/fail summary>
    warnings: <any concerns>
  artifacts:
    - path: src/auth/service.rs
      change_type: Modify
    - path: src/auth/mod.rs
      change_type: Modify
```

### Handoff Rules

- **Every handoff includes reasoning** — why decisions were made, what was considered
- **Handoffs are asynchronous** — the sending agent does not wait for the receiver
- **Handoffs go through the event bus** — no direct agent-to-agent coupling
- **Handoffs include error context** — if the previous task failed, include the error and what was attempted
- **Handoffs are logged** — every handoff creates an `EventRecord` with parent ID for tracing

### Handoff Example

```
Agent: backend-worker-42
State: Completed
Task: "Add UserProfile model"

Handoff to: frontend-worker-17
Context:
  - Created: src/models/user_profile.rs
  - Modified: src/models/mod.rs, src/db/schema.rs
  - API endpoints at: /api/v1/profiles (GET, POST, PUT)
  - Pending: avatar upload endpoint not yet implemented
  - Warnings: migration is backward-compatible but indexes are missing

Artifacts:
  - src/models/user_profile.rs (Create)
  - src/models/mod.rs (Modify)
  - src/db/schema.rs (Modify)
  - src/api/profiles.rs (Create)
```

## Progress Tracking

### Per-Step Recording

Each step in a task's lifecycle must record structured data in the event sourcing log:

```
Step                          | Data Recorded
Task Created                  | Task ID, Kind, Priority, Dependencies, Scope
Task Started                  | Task ID, Agent ID, Snapshot ID, Start Time
AI Inference                  | Model Used, Token Count, Duration, Prompt Size
Change Produced               | Files Modified, Lines Changed, Change Types
Validation Gate 1 (AST)       | Pass/Fail, Errors
Validation Gate 2 (TypeCheck) | Pass/Fail, Errors
Validation Gate 3 (Lint)      | Pass/Fail, Warnings
Validation Gate 4 (Security)  | Pass/Fail, Violations
Validation Gate 5 (Tests)     | Pass/Fail, Test Results
Validation Gate 6 (Semantic)  | Pass/Fail, Conflicts
Commit Proposed               | Proposal ID, Snapshot IDs, Reasoning
Commit Accepted / Rejected    | Commit ID or Rejection Reason
Task Complete                 | Total Duration, Total Tokens, Final State
```

### Progress Reporting

For human-facing updates, the agent should consolidate tracking data into concise summaries:

```
Summary format:
  [Project: auth-system]
  ├── Phase 1: Core Models  [3/3 tasks complete]
  │   ├── ✅ User model + migration
  │   ├── ✅ Profile model + migration
  │   └── ✅ Role enum + seed data
  ├── Phase 2: API Layer    [2/4 tasks complete]
  │   ├── ✅ Auth endpoints (login, register)
  │   ├── ✅ Profile endpoints (CRUD)
  │   ├── ⏳ Avatar upload    [worker running]
  │   └── ⏳ Rate limiting    [queued, depends on middleware]
  └── Phase 3: Frontend     [0/2 tasks complete]
      └── ⏳ Waiting on API layer
```

## Quality Gates

Before a task can be marked complete, these conditions must all be true:

```
Gate 1: AST valid       ── All modified files parse successfully
Gate 2: Type checks     ── Compiler produces no errors (cargo check / tsc)
Gate 3: Lint clean      ── No new lint violations
Gate 4: Secure          ── No security policy violations
Gate 5: Tests pass      ── All existing tests still pass
Gate 6: Semantics ok    ── No broken interfaces, traits, or schemas
```

### Additional Quality Rules

- **No regressions** — The change must not break any existing functionality
- **Documentation updated** — If the change adds or modifies a public API, docs must be updated in the same task batch
- **Tests updated or added** — New functionality must include tests in the same task batch
- **CHANGELOG entry** — If the change is user-visible, a changelog entry must be included
- **Migration included** — Schema changes must include the migration file in the same task batch

### Pass/Fail Decision Rules

```
ALL conditions → Task state = Passed → Ready for merge
ANY gate fails → Task state = Failed → Check retry budget
  IF retries remaining:
    → Task state = Retry
    → Escalate model tier or adjust context
    → Re-execute
  ELSE:
    → Task state = RetryExhausted
    → Escalate to human
    → Cancel dependent tasks

IF all gates pass BUT quality rules are not met:
  → Soft failure: flag for review but allow merge with coordinator approval
```

## Human Escalation Criteria

These conditions require an agent to stop and request human input before proceeding.

| # | Condition | Example | Severity |
|---|-----------|---------|----------|
| 1 | **Public API breaking change** | Changing function signature, removing public type, modifying trait | Critical |
| 2 | **Security-sensitive modification** | Auth logic, crypto, permissions, secrets handling | Critical |
| 3 | **Architecture decision** | New module structure, new dependency, new design pattern | High |
| 4 | **Dependency change** | Adding/removing/upgrading a dependency (crate, package, library) | High |
| 5 | **Impact exceeds threshold** | Change touches 10+ files, 3+ modules, or 2+ domains | High |
| 6 | **Budget escalation needed** | Task requires more tokens/time/retries than default budget | Medium |
| 7 | **Cross-domain change** | Modification in a domain the agent does not own | High |
| 8 | **Unrecoverable task failure** | All retries exhausted, dependent tasks blocked | Critical |
| 9 | **Deletion of code** | Any file deletion or removal of a public symbol | High |
| 10 | **Configuration change** | Modifying config files, CI pipeline, deployment settings | High |
| 11 | **Unsafe code** | Any `unsafe` block in Rust, or equivalent in other languages | High |
| 12 | **Semantic conflict detected** | Coordinator detected meaning-level conflict between agents | Critical |

### Escalation Protocol

```
WHEN escalation condition is met:
  1. Agent stops current operation
  2. Agent packages all relevant context:
     a. What was being done (task description)
     b. What triggered escalation (condition + details)
     c. What was attempted (actions taken)
     d. Proposed options (2-3 alternatives with tradeoffs)
  3. Agent publishes EscalationRequest event
  4. Agent transitions to Suspended state
  5. Human reviews and responds:
     a. Approve → Resume
     b. Reject with guidance → Modify + retry
     c. Reject outright → Cancel
  6. Max suspension duration applies (default: 5 minutes)
```

### Escalation Response Format

When escalating, the agent should present a structured decision request:

```
Request: Human approval needed
Reason: Public API breaking change
Details:
  - File: src/auth/service.rs
  - Change: `fn login(username: &str, password: &str) -> Result<Token>`
  - Proposed: `fn login(credentials: Credentials) -> Result<Token>`
  - Impact: 3 callers will need updates (auth-cli.rs, web-handler.rs, test-auth.rs)
Options:
  A. Apply change + update all callers (recommended — cleaner API)
  B. Add new method, keep old as deprecated (backward compatible, tech debt)
  C. Skip this change, keep existing API (no breaking change, less clean)
```

## Decision Records (ADR)

As the project evolves, agents should record architectural decisions.

### When to Record an ADR

```
RECORD an ADR when:
  - A significant architectural choice is made
  - A design alternative is considered and rejected
  - A convention or pattern is established
  - A dependency is added or changed
  - A tradeoff decision affects future development

SKIP an ADR for:
  - Routine implementation decisions (variable names, formatting)
  - Bug fix approaches (unless they reveal architectural issues)
  - Test strategy adjustments
```

### ADR Format

Follow the existing pattern in `docs/adr/`:

```markdown
---
title: ADR-NNNN: Title
tags: [adr, decision, relevant-tags]
related: [relevant-docs.md]
status: Proposed | Accepted (Phase N) | Deprecated | Superseded
date: YYYY-MM-DD
---

# ADR-NNNN: Title

## Context

What is the issue motivating this decision?

## Decision

What is the change being proposed?

## Rationale

Why is this decision the right one?

## Consequences

What becomes easier or harder?

## Implementation

How will this be implemented?
```

---

## Stub: Project-Specific Config

> **TODO: Fill per project.**
>
> ```
> Project-specific task patterns:
>   - Common decomposition templates: _______
>   - Preferred task sizes: _______
>   - Custom quality gates: _______
>
> Custom escalation contacts:
>   - Backend architecture: _______
>   - Frontend architecture: _______
>   - Infrastructure/DevOps: _______
>   - Security review: _______
>
> Project-specific quality rules:
>   - _______
>   - _______
>
> Standard labels/tags for tasks:
>   - _______
> ```

---

## Related Documents

| Document | Relationship |
|----------|-------------|
| [Workflow](../core/workflow.md) | End-to-end execution flow that PM conventions build on |
| [Task System](../core/task-system.md) | Task model and state machine used by project manager |
| [Scheduler](../core/scheduler.md) | How tasks are ordered and dispatched |
| [Agent Model](../agents/agent-model.md) | Agent roles and lifecycle that PM coordinates |
| [Coding Restrictions](../quality/coding-restriction.md) | Constraints that shape what tasks can do |
| [Error Handling](../quality/error-handling.md) | Error recovery strategies referenced in escalation |
| [Glossary](../glossary.md) | Terminology used in this document |
