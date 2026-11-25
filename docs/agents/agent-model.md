---
title: Agent Model
tags: [agent, lifecycle, hierarchy, capabilities, actor-model, concurrency]
related: [../architecture/architecture.md, ../core/event-system.md, ../core/security-model.md, ../core/workflow.md, ../glossary.md]
glossary: [Agent, Actor Model, Capability, Mailbox, AgentState, Domain Lead, Coordinator]
priority: required
reading_order: 1
---

# Agent Model

Status: **Partial — general-agent design with a Current subset: code
workers, coordinators, and since I-052 a Tester step, a Planner, and Domain
Leads that coordinate one area of a large task** as of 2026-11-25.

> **⚠️ Design document.** The general agent hierarchy (a permanent Root
> Coordinator, long-lived Domain Leads with domain context and peer sync) and
> the lifecycle below are **not implemented**; a Domain Lead today is a
> coordinator for one area of one task ([specialist
> roles](../core/adaptive-orchestration.md#specialist-agent-roles-design)),
> and the runtime suspends tasks, not agents
> ([suspension](../core/execution-runtime.md#suspension-on-provider-outages)). What runs today is described in
> [Worker Agent](worker-agent.md): `CodeWorkerAgent` executes file-scoped code
> tasks through an injected `SamplingBackend`, and `CoordinatorAgent` runs one
> child per step of a task's plan and reconciles them from runtime snapshots.
> Neither implements the planned general hierarchy. The one pause that exists
> is a human's ([steering](interaction-model.md#steering-a-worker)).
> [`dev/gaps.md`](../../dev/gaps.md#agent-hierarchy) has each component's state.

## Core Definition

An agent is a **stateful, event-driven actor** with scoped capabilities and an
isolated execution context: planner, memory (working/episodic/semantic),
policy, tools, permissions, and an LLM backend as one replaceable component.

```rust
struct Agent { id: AgentId, role: Role, capabilities: Vec<Capability>,
               state: AgentState, mailbox: Mailbox, memory: MemoryStore }
```

## Agent ≠ LLM

The LLM is a replaceable inference backend, not the agent. An agent maintains
state across invocations, owns a mailbox, follows behavior policies, holds
scoped permissions, and can run deterministic fallbacks without an LLM. Swap
providers freely; fall back to rules when AI is unnecessary; use different
models per task.

## Agent Hierarchy

```
Root Coordinator (system planning, global context, spawns domain leads, resolves conflicts)
  └── Domain Lead, long-lived per project session (owns domain context, spawns/validates workers, peer sync)
        └── Worker, ephemeral per task (fresh context, isolated snapshot, discarded after report)
```

## Agent Lifecycle

`AgentState` (`crates/core/src/agent.rs`) names the designed lifecycle in nine
states: Spawned → Assembling (context + snapshot) → Executing (LLM if needed)
→ Validating (AST → TypeCheck → Lint → Security → Tests) → Passing, or
Failing → Retrying (while retries remain, back to Executing); an executing
agent can be Suspended (contention, review, dependency wait, budget hold;
resume on release), and every path ends at Destroyed (resources freed, event
logged). The enum checks its transitions, but the runtime does not drive it
and it is deprecated: the runtime drives `LifecycleState`
([execution runtime](../core/execution-runtime.md#lifecycle)). Whether the
work merged or ran out of retries is the task's state
([task system](../core/task-system.md#authoritative-states)).

Suspension preserves state and snapshot without freshness guarantees, releases
locks (re-acquire on resume), counts toward the task deadline, defaults to a
5-minute max, then cancels the task and destroys the agent. Resume triggers:
resource released, human approval, dependency resolved, budget refreshed,
coordinator preemption lifted.

## Spawn Conditions

Spawn only when the deterministic pipeline cannot resolve the task.
[Adaptive Orchestration](../core/adaptive-orchestration.md)
([ADR-0013](../adr/0013-adaptive-orchestration.md)) owns this decision: a
deterministic policy picks the execution mode from the task's file impact
(target count), its dependencies (code-graph coupling), and its risk, which
also say what can run in parallel; spawning is a granted capability. The
[complexity score](../operations/model-router.md#complexity-scoring) is not an
input (decided 2026-11-13): it is built from the same facts and chooses the
model tier, not whether to split.

## Capability Security

```rust
struct Capability { resource: ResourcePattern, actions: Vec<Action> }
```

Assign least privilege, e.g. test agents get `tests/*` + read-only `src/*`,
backend workers get `api/src/*` + `db/migrations/*`, reviewers get
read-only-any. This bounds runaway modifications, accidental deletion, prompt
injection, and bad refactors. Enforcement lives in the security model, not here.

## Communication Model

Message passing over the event bus; no shared mutable state; async;
bounded message sizes; full audit/replay logging.

```rust
enum Message { TaskRequest(Task), TaskResult(Result), CapabilityRequest(Capability),
               LockRequest(ResourceId), Event(Event) }
```

Peer-to-peer is allowed within a domain; cross-domain traffic routes through
domain leads.

## Concurrency Model

Isolated snapshots per agent, optimistic concurrency by default, semantic
locks for critical resources (trait definitions, public API schemas), lease
locks with timeouts against deadlocks, and deadlock detection with rollback
and retry.

## Agent Types (Built-in)

| Agent | Role | Lifespan |
|-------|------|----------|
| Coordinator | System orchestration | Permanent |
| Backend / Frontend / Infra / QA Lead | Domain ownership | Session |
| Worker | Single task execution | Ephemeral |
| Reviewer | Code review | Ephemeral |
| Planner | Task decomposition | Ephemeral |

## Decision Rules

```
On matching event: if spawn conditions met → spawn, assign capabilities,
assemble context, execute; else queue for later.
On validation failure: first determine whether the world changed or the
hypothesis was wrong. World changed → re-observe and rebase or replan.
Hypothesis wrong, retries remaining → Retry (escalate model tier, reassemble
context with errors, re-execute); else RetryExhausted → escalate to human
with task + error history.
```

## Semantic extension

**Future** ([ADR-0010](../adr/0010-semantic-world-direction.md); detail in
[Semantic Agent](../semantic/semantic-agent.md)). The actor model above stays;
agents gain an explicit relation to the shared world:

- **Two separate axes.** Execution state (running, suspended, completed,
  failed) is tracked apart from cognitive state (known, unknown, hypothesis,
  stale, conflict). One enum must not encode both.
- **Text grants no authority.** Capabilities bound what an agent may observe,
  propose, or execute; a valid-looking instruction from a model changes
  nothing until the runtime validates it. This is already how code workers
  run.
- **Compiled context.** Agents receive a projection chosen by the
  [Context Compiler](../semantic/context-compiler.md), never an omniscient
  transcript; the worker code map is the first such projection.
- **Semantic handoff.** A handoff passes task, entity, state, evidence,
  unknowns, assumptions, dependencies, and intent by reference, so the
  receiver does not reconstruct them from history.
- **Results are evidence.** Agent output enters the
  [Evidence Graph](../semantic/evidence-graph.md) and may need independent or
  deterministic verification before it counts as fact.

---

## Related documents

| Document | Relationship |
|----------|-------------|
| [Architecture](../architecture/architecture.md) | The hierarchy and event bus agents operate on |
| [Semantic Agent](../semantic/semantic-agent.md) | Future semantic extension of agents |
| [Event System](../core/event-system.md) | Message types and event bus for agent communication |
| [Security Model](../core/security-model.md) | Capability enforcement and confirmation policy |
| [Workflow](../core/workflow.md) | How agents participate in the end-to-end flow |
| [Glossary](../glossary.md) | Agent-related terminology |
