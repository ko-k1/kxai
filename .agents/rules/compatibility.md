---
description: Wire, persisted, public API, config, and CLI changes — the compatible default, and when a break is allowed.
paths:
  - "crates/protocol/**"
  - "crates/shared/**"
  - "crates/client/**"
  - "crates/infrastructure/src/repository/**"
  - "apps/kotelid/**"
  - "apps/cli/**"
  - "apps/tui/src/session/**"
  - "docs/migrations/**"
---

# Compatibility rules

- Change compatibly by default: add an optional field rather than changing or removing one. RPC methods stay typed `RpcMethod` identifiers with one wire spelling; persisted formats carry a schema version and migration tests; protocol fixtures pin field names, enum representations, defaults, and unknown-field behavior.

## Breaking changes

Allowed, never casual. Break a public API, wire format, or persisted format only when the old one:

- exposes mutable state that defeats invariants;
- silently reports unsafe or incorrect success;
- would keep a dependency inversion;
- cannot express a required error or version; or
- is a proven uncalled prototype.

Every break needs agreement first ([hard rules](../../AGENTS.md#hard-rules)) and ships with: a failing test or boundary rule that shows why; the migration mapping in a `docs/migrations/` guide; compatibility reads or re-exports where they do not preserve the defect; a clear error for unsupported old data or protocol; docs and changelog updates. Remove a compatibility bridge only after its migration release.

| Surface | Migration rule |
|---|---|
| Rust paths | deprecated re-export for one migration release where safe |
| RPC | versioned envelope, old decoder kept for the migration release, golden fixtures for both |
| Endpoint files | read old and new; write new atomically |
| TUI sessions | back up before the first migration; fixture-tested, idempotent; never rewrite raw archives destructively |
| Config | accept old keys with a warning |
| CLI | keep aliases for renamed options for one release unless safety requires rejecting them |

Worked example: the [0.1.0 compatibility migration guide](../../docs/migrations/phase-12-compatibility-release.md), produced under the [package refactoring plan](../plans/package-by-package-refactoring-plan.md).
