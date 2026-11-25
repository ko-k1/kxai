---
title: Memory Model
tags: [memory, context, hierarchy, cache, compression]
related: [../semantic/semantic-memory.md, ../adr/0010-semantic-world-direction.md, ../operations/semantic-indexing.md, ../operations/knowledge-compression.md]
glossary: [Structural Memory, Semantic Memory]
priority: required
reading_order: 5
---

# Memory Model

Status: **Future — design, superseded by semantic memory; no memory layer is
built** as of 2026-09-24.

## What exists

None of this hierarchy: its `MemoryLayer` trait was removed on 2026-11-26,
when the [project memory](../semantic/semantic-memory.md#project-memory-design)
reused the `MemoryStore` name for what finished tasks taught. Structural memory — the
module and symbol graph from deterministic parsing — exists as the
[syntactic code graph](../adr/0007-syntactic-code-graph.md), and projections of
it reach task workers as the
[code map](../adr/0008-graph-projected-worker-context.md). Nothing else is
remembered across tasks besides that project memory.

## Design

The memory design is [Semantic Memory](../semantic/semantic-memory.md): durable
semantic blocks, entities, evidence, decisions, failures, and unknowns, each
with provenance, scope, and a lifecycle, from which the
[Context Compiler](../semantic/context-compiler.md) projects what one model
call needs. Memory is not context, and remembered information is not current
truth until checked against the world.

[ADR-0010](../adr/0010-semantic-world-direction.md) withdrew this page's earlier
design — a Global/Domain/Task/Ephemeral hierarchy, an L1–L3 cache, and a
seven-step context-assembly algorithm — in favour of semantic memory. The
`MemoryLayer` names above date from it.

## Anti-Patterns

Carried over from the earlier design, and still binding:

- Give every agent the full repository context
- Keep AI context across unrelated tasks
- Rely on the LLM to "remember" past decisions
- Share mutable memory between agents
- Load files that aren't directly relevant to the task
- Treat remembered information as current without checking it

## Related documents

| Document | Relationship |
|----------|-------------|
| [Semantic Memory](../semantic/semantic-memory.md) | The memory design |
| [ADR-0010](../adr/0010-semantic-world-direction.md) | Why the hierarchy was superseded |
| [Semantic Indexing](../operations/semantic-indexing.md) | Structural memory that exists today |
| [Knowledge Compression](../operations/knowledge-compression.md) | How context is reduced for AI invocation |
| [Glossary](../glossary.md) | Memory-related terminology |
