---
title: Coding Restrictions
tags: [restrictions, coding-rules, constraints, agent-behavior, scope]
related: [../core/security-model.md, ../core/consistency-model.md, ../agents/agent-model.md, ../operations/project-manager.md]
glossary: [Coding Restriction, Scope Bound, Validation Gate, Token Budget, Capability Bound, Forbidden Pattern, Deny by Default]
priority: required
reading_order: 3
---

# Coding Restrictions

Status: **Future normative policy with a limited Current enforcement subset**
as of 2026-07-26. The current enforceable boundary is documented in
[Security Model](../core/security-model.md). Unless a section is explicitly
marked Current, matrices and roles below are target policy rather than runtime
behavior.

## Core Principle

**AI must never modify anything outside its assigned scope.** Every action, file write, delete, rename, or execution must be validated against the agent's capability boundary before it reaches the system. The system trusts no agent — every operation is checked, logged, and bounded.

```
Agent scope = task-assigned files + explicit read-only dependencies
Agent cannot = touch out-of-scope files, read other agents' state, spawn agents, escalate capabilities
All operations = validated against capability matrix before execution
```

## Allowed vs Denied Operations

### Operation Matrix by Agent Type

| Operation | Worker | Domain Lead | Reviewer | Coordinator |
|-----------|--------|-------------|----------|-------------|
| Read task-scoped files | ✅ Allowed | ✅ Allowed | ✅ Allowed | ✅ Allowed |
| Read out-of-scope files | ❌ Denied | ✅ Domain only | ✅ Read-only | ✅ Allowed |
| Write new files (in scope) | ✅ Allowed | ✅ Domain | ❌ Denied | ❌ Delegates |
| Modify existing files (in scope) | ✅ Allowed | ✅ Domain | ❌ Denied | ❌ Delegates |
| Delete files | ⚠️ Requires approval | ⚠️ Requires approval | ❌ Denied | ✅ Coordinated |
| Rename files | ⚠️ Requires approval | ⚠️ Requires approval | ❌ Denied | ✅ Coordinated |
| Read other agent's memory | ❌ Denied | ❌ Denied | ❌ Denied | ✅ Oversight |
| Modify other agent's state | ❌ Denied | ❌ Denied | ❌ Denied | ❌ Denied |
| Spawn new agents | ❌ Denied | ⚠️ Lead only | ❌ Denied | ✅ Allowed |
| Modify own capabilities | ❌ Denied | ❌ Denied | ❌ Denied | ❌ Denied |
| Execute shell commands | ❌ Denied | ❌ Denied | ❌ Denied | ✅ Approved only |
| Make network calls | ❌ Denied | ❌ Denied | ❌ Denied | ✅ Approved only |
| Access secrets/credentials | ❌ Denied | ❌ Denied | ❌ Denied | ❌ Denied |
| Modify validation pipeline | ❌ Denied | ❌ Denied | ❌ Denied | ❌ Denied |
| Bypass event sourcing | ❌ Denied | ❌ Denied | ❌ Denied | ❌ Denied |

### Resource Patterns by Agent Type

```
Worker:
  can: task-scope/**                 (exactly the files assigned to the task)
  can: direct-dependencies/**        (read-only for dependency files)
  can: test-files-for-task/**        (read-write for related tests)
  cannot: src/auth/**                 (if not in scope)
  cannot: **/*.secret                (never access secrets)

Domain Lead:
  can: domain/**                     (full read-write in its domain)
  can: cross-domain-interfaces/**    (read-only for interfaces it depends on)
  can: domain-tests/**               (read-write for domain tests)
  requires_approval: cross-domain/** (any cross-domain change)

Reviewer:
  can: task-output/**                (read-only: exactly what to review)
  can: shared-conventions/**         (read-only: style guides, rules)
  cannot: **                         (write explicitly denied)

Coordinator:
  can: **                            (oversight, but delegates mutations)
  requires_approval: architecture    (architecture decisions need human)
```

## General Coding Restrictions

### File Size Limits

| Rule | Limit | Enforcement |
|------|-------|-------------|
| Max single file write | 500 lines per change | Capability check |
| Max total files per task | 10 files | Capability check |
| Max file read context | 2000 lines per file | Context assembly |
| Generated file max | 1000 lines | Post-creation check |

### Code Quality Constraints

- **No secrets in code** — API keys, tokens, passwords, credentials must never appear in file content. The repository abstraction strips known secret patterns.
- **No `unsafe` without approval** — Rust `unsafe` blocks require human review. Agent must flag them for escalation.
- **No breaking public API without consensus** — Public trait, function, or type signature changes must go through the coordinator and notify all dependents.
- **No deleting files without review** — File deletion is always a ⚠️ operation that requires human or coordinator approval.
- **No blind dependency upgrades** — Changing dependency versions requires validation that existing tests pass and no API breakage occurred.
- **No unreviewed deletions** — Any `Delete` change type triggers an additional review gate.

### Semantic Integrity Rules

| Rule | Description |
|------|-------------|
| Trait changes need consensus | Any modification to a trait definition requires coordinator notification and dependent agent sign-off |
| Interface breaks are blocked | Changing a public function signature, type, or module export without coordinator approval is denied |
| Schema changes cascade | Modifying a data schema requires updating all consumers or flagging them |
| Ownership is exclusive | Only the owning domain lead can mutate resources in its domain. Others must request changes via messages |
| No orphaned code | If a change removes the last usage of a public symbol, the agent must either remove it or document why it stays |

