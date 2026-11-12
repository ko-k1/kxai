---
name: update-docs
description: Creates or changes koteli documentation in docs/, dev/, or README.md. Use when a behavior change needs docs, when adding an ADR, design plan, or migration guide, or when fixing doc drift. Follows docs/document-manifest.md.
---

# Update docs

Done when the one page that owns the topic states what the code does now, its `Status` line and its `dev/gaps.md` rows agree with that, and the docs checks pass. The rules every step follows: [docs rules](../../rules/docs.md).

1. Find the owner: one topic per file, placed by the table in the [document manifest](../../../docs/document-manifest.md). Extend the owning file instead of adding a second one; link instead of duplicating.
2. Start a new file from the manifest's template and keep its required skeleton: frontmatter, H1, `Status` line, `## Related documents`.
3. Write: check every claim against the code and [`dev/gaps.md`](../../../dev/gaps.md) before stating it as Current. State a fact another file owns by linking it ([owners](../../../docs/document-manifest.md#one-owner-per-fact)).
4. Set the status: when the change moves how much of the page is built, update its `Status` label and date ([status labels](../../../docs/document-manifest.md#status-labels)) and the component's row in `dev/gaps.md`, in the same change.
5. Register: run `python scripts/check_docs.py --write-index` after adding or moving a page, or changing its frontmatter or `Status` line; it regenerates the tables in [`docs/INDEX.md`](../../../docs/INDEX.md). New terms go into [`docs/glossary.md`](../../../docs/glossary.md) as a definition that links its page, with no status tag.
6. Check: `python scripts/check_markdown_links.py` and `python scripts/check_docs.py` must pass. The second also fails when the code declares a name its page lacks ([code surfaces](../../../docs/document-manifest.md#code-surfaces)).
7. A behavior change also gets its `CHANGELOG.md` entry ([git rules](../../rules/git.md)).
