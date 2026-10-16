---
name: refactor-safely
description: Restructures koteli code without changing behavior — moving, renaming, splitting, or extracting modules, files, or packages. Use for refactors and cleanups, not feature work.
---

# Refactor safely

A refactor changes structure, not behavior, and adds no product capability.

1. Approval first: file deletions or renames, new production dependencies, and any public, wire, or persisted break ([hard rules](../../../AGENTS.md#hard-rules), [compatibility](../../rules/compatibility.md)).
2. Characterize: pin current behavior with tests or snapshots before moving anything. Reason: style cleanup without evidence changes behavior silently.
3. Slice: put a narrow interface in place, move callers behind it, and delete the old path in the same slice. Every slice is green and leaves exactly one supported execution path. Reason: a long-lived dual path drifts.
4. Stay honest: give an incomplete capability an explicit unsupported error and `Future` in its docs, or quarantine it; delete proven-uncalled prototypes instead of carrying them along.
5. Size: a file over ~500 production lines or a function over ~80 lines triggers a cohesion review, not an automatic split. No drive-by reformats — match the surrounding style.
6. Package moves: follow the `Cargo.toml` steps in [architecture](../../rules/architecture.md), and update [project structure](../../../docs/architecture/project-structure.md) when the package map changes.
7. Verify with [verify-change](../verify-change/SKILL.md).

Where this method comes from: the completed [package refactoring plan](../../plans/package-by-package-refactoring-plan.md).
