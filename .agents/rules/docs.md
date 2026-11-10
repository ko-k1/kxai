---
description: Rules for docs, trackers, and README changes.
paths:
  - "docs/**"
  - "dev/**"
  - "README.md"
---

# Docs rules

- `docs/` is the architecture source of truth: follow the [document manifest](../../docs/document-manifest.md) for placement, the one-file rule, and the required skeleton. Procedure: [update-docs](../skills/update-docs/SKILL.md).
- Describe only shipped behavior as Current; mark aspirational work `Future`, never as shipped.
- NEVER edit `docs/generated/` by hand: it is script output, so regenerate it (the crate graph with `python scripts/generate_dependency_graph.py`; the gate's `--check` fails on drift).
- Keep repo-local links valid (`python scripts/check_markdown_links.py`); renaming a `##` header means updating its incoming links.
- Accepted ADRs are immutable — supersede one with a new ADR. Completed plans are history: update their links, never their content.
- `dev/` trackers follow the conventions in [`dev/INDEX.md`](../../dev/INDEX.md): frontmatter, `T-NNN` task IDs, fixed status and priority values.
