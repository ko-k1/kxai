---
title: "ADR-0013: Adaptive Orchestration Chooses How Each Task Runs"
tags: [adr, decision, orchestration, execution-mode, permissions, a2a, verification]
related: [../core/adaptive-orchestration.md, 0012-sessions-own-orchestration.md, 0010-semantic-world-direction.md, ../agents/agent-model.md, ../core/security-model.md, ../vision/roadmap.md]
glossary: [Adaptive Orchestration Engine, Execution Mode]
priority: required
reading_order: 13
---

# ADR-0013: Adaptive Orchestration Chooses How Each Task Runs

Status: **Accepted decision; Future behavior** as of 2026-10-28. Nothing of
it is built. The design lives in
[Adaptive Orchestration](../core/adaptive-orchestration.md), and
[`dev/gaps.md`](../../dev/gaps.md#adaptive-orchestration-adr-0013) tracks each
slice until it ships.

**Date:** 2026-10-28

## The user's intent

The project owner brought the proposal (*kxai: Adaptive Orchestration
System*, v2) and decided, in their words:

> yes, i want adopt this, this part of feature that orchestration sys.
> semantic state world, a2a permission model, cognition model are might
> dependency of this feature

The proposal's own core principle: orchestration is not a feature that lets
a root agent hand work to subagents, but an execution substrate in which the
system builds a permissioned agent network and keeps independent reasoning
and execution in step through small state deltas and verifiable evidence.

## Context

- How a task runs is fixed by one rule: more than one writable path makes a
  `CoordinatorAgent` that splits it one child per file; otherwise one
  `CodeWorkerAgent` runs it. File count alone decides, and nothing revisits
  the choice.
- Permissions are four booleans (`read`, `write`, `bash`, `web`) and the
  task's writable paths. Agents exchange no messages; a chat delegates
  through `run_coding_task` ([ADR-0006](0006-chat-delegates-coding-tasks.md))
  and gets the outcome back.
- Rust proposals are built, linted, and tested before they merge; a non-Rust
  proposal merges on content checks alone.
- Several Future designs already point this way without a single owner:
  roadmap S5 ("full orchestration only for complex tasks"),
  [interaction routing](../semantic/interaction-routing.md) (deterministic
  first, an LLM only for ambiguity), the agent model's
  [capability security](../agents/agent-model.md#capability-security), and the
  [verification model](../semantic/verification-model.md).
- Roadmap 4.1 (agents spawning sub-agents) was planned as a worker tool any
  writing worker would get.

## Decision

1. **The Adaptive Orchestration Engine is koteli's orchestration
   direction.** For each task the system chooses an execution mode — Single,
   Small Multi-Agent, or Full Orchestrated — and compiles an execution plan
   (roles, contexts, permissions, budget, verification, stop conditions)
   that the runtime runs. [Adaptive Orchestration](../core/adaptive-orchestration.md)
   is the one page that owns the design.
2. **Rules decide first.** Task normalization, risk assessment, and
   structural analysis feed a deterministic policy; an LLM gateway answers
   only what the rules cannot, and its answer is input to policy. File and
   line counts are signals, never the decision.
3. **Authority is granted, never assumed.** Permission is identity × role ×
   task scope × typed capability, enforced by the system; an agent cannot
   widen its own grants, and spawning is a capability (`spawn:`) like any
   other.
4. **Completion is evidence-based.** The system sets verification state from
   evidence; an agent's report never makes an artifact verified, and agent
   agreement is not evidence.
5. **It depends on, and does not duplicate, three designs:** the Semantic
   World state ([ADR-0010](0010-semantic-world-direction.md)) for the shared
   state and evidence store, the agent-to-agent permission model for its
   authority protocol, and the cognition model
   ([cognitive state](../semantic/cognitive-state.md)) for what agent reports
   are. Slices that need none of them (task descriptor, policy engine,
   execution plans) ship first.
6. **Each slice lands through its own plan**, and a slice that changes a
   persisted or wire format (typed capabilities on `Task`) follows the
   compatibility rule with its own migration guide.

## Consequences

- Roadmap Phase 4 is led by the slices AO1–AO8; 4.1 sub-agent spawning moves
  after the authority protocol (AO4), as a `spawn:` grant in a compiled
  plan. The [spawning plan](../../.agents/plans/2026-10-28-recursive-spawning.md)
  is on hold until then.
- Roadmap S5 is delivered by this design rather than by a separate one.
- The first code slice (AO1–AO2) replaces the file-count routing rule; until
  AO3 its plans run on today's worker and coordinator, so behavior changes
  only where the policy picks a different mode.
- Verification states follow the verification model; *blocked* stays on the
  execution axis (ADR-0010 decision 4).

## Alternatives considered

- **Worker-driven spawning first (the draft 4.1 plan).** Rejected as the
  first step: agents would build the team ad hoc before the system can
  decide modes or grant `spawn:` explicitly, which the proposal forbids for
  specialists.
- **Let an LLM pick the mode.** Rejected: unconstrained judgment is neither
  reproducible nor auditable; the system decides, the model advises.
- **Wait for the Semantic World.** Rejected: AO1–AO3 need none of it, and
  waiting would keep the file-count rule in place.

## Related documents

- [Adaptive Orchestration](../core/adaptive-orchestration.md)
- [ADR-0012: Sessions own the orchestration](0012-sessions-own-orchestration.md)
- [ADR-0010: Semantic World direction](0010-semantic-world-direction.md)
- [Agent model](../agents/agent-model.md), [security model](../core/security-model.md)
- [Roadmap](../vision/roadmap.md#phase-4-advanced-orchestration)
