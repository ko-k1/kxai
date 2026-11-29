---
title: Cognitive State
tags: [semantic-world, cognition, belief, hypothesis]
related: [world-state.md, semantic-agent.md, state-model.md]
glossary: [Cognitive State, Cognitive Integrity]
priority: recommended
reading_order: 6
---

# Cognitive State

Status: **Partial — design, proposed; a worker's assumptions are built: stated with `assume`, kept with each attempt, invalidated when the world changes, and checked before its commit ([what exists today](#what-exists-today), I-077 S2 and S3); no other component is** as of 2026-11-29.

This page is part of the [Semantic World proposal](overview.md), accepted as the architectural direction by [ADR-0010](../adr/0010-semantic-world-direction.md). It describes intended behavior; the current runtime is described by the pages it links to.

## Purpose

Cognitive State represents what an agent currently knows, believes, assumes, hypothesizes, intends, and commits to.

It is distinct from authoritative World State.

## Core Distinction

```text
World State
= what the runtime currently knows to be authoritative

Cognitive State
= what an agent currently believes/assumes/infers/intends
```

Cognitive State may be incomplete or wrong.

## Components

A cognitive state may contain:

```text
Observed
Known
Unknown
Assumption
Hypothesis
Belief
Plan
Intent
Commitment
Uncertainty
```

## Epistemic Discipline

The system should preserve the distinction between:

```text
observed fact
inferred fact
hypothesis
assumption
unknown
```

This reduces false certainty and makes verification targeted.

## Cognitive Integrity

Cognitive Integrity is the degree to which an agent's recognized world remains consistent with authoritative World State.

A change in World State may make a previously valid cognitive state stale.

## Lifecycle

```text
Observe
  ↓
Understand
  ↓
Hypothesize
  ↓
Reason
  ↓
Intent
  ↓
Act
  ↓
Observe
  ↓
Verify
  ↓
Update
  ↓
Rethink
```

## Interruption

An interaction does not necessarily destroy cognitive state.

A conversation can be ephemeral while the long-running task continues.

```text
Task A
  │
  ├── Ephemeral Interaction → Answer
  │
  └── continue
```

If the interaction mutates World State, affected cognitive states are revalidated.

## Summary

Cognitive State is agent-local cognition grounded against a shared, versioned world.

## Assumptions kept and revalidated (design, I-077)

**Accepted by the user 2026-11-29 (I-077 S1), with every recommendation below. Decisions 1 to 3 and 7 are built (S2), 4 to 6 too (S3).** Only the
`Assumption` component above is designed here; the others stay Future.

### Evidence

