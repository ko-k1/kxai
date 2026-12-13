---
title: Context Compiler
tags: [semantic-world, context, compilation, projection, llm]
related: [semantic-world.md, semantic-block.md, cognitive-state.md, semantic-memory.md, ../adr/0008-graph-projected-worker-context.md, ../architecture/smart-compaction.md]
glossary: [Context Compiler]
priority: recommended
reading_order: 7
---

# Context Compiler

Status: **Partial — the worker code map is the first compiled projection; a first general compiler compiles each worker's and reviewer's hints, the Semantic World facts among them, under one budget with a header ([I-060](#the-first-compiled-projection-design-i-060)); the chat agent's projection is built ([I-062](#the-chat-agents-projection-design-i-062)), only under `[subagents] run_coding_task = true` since I-098 S2, and the policy gateway's (I-065); semantic compaction is built as the conversation's ledger (I-069)** as of 2026-12-13.

This page is part of the [Semantic World proposal](overview.md), accepted as the architectural direction by [ADR-0010](../adr/0010-semantic-world-direction.md). It describes intended behavior; the current runtime is described by the pages it links to.

## Purpose

The Context Compiler transforms persistent structured state into the bounded context presented to an LLM.

It prevents the model context from becoming the system's source of truth.

> Context is a projection, not storage.

## Inputs

```text
World State
Agent State
Task State
Semantic Memory
Entities
Evidence Graph
Causal Graph
Relevant Blocks
Identity / Capabilities
Unknowns
```

## Output

```text
LLM Context
```

The output should contain only the information relevant to the current cognitive step.

## Projection

```text
Semantic World
      │
      ▼
Relevance / Scope
      │
      ▼
Evidence / Dependency Filtering
      │
      ▼
Conflict / Staleness Detection
      │
      ▼
Context Compilation
      │
      ▼
LLM
```

## Context Selection

Selection should consider:

- task scope
- current entity
- dependency graph
- causal ancestry
- evidence requirements
- unresolved unknowns
- agent capability
- permissions
- current world version
- recent observations
- relevant memory

## Conversation

Conversation history is not automatically equivalent to task context.

An ephemeral conversational question can receive a small context projection without injecting the entire active orchestration state.

## Compaction

Compaction should preserve semantic structure rather than merely deleting tokens.

Important information should remain represented as:

```text
Entity
State
Evidence
Decision
Dependency
Unknown
Causal relation
Snapshot
```

## Failure Handling

The compiler should make missing information explicit:

```text
UNKNOWN: evidence for X is unavailable
STALE: source was generated against World v40
CONFLICT: sources disagree
```

It should not silently fill gaps with model-generated facts.

## Summary

The Context Compiler is the boundary between persistent cognition infrastructure and transient model context.

## The first compiled projection (design, I-060)

**Accepted by the user 2026-11-27 (I-060 S1), with every recommendation below (the budget from the window, the order, the header and markers, the reviewer as the second consumer). Built for workers, with the Semantic World section, and for the reviewer (S2–S4, [what exists today](#what-exists-today)).**

### Evidence

A worker's first request today is assembled by `assemble_context`
(`crates/agents/src/worker/context.rs`) from blocks each capped on its own:

| Block | Source | Own cap | When it does not fit |
|---|---|---|---|
| Task instruction, retry feedback | the task | none | always sent |
| Target files | the overlay | whole up to 32 KiB, else an outline up to 16 KiB | the task fails past 4 MiB in total |
| `Cargo.toml` (code targets) | the overlay | counted in the 4 MiB | the task fails |
| Project instructions | `AGENTS.md` and the like | its loader's | replaced by an "omitted" line |
| Code map | the code graph ([ADR-0008](../adr/0008-graph-projected-worker-context.md)) | 16 KiB | replaced by an "omitted" line |
| Project memory | `memory.jsonl` (I-054, entity-matched since I-055 S5) | 2 KiB | replaced by an "omitted" line |
| Recent events | the journal (I-059 S3) | 10 lines, 1.5 KiB | replaced by an "omitted" line |

So the only shared bound is 4 MiB, far above any model's window; memory and
recent events are not even added to the running total; a block the worker
never sees leaves no trace beyond a one-line note; nothing says which world
version the context describes; and an unreadable source (a memory store
that fails to load, a code graph still building) is logged, not told to the
worker. A profile may declare `context_window` (tokens); most do not.

### Decisions

1. **Where.** A pure `koteli_core::context` compiler: it takes sections
   (name, priority, required or optional, items, own cap) and a budget, and
   returns the messages and a ledger (what each section used, what was
   omitted and why). No I/O: the application gathers the sources as it does
   now, and the worker's `assemble_context` hands them to the compiler.
   *Alternative*: compile in the application and pass finished messages;
   rejected because the worker owns the file reads the budget depends on.
2. **Budget.** One byte budget for the optional sections, after the
   required ones: 25 % of the profile's `context_window` at 4 bytes a token
   when it is declared, else 64 KiB; never below 16 KiB. The required
   sections (task, retry feedback, target files, `Cargo.toml`) are always
   sent and keep today's 4 MiB failure; they are not counted against the
   optional budget. *Alternatives*: a config key `[context] budget_bytes`
   (a new key, ask first; not needed for a first slice), or a share of the
   whole window including files (it would starve hints for a large file).
3. **Priority.** Optional sections are filled in this order, each still
   within its own cap: project instructions, code map, project memory,
   Semantic World facts (S3), recent events. List sections (memory items,
   world facts, event lines) keep the whole items that fit, most relevant
   first; the instructions and the code map are kept whole or omitted.
4. **Header.** The compiled context begins with one message (untrusted
   data, source `worker_context_header`): the world version it was compiled
   at, the budget and what was used, and one line per section that was cut
   or left out: `Omitted: recent events (3 of 8 lines; budget)`,
   `UNKNOWN: project memory (the store could not be read)`,
   `STALE: code map (built at world v10; now v12)`. A section with nothing
   to say (no memory about these files) is neither shown nor listed.
   `STALE` applies only to a source that records the world version it was
   built at (the Semantic World facts in S3; the code map only if its graph
   records one).
5. **Messages.** Each section stays its own untrusted message with today's
   source tag, so prompts, tests, and recorded conversations keep their
   shape; the header is added before them.
6. **Consumers.** Workers first (S2), then the reviewer's request (S4: it
   gets the project memory and the target definitions' evidence under the
   same compiler); the chat agent's delegation later. A resumed attempt
   keeps its restored conversation and is not compiled again.
7. **Configuration and persistence.** None: no config key, no persisted or
   wire change.

### Decided

Decisions 2 (the budget rule), 3 (the order), 4 (the header and markers),
and 6 (the reviewer as the second consumer), accepted 2026-11-27.

## The chat agent's projection (design, I-062)

**Accepted by the user 2026-11-28 (I-062 S1), with every recommendation below (every naming turn, a fixed 16 KiB, no hand-over to delegated tasks). Built (S2, S3, [what exists today](#what-exists-today)).**

### Evidence

- A chat turn's model calls carry, besides the conversation, per-turn
  *guidance* that is sent on every call of the turn and never stored in the
  conversation: the project instructions and, with routing on, the router's
  one line (`PreparedAgentTurn::new_guided`, `daemon/chat.rs`).
- The router (I-056 S5) already finds the project files and the
  definitions a message names (paths that resolve under the project, and
  identifiers the Semantic World defines), but keeps them only for a
  `new_task` route; a question ("why does `add` fail?") keeps none, and with
  `[router] mode = "off"` nothing is routed.
- Workers and reviewers get the project memory, Semantic World facts, and
  recent events of their files through the compiler (I-060); a chat turn gets
  none of them.
- A task the turn delegates already compiles its own context for its targets
  when its worker starts, from the state current then.

### Decisions

1. **What it covers.** The files the last user message names (paths) and
   the files defining the definitions it names, found by the router's
   scanner for every class of turn and whatever the router's mode (a pure
   function of the message and the world), at most 8 files; a retry turn
   reuses its first turn's. *Alternative*: only when the router classes the
   turn `new_task` (misses the questions that need history most).
2. **Sections.** The project memory of those files, their Semantic World
   facts (named definitions first; with `STALE`/`UNKNOWN` and who changed
   each block), and their recent events, in that order; not the code map
   (the chat agent reads files itself) and not the instructions (already
   guidance).
3. **Where.** One more guidance message after the project instructions and
   the router's line: the compiled header and sections joined, untrusted
   data, source `chat_context`. Guidance, so it is sent with each model call
   of the turn and never stored in the conversation or its compactions; the
   next turn compiles its own.
4. **Budget.** A fixed 16 KiB (the compiler's floor), whatever the chat
   profile's window: the conversation already fills the window, and the
   hints are about a few named files. *Alternative*: the workers' rule (25 %
   of the window, else 64 KiB), which can take a large share of a long chat.
5. **Delegation.** Nothing extra: a delegated task's worker compiles its
   own context from its targets when it starts, which is newer than the
   turn's. S3 is recent events only. *Alternative*: pass the turn's
   compiled text in the task brief (duplicated and possibly older).
6. **When nothing is named, or no world/memory is kept:** no message.
7. **Configuration and persistence.** None.

### Decided

Decisions 1 (every turn, any router mode), 4 (a fixed 16 KiB), and 5 (no
hand-over to delegated tasks, so S3 is recent events only), accepted
2026-11-28.

## Semantic compaction: the conversation's ledger (design, I-069)

**Accepted by the user 2026-11-28 (I-069 S1), with every recommendation below (the content and bounds, every turn as the first section, the compactor's sentence). Built (S2, S3, [what exists today](#what-exists-today)).**

### Evidence

- A long conversation is compacted by a summary ([smart compaction](../architecture/smart-compaction.md)):
  the compactor model is asked to keep goals, decisions, files, and state,
  and a deterministic fallback groups them, both as prose; what a turn's
  delegated tasks did survives only as well as that prose does.
- The runtime already keeps that outcome as structure: every delegated task
  records its conversation (`session`), state, and verification, and
  restored records survive a restart; the Semantic World links the version a
  task's commit made (`caused_by`, I-061 S4) to the definitions it changed,
  and each definition's current version says whether it changed since.
- A chat turn already gets a compiled context about the files its message
  names (I-062), as guidance never stored in the conversation.

### Decisions

1. **What the ledger holds.** For the conversation's top-level delegated
   tasks, newest first: one line each — id, state, verification, the
   description's first 80 characters, and, for a merged one, the definitions
   its commit changed with the world version (`fn src/lib.rs::add at v12`,
   `, changed since at v15` when the block moved on) — at most 20 tasks;
   then an `Open:` line per task that failed, is still running, or merged
   below `VERIFIED`. Sub-tasks are folded into their parent.
2. **Where.** The first section of the chat turn's compiled context (before
   the named files' memory, facts, and events), source `chat_ledger` (built
   as the section `conversation ledger`), for
   every fresh turn of a conversation that delegated anything, whether or not
   its message names a file; cut at whole lines by the same 16 KiB budget.
3. **Derived, never stored.** Recomputed for each turn from the runtime's
   tasks (by the conversation id) and the world; nothing new is persisted,
   and compaction cannot remove it.
4. **The compactor.** Its instructions gain one sentence: delegated tasks'
   outcomes are kept outside the summary (the ledger), so the summary
   should keep the user's goals, decisions with their reasons, and requests
   still outstanding, and need not restate task results.
5. **What stays prose.** Goals, rationale, the user's preferences, and
   anything said rather than done.

### Decided

Decisions 1 (content and bounds), 2 (always, first section), and 4 (the
compactor's sentence), accepted 2026-11-28. No config, persisted, or wire
change.

## What exists today

- Compiled worker hints (I-060 S2): `koteli_core::context::compile` fills
  a fresh worker attempt's optional sections, in order project
  instructions, code map, project memory, recent events, under one budget
  (25 % of the profile's `context_window` at 4 bytes a token, else 64 KiB,
  at least 16 KiB): a whole section or, for memory and recent events, the
  whole lines that fit. A header message (untrusted data, source
  `worker_context_header`) comes before them: `Compiled context at world
  v<N>: <used> of <budget> bytes for hints …` (`world unknown` without a
  world), then `Omitted: <section> (budget)` or `(<k> of <n> lines;
  budget)`, and `UNKNOWN: project memory (the store could not be read)` or
  `UNKNOWN: recent events (the journal could not be read)`. The task, retry
  feedback, target files, and `Cargo.toml` are sent as before and keep the
  4 MiB failure; a resumed attempt keeps its restored conversation. The
  header's first line names the sections it was given.
- The Semantic World section (I-060 S3; source `worker_world_facts`,
  between the memory and recent events): one line per Rust definition
  entity in the target files, those the task description names first, then
  the most recently changed, at most 40 before the budget, each with the
  world version its block last changed at and its latest evidence (check,
  review, or commit; outcome; statement; task; the version it was recorded
  at; `model:<role>` when a model's words): `function src/lib.rs::add (block
  changed at v12): commit passed — committed src/lib.rs (task-…, v12)`.
  Evidence recorded before the block last changed is marked `STALE: …,
  before the block changed at v<N>` and counted in the header (`STALE:
  Semantic World (<k> definitions' latest evidence predates its code)`); a
  definition with none says `UNKNOWN: no evidence recorded`; a target the
  world does not track yet puts `UNKNOWN: Semantic World (<path> is not
  tracked yet)` in the header, and an unreadable entity table or evidence
  log `UNKNOWN: Semantic World (… could not be read)`.
- The reviewer's request (I-060 S4): after its question (the task,
  criteria, disputes, and each changed file), the independent reviewer gets
  a header (`review_context_header`) and, under a budget from the reviewer
  model's `context_window` (the same rule), the project instructions, the
  project memory of the changed files (`review_project_memory`), and the
  Semantic World facts about their definitions (`review_world_facts`), and,
  since I-068, their recent events (`review_recent_events`), with the same `Omitted`/`UNKNOWN`/`STALE` lines; its prompt says these
  are history, not part of the change to judge.
- The chat agent's projection (I-062 S2): for each fresh daemon chat turn
  on a daemon with `[subagents] run_coding_task = true` (since I-098 S2,
  A2: the ledger and project memory it compiles are written only by
  delegated tasks, and on a default turn the block said only that a commit
  passed; no reference harness compiles one),
  `router::named_files` finds the files the last user message names (paths
  under the project, and the files defining the definitions it names; at
  most 8), whatever the router's mode; the behavior factory compiles their
  project memory, Semantic World facts, and recent events (S3; the workers'
  selection, cut at whole lines, `UNKNOWN` when the journal cannot be read)
  under a fixed 16 KiB after the header, and the text is one guidance message (source `chat_context`)
  after the project instructions and any router's line, sent with each of
  the turn's calls and never stored. Nothing named, or nothing to say: no
  message.
- The conversation's ledger (I-069 S2): every fresh chat turn of a
  conversation that delegated anything starts its compiled context with it
  (section `conversation ledger`), before the named files' memory, facts,
  and events, and also when the message names no file: the conversation's
  top-level tasks (by its id as their `session`), newest 20, one line each
  (`task-… merged (VERIFIED): <description>` and the definitions its commit
  changed, `function src/lib.rs::add at v12, changed since at v15`), then
  `Open: task-… is failed` (or running, or merged below `VERIFIED`). It is
  derived each turn from `TaskService` and the world's `caused_by` edges
  (`WorldService::changes_by_task`) and never stored, so a compaction that
  removes the turns that delegated keeps it. The compactor's instructions
  say so (I-069 S3), so its summary leaves task results to the ledger.
- The policy gateway (I-065): when the routing policy asks a model which
  of a task's targets must change together, its question is followed by
  the same compiled projection of those targets (`files_context`: memory,
  Semantic World facts, recent events, 16 KiB, the header; source
  `gateway_context`), when the task may read and there is any. Every model
  koteli asks now gets a compiled projection.
- The [worker code map](../adr/0008-graph-projected-worker-context.md)
  compiles a bounded projection of the code around a task's files from the
  code graph: callers and callees within a fixed distance, each relation
  tagged with how it was derived, capped in size, and ending with what it
  could not cover (files outside the index, a still-refreshing index, cut
  entries) — an explicit form of the `UNKNOWN` and `STALE` notes above.
- [Conversation compaction](../architecture/smart-compaction.md) shrinks chat
  history by summary. It is token compaction, not the semantic compaction
  this page describes.

## Related documents

- [Semantic World](semantic-world.md)
- [Semantic Memory](semantic-memory.md)
- [Cognitive State](cognitive-state.md)
- [ADR-0008: Graph-projected worker context](../adr/0008-graph-projected-worker-context.md)
- [Smart compaction](../architecture/smart-compaction.md)
