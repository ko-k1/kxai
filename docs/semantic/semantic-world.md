---
title: Semantic World
tags: [semantic-world, world-model, entities, state, knowledge]
related: [overview.md, semantic-block.md, entity-model.md, world-state.md, cognitive-state.md, context-compiler.md, semantic-consistency.md]
glossary: [Semantic World, Semantic State]
priority: recommended
reading_order: 2
---

# Semantic World

Status: **Partial — design, proposed; [every change in the world](#every-change-in-the-world-design-i-061) accepted, outside edits observed (I-061 S2); world versions, file and Rust-symbol entities, evidence, causal edges, a commit check over touched definitions, and memory by definition are built ([what exists today](#what-exists-today), I-055); the rest is Future** as of 2026-11-27.

This page is part of the [Semantic World proposal](overview.md), accepted as the architectural direction by [ADR-0010](../adr/0010-semantic-world-direction.md). It describes intended behavior; the current runtime is described by the pages it links to.

## Purpose

The Semantic World is the shared, structured representation of the environment in which `koteli` operates.

It is the source from which agents, tasks, memory, verification, and context projections derive their understanding. Conversation context is not the world itself; it is a temporary projection of the world.

> Context is a projection of the world, not the world itself.

## Core Model

```text
Raw Data
  ↓
Fragment
  ↓
Semantic Block
  ↓
Entity / Relation
  ↓
State / Evidence / History
  ↓
Semantic World
  ↓
Context Compiler
  ↓
LLM
```

The Semantic World contains structured facts, observations, claims, evidence, unknowns, dependencies, causal history, and current state.

## Goals

- provide a shared semantic reference for multiple agents
- separate persistent knowledge from transient model context
- preserve provenance and scope
- represent uncertainty and unknowns explicitly
- support versioned state and concurrent work
- make agent communication semantic rather than raw-text dependent
- permit deterministic system state and probabilistic AI cognition to coexist

## Non-Goals

The Semantic World is not:

- an LLM prompt
- a transcript of every conversation
- a replacement for the repository
- a guarantee that every stored claim is true
- an unrestricted omniscient view given to every agent

## Semantic State

Useful semantic states include:

```text
UNKNOWN
UNVERIFIED
PARTIAL
VERIFIED
FAILED
CONFLICT
STALE
SUPERSEDED
```

`UNKNOWN` is first-class. Missing evidence must not silently become false or true.

## Evidence

Claims should have an explicit evidence path:

```text
Claim
  ↓
Required Evidence
  ↓
Observation
  ↓
Evidence
  ↓
Verification
  ↓
Semantic State
```

A model assertion is not automatically a verified world fact.

## World State and Cognitive State

The Semantic World contains both:

- World State: authoritative state of the environment/runtime/repository/task system.
- Cognitive State: agent-specific knowledge, beliefs, hypotheses, assumptions, intentions, and commitments.

Cognitive State may be wrong. World State is the system's authoritative state.

## Agent Boundary

Agents should not receive an implicit omniscient world dump. They receive a projection appropriate to:

- task scope
- capabilities
- permissions
- current state
- required evidence
- relevant entities and relations
- known unknowns
- causal dependencies

This projection is produced by the Context Compiler.

## Multi-Agent Semantics

Agents may concurrently inspect and propose changes against the same Semantic World.

The runtime remains authoritative:

```text
LLM → proposal / hypothesis / intent
Runtime → validation / authorization / commit
```

Agent-to-agent communication should carry semantic objects and references rather than requiring raw transcript replay.

## Integrity

Three integrity layers are distinguished:

1. Data Integrity — the underlying data is intact and correctly represented.
2. Semantic Integrity — meaning is preserved when data is interpreted or transferred.
3. Cognitive Integrity — an agent's recognized state remains consistent with the authoritative world.

## Runtime Loop

```text
World
  ↓
Projection
  ↓
Context
  ↓
Cognition
  ↓
Intent
  ↓
Action
  ↓
Observation
  ↓
World
```

The loop is continuous. A task is not considered reliable merely because an LLM produced an answer; the resulting state and evidence must be reconciled with the world.

## Summary

The Semantic World is the persistent semantic layer between raw system state and model context.

```text
Semantic Block
    ↓
Entity
    ↓
Relations / State / Evidence / History
    ↓
Semantic World
    ↓
Context Compiler
    ↓
Cognition
```

## Semantic World core (design)

**Accepted by the user 2026-11-26 (I-055 S1), with all four decisions below; versions, entities, and their surfaces built (S2), evidence and causal edges built (S3), the commit check built (S4) by comparing three versions of each moved file instead of recording versions at task start (agreed 2026-11-27), and memory by definition (S5).** The
first built part of the Semantic World: narrow and single-process, each part
read by the runtime, workers, or `koteli-cli`. It builds on the syntactic code
graph (ADR-0007), the repository's commit log, and the
[project memory](semantic-memory.md#project-memory-design).

### Evidence

- **State is per subsystem.** Tasks (records), files (snapshots and
  `commits.jsonl`), and events (the journal) each have their own history;
  nothing numbers the project's state as a whole, so no plan can say which
  state it reasoned against.
- **Symbols already have most of an identity.** The code graph's `Symbol` has
  a file, inline module path, owner, name, kind, and line span; only its
  position is unstable across edits.
- **Every commit passes one hook.** The pin registry's `CommitListener` hears
  each task and chat commit with its changed files, so one writer can advance
  a version.
- **Evidence and causes are scattered.** Checks live in task records, review
  findings in the plan log, supersession in the project memory, retries in
  `Task.retry_feedback`; an event may name a parent, untyped.
- **Commit conflicts are byte-level.** A commit compares each written file's
  original hash, and a moved file is merged (I-036); no check knows whether
  the *definition* a task relied on changed.

### Recommended shape

1. **World version.** A `u64` that advances by one on every commit (task or
   chat turn), from the commit listener. Each version is a line in
   `world.jsonl`: `{world_version, at, commit, task?, files, entities}` (the
   files and entities it changed); the newest 2,000 kept. The version is the
   daemon's single writer's; a restart reads the last line.
2. **Entities.** One per file (`file:<path>`, every language) and one per
   non-test Rust symbol of the code graph:
   `rust:<path>::<module path>::<Owner::name>#<kind>`, stable while a body,
   doc, or position changes, new on a rename or move (rename tracking is
   Future). Each keeps its **block**: line span and the content hash of those
   lines, provenance `syntactic index`. An entity's version is the world
   version at which its block's hash last changed; `entities.json` (rewritten
   durably) keeps `{id, version, hash}` so versions survive restarts.
3. **Evidence.** `evidence.jsonl`, one line each: `{id, kind: check | review
   | commit, outcome: passed | failed | skipped, statement, provenance
   (system | model:<role>), task, world_version, about: [entity ids]}`,
   written by the daemon when a task record is saved (its checks and grounded
   findings) and at each commit; newest 5,000 kept.
4. **Causal edges.** `causal.jsonl`: `{from, kind, to, at}` over node ids
   `task:<id>`, `evidence:<id>`, `world:<n>`, `memory:<id>`, with four kinds
   the runtime writes: `caused_by` (a world version by its task), `verified_by`
   (a task by its passing evidence), `triggered_by` (a retry by the failing
   evidence it carries), `supersedes` (a memory item by the decision that
   replaced it); newest 10,000 kept.
5. **Cognitive transaction (commit check).** When a task's first attempt
   starts, the runtime records the world version and the versions of the
   entities in its targets. At commit, every entity its change touches whose
   version moved past the recorded one refuses the commit with `entity <id>
   changed at world v<n> since this task planned at v<m>`, and the attempt
   retries from the current state like a stale read. Untouched entities in a
   moved file still merge (I-036 unchanged).
6. **Memory by entity.** A project memory item gains `entities` (the touched
   or failing definitions' ids); retrieval also matches a task's target
   entities, so an item about `add` reaches a task on another file that calls
   it through the code graph.
7. **Surfaces.** `world.status` and `world.entity` RPCs; `koteli-cli world
   status` (version, entity count, latest versions) and `koteli-cli world
   entity <id | path>` (its version, block, evidence, and causal edges).

### Changes for the user to decide

- Persisted: `world.jsonl`, `entities.json`, `evidence.jsonl`, `causal.jsonl`
  (each version 1, under `~/.koteli/runtime/<project-hash>/`), and an
  optional `entities` field on project memory items (an older daemon skips
  such a line).
- Wire: `world.status`, `world.entity` (additive); CLI `koteli-cli world`.
- Behavior: the commit check refuses commits that today merge when the same
  definition moved on.

### Unknowns

- How often the entity check refuses real models' parallel tasks (the live
  checks use the stub).
- The cost of hashing every symbol's block on each commit in a large crate
  (only the changed files are re-hashed).

### Decisions (accepted 2026-11-26)

1. Versions, entities with blocks, evidence, and causal edges as above.
2. The four files and the memory field, version 1, with the stated retention.
3. The commit check (refuse on a touched entity that moved on).
4. `world.status`, `world.entity`, and `koteli-cli world`.

## Every change in the world (design, I-061)

**Accepted by the user 2026-11-27 (I-061 S1), with every recommendation below (observe at start and before attempts; refuse a conflicting chat write; attribution and the commit id, no chat evidence). Built: observing outside edits, the chat-turn check, attribution, and the commit id (S2–S4, [what exists today](#what-exists-today)).**

### Evidence

- Only commits through the pin registry advance the world
  (`WorldObserver::committed`), a task's or a chat turn's; an edit made
  outside koteli (an editor, a `git pull`) does not, so `entities.json`
  keeps the old block's version and evidence about the old code is never
  `STALE` (I-060 S3 could not show one live). The only trace today is
  `world entity` printing `changed` for a block that differs.
- A chat turn's commit advances the world with its session, but gets no
  entity check (S4 of I-055 checks task commits only) and no evidence:
  `Evidence.task` is a required task id, and a chat turn has none.
- A task record keeps the files its commit changed (`committed`) but not the
  commit id, so `caused_by` matches a world version to a task by its files.
- `WorldVersion`, `Evidence`, and `TaskRecord` refuse unknown fields; a new
  required field or enum variant would make an older daemon fail to read
  them.

### Decisions

1. **When outside edits are observed.** At daemon start, for every file
   `entities.json` tracks, and before each fresh attempt's context is
   compiled, for its target files: a file whose current entities differ
   from the recorded ones (a changed block hash, an entity added or gone)
   advances the world by one version. *Alternatives*: a file watcher
   (continuous, platform-specific, and a non-goal); only at start (misses
   edits made while the daemon runs); only before attempts (misses files no
   task targets until a reviewer or `world entity` reads them).
2. **What an observed version records.** An ordinary `WorldVersion` whose
   `commit` is `outside` and whose `session` is absent, with the files and
   entities that changed: no new field, so `world.jsonl` stays format 1 and
   an older daemon reads it. The changed entities take the new version, so
   evidence recorded before it reads `STALE`. `world status` lists it as
   `v<n> … outside koteli`. No evidence item: the version itself is the
   observation. *Alternative*: an `observed` evidence kind (a new enum
   variant, which an older daemon could not read).
3. **Chat-turn commits: check.** A chat turn's write of a `.rs` file runs
   the same entity comparison as a task's commit (what the turn last read,
   what it writes, what the file holds now); a definition changed on both
   sides refuses that write as a tool error naming the definition and the
   world version (or task) that changed it, so the model reads the file
   again. *Alternatives*: warn and write anyway (silently loses the other
   change), or refuse the whole turn (too coarse).
4. **Chat-turn commits: attribution, not new evidence.** The world version
   already records the chat session; the Semantic World section and `world
   entity` name who last changed a block: `(block changed at v12 by chat
   <session>)`, `(… by task-…)`, `(… outside koteli)`. No chat evidence item:
   `Evidence.task` stays required, `evidence.jsonl` unchanged.
   *Alternative*: evidence with an optional session and an optional task
   (format 2 of `evidence.jsonl`, a migration).
5. **The commit id.** `TaskRecord` gains an optional `commit` (the id of the
   commit that merged the task), absent and not written when there is none,
   as `plan` and `committed` were added within version 1; `caused_by` uses it
   when present and falls back to matching files for older records.

### Decided

- Decision 1 (when), 3 (refuse a chat write), and 4 (attribution instead of
  chat evidence), accepted 2026-11-27.
- Persisted (accepted): `TaskRecord.commit`, optional within record version 1 (an
  older daemon refuses only a record that has one, as with `plan`); `outside`
  as a `world.jsonl` commit value. No other format change.

## What exists today

World versions and entities (I-055 S2, 2026-11-26):

- **Versions**: every commit through the pin registry, a task's or a chat
  turn's, advances the world by one (`WorldObserver`), recorded in
  `~/.koteli/runtime/<project-hash>/world.jsonl` (format 1, newest 2,000)
  with its commit, chat session, files, and the entities that appeared,
  changed, or vanished. A failure to record is logged; the commit stands.
  Version 0 is the world before koteli's first commit.
- **Observed edits** (I-061 S2): at daemon start every file `entities.json`
  tracks, and before each attempt its target files, are compared with the
  recorded entities; a file whose blocks changed, appeared, or vanished (or
  that is gone) advances the world by one version with commit `outside`, no
  session, and only those files and entities, which take the new version,
  so evidence recorded before it reads `STALE` in a worker's Semantic World
  section. Untracked files stay untracked; nothing changed, no version.
  `koteli-cli world status` marks such a version `(outside koteli)`. A
  failure to observe is logged and the daemon or attempt goes on.
- **Entities**: `file:<path>` for every committed file, and
  `rust:<path>::<module path>::<Owner::name>#<kind>` for each non-test Rust
  definition of a committed `.rs` file (a second definition with the same
  id, such as two `impl`s' `fmt`, takes `~2`), each with its block (line span,
  hash of those lines). `entities.json` (format 1) keeps each id's hash and
  the world version at which its block last changed; a rename drops the old
  id and adds a new one, a moved but unchanged block keeps its version.
- **Reading**: `world.status` / `koteli-cli world status` (version, entities
  tracked, newest 10 versions) and `world.entity` / `koteli-cli world entity
  <id | path>` (the file's entities now, each with its version, 0 when no
  commit changed it, and `changed` when its block differs from the recorded
  one).
- **Evidence** (S3): when a finished task's record is saved, one item per
  distinct check outcome across its attempts (`check`, or `review` with
  `model:reviewer` provenance; `passed`, `failed`, `skipped`; the message on
  one line), about its targets' file and Rust entities, and a `commit` item
  for a merged top-level task, about the entities its world version changed;
  in `evidence.jsonl` (format 1, newest 5,000), each id once.
- **Causal edges** (S3), in `causal.jsonl` (format 1, newest 10,000):
  `world:<n> caused_by task:<id>` (the version whose commit is the task
  record's `commit`, since I-061 S4; for an older record without one, the
  newest unclaimed version without a chat session whose files are exactly
  the task's committed files, recorded no later than its record; no match,
  no edge, logged); `task:<id> verified_by evidence:<id>` for each passing check
  of its last attempt; `attempt:<task>/<n+1> triggered_by evidence:<id>` for
  each failure of attempt `n`; `memory:<decision> supersedes memory:<item>`.
- **Reading** (S3): `world.entity` adds the evidence about the file's
  entities (newest 20) and the edges touching that evidence or the versions
  that changed them; `koteli-cli world entity` prints both.
- **Commit check** (S4): when a file a change wrote moved on since its task
  read it, the workflow compares what the task read, what it wrote, and what
  the file holds now (`EntityConflicts`, implemented by the world service).
  A non-file entity that differs on both sides (changed, added, or removed)
  refuses the merge with the soft `entities` check, naming it and the world
  version of its change (or "changed outside koteli"); the attempt retries
  on the current file. Other definitions of the file still merge (I-036).
  Without a world the workflow merges as before.
- **Chat-turn writes** (I-061 S3): a daemon chat turn's `write_file` or
  `edit_file` of a `.rs` file that changed since the turn read it (another
  commit, or an edit outside koteli) runs the same comparison over what the
  turn read, what it writes, and what the file holds now; a definition
  changed on both sides refuses that write as a tool error naming it, ending
  `read the file again and redo your edit on what it holds now`, and the
  file keeps the other change. Other writes, files that did not move, and
  files other than `.rs` write as before; without a world, no check.
- **Who changed a block** (I-061 S3): `world.entity` (`changed_by`) and
  `koteli-cli world entity` name who made each entity's version — `by
  task-…` (its `caused_by` edge), `by chat <session>`, or `outside koteli` —
  and a worker's or reviewer's Semantic World section says it on each line:
  `(block changed at v12 by chat …)`.
- **Memory by definition** (S5): project memory items name the
  definitions they are about, and workers get the items about definitions
  their targets use ([semantic memory](semantic-memory.md#what-exists-today)).

## Related documents

- [Semantic architecture overview](overview.md)
- [Semantic Block](semantic-block.md)
- [Entity Model](entity-model.md)
- [World State](world-state.md)
- [Cognitive State](cognitive-state.md)
- [Context Compiler](context-compiler.md)
- [ADR-0010: Semantic World as the architectural direction](../adr/0010-semantic-world-direction.md)
