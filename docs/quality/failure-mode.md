---
title: Failure Mode Catalog
tags: [failure, errors, recovery, resilience, fault-tolerance]
related: [../quality/error-handling.md, ../core/consistency-model.md, ../core/security-model.md, ../quality/testing-strategy.md]
glossary: [Failure Mode, Failure Response Matrix, Failure Detection, Failure Recovery, Severity]
priority: required
reading_order: 6
---

# Failure Mode Catalog

Status: **Future risk catalog with a Current tested subset** as of 2026-07-26.
Detection, recovery, and prevention text below is proposed unless it explicitly
links to a current implementation or test. In particular, semantic locking,
semantic indexing, rebase, deadlock detection, and automated human escalation
are not implemented.

## Design Principle

AI agents **will** fail. The system is designed to survive failures, not to prevent them. Every failure mode has a detection mechanism, a recovery strategy, and a prevention tactic.

```
AI succeeds sometimes  →  No.  System survives failures.
```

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

### 1. Context Conflict

**Description:** Two agents receive overlapping or contradictory context, leading to incompatible changes.

**Detection:** Scope overlap analysis in scheduler. Semantic index check at task creation.

**Recovery:** Reject the second task until the first completes. Rebase on completion.

**Prevention:** Semantic locking on shared resources. Dependency-aware scheduling.

### 2. Same-File Edit Collision

**Description:** Two agents modify different parts of the same file in incompatible ways.

**Detection:** Tree-sitter based conflict detection at merge time. Not just line-level diff — check for overlapping symbol modifications.

**Recovery:** Auto-merge if non-overlapping symbols. Reject and re-queue if conflicting.

**Prevention:** Symbol-level lock granularity. If two tasks touch symbols in the same file, serialize them.

### 3. Design Philosophy Drift

**Description:** Different agents introduce inconsistent architectural patterns (e.g., one uses Result, another uses exceptions).

**Detection:** Code review agent flags pattern inconsistencies. Lint config diff across commits.

**Recovery:** Revert inconsistent changes. Re-queue with explicit pattern specification.

**Prevention:** Enforce global coding rules in the validation pipeline. Include architecture examples in context assembly.

### 4. Dependency Collapse

**Description:** A change to a shared dependency breaks multiple dependent modules simultaneously.

**Detection:** `cargo check` / `tsc` — the compiler catches all dependency breaks at once.

**Recovery:** Revert the dependency change. Schedule parallel fix tasks for all broken dependents.

**Prevention:** Impact analysis before any dependency change. Semantic lock on shared public interfaces.

### 5. Hallucination Chain

**Description:** One agent's hallucinated output is consumed by another agent, which builds on the incorrect foundation.

**Detection:** Validation pipeline catches syntax/type errors from the first hallucination. But semantic hallucinations (wrong logic that compiles) need review.

**Recovery:** Trace the causal chain through event sourcing. Roll back to before the first hallucination.

**Prevention:** Each agent's output is validated before being visible to other agents. Never pass unvalidated AI output between agents.

### 6. Merge Conflict

**Description:** Standard git-like conflict when two agents modify the same lines.

**Detection:** Repository layer detects conflicting hunks at commit proposal time.

**Recovery:** Auto-merge if possible. Reject with conflict report. Rebase one agent's changes.

**Prevention:** Semantic locking at finer granularity than file-level. Parallel tasks should touch distinct symbols.

### 7. Token Cost Explosion

**Description:** A single task consumes far more tokens than budgeted, driving up costs.

**Detection:** Token budget tracking per task. Alert on >2x budget consumption.

**Recovery:** Kill the task and retry with smaller context budget. Escalate to cheaper model.

**Prevention:** Knowledge compression (see docs/knowledge-compression.md). Strict token budgets at task creation.

### 8. Agent Explosion

**Description:** The coordinator spawns too many agents simultaneously, overwhelming system resources.

**Detection:** Active agent count exceeds threshold (e.g., >10 concurrent workers).

**Recovery:** Queue new spawn requests. Kill lowest-priority agents if resources critically low.

**Prevention:** Hard concurrency limit. Spawn conditions (complexity score, file impact, dependency count, parallelizability). Never spawn indiscriminately.

### 9. Recursive Loop

**Description:** Agent A spawns Agent B which spawns Agent A (or deeper cycle). Agents call each other in an infinite regress.

**Detection:** Spawn depth tracking. If an agent's spawn chain depth exceeds threshold (e.g., 10), flag as recursion.

**Recovery:** Kill the deepest agent. Block the spawn chain at the cycle detection point.

**Prevention:** Spawn depth limit. Cycle detection in task dependency graph. Only the coordinator can spawn agents (not agents themselves).

### 10. Duplicate Work

**Description:** Two agents independently work on the same task or overlapping tasks.

**Detection:** Task hash comparison before spawn. Same task signature + same context refs = duplicate.

**Recovery:** Cancel the second agent. Reuse the first agent's result if compatible.

