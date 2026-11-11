---
title: Semantic Agent
tags: [semantic-world, agents, handoff, capabilities]
related: [cognitive-state.md, verification-model.md, context-compiler.md, ../agents/agent-model.md, ../core/security-model.md]
glossary: [Semantic Agent]
priority: recommended
reading_order: 14
---

# Semantic Agent

Status: **Future — design, proposed; nothing of it is built** as of 2026-09-24.

This page is part of the [Semantic World proposal](overview.md), accepted as the architectural direction by [ADR-0010](../adr/0010-semantic-world-direction.md). It describes intended behavior; the current runtime is described by the pages it links to.

## Purpose

A Semantic Agent is an agent whose interaction with the runtime is expressed through structured semantic state rather than raw conversation alone.

## Boundary

```text
Context Compiler
      ↓
Semantic Agent
      ↓
Intent / Proposal
      ↓
Runtime Validation
      ↓
World
```

## Agent Output

An agent should be able to express:

```text
Observation
Claim
Hypothesis
Plan
Intent
Evidence Request
Action Proposal
Unknown
```

## Capability

Capabilities determine what an agent may observe, propose, or execute.

An agent should not gain authority merely because an LLM generated a valid-looking instruction.

## Handoff

Agent handoff should transfer semantic references:

```text
Task
Entity
Current State
Evidence
Unknowns
Assumptions
Dependencies
Intent
```

rather than requiring the receiving agent to reconstruct everything from transcript history.

## Agent model extension

### Architectural Extension

Agents remain actor-like execution units with capabilities, mailbox/event interfaces, lifecycle, and task ownership.

The semantic architecture adds explicit Cognitive State and Semantic World references.

### Agent State

An agent may maintain:

```text
Identity
Capabilities
Task
Cognitive State
Current World Version
Observations
Evidence
Unknowns
Hypotheses
Intent
```

### Lifecycle

Execution lifecycle remains distinct from cognitive state.

An agent may be:

```text
Running
Suspended
Completed
Failed
```

while its cognitive state contains:

```text
UNKNOWN
HYPOTHESIS
STALE
CONFLICT
```

These are separate dimensions.

### Capabilities

Capabilities constrain observation, proposal, and execution.

The model's ability to produce text does not grant runtime authority.

### Context

Agents receive compiled projections rather than an omniscient transcript.

### Handoff

Handoffs should preserve semantic references and provenance.

### Verification

Agent results enter the Evidence Graph and may require independent or deterministic validation.

## Summary

Semantic Agents are cognitive workers operating over the shared Semantic World under runtime-enforced boundaries.

Agents are bounded cognitive actors operating over a shared semantic world under runtime authority.

## What exists today

Agents already cannot gain authority from generated text: tool catalogs
follow task permissions, and repository capabilities are enforced beneath the
tools ([security model](../core/security-model.md)). Agents exchange text and
file changes, not semantic objects; see the current
[agent model](../agents/agent-model.md).

## Related documents

- [Cognitive State](cognitive-state.md)
- [Verification Model](verification-model.md)
- [Context Compiler](context-compiler.md)
- [Agent model (current)](../agents/agent-model.md)
- [Security model](../core/security-model.md)
