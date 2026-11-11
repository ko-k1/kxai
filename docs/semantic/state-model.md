---
title: State Model
tags: [semantic-world, state, layers]
related: [world-state.md, cognitive-state.md, interaction-routing.md, ../core/task-system.md]
priority: recommended
reading_order: 9
---

# State Model

Status: **Future — design, proposed; nothing of it is built** as of 2026-09-24.

This page is part of the [Semantic World proposal](overview.md), accepted as the architectural direction by [ADR-0010](../adr/0010-semantic-world-direction.md). It describes intended behavior; the current runtime is described by the pages it links to.

## Purpose

The State Model separates authoritative system states from semantic and cognitive states.

## Layers

```text
World State
    ↓
Task State
    ↓
Agent Cognitive State
    ↓
Interaction State
```

Each layer has different ownership and consistency rules.

## World

Authoritative runtime state.

## Task

Execution lifecycle and dependency state.

Existing task states may include:

```text
Pending
Queued
Running
Passed
Failed
Retry
RetryExhausted
Suspended
Cancelled
Merged
```

New semantic/cognitive states should not replace these execution states; they complement them.

## Cognitive

Represents knowledge, assumptions, hypotheses, intent, and commitment.

## Interaction

Represents the current human interaction and its scope:

```text
Ephemeral
Conversation
Task
Project
World
```

## Principle

Do not encode fundamentally different concerns in one enum.

Execution status, semantic truth, cognitive belief, and interaction lifetime are separate axes.

## What exists today

The task states listed above are the current `TaskState` values of the
[task system](../core/task-system.md), unchanged. The world, cognitive, and
interaction layers do not exist yet.

## Related documents

- [World State](world-state.md)
- [Cognitive State](cognitive-state.md)
- [Interaction Routing](interaction-routing.md)
- [Task system](../core/task-system.md)