**Prevention:** Task deduplication at queue insertion. Semantic lock on task scope.

### 11. Token Runaway

**Description:** An agent keeps generating tokens without stopping (e.g., producing infinite output).

**Detection:** Token counter per inference call. Hard limit on max completion tokens.

**Recovery:** Truncate output after limit. Mark task as failed.

**Prevention:** Always set `max_tokens` on LLM calls. Never use unbounded generation.

### 12. Infinite Loop

**Description:** Agent enters a loop of "think → produce action → validate failure → retry → think..." without convergence.

**Detection:** Retry counter per task. Timeout per execution phase.

**Recovery:** Kill agent after max retries. Escalate to human with full trace.

**Prevention:** Hard limit on retries (3-5 max). Different strategy on each retry (escalate model, adjust context).

### 13. Invalid Patch

**Description:** AI produces a code change that doesn't apply cleanly (wrong line numbers, syntax errors, incomplete changes).

**Detection:** Validation pipeline — AST check fails, type check fails, or patch application fails.

**Recovery:** Retry with error message as context for the next AI call. Escalate model tier.

**Prevention:** Include exact file structure in context. Use structured output format (not free-form diffs).

### 14. Stale Context

**Description:** Agent operates on outdated code snapshot while another agent has committed changes to the same area.

**Detection:** Snapshot staleness check at commit proposal time. Compare base snapshot hash with current HEAD.

**Recovery:** Rebase the agent's changes on current HEAD. Re-run validation. If conflicts, retry from scratch.

**Prevention:** Lease locks with TTL. Periodic context freshness checks for long-running tasks.

### 15. Contradictory Reasoning

**Description:** Agent makes a decision that contradicts an earlier decision in the same session or a previous session.

**Detection:** Adherence check against global rules and domain conventions. Review agent flags inconsistencies.

**Recovery:** Flag to coordinator for resolution. Coordinator decides which direction to follow.

**Prevention:** Include relevant past decisions (episodic memory) in context. Explicitly state constraints.

### 16. Prompt Injection

**Description:** User-provided content in the prompt instructs the agent to ignore system instructions and perform malicious actions.

**Detection:** Input sanitization layer. Detect separator-breaking patterns, instruction overrides, base64 payloads.

**Recovery:** Reject the response. Terminate the agent if intent is clearly malicious. Log for audit.

**Prevention:** Strict separation of system prompt from user content. Capability enforcement at the action level (agent can't act on injected instructions if it lacks permissions).

### 17. Accidental Deletion

**Description:** Agent deletes files or code that should not be removed.

**Detection:** Capability check at repository layer. Delete operations require explicit permission.

**Recovery:** Repository-level rollback to previous snapshot.

**Prevention:** Deletion requires explicit capability. Deletion of non-task-scope files is always denied. Deletion of test-covered code requires human approval.

### 18. Runaway Modification

**Description:** Agent starts modifying files beyond its scope or in an unconstrained manner.

**Detection:** Capability check at every write operation. If agent exceeds file count or scope limits, block.

**Recovery:** Snapshot rollback. Terminate agent.

**Prevention:** Strict capability boundaries. Max file count per task. Human approval gates for large modifications.

### 19. Bad Refactor

**Description:** Agent's refactoring introduces logical errors, performance regressions, or security vulnerabilities while passing type checks.

**Detection:** Full test suite run. Performance benchmark comparison. Security audit of changed lines. Code review agent.

**Recovery:** Rollback refactor. Re-queue with more specific instructions.

**Prevention:** Incremental changes (one refactor at a time). Full test coverage requirement. Human review for complex refactors.

### 20. Deadlock

**Description:** Agent A holds lock on resource X and needs resource Y. Agent B holds lock on resource Y and needs resource X.

**Detection:** Lock wait graph cycle detection in the scheduler. If a wait-for cycle exists, deadlock detected.

**Recovery:** Rollback the lower-priority agent's task. Release its locks. Re-queue for later execution.

**Prevention:** Lock ordering (always acquire locks in a consistent global order). Lock timeouts. Optimistic concurrency where possible.

---

## Failure Response Matrix

| Recovery Strategy | Description | Applies To |
|-----------------|-------------|------------|
| Auto-retry | Re-run the task with same config | 12, 13 |
| Retry with escalation | Use higher-tier model | 5, 13, 14 |
| Retry with isolation | Use stronger sandbox | 16, 18 |
| Rollback and restart | Undo changes, start fresh | 4, 5, 17, 19 |
| Cancel dependents | Fail all tasks downstream | 4, 8, 9 |
| Schedule later | Re-queue when resources available | 1, 2, 6, 8, 10, 20 |
| Human escalation | Ask a person to decide | 3, 9, 11, 12, 15, 16, 19 |
| Auto-merge | Merge non-conflicting changes | 2, 6 |
| Lock wait timeout | Wait then retry | 20 |
| Context refresh | Reassemble context from current state | 14 |