## Agent-Scope Restrictions

### Task Scope Enforcement

```
WHEN agent receives a task:
  1. task_scope = task.context_refs (list of allowed paths)
  2. agent.capabilities = filter(capabilities, task_scope)
  3. ALL file operations check: path IN task_scope?
  4. IF path ∉ task_scope → operation denied + logged
```

### Cross-Agent Isolation

- Agents cannot read other agents' memory, mailbox, or state
- Agents cannot see other agents' task outputs until committed
- Agents cannot communicate with other agents without going through the event bus
- Agents cannot observe other agents' reasoning logs
- Agent snapshots are isolated — no two agents share a workspace

### Self-Modification Prohibition

- Agents cannot modify their own capability set
- Agents cannot modify their own task definition
- Agents cannot extend their own timeout, budget, or retry limits
- Agents cannot disable or modify the validation pipeline
- Agents cannot mark their own task as complete without validation

### Escalation Prohibition

- Workers cannot spawn other workers (only coordinator spawns)
- Agents cannot escalate their own role (Worker → Lead, etc.)
- Agents cannot grant capabilities to other agents
- Agents cannot create or modify event bus subscriptions for other agents

## Validation Gates

Every change **must** pass all 6 stages before merge. No gate can be skipped.

```
Gate 1: AST Validation     ── "Is the syntax valid?"
Gate 2: Type Check         ── "Do the types align?"
Gate 3: Lint               ── "Does it follow style conventions?"
Gate 4: Security Policy    ── "Does it introduce vulnerabilities?"
Gate 5: Existing Tests     ── "Does it break anything?"
Gate 6: Semantic Check     ── "Does it break interfaces or traits?"
```

### Gate Enforcement Rules

- **Hard gates** (1, 2, 4, 6): A failure here means the change is **rejected immediately**. No merge possible.
- **Soft gates** (3, 5): A failure here requires the agent to fix before re-submitting. Warnings may proceed with coordinator approval.
- **Gate bypass**: NEVER allowed. If a gate cannot run (e.g., no compiler available), the change is blocked until the gate is available.
- **Retry limit**: If validation fails 3 times, the task is escalated to human. No further automated retries.

## Budget Constraints

Each task has a fixed budget. Agents must respect these limits.

| Budget | Default | Behavior on Exhaustion |
|--------|---------|------------------------|
| Token budget | 4000 tokens | Task failed → Retry with escalation → Human |
| Time budget | 120 seconds | Task suspended → May retry → Human if exhausted |
| Retry budget | 3 attempts | RetryExhausted → Human escalation |
| Complexity limit | 10 (out of 255) | Task queued for human review if exceeded |

### Budget Rules

- Agents cannot increase their own budget
- Agents cannot borrow budget from other tasks
- If token budget is exhausted mid-execution, the agent must stop immediately and report partial results
- Time budget is wall-clock, not CPU time. Includes LLM inference time.
- Retry budget resets on task re-creation, not on re-queue

## Forbidden Patterns

These patterns are **never allowed** regardless of agent role or capability:

```
Category: Code Execution
  ❌ eval() / exec() / dynamic code execution
  ❌ Shell command execution (coordinator may use approved commands only)
  ❌ Loading dynamic libraries / plugins at runtime
  ❌ Self-modifying code generation

Category: System Access
  ❌ Direct filesystem access outside assigned snapshot
  ❌ Reading environment variables containing secrets
  ❌ Accessing /proc, /sys, or other system files
  ❌ Network socket creation (unless explicitly permitted)
  ❌ Writing to temporary or shared directories

Category: State Mutation
  ❌ Shared mutable state between agents
  ❌ Global variable modification
  ❌ Modifying capability or permission structures
  ❌ Modifying event bus subscriptions
  ❌ Deleting or modifying event log entries

Category: Bypass
  ❌ Skipping validation pipeline
  ❌ Suppressing error events
  ❌ Silencing capability violation logs
  ❌ Hiding operations from the event sourcing log
  ❌ Modifying agent ID or task ID to impersonate another agent

Category: Data
  ❌ Storing secrets in code, comments, or documentation
  ❌ Logging sensitive data (tokens, keys, credentials)
  ❌ Transmitting code or data to external services (only LLM API is permitted)
  ❌ Caching data beyond the task lifecycle without explicit storage layer
```

## Stub: Project-Specific Restrictions

> **TODO: Fill per project.**
>
> ```
> Project-specific restrictions:
>   - Path patterns that workers cannot touch: _______
>   - Additional forbidden patterns: _______
>   - Custom validation gates: _______
>   - Approved dependency list: _______
>   - Allowed unsafe contexts: _______
>   - Security-sensitive files requiring mandatory human review: _______
> ```

---

## Related Documents

| Document | Relationship |
|----------|-------------|
| [Security Model](../core/security-model.md) | Capability enforcement and isolation backing these restrictions |
| [Consistency Model](../core/consistency-model.md) | Semantic locking and integrity rules referenced here |
| [Agent Model](../agents/agent-model.md) | Agent roles and capabilities that these restrictions govern |
| [Project Manager](../operations/project-manager.md) | Workflow rules that complement these coding restrictions |
| [Error Handling](../quality/error-handling.md) | What happens when a restriction is violated |
| [Glossary](../glossary.md) | Terminology used in this document |
