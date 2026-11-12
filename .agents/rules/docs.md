---
description: Rules for docs, trackers, and README changes.
paths:
  - "docs/**"
  - "dev/**"
  - "README.md"
---

# Docs rules

- `docs/` is the architecture source of truth: follow the [document manifest](../../docs/document-manifest.md) for placement, the one-file rule, and the required skeleton. Procedure: [update-docs](../skills/update-docs/SKILL.md).
- One owner per fact ([owners](../../docs/document-manifest.md#one-owner-per-fact)): NEVER restate a page's status, a component's state, a test count, or the list of pages in a second file — link the owner. Reason: every copy found here had drifted from its owner.
- A page's `Status` line starts with one of the four [status labels](../../docs/document-manifest.md#status-labels) and says how much is built; when code changes that, change the line in the same change. `python scripts/check_docs.py` (a gate step) checks its form, the index, and `dev/gaps.md` against it.
- Describe only shipped behavior as Current; mark aspirational work `Future`, never as shipped.
- A name the code declares (an RPC method, HTTP route, CLI command, event, daemon config key or option, error variant, metric, task or lifecycle state, package) is named in the page that documents that list, in the same change; `check_docs.py` fails until it is ([code surfaces](../../docs/document-manifest.md#code-surfaces)). Glossary entries define a term and link its page; they carry no status tag.
- NEVER edit `docs/generated/` or the page tables in `docs/INDEX.md` by hand: they are script output, so regenerate them (the crate graph with `python scripts/generate_dependency_graph.py`, the index with `python scripts/check_docs.py --write-index`; the gate fails on drift).
- Keep repo-local links valid (`python scripts/check_markdown_links.py`, which checks `#heading` fragments too); renaming a `##` header means updating its incoming links.
- Accepted ADRs are immutable, except the `Status` line, which follows the code — supersede a decision with a new ADR. Completed plans are history: update their links, never their content.
- `dev/` trackers follow the conventions in [`dev/INDEX.md`](../../dev/INDEX.md): frontmatter, `T-NNN` task IDs, fixed status and priority values. Each `dev/gaps.md` section starts with a `Pages:` line linking the pages that own its design.
