---
title: Semantic indexing
tags: [semantic, parsing, ast, symbol, graph]
related: [../architecture/architecture.md, knowledge-compression.md, ../agents/memory-model.md, ../core/consistency-model.md]
glossary: [Semantic Index, Symbol Table, Code Graph, Impact Analysis]
priority: required
reading_order: 5
---

# Semantic indexing

Status: **Experimental contracts; analysis implementation is Future** as of
2026-07-26.

`koteli-semantic` is a non-publishable workspace member. Workspace membership
keeps its Rust contracts compiling and tested; the dependency-boundary check
forbids every production package from consuming it.

## Current experimental behavior

The crate contains tested in-memory collections:

- `SymbolTable`;
- `DependencyGraph`;
- `CallGraph`;
- `OwnershipGraph`;
- `TraitImplGraph`.

These collections only store values explicitly inserted by a caller. They are
not populated from source code and do not participate in runtime scheduling,
validation, repository commits, compaction, or context assembly.

## Explicitly unsupported operations

The following parser/index-shaped methods return
`ExperimentalError::NotImplemented`:

- parse and incremental parse;
- source query and file indexing;
- changed-file lookup;
- impact analysis;
- cache serialization.

They never return copied source or an empty value as a plausible successful
analysis. There is no tree-sitter dependency or AST implementation in the
current crate.

## Future design

Possible future work includes language parsing, symbol extraction, dependency
and call graph population, incremental invalidation, impact analysis, and a
versioned cache. None of those designs is a current product capability or an
authorization to connect the crate to production.

Before production integration, a later feature phase would need:

1. real parser adapters with language/version contracts;
2. deterministic extraction fixtures and malformed-source behavior;
3. an incremental cache schema and migration policy;
4. performance and memory baselines;
5. application-level ports and dependency-boundary review;
6. explicit security handling for untrusted source.

## Verification

Contract tests prove unsupported methods return named errors, while graph and
symbol-table tests prove only their actual in-memory behavior. The repository
boundary checker proves `koteli-semantic` has no production consumers.

See the [0.1.0 compatibility migration guide](../migrations/phase-12-compatibility-release.md)
and [Implementation Gaps](../../dev/gaps.md).

## Related documents

- [Architecture](../architecture/architecture.md)
- [Knowledge Compression](knowledge-compression.md)
- [Memory Model](../agents/memory-model.md)
- [Consistency model](../core/consistency-model.md)
