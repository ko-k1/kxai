---
title: Causal Graph
tags: [semantic-world, causality, provenance, history]
related: [evidence-graph.md, cognitive-transaction.md, ../core/event-system.md]
glossary: [Causal Graph]
priority: recommended
reading_order: 13
---

# Causal Graph

Status: **Partial — design, proposed; five typed edge kinds the runtime writes are built ([what exists today](#what-exists-today), I-055 S3, I-077 S3); causal queries, interruption, and the chat agent's `world_why` are built ([built so far](#built-so-far), I-079); the other kinds are Future** as of 2026-11-29.

This page is part of the [Semantic World proposal](overview.md), accepted as the architectural direction by [ADR-0010](../adr/0010-semantic-world-direction.md). It describes intended behavior; the current runtime is described by the pages it links to.

## Purpose

The Causal Graph records why state or events followed from previous state, actions, observations, decisions, and mutations.

A log answers "what happened". A causal graph additionally represents "what led to it".

## Nodes

Possible nodes:

```text
Observation
Action
Decision
State Change
Task
Agent Result
Failure
User Interaction
Evidence
```

## Edges

Possible relationships:

```text
caused_by
depends_on
observed_after
invalidated_by
derived_from
verified_by
supersedes
triggered_by
```

## Use Cases

- task diagnosis
- failure analysis
- impact analysis
- state reconstruction
- agent handoff
- interruption handling
- provenance
- explaining why a result exists

## Interruption

A user mutation can become a causal node:

```text
User Interaction
      ↓
World Mutation
      ↓
Affected Entity
      ↓
Invalidated Task Assumption
      ↓
Replan
```

## Summary

The Causal Graph complements the event journal by preserving causal relationships needed for reasoning and recovery.

## Causal queries and interruption (design, I-079)

**Accepted by the user 2026-11-29 (I-079 S1), with every recommendation below. Decisions 1 to 4 are built ([built so far](#built-so-far), S2 and S3); 5 names what is not.** It designs a bounded "why"
query over the world and the interruption node; the other edge kinds and
node types above stay Future.

### Evidence

- **What is kept.** `causal.jsonl` holds typed edges, `from kind to`
  (`crates/core/src/world/mod.rs`, written by
  `crates/infrastructure/src/world_store.rs`): `world:<v>` `caused_by`
  `task:<id>`; `task:` `verified_by` `evidence:`; `attempt:<task>/<n>`
  `triggered_by` `evidence:`; `memory:` `supersedes` `memory:`; and
  `assumption:<task>-a<n>` `invalidated_by` `world:<v>` or `task:<id>`
  (I-077, I-078). Lines are appended, and the store keeps the newest
  10,000 (`CAUSAL_KEPT`; evidence keeps 5,000).
- **What is not an edge.** Which entities a world version changed is in
  `world.jsonl` (each `WorldVersion`'s `entities`, its `session` for a chat
  turn, `commit: outside` for an observed edit), at most 2000 versions. What
  evidence says and which task and attempt it is from are in the evidence
  items. A task's description, state, parent, and attempts (with their
  assumptions) are in its task record. So a "why" walk joins the edges with
  three stores the world already reads.
- **What the user can ask today.** `world.status` (the version and newest
  steps) and `world.entity <target>` (a file's entities, the evidence about
  them, and the edges touching that evidence or the versions that changed
  them, unordered and one hop; an edge ending at a task is left out).
  `changed_by` (`crates/application/src/world.rs`) already names who made
  each version.
- **Interruption today.** A human steers a running worker through one point:
  every steer, from chat (I-074's pause, resume, and redirect, which is an
  `Ask`) or from `agent.steer` (the TUI, the GUI, `koteli-cli agent steer`),
  reaches the runtime as `RuntimeCommand::SendToAgent` and
  `deliver_agent_message`, which knows the agent, its task, and the running
  attempt. A pause is kept across a restart (I-072 S3) and an ask in the
  resume store (I-059 S4b), but neither is a node in the world: nothing says
  which attempt a human changed the course of.

### Options

| The query | For | Against |
|---|---|---|
| Q1. Backward from one target, typed and bounded: a definition or file to the versions that changed it, each version to its maker, a task to its evidence, retries, interruptions, and parent; plus the assumptions those versions invalidated | Answers "why" with what the world holds, in a fixed order, cheaply | Only the edge kinds that exist |
| Q2. A general graph walk over every edge, both ways, to a depth | Finds any connection | Unordered and large; an answer a user cannot read |
| Q3. A query language | Any question | A product of its own (non-goal) |

| An interruption | For | Against |
|---|---|---|
| I1. A node per steer that changes the course, kept with the attempt (`steers`, like `questions`), and an edge `attempt:<task>/<n>` `interrupted_by` `steer:<task>/<n>/<k>` | The attempt record says what the human did; the edge puts it in the chain; both survive a restart | A persisted change (additive) |
| I2. Read interruptions from the event journal at query time | Nothing new kept | The journal is trimmed and keyed by agent, not attempt; a query would scan it |

| The chat agent | For | Against |
|---|---|---|
| C1. A read-only `world_why` tool for the chat agent, the same query, its answer as untrusted data | Answers "why did X change" from the world, only when asked | One more tool in every chat turn's list |
| C2. A compiled section in every turn | No tool call | Costs tokens on every turn, asked or not |
| C3. None yet | Smallest | The chat agent still answers from history |

### Decisions

1. **The query (Q1).** `world.why {target, depth?}` resolves `target` as
   `world.entity` does (an entity id, `<path>::<name>`, or a path), or as a
   task id, and walks backward:
   - an entity or file → the world versions whose `entities` name it (for
     a path, any of its entities), newest first;
   - a version → who made it: `caused_by` task, a chat session, or an edit
     outside koteli; and the assumptions it invalidated (`invalidated_by`
     ending at it);
   - a task → its evidence (`verified_by`), its retries and what triggered
     them (`triggered_by`), its interruptions (`interrupted_by`, below),
     the assumptions it invalidated through a staged change, and its parent.
   Each node is labelled from its store (a task's first description line
   and state, an evidence statement, an assumption's statement and step, a
   steer's action and text). Bounds: depth 3 by default and at most 5, at
   most 8 versions per entity and 60 nodes in all; what a bound cuts is
   counted, never dropped silently (`… 4 older versions`).
2. **The answer.** `WorldWhyResult { target, nodes, edges, cut }`, nodes
   with `id`, `kind`, and `label`, edges `from kind to`, in walk order; the
   CLI prints it as an indented tree, newest version first, with `--depth`
   and `--output json`. The edge kinds are named as `causal.jsonl` names
   them; one the query does not know is listed, not followed.
3. **The interruption (I1).** A steer that changes an attempt's course is
   kept with the attempt as `steers` (at most 20, text cut to 200
   characters): `Interrupt`, `TakeControl`, an `Ask` (a typed steer, an
   injected message, or a chat redirect), and a `Deny`. `Release` and
   `Approve` let it go on and are not kept. Each is recorded when the
   runtime delivers it to a running attempt, with its action, its words for
   an `Ask` or a `Deny` reason, the chat session when chat sent it, and the
   time; the runtime writes `attempt:<task>/<n>` `interrupted_by`
   `steer:<task>/<n>/<k>`. A steer to an agent with no running attempt
   records nothing.
4. **The chat agent (C1), in S3.** A read-only `world_why` tool, offered
   only when the project has a world, with the same bounds; its answer is
   wrapped as untrusted data, since labels quote task descriptions and
   human words.
5. **Not built here.** Edges `depends_on`, `observed_after`, and
   `derived_from`; forward queries ("what did this cause") beyond the
   assumptions a version invalidated; `world entity` listing task-ended
   edges (`world why` covers them); a query across peers.

### Changes for the user to decide

- A wire change, additive: the `world.why` RPC and its result;
  `koteli-cli world why`.
- A persisted change, additive: the optional `steers` on an attempt's
  record, the `steer:` node and `interrupted_by` edge in `causal.jsonl`
  (world format 1 stays; an older daemon skips the line).
- A model-facing tool for the chat agent, `world_why` (S3).

### Decided

Decisions 1 to 5, accepted 2026-11-29: the typed, bounded backward query
(Q1), interruptions kept with the attempt (I1), the chat agent's read-only
`world_why` tool (C1, in S3), and every additive wire and persisted change
listed above.

### Built so far

Since I-079 S2 `world.why {target, depth?}` (`koteli_core::causal_query`)
answers from the four stores the world keeps. `target` is a definition
(`<path>::<name>`, resolved as `assume` resolves it, or an entity id, one
that vanished included), a path (every entity it holds now or held), or a
task id; anything else is `NotFound`. From an entity it walks to the world
versions whose `entities` name it (`changed_in`, newest first, at most 8),
from a version to its maker (`caused_by` a task, or `made_by` a chat turn
or an edit outside koteli) and to the assumptions it invalidated, and from
a task to its evidence (`verified_by`), its retried attempts (`retried_in`)
and what triggered them (`triggered_by`), the assumptions its staged change
invalidated, and its parent (`split_from`). Each node is labelled from its
store (a task's state and first description line, an evidence item's
outcome and statement, an assumption's task and statement); depth 3 by
default and at most 5, at most 60 nodes, and what a bound cuts is listed
in `cut`. `koteli-cli world why <target> [--depth <n>]` prints it as a tree
under the target, and `--output json` prints the answer.

Seen live with the stub (T-328): `world why src/util.rs::helper` after
four tasks, two of which changed `helper` and one of which assumed it,
printed v4 and v2 each caused by its task with the task's evidence, v2's
invalidation of the third task's assumption `"helper returns 1"`, and v1;
the third task's own commit (v3, `src/lib.rs`) is not in the chain.
`world why <that task>` printed its evidence and `retried_in attempt 2`,
triggered by the failed `assumptions` check; a path target and a daemon
restart give the same chain, and an unknown target says it names nothing
the world tracked.

Since I-079 S3 a human's steer that changes a running attempt's course
(`Interrupt`, `TakeControl`, an `Ask` — a typed steer, an injected message,
or a chat redirect — and a `Deny`) is kept with the attempt as `steers`
(action, the words or reason cut to 200 characters, the time; at most 20)
once the runtime hands it to the worker, and the runtime writes
`attempt:<task>/<n>` `interrupted_by` `steer:<task>/<n>/<k>`. `Release` and
`Approve` are not kept, and a steer to an agent with no running attempt
records nothing. `world why` shows each under its task (`interrupted_by
attempt 1: a human asked: "…"`, `… paused by a human`), and `task status`
lists them on the attempt (`steered: ask "…"`), its JSON as `steers`. The
chat agent gets a read-only `world_why {target, depth?}` tool in turns that
may read, when the project has a world and the daemon sets `[subagents]
run_coding_task = true` (since I-098 S2, A4: the tree is what delegated
tasks record, and on default turns its 15 calls in 168 parity runs were
answered with an error or the chat turn that last wrote the file); it
answers with the same tree, which reaches the model as untrusted data. Not kept: which chat session sent a
steer (the runtime sees only the steer).

Seen live with the stub (T-329): a task on `src/lib.rs` held by the stub was
sent `ask "keep run returning a u32"`, `interrupt`, and `release` with
`koteli-cli agent steer`; its attempt listed the first two, `causal.jsonl`
held two `interrupted_by` edges, `world why src/lib.rs` showed both under
the task, and a chat turn asking `WHY: src/lib.rs` called `world_why` and
got the same tree.

### Unknowns

- How long a walk takes on a large `causal.jsonl`: the query reads every
  kept edge each time. Measured in S2 (a debug build, 2,000 versions,
  depth 5): 13 ms at the 10,000 edges kept, 144 ms at 100,000; no index is
  needed at the kept size (`the_walk_stays_cheap_on_large_stores`, run with
  `--ignored`).
- Whether a real model asks `world_why` when a user asks "why"; only the
  stub is scripted to.
## What exists today

The [event journal](../core/event-system.md) records what happened, in
cursor order, and an event record can name a parent event. Since I-055 S3
the runtime also writes typed edges, `caused_by`, `verified_by`,
`triggered_by`, and `supersedes`, between world versions, tasks, attempts,
evidence, and memory items
([Semantic World](semantic-world.md#what-exists-today)). Since I-077 S3 an
assumption a change made out of date gets `assumption:<task>-a<n>`
`invalidated_by` `world:<v>` when it is invalidated
([cognitive state](cognitive-state.md#what-exists-today)), and since I-078
S3 `invalidated_by` `task:<step>` when another step's staged change did
([semantic handoff](../agents/agent-model.md#built-so-far)).

## Related documents

- [Evidence Graph](evidence-graph.md)
- [Cognitive Transaction](cognitive-transaction.md)
- [Event system](../core/event-system.md)
