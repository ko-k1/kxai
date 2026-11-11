---
title: Interaction Routing
tags: [semantic-world, interaction, routing, scope, interruption]
related: [semantic-world.md, state-model.md, cognitive-transaction.md, ../agents/interaction-model.md, ../adr/0006-chat-delegates-coding-tasks.md]
glossary: [Interaction Class, Task Injection]
priority: recommended
reading_order: 8
---

# Interaction Routing

Status: **Future — design, proposed; nothing of it is built** as of 2026-09-24.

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

## What exists today

A chat turn can hand scoped coding work to the task pipeline through
`run_coding_task` ([ADR-0006](../adr/0006-chat-delegates-coding-tasks.md)).
The model decides when to do so; there is no deterministic router, no
interaction class, and no task injection into a running task. The client
surfaces (CLI, TUI, TCP, HTTP) are described by the separate
[interaction model](../agents/interaction-model.md).

## Related documents

- [Semantic World](semantic-world.md)
- [State Model](state-model.md)
- [Cognitive Transaction](cognitive-transaction.md)
- [Interaction model (client surfaces)](../agents/interaction-model.md)
- [ADR-0006: Chat turns delegate coding tasks](../adr/0006-chat-delegates-coding-tasks.md)
