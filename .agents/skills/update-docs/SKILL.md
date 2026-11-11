---
name: update-docs
description: Creates or changes koteli documentation in docs/, dev/, or README.md. Use when a behavior change needs docs, when adding an ADR, design plan, or migration guide, or when fixing doc drift. Follows docs/document-manifest.md.
---

# Update docs

Done when the one page that owns the topic states what the code does now, is registered in the index, and passes the link check. The rules every step follows: [docs rules](../../rules/docs.md).

1. Find the owner: one topic per file, placed by the table in the [document manifest](../../../docs/document-manifest.md). Extend the owning file instead of adding a second one; link instead of duplicating.
2. Start a new file from the manifest's template and keep its required skeleton: frontmatter, H1, `Status` line, `## Related documents`.
3. Write: check every claim against the code and [`dev/gaps.md`](../../../dev/gaps.md) before stating it as Current.
4. Register: a new document gets an entry in [`docs/INDEX.md`](../../../docs/INDEX.md), and new terms go into [`docs/glossary.md`](../../../docs/glossary.md).
5. Check: `python scripts/check_markdown_links.py` must pass.
6. A behavior change also gets its `CHANGELOG.md` entry ([git rules](../../rules/git.md)).
