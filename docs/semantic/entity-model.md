---
title: Entity Model
tags: [semantic-world, entity, identity, relations]
related: [semantic-world.md, semantic-block.md, context-compiler.md, ../operations/semantic-indexing.md]
glossary: [Entity]
priority: recommended
reading_order: 4
---

# Entity Model

Status: **Future — design, proposed; nothing of it is built** as of 2026-09-24.

This page is part of the [Semantic World proposal](overview.md), accepted as the architectural direction by [ADR-0010](../adr/0010-semantic-world-direction.md). It describes intended behavior; the current runtime is described by the pages it links to.

## Purpose

An Entity is a stable semantic subject in the Semantic World.

The entity identity remains stable even when its textual description, state, or evidence changes.

## Structure

An entity may contain:

```text
Identity
Type
Purpose
Properties
Current State
Requirements
Constraints
Dependencies
Components
Evidence
History
Hypotheses
Unknowns
Relations
```

## Initial Entity Types

```text
Agent
Task
Repository
Project
Service
Component
API
Database
User
Requirement
Bug
Finding
Deployment
Environment
Test
Artifact
Document
Resource
```

The model is extensible.

## Identity

Entity identity must not depend on a single textual representation.

For example:

```text
AuthenticationService
```

can retain the same identity while:

- implementation changes
- documentation changes
- ownership changes
- dependencies change
- security findings change

## State

Entity state is versioned and evidence-aware.

A state transition should preserve:

```text
previous state
new state
cause
evidence
world version
timestamp
actor
```

## Requirements and Constraints

Requirements and constraints are explicit semantic objects.

This allows agents to distinguish:

```text
Goal
Constraint
Assumption
Dependency
Preference
Requirement
```

rather than treating all of them as natural-language instructions.

## Dependencies

Dependencies should be represented as typed graph edges.

Examples:

```text
Service → depends_on → Database
Task → modifies → Component
Test → validates → Requirement
Finding → concerns → API
Agent → assigned_to → Task
```

## Evidence and Unknowns

Entities maintain references to evidence and unresolved unknowns.

An entity can therefore be:

```text
partially understood
well evidenced
in conflict
stale
```

without requiring a binary known/unknown representation.

## History

History is represented through events, snapshots, and causal relations rather than rewriting the entity into a single narrative.

## Context Projection

Agents should receive the subset of an entity relevant to their current task.

Example:

```text
Entity
 ├─ identity
 ├─ relevant state
 ├─ required constraints
 ├─ relevant dependencies
 ├─ evidence
 └─ unknowns
```

The Context Compiler chooses the projection.

## Summary

```text
Semantic Block
      ↓
Entity
      ↓
Relations / State / Evidence / History
      ↓
Semantic World
```

## What exists today

The [syntactic code graph](../adr/0007-syntactic-code-graph.md) indexes
code definitions and the calls between them. Those are code symbols, not
entities: they have no stable identity across renames, and no state,
evidence, or history.

## Related documents

- [Semantic World](semantic-world.md)
- [Semantic Block](semantic-block.md)
- [Context Compiler](context-compiler.md)
- [Semantic indexing](../operations/semantic-indexing.md)
