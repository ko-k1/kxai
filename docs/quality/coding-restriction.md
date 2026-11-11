---
title: Coding Restrictions
tags: [restrictions, coding-rules, constraints, agent-behavior, scope]
related: [../core/security-model.md, ../core/consistency-model.md, ../agents/agent-model.md, ../operations/project-manager.md]
glossary: [Coding Restriction, Scope Bound, Validation Gate, Token Budget, Capability Bound, Forbidden Pattern, Deny by Default]
priority: required
reading_order: 3
---

# Coding Restrictions

Status: **Partial — normative policy with a limited Current enforcement
subset** as of 2026-11-11. The current enforceable boundary is documented in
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

File limits (Future): max 500 lines per single file write, max 10 files per
task, and max 2000 lines of file-read context are targets; no code enforces
them yet (byte-size limits do apply, see the
[security model](../core/security-model.md#size-and-traversal-bounds)).
Budgets (Current): 4000 tokens, 120s wall-clock, 3 retries
(`TaskBudget::default`) — agents cannot raise their own.

Quality constraints: no secrets in code (abstraction strips known patterns);
no `unsafe` without human review; no public trait/fn/type break without
coordinator consensus and dependent notification; no file deletion without
review (every `Delete` change triggers an extra gate); no blind dependency
upgrades (tests must stay green, no API breakage).

Semantic integrity: trait changes need coordinator notification + dependent
sign-off; public signature/module-export breaks without approval are denied;
schema changes must update or flag all consumers; only the owning domain lead
mutates its domain (others request via messages); removing the last usage of
a public symbol requires removing it or documenting why it stays.

## Agent-Scope Restrictions

Task scope = `task.context_refs`; every file operation checks path membership
— out-of-scope means deny + log. Agents cannot read other agents' memory,
mailbox, state, outputs (until committed), or reasoning logs; snapshots are
isolated and all inter-agent traffic goes through the event bus. No
self-modification: capabilities, task definition, timeout/budget/retries,
validation pipeline, and self-completion without validation are all denied.
No escalation: workers never spawn, roles never self-promote, capabilities
are never granted to others, and no agent touches another's subscriptions.

## Validation Gates

All 6 gates must pass before merge — no bypass (an unrunnable gate blocks the
change until available):

```
Gate 1: AST Validation     ── "Is the syntax valid?"               (hard)
Gate 2: Type Check         ── "Do the types align?"                (hard)
Gate 3: Lint               ── "Does it follow style conventions?"  (soft)
Gate 4: Security Policy    ── "Does it introduce vulnerabilities?" (hard)
Gate 5: Existing Tests     ── "Does it break anything?"            (soft)
Gate 6: Semantic Check     ── "Does it break interfaces/traits?"   (hard)
```

Hard-gate failure rejects immediately; soft-gate failure must be fixed before
re-submit (warnings may proceed with coordinator approval). Three validation
failures escalate the task to a human — no further automated retries.

## Budget Constraints

| Budget | Default | Behavior on Exhaustion |
|--------|---------|------------------------|
| Token budget | 4000 tokens | Stop immediately, report partial results → retry with escalation → human |
| Time budget | 120 seconds wall-clock (incl. LLM inference) | Suspend → may retry → human if exhausted |
| Retry budget | 3 attempts | RetryExhausted → human escalation |

No agent may raise, borrow, or extend budgets; retry budget resets on task
re-creation, not on re-queue.

## Forbidden Patterns

Never allowed, regardless of role: `eval`/dynamic exec, unapproved shell use,
runtime-loaded libraries/plugins, self-modifying code; filesystem access
outside the snapshot, secret env reads, `/proc`/`/sys`, unpermitted sockets,
shared temp writes; shared mutable inter-agent state, global mutation,
capability/permission edits, subscription edits, event-log deletion or
mutation; validation skipping, error/capability-log suppression, hidden
operations, ID impersonation; secrets in code/comments/docs/logs, sensitive
log data, exfiltration beyond the configured LLM API, cross-lifecycle caching
without an explicit storage layer.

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

## Related documents

| Document | Relationship |
|----------|-------------|
| [Security Model](../core/security-model.md) | Capability enforcement and isolation backing these restrictions |
| [Consistency Model](../core/consistency-model.md) | Semantic locking and integrity rules referenced here |
| [Agent Model](../agents/agent-model.md) | Agent roles and capabilities that these restrictions govern |
| [Project Manager](../operations/project-manager.md) | Workflow rules that complement these coding restrictions |
| [Error Handling](../quality/error-handling.md) | What happens when a restriction is violated |
| [Glossary](../glossary.md) | Terminology used in this document |
