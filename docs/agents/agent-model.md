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
Leads that coordinate one area of a large task; the hierarchy's root and
the semantic handoff are designed, accepted, and built: the handoff down to
a child and a staged step's assumptions rolled up to the ancestor that
commits ([design](#the-root-and-the-semantic-handoff-design-i-078), I-078)** as of 2026-11-29.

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

## The root and the semantic handoff (design, I-078)

**Accepted by the user 2026-11-29 (I-078 S1), with every recommendation below. Decisions 3 to 7 are built ([built so far](#built-so-far), S2 and S3); 1 and 2 decide what exists, and 8 what is not built.** It designs the
[hierarchy](#agent-hierarchy)'s root for one daemon and the
[semantic handoff](#semantic-extension) between a parent task and a child
task; long-lived Domain Leads and the other parts of the semantic extension
stay Future.

### Evidence

- **What a delegation's root does today.** A chat turn's `run_coding_task`
  submits one top-level task ([conversational
  agent](conversational-agent.md)). The factory plans it: the policy and the
  policy gateway (with the Planner's ordering, I-052 S3) choose the steps, and
  a plan of several steps runs as a `CoordinatorAgent`
  (`crates/agents/src/coordinator.rs`), which starts one child per step, a
  Domain Lead per area on large plans (I-052 S4), and validates the combined
  change once. Context reaches every model call compiled from the world by
  its files (I-060, I-065), and a conversation's delegated tasks are kept in
  its ledger (I-069, `crates/application/src/ledger.rs`). Conflicts between
  tasks are settled deterministically by the scheduler, definition locks,
  and the workflow's checks ([consistency model](../core/consistency-model.md)).
  Each part the sketch gives the root coordinator (planning, global context,
  spawning Domain Leads, resolving conflicts) already belongs to one of these,
  per delegation; nothing plans across delegations.
- **What a coordinator's child inherits.** `child_for` copies the parent's
  description (`<parent's description> — <its targets>`), its whole brief
  (acceptance criteria, constraints, risk), its retry feedback, session,
  read-only context, and budget share; `order_children` adds which files the
  other steps change and which earlier steps it builds on. A child compiles
  its own memory, world facts, and recent events from its targets.
- **What a `spawn_subtask` child inherits.** The same `child_for`, then its
  description is replaced by the parent worker's words
  (`crates/agents/src/worker/spawn.rs:315`), so the parent task's own words
  are gone; the parent worker's assumptions (I-077) are not passed.
- **Unknowns.** The policy gateway's answer carries `missing_information`
  (`koteli_core::task_policy::GatewayAnswer`), what its model says it would
  need to be sure; it is parsed and never read. The plan's `unresolved`
  holds one kind, "coupling of the targets is unknown", which the gateway is
  asked to settle, and becomes a memory `unknown` only after the task ends.
- **Assumptions and staging.** Code workers, the Tester included, state
  assumptions; coordinators and Domain Leads state none (I-077 decision 1).
  In the daemon every coordinator's step stages its accepted change for the
  coordinator instead of committing it (`factory.rs`, `with_staging`), so a
  step's change advances no world version: a sibling's staged change to a
  definition a step assumed invalidates nothing, and the coordinator's
  `assumptions` check reads only its own attempt's assumptions, which are
  always empty. A step's assumptions are recorded with its attempt and never
  checked when its change lands.

### Options

| The root | For | Against |
|---|---|---|
| R1. The delegation's top-level task: its coordinator, when its plan splits, is the root coordinator | Every role already runs there; no new agent or model call | Nothing plans across delegations of one conversation |
| R2. A coordinator per conversation, living while the conversation does | Could plan across delegations | A long-lived agent and new model calls (non-goals); the ledger already gives each turn the conversation's tasks |
| R3. One per daemon | Could plan across conversations | Conversations are separate users' work; the scheduler already shares the slots |

| A handoff carries | For | Against |
|---|---|---|
| H1. Only what the world does not hold: the parent's intent, its unknowns, and a worker parent's assumptions | Entities, evidence, memory, and dependencies are already compiled per child from its files, so nothing is duplicated | A child cannot see what its parent saw unless it is in the world |
| H2. Everything the sketch lists, copied | One self-contained record | Duplicates the compiled context and goes stale with it |

| Assumptions across a handoff | For | Against |
|---|---|---|
| A1. Down from a `spawn_subtask` parent, and up from every staged child to the ancestor that commits | Covers both gaps found: the lost parent's reliance, and the step whose assumptions are never checked | Up needs the combined change compared with the steps' assumptions |
| A2. Down only | Smaller | A step's assumptions stay unchecked when its change lands |

### Decisions

1. **The root is the delegation's top-level task (R1).** The policy, the
   gateway, and the Planner plan it; its coordinator, when the plan splits,
   is the root coordinator, and Domain Leads are its nested coordinators; the
   conversation's ledger and the compiled context are its global context;
   the scheduler, definition locks, and the workflow resolve conflicts. No
   permanent or per-conversation agent, and no new model call. The agent
   model's table and glossary say so once built.
2. **A Domain Lead keeps nothing beyond its task.** It stays a coordinator
   for one area of one task; a long-lived lead stays Future.
3. **The handoff record (H1).** A child task gains an optional `handoff`,
   copied when the child is made, so a child that outlives a restart or its
   parent's attempt still has it: `from` (the parent task), `intent` (the
   parent's first description line, set only when the child's description
   does not start with it, as for `spawn_subtask`), `unknowns` (the
   gateway's `missing_information` for the parent's plan, at most 5 of 200
   characters each), and `assumptions` (below). Its worker sees it after its
   instruction as one untrusted block, `handoff from task T-…`, because the
   unknowns are a model's words. Entities, evidence, memory, and dependencies
   are not copied: the child compiles them from its own files.
4. **Assumptions down (A1).** A `spawn_subtask` child starts with its parent
   worker's open assumptions, at most 20, with their ids and versions and
   marked `inherited from T-…`; the child's attempt holds them as its own, so
   I-077's invalidation and `assumptions` check apply to it unchanged. One
   about a definition in the child's own targets is also listed in the block
   as "your parent relies on this; keep it true or say why not". A
   coordinator's or a Domain Lead's child inherits none: they state none.
5. **Assumptions up (A1).** When a staged child ends, its last attempt's open
   and invalidated assumptions roll up to the parent, and on to the ancestor
   that commits. That ancestor's `assumptions` check covers them with its
   own: against the world's entity versions, as I-077 does, and against the
   combined change, where an assumption about a definition that another
   step's staged change rewrote, and the step itself did not, is invalidated
   by that step. The refusal names the step and its assumption and is soft
   and not fatal, so the ancestor retries as it does today; the retried steps
   state their assumptions again.
6. **Recorded against both.** The ancestor's attempt lists the rolled-up
   assumptions as `(from step T-…)`; an invalidation keeps the step's
   assumption id, so `assumption:<step>-a<n>` `invalidated_by` names it, by
   the world version or, for a sibling's staged change, `task:<sibling>`
   (`invalidated_by` gains that node kind, additive); `TaskAssumptionInvalidated`
   is published for the ancestor.
7. **Shown.** `task status` shows a child's `handoff from T-…: intent "…";
   unknowns: …`, an inherited assumption's `inherited from T-…`, and an
   ancestor's rolled-up ones; the task's wire record gains an optional
   `handoff` and an assumption an optional `from_task`, both additive.
8. **Not built here.** A root that plans across delegations (R2, R3);
   long-lived Domain Leads; telling a running step when a sibling stages a
   change (it is caught at the ancestor's commit); copying entities,
   evidence, or memory into the handoff (H2).

### Changes for the user to decide

- The root as the delegation's top-level task, with no new agent (R1).
- A persisted change, additive: the optional `handoff` on a task's record,
  and the optional `from_task` on an assumption; the `task:` node as an
  `invalidated_by` target.
- A wire change, additive: `handoff` and `from_task` in `task status`.
- The queue's acceptance, changed by decisions 4 and 5: S2 shows a
  coordinated step's handoff (intent, unknowns) and a `spawn_subtask`
  child's inherited assumption; S3 is the roll-up: a step's assumption that a
  sibling's staged change or another commit broke refuses the ancestor's
  commit, recorded against both.

### Decided

Decisions 1 to 8, accepted 2026-11-29: the root as the delegation's
top-level task (R1), the handoff of only what the world does not hold (H1),
assumptions down from `spawn_subtask` and up from every staged step (A1),
every additive persisted and wire change listed above, and the revised
queue (S2 the handoff shown, S3 the roll-up).

### Built so far

Since I-078 S2 a child task's brief carries an optional `handoff`
(`koteli_shared::task::Handoff`), copied when the child is made: `from` its
parent, the parent's first description line as `intent` when the child's
description does not start with it, `unknowns`, and the parent worker's
open `assumptions`. `child_for` carries on the unknowns a coordinator was
handed (so a Domain Lead's steps keep the root's), and the factory hands a
coordinator's steps the policy gateway's `missing_information` when the
gateway answered (`CoordinatorAgent::with_unknowns`); at most 5 of 200
characters each. `spawn_subtask` hands the parent task's words and the
parent worker's open assumptions. A handed worker's context gets one
untrusted `handoff from task T-…` block after its instruction, listing what
it was handed and the parent's assumptions about the files it changes, and
each fresh attempt of the child starts holding the handed assumptions as
open, with their parent's ids, marked `from_task`, so I-077's invalidation
and `assumptions` check apply to them unchanged. `task status` shows a
`Handoff` row (`from T-…; intent "…"; unknowns: …; 1 assumption`) and an
inherited assumption as `(open, inherited from T-…)`; its JSON gains
`handoff` and an assumption's `from_task`.

Seen live with the stub (T-325): a coordinated task on two Markdown files,
whose gateway answer named one missing piece, handed both steps `unknowns:
whether src/b.rs is part of the public API`, and their workers' context
began with it; a directory task's worker that assumed `src/util.rs::helper`
and spawned a sub-task for `src/lib.rs` handed it the parent's words and
the assumption, shown `inherited from` the parent. The gateway is asked
only when the plan leaves the targets' coupling unknown: two Rust files the
code graph settles hand nothing.

Since I-078 S3 a staged step's assumptions roll up. When a step stages its
change, its last attempt's open and invalidated assumptions about files it
did not change (not the inherited ones, which its parent holds) join its
parent's running attempt, marked `from_step`, and a Domain Lead passes its
steps' on when it stages. The parent's own `assume` and `withdraw` do not
reach them, a continued attempt drops them, and their invalidation by
another commit is published and recorded but sent to no worker. Before the
parent's change goes to the workflow, the runtime extracts the definitions
of each file its combined change writes: a rolled-up assumption whose
definition another step's staged change rewrote is invalidated `by task
<that step>'s staged change`, recorded as `assumption:<step>-a<n>`
`invalidated_by` `task:<that step>`, and published for the parent. The
`assumptions` check then refuses the commit, naming the assumption and the
step that made it, and the parent retries as it does for any soft failure.
`task status` shows a rolled-up assumption as `(…, from step T-…)`, and its
JSON as `from_step`.

Seen live with the stub (T-326): a split task on `src/lib.rs` and
`src/util.rs`, whose `lib.rs` step assumed `src/util.rs::helper` while the
`util.rs` step rewrote it; the root's attempt 1 listed `assumed
src/util.rs::helper#function at world v1: "helper returns 1" (invalidated by
world v1, task T-…'s staged change, from step T-…)` and failed
`assumptions`, its retry on one worker committed, and `causal.jsonl` holds
`assumption:<step>-a1 invalidated_by task:<sibling>`. `koteli-cli world
entity` does not list that edge: it lists edges of the file's evidence and
world versions, and this one ends at a task.

### Unknowns

- How often the gateway's `missing_information` says anything a worker can
  use: the stub sends none, and no recorded real-model answer is kept.
  Measured by S2's live check only if the user allows a real model.
- The cost of a refused ancestor: its retry re-runs its steps, which may cost
  more than the assumption saves; seen only in S3's live check.
- Whether comparing a sibling's staged change needs the world's block
  extraction on content not yet committed; S3's code reading decides where
  it runs.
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
