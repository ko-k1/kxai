---
title: Future Directions
tags: [future, roadmap, vision, orchestration, swarm]
related: [../vision/vision.md, ../vision/roadmap.md, ../operations/node-graph.md]
glossary: [Recursive Agent, Negotiation Protocol, CRDT, Swarm, Orchestration]
priority: optional
reading_order: 9
---

# Future Directions

Status: **Future — directions; not implemented** as of 2026-07-26.

Longer-term concepts that would fundamentally expand the AI cluster. None is
scheduled; none constrains current architecture.

## 1. Recursive Agent Spawning

Today only chat-driven child tasks and coordinators spawn sub-work. A
recursive model would let agents spawn sub-agents within their own capability
domain (User Chat → Research Agent → Web Search Agent → Page Analysis Agent),
with inherited capability subsets, bounded depth (default 5), parent-owned
output quality and lifecycle, and full parent chains in the node graph. Open
problems: per-level context compression decay, deep-hierarchy error
propagation, hierarchical cost tracking.

## 2. Agent Negotiation Protocol

Disagreements (e.g. conflicting source reliability claims) would resolve
through voting with evidence, evidence collection (cross-reference, authority
scoring), arbitration (coordinator, human, or LLM judge), and a binding
logged resolution. Strategy by case: evidence-based for measurable
tradeoffs, voting among evaluable peers (coordinator breaks ties), human
escalation for equally strong cases, compromise when both sides partially fit.

## 3. CRDT-Based Collaboration

Eventual consistency for maximum parallelism: CRDTs for additive work (new
files, findings, data points), semantic locks for modifications — parallelism
where nothing conflicts, safety where it does.

## 4. Swarm Orchestration Patterns

Beyond trees: Divide & Conquer (N identical sub-tasks, e.g. scraping URLs),
Pipeline (research → outline → write → review), Debate (opposing positions
for decisions/risk), Ensemble (N agents, consensus-compared), Supervisor
(one monitor coordinating a complex workflow).

## 5. Plugin / SDK Ecosystem

Third-party tools (any executable following the tool protocol), reusable
domain agent templates, and custom node visualizations.

## 6. Multi-User Collaborative Orchestration

Multiple users on one daemon with private chat sessions over a shared agent
graph: role-based shared workspaces, output sharing, collaborative steering,
and user-attributed audit trails.

## Related documents

- [Vision](../vision/vision.md)
- [Roadmap](../vision/roadmap.md)
- [Node graph — live agent orchestration visualization](../operations/node-graph.md)
