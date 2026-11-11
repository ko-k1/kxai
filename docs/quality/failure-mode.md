---
title: Failure Mode Catalog
tags: [failure, errors, recovery, resilience, fault-tolerance]
related: [../quality/error-handling.md, ../core/consistency-model.md, ../core/security-model.md, ../quality/testing-strategy.md]
glossary: [Failure Mode, Failure Response Matrix, Failure Detection, Failure Recovery, Severity]
priority: required
reading_order: 6
---

# Failure Mode Catalog

Status: **Partial — risk catalog with a Current tested subset** as of 2026-11-12.
Detection, recovery, and prevention text below is proposed unless it explicitly
links to a current implementation or test. In particular, semantic locking,
rebase, deadlock detection, and tree-sitter conflict analysis are **not
implemented** (marked "(Future)" below). Three things the table leans on
exist only in part: the code graph is syntactic and detects no conflicts
([semantic indexing](../operations/semantic-indexing.md)), the one OS sandbox
is the optional OCI container for `bash`
([security model](../core/security-model.md#process-execution)), and the one
automated human escalation is the completion gate for high-risk changes
([workflow](../core/workflow.md#current-checks)).

## Design Principle

AI agents **will** fail. The system is designed to survive failures, not to
prevent them: every mode gets a detection mechanism, a recovery strategy, and
a prevention tactic.

## Failure Modes Overview

| # | Failure Mode | Category | Severity | Phase Detected |
|---|-------------|----------|----------|----------------|
| 1 | Context Conflict | Coordination | Medium | Assembly |
| 2 | Same-File Edit Collision | Coordination | Medium | Merge |
| 3 | Design Philosophy Drift | Quality | Low | Review |
| 4 | Dependency Collapse | Structural | High | Validation |
| 5 | Hallucination Chain | AI Quality | High | Validation |
| 6 | Merge Conflict | Coordination | Medium | Merge |
| 7 | Token Cost Explosion | Resource | Medium | Runtime |
| 8 | Agent Explosion | Resource | Critical | Scheduling |
| 9 | Recursive Loop | Logic | High | Runtime |
| 10 | Duplicate Work | Efficiency | Low | Scheduling |
| 11 | Token Runaway | Resource | High | Runtime |
| 12 | Infinite Loop | AI Quality | Critical | Runtime |
| 13 | Invalid Patch | AI Quality | Medium | Validation |
| 14 | Stale Context | AI Quality | Medium | Assembly |
| 15 | Contradictory Reasoning | AI Quality | High | Review |
| 16 | Prompt Injection | Security | Critical | Execution |
| 17 | Accidental Deletion | Security | Critical | Repository |
| 18 | Runaway Modification | Security | High | Repository |
| 19 | Bad Refactor | Quality | Medium | Validation |
| 20 | Deadlock | Coordination | Medium | Scheduling |

---

| # | Detection | Recovery | Prevention |
|---|-----------|----------|------------|
| 1 | Scope-overlap analysis at schedule time; semantic-index check (Future) | Reject second task until first completes; rebase (Future) | Semantic locking (Future); dependency-aware scheduling |
| 2 | Symbol-overlap (not line-level) conflict check at merge (tree-sitter analysis is Future) | Auto-merge non-overlapping symbols; else reject and re-queue | Serialize tasks touching symbols in the same file (symbol-level locking is Future) |
| 3 | Review agent flags pattern inconsistencies; lint-config diff across commits | Revert; re-queue with explicit pattern | Enforce global coding rules in validation; include architecture examples in context |
| 4 | Compiler (`cargo check`) catches all dependency breaks at once | Revert dependency change; parallel-fix all broken dependents | Impact analysis before dependency changes; lock shared public interfaces (Future) |
| 5 | Validation catches syntax/type errors; semantic (compiles-but-wrong) hallucinations need review | Trace causal chain via events; roll back before first hallucination | Validate every agent output before other agents see it; never pass unvalidated AI output along |
| 6 | Repository layer detects conflicting hunks at commit proposal | Auto-merge if possible, else reject with conflict report; rebase one side (Future) | Parallel tasks touch distinct symbols (finer-than-file locking is Future) |
| 7 | Per-task token budget tracking; alert past ~2x budget | Kill task, retry with smaller context, escalate to cheaper model | Knowledge compression (`../operations/knowledge-compression.md`); strict budgets at creation |
| 8 | Active agent count past threshold (e.g. >10 concurrent workers) | Queue new spawns; kill lowest-priority agents if critical | Hard scheduler concurrency limit; spawn only on complexity/impact/dependency/parallelizability signal |
| 9 | Spawn-chain depth past threshold (e.g. 10) | Kill deepest agent; block the spawn chain at the cycle | Spawn depth limit; cycle detection in task graph; only coordinators spawn |
| 10 | Task-hash comparison before spawn (same signature + context refs) | Cancel the duplicate; reuse the first result if compatible | Deduplicate at queue insertion; lock task scope (Future) |
| 11 | Per-call token counter; hard max-completion limit | Truncate at limit; mark task failed | Always set `max_tokens`; never unbounded generation |
| 12 | Per-task retry counter; per-phase timeout | Kill agent past max retries; escalate to human with full trace | Cap retries (budget `max_retries`); change strategy per retry (model tier, context) |
| 13 | Validation pipeline (AST, types, patch application) | Retry with the error message as context; escalate model tier | Exact file structure in context; structured output, not free-form diffs |
| 14 | Snapshot-staleness check at commit proposal (base hash vs HEAD) | Rebase on HEAD and re-validate, else retry from scratch (rebase is Future) | Lease locks with TTL; freshness checks for long tasks |
| 15 | Adherence check vs global rules and domain conventions; reviewer flags | Coordinator resolves direction | Include past decisions (episodic memory, Future) in context; state constraints explicitly |
| 16 | Input policy checks; reject instruction overrides | Reject response; terminate agent on clear malice; audit-log | Separate system prompt from user content; capability enforcement bounds what injected instructions can do |
| 17 | Repository capability check; deletes need explicit permission | Roll back to previous snapshot | Deletion requires explicit capability; out-of-scope deletes always denied; test-covered code needs human approval |
| 18 | Capability check on every write; file-count/scope limits | Snapshot rollback; terminate agent | Strict capability boundaries; per-task file cap; human gates for large modifications |
| 19 | Full test suite, benchmark comparison, security audit of changed lines, review agent | Roll back; re-queue with tighter instructions | Incremental changes; full test coverage; human review for complex refactors |
| 20 | Wait-for cycle detection (Future — no lock graph exists today) | Roll back lower-priority task, release locks, re-queue | Global lock ordering, lock timeouts, optimistic concurrency where possible |

---

## Failure Response Matrix

| Recovery Strategy | Description | Applies To |
|-----------------|-------------|------------|
| Auto-retry | Re-run with same config | 12, 13 |
| Retry with escalation | Higher-tier model | 5, 13, 14 |
| Retry with reduced scope | Tighten capability scope | 16, 18 |
| Rollback and restart | Undo changes, start fresh | 4, 5, 17, 19 |
| Cancel dependents | Fail all tasks downstream | 4, 8, 9 |
| Schedule later | Re-queue when resources available | 1, 2, 6, 8, 10, 20 |
| Human escalation | Ask a person to decide (manual today) | 3, 9, 11, 12, 15, 16, 19 |
| Auto-merge | Merge non-conflicting changes | 2, 6 |
| Lock wait timeout | Wait then retry | 20 |
| Context refresh | Reassemble context from current state | 14 |

## Related documents

- [Error Handling](../quality/error-handling.md)
- [Consistency model](../core/consistency-model.md)
- [Security Model](../core/security-model.md)
- [Testing Strategy](../quality/testing-strategy.md)
