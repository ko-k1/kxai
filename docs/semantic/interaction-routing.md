---
title: Interaction Routing
tags: [semantic-world, interaction, routing, scope, interruption]
related: [semantic-world.md, state-model.md, cognitive-transaction.md, ../agents/interaction-model.md, ../adr/0006-chat-delegates-coding-tasks.md]
glossary: [Interaction Class, Task Injection]
priority: recommended
reading_order: 8
---

# Interaction Routing

Status: **Partial — design, proposed; a deterministic router that classes each chat turn and advises or constrains it is built ([what exists today](#what-exists-today), I-056 S5); task injection, scopes, and interruption are Future** as of 2026-11-27.

This page is part of the [Semantic World proposal](overview.md), accepted as the architectural direction by [ADR-0010](../adr/0010-semantic-world-direction.md). It describes intended behavior; the current runtime is described by the pages it links to.

## Purpose

The Interaction Layer is the boundary that converts human input into system-level interaction primitives.

It is not simply an LLM prompt classifier.

## Principle

Use deterministic parsing and state inspection first. Invoke an LLM only where semantic ambiguity requires it.

```text
User Input
   ↓
Parse
   ↓
Resolve Active Context
   ↓
Detect Target / Scope
   ↓
Semantic Interpretation if needed
   ↓
Route
```

## Interaction Classes

```text
Answer
Task Injection
New Task
World Mutation
Control / System Command
```

## Scope

```text
Ephemeral
Conversation
Task
Project
World
```

A simple conversational question can remain ephemeral and must not automatically pollute a long-running task.

## Simple vs Complex

Complexity is a routing property, not a personality trait of the model.

Examples:

```text
"Rustのtraitとは？"
→ Answer / Ephemeral

"READMEを修正して"
→ Task

"repository全体の認証を監査して"
→ Complex Task / Orchestration
```

The system should avoid invoking the full orchestrator for trivial interactions.

## Task Injection

A user may add work while a task is running.

The new request becomes a task or dependency rather than being appended blindly to the existing transcript.

## World Mutation

If an interaction changes authoritative state:

```text
Interaction
  ↓
World Mutation
  ↓
New World Version
  ↓
Impact Analysis
  ↓
Affected cognitive/task states
```

## Interruption

Interruption is not equivalent to cancellation.

An ephemeral interaction may run while a task continues.

A world mutation may invalidate only affected descendants.

## Return to Root

The runtime should not require:

```text
child completes
→ root resumes
```

Instead:

```text
World Change
→ dependency/impact analysis
→ unaffected tasks continue
→ stale tasks re-observe/rebase
→ invalid tasks suspend/replan
```

This makes interruption graph-based rather than stack-based.

## Summary

The Interaction Layer provides the human-to-runtime boundary, while the Semantic World and scheduler maintain long-lived task continuity.

## Deterministic router design (I-056)

**Accepted by the user 2026-11-27 (I-056 S1), with every decision below; built (S5), with `decide` withholding the turn's writing tools instead of delegating without a model call (agreed 2026-11-27).**

### Evidence

- A chat turn delegates only when its model calls `run_coding_task`; the
  same message can be answered in one turn and delegated in the next, and
  nothing records why.
- The chat model sometimes edits files itself after being asked to delegate
  (the Kilo live check, T-247).

### Recommended shape

1. **Parse** the user's message deterministically: project files it names
   (paths that exist), definitions it names (entity ids by name in the
   Semantic World), and whether it asks for a change (an edit verb: add,
   change, fix, implement, refactor, remove, rename, update, write) or a
   question (`?`, how, what, why, explain, show).
2. **Route** to one class: `new_task` (a change that names an existing file
   or definition: targets are the named files and the files of the named
   definitions), `answer` (a question, or a change naming nothing), or
   `control` (a message starting with `/`, left to the client as today).
3. **Advise, by default.** The turn's model receives a `Routing` note before
   the message (untrusted-data framing, like project instructions): the
   class, the targets, and the reason (`names src/math.rs and asks to fix
   add`); the chat client shows the same line. With `[router] mode =
   "decide"` a `new_task` turn calls `run_coding_task` itself with the
   message as the description and the routed targets, without a model call;
   `off` sends no note.

### Changes for the user to decide

- Config: `[router] mode = "advise" | "decide" | "off"` (default `advise`).
- Wire: the routing line as a turn notice (an existing notice kind).

### Decisions (accepted 2026-11-27)

1. The parse and the three classes above.
2. `advise` by default, `decide` and `off` by config.

## What exists today

A chat turn can hand scoped coding work to the task pipeline through
`run_coding_task` ([ADR-0006](../adr/0006-chat-delegates-coding-tasks.md)).
The model still makes the call, but since I-056 S5 a deterministic router
(`koteli-application::router`) reads each fresh turn's last user message:
the project files it names (through the path policy), the Rust definitions
it names (from the Semantic World's entities), a change word, or a question
(a trailing `?` or a leading how/what/why/explain/show/where/which). It
classes the turn `new_task` (a change naming files or definitions; targets
are those files), `answer`, or `control` (`/…`), with a reason. Under
`[router] mode = "advise"` (the default) a `Routing: …` note goes ahead of the
conversation on the turn's model calls (untrusted data, source `router`,
after the project instructions, never stored), and once a `new_task` turn
ends the conversation gets a notice with the same line (an `answer` or
`control` turn gets none, so turns do not crowd it); under `"decide"` a `new_task`
turn also gets no writing or shell tools of its own, so it can read and
delegate but not edit; `"off"` routes nothing. A retry is not routed. There
is no task injection into a running task. The client
surfaces (CLI, TUI, TCP, HTTP) are described by the separate
[interaction model](../agents/interaction-model.md).

## Related documents

- [Semantic World](semantic-world.md)
- [State Model](state-model.md)
- [Cognitive Transaction](cognitive-transaction.md)
- [Interaction model (client surfaces)](../agents/interaction-model.md)
- [ADR-0006: Chat turns delegate coding tasks](../adr/0006-chat-delegates-coding-tasks.md)