- A worker's reads are already guarded at file grain. Its overlay records
  the hash of each file it read; a commit by another task or a chat turn
  sends a stale-read notice before its next turn (`notify_stale_reads`,
  `crates/core/src/runtime/outcome.rs:586`), and its own commit fails the
  hard `reads_unchanged` check if a file it read moved on
  ([consistency model](../core/consistency-model.md#current-behavior)).
- What a worker relies on **without reading** is not guarded: the
  signatures in its code map, the definitions in its compiled Semantic World
  section (`crates/application/src/world_facts.rs`), its project memory, and
  the dependents of files it read, which get advice only ("a dependent read
  never fails `reads_unchanged`"). Nothing records what the worker took from
  them, and nothing in the code names an assumption today.
- The world already knows which definitions each commit changed: every
  landed commit, task or chat, advances the world inside the commit
  (`WorldObserver::committed`, `crates/core/src/snapshot_pins.rs:55`),
  before the runtime sends its stale-read notices, and the
  `WorldVersion` lists the entities that appeared, changed, or vanished.
  Each `EntityRecord` holds the version its block last changed at. Edits
  made outside koteli advance it when observed, at start and before each
  attempt (I-061 S2).
- Entity ids are `file:<path>` for any file and
  `rust:<path>::<name>#<kind>` for a non-test Rust definition; a renamed
  definition's old id vanishes (no rename tracking).
- Causal edges are `from kind to` over `task:`, `attempt:`, `evidence:`,
  `world:`, and `memory:` nodes in `causal.jsonl`; an older daemon skips a
  line it cannot read, with a warning (`world_store.rs`).
- An attempt's record (`AttemptTiming`) already gained optional fields
  within record version 1 for `questions` and `world_version`; an older
  daemon ignores them.

### Options

| How an assumption comes to exist | For | Against |
|---|---|---|
| A. The worker states it with a tool, at the version it holds then | Exact: only what the worker relies on; mid-attempt, so invalidation can reach it before it finishes | Needs the model's cooperation; a model may state none |
| B. The runtime derives one per definition the worker was shown but did not read | No model cooperation | Records what was shown, not what was relied on: dozens per attempt, most never used, and every unrelated commit to them would interrupt the worker |
| C. Parsed from the worker's final report | No new tool | Too late: the attempt has ended, so invalidation can only fail it |

### Decisions

1. **Stated with tools (option A).** Code workers, the Tester included,
   get `assume {"about": "<path>::<name>" | "<path>", "statement": "…"}`
   and `withdraw {"about": …}`. The runtime resolves `about` to a tracked
   entity id, a Rust definition or a whole file, and records the world
   version and the entity's version at that moment. An untracked or
   ambiguous name is a tool error that names the candidates. Restating an
   assumption about the same entity replaces it at the current version.
   Coordinators and Domain Leads get neither tool: they commit nothing of
   their own.
2. **Bounds.** At most 20 open assumptions per attempt and 200 characters
   per statement; past either, the tool refuses and says so.
3. **Kept on the attempt.** A new optional field of `AttemptTiming`,
   `assumptions`, within record version 1 (the precedent of `questions`):
   each with an id `<task>-a<n>`, the entity, the statement, the world and
   entity versions it was made at, and a state (`open`, `invalidated` with
   the world version that did it, or `withdrawn`). An attempt that continues
   from its checkpoint (after stale reads, a full context window, a stall, or
   a restart) keeps its open assumptions; a fresh attempt starts with none.
4. **Invalidated by the world.** An open assumption is invalidated when its
   entity's version moves past the one it was made at, or the entity
   vanishes. The runtime checks this when a task's or chat turn's commit
   lands, beside the stale-read notice and through the same mailbox, and
   before each attempt continues after an outside edit was observed. The
   worker's next turn is told: "Task T-… (or chat …, or an edit outside
   koteli) changed `parse_config`, which you assumed: '…'. Read it again,
   then `assume` again if it still holds, or `withdraw` it." The attempt
   records it, and the runtime publishes `TaskAssumptionInvalidated`.
5. **A causal edge.** `assumption:<task>-a<n>` `invalidated_by`
   `world:<v>`, written to `causal.jsonl` with the invalidation; the new
   node kind and edge kind are additive, and an older daemon skips the line.
6. **The commit precondition.** Before validation, and again right before
   the commit under the workflow's commit lock, a new soft, non-fatal
   `assumptions` check fails an attempt with an assumption still
   `invalidated` (neither restated nor withdrawn). It compares entity
   versions in the world table, not notices, so it also catches a change
   whose notice was missed. Like `reads_unchanged`, the retry continues
   from the checkpoint with the notice, unless a file the attempt wrote
   also moved on.
7. **Shown.** `task status` lists each attempt's assumptions
   (`assumed rust:src/config.rs::parse_config#function at world v12:
   "returns Result<Config>" — invalidated by world v14 (task T-…)`); the
   task's wire record gains an optional `assumptions` list, additive. The
   TUI and GUI are not changed in this Initiative.
8. **Not built here.** Beliefs, hypotheses, plans, and intents as kinds
   of their own; assumptions about evidence or capabilities; carrying
   assumptions across a fresh attempt or a handoff (a handoff's is designed
   in the [agent model](../agents/agent-model.md#the-root-and-the-semantic-handoff-design-i-078),
   I-078); derived assumptions (option B) as an addition later.

### Changes for the user to decide

- Two model-facing tools for code workers: `assume` and `withdraw`.
- A persisted change, additive: the optional `assumptions` field on an
  attempt's record (record version 1 stays), and the `assumption:` node and
  `invalidated_by` edge in `causal.jsonl` (world format 1 stays).
- A wire change, additive: an optional `assumptions` list on an attempt in
  `task status`, and the `TaskAssumptionInvalidated` event.
- A new workflow check, `assumptions`, soft and non-fatal.

### Decided

Decisions 1 to 8, accepted 2026-11-29: the tools (option A), the soft
`assumptions` check with the retry continuing from the checkpoint, and
every additive persisted and wire change listed above.

### Unknowns

- Whether a real model states assumptions unprompted. The tools' prompt
  asks for one per definition the change relies on and did not change; the
  stub states them by script. Measured only by S2's live check with a real
  model, if the user allows one.
- Whether a restart restores open assumptions: the checkpoint resumes the
  conversation, but whether the running attempt's record is saved before it
  ends is to be confirmed in S2's code reading; if not, S2 saves it with the
  checkpoint.

## What exists today

Since I-077 S2 a code worker under `kotelid` gets `assume {"about",
"statement"}` and `withdraw {"about"}` when the project has a Semantic
World (`crates/agents/src/assume.rs`). `about` resolves to a tracked entity:
`<path>::<name>`, with `#<kind>` when several share the name, a whole
`<path>`, or a full id (`koteli_core::assumption::resolve`); an untracked or
ambiguous name is a tool error naming the candidates, and records nothing.
The world tracks only files koteli committed or observed, so an assumption
about a file koteli has never seen is refused. Each assumption is recorded
with the world version and the entity's version then, at most 20 open and
200 characters each, restated in place or withdrawn.

The runtime gives each attempt its tally through the agent's mailbox and
records it as the attempt's `assumptions` (an optional field of the
attempt's record); a running attempt's tally shows in `task status` and is
saved with the record a daemon stop keeps. An attempt that continues the one
before it (after stale reads, a full window, a stall, an outage) or follows
one a stop interrupted keeps its open assumptions with their ids; any other
attempt starts with none, numbered on from the earlier ones. `task status`
shows each as `assumed <entity> at world v<n>: "<statement>" (open)`, and its
JSON as the attempt's `assumptions` list.

A sub-task started with `spawn_subtask` starts each fresh attempt holding its parent worker's open assumptions, with the parent's ids, shown `inherited from T-…` (I-078 S2), and a staged step's assumptions roll up to the ancestor that commits, whose `assumptions` check covers them against the world and its combined change (I-078 S3, [semantic handoff](../agents/agent-model.md#built-so-far)).

An assumption whose definition was renamed or moved, its block unchanged, follows it: it names the new id and stays open, and the worker is told once (I-080 S3, [renamed definitions](semantic-world.md#built-so-far-i-080)).

Since I-077 S3 the world invalidates them. When a task's or a chat turn's
commit lands, the runtime compares every other running attempt's open
assumptions with the world's entity table: one whose entity's version moved
past the one assumed, or whose entity vanished, becomes `invalidated` at the
version that changed it, with who made it (`task <id>`, `chat <session>`,
`outside koteli`). The same comparison runs when an attempt continues an
earlier one, after the factory observed edits made outside koteli and before
the worker's first turn, the maker then looked up in the world. Each
invalidation is told to the worker before its next model turn ("Task T-…
changed `src/util.rs::helper#function` (world v2), which you assumed: …. Read
it again, then `assume` again if it still holds, or `withdraw` it"),
published as `TaskAssumptionInvalidated`, and recorded as
`assumption:<task>-a<n>` `invalidated_by` `world:<v>` in `causal.jsonl`;
`koteli-cli world entity <path>` lists the edge with the version's others.
`task status` shows it as `(invalidated by world v2, task …)`, and its JSON
as `invalidated_at` and `invalidated_by`.

The workflow checks an attempt's assumptions before validation and again
under the commit lock, against the entity versions, not the notices, so a
change whose notice was missed is still caught. One still `invalidated`, or
`open` while its entity moved on, fails the soft, non-fatal `assumptions`
check, naming each with the version that changed it. When nothing else
failed but `reads_unchanged`, the retry continues the attempt from its
checkpoint with the check's message, so the worker restates or withdraws the
assumption and its change commits. A world that cannot be read is logged
and does not refuse a commit.

Seen live with the stub (T-323): a task on `src/lib.rs` assumed
`src/util.rs::helper`, a second task changed `helper`'s body while the first
worked, the first was told, its commit was refused by `assumptions`, and its
continued attempt restated the assumption at world v2 and merged.

## Related documents

- [World State](world-state.md)
- [Semantic Agent](semantic-agent.md)
- [State Model](state-model.md)
- [Semantic World](semantic-world.md)
