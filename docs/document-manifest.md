---
title: Document Manifest
tags: [documentation, manifest, template, llm, writing-guide]
related: [INDEX.md, architecture/project-structure.md, quality/testing-strategy.md]
priority: required
reading_order: 1
---

# Document Manifest

Status: **Current documentation standard** as of 2026-09-10.

This manifest defines how to write documents in this repository so that LLMs
and humans can consume them with minimal context. When creating or modifying
any document, follow this manifest.

## Where a document lives

| Directory | Contents |
|-----------|----------|
| `vision/` | Philosophy, roadmap, future directions |
| `architecture/` | System structure, crate layout, configuration, chat compaction |
| `core/` | Runtime components: tasks, scheduler, events, repository, security, consistency, workflow |
| `agents/` | Agent model, memory hierarchy, interaction surfaces |
| `quality/` | Testing, error handling, failure modes, coding restrictions |
| `operations/` | Observability, model routing, deploy runbooks, indexing |
| `mcp/` | MCP tools, resources, sampling, server architecture |
| `semantic/` | The Future Semantic World design (ADR-0010); every page labelled Future or Partial |
| `adr/` | Architecture Decision Records (immutable once accepted) |
| `migrations/` | Breaking-change migration contracts (consolidated guides only; remove once superseded) |
| `generated/` | Script output (`crate-dependencies.md`) and frozen evidence artifacts — never edit by hand; generated files are exempt from the skeleton below |
| `plans/` | Point-in-time plans (historical once complete — update links, never rewrite history) |

## One-file rule

Write one topic per file. A feature implementation, a behavior or process
description, a vision note, a usage or testcase guide, a deploy runbook, or a
how-to belongs in a single file — do not scatter one topic across several
documents. Link to related documents instead of duplicating their content.

Split a file only when it exceeds ~400 lines or covers two independently
reusable topics. Each split file must stand alone with its own frontmatter
and `Status` header.

## Required skeleton

Every document has, in this order:

1. YAML frontmatter with `title`, `tags`, `related` (repository-local relative
   paths), `priority` (`required`, `recommended`, or `optional`), and
   `reading_order`. Add `glossary` when the document defines new terms.
2. An `# H1` title matching the frontmatter `title`.
3. A `Status: **<label> ...** as of YYYY-MM-DD.` line. The label is one of
   `Current`, `Partial`, `Experimental`, or `Future`. Required architecture
   pages never describe future behavior in the present tense.
4. Body sections ordered for flow: goal and context first, details second,
   verification and limits last.
5. A `## Related documents` section with repository-local relative links.

## Section checklist per kind

| Kind | Each file must cover |
|------|----------------------|
| Feature implementation | Goal, scope and non-goals, API or behavior changes, tests added, how to verify |
| Behavior or process | Trigger, step-by-step flow, state transitions and why, failure and recovery paths |
| Vision | Problem, guiding principle, non-goals, current status label |
| Usage or testcase | Setup, exact commands, expected output, cleanup |
| Deploy | Prerequisites, ordered steps, verification, rollback |
| How-to | Goal, ordered steps, expected result, troubleshooting |

## Minimal-context rules for LLM consumption

- Link, do not duplicate. If another document owns a fact, reference it.
- Define each term on first use and add new terms to `glossary.md`.
- Prefer tables for matrices and mappings; use fenced code blocks with a
  language tag for commands, configs, and schemas.
- Keep `##` headers stable; never rename a header without updating incoming
  links (`python scripts/check_markdown_links.py` enforces this).
- Use repository-local relative links only; never absolute filesystem paths.
- No secrets, credentials, or personal data in docs. No aspirational claims
  in the present tense — mark them `Future`.
- Prefer a short complete file over a long exhaustive one; move detail into
  linked files, not into the same file.

## Template

Copy and fill in this template for a new document:

````markdown
---
title: <Title>
tags: [<tag1>, <tag2>]
related: [<relative/path.md>]
glossary: [<NewTerm>]
priority: required
reading_order: 1
---

# <Title>

Status: **Current ...** as of YYYY-MM-DD.

## Goal

<What this document covers and why it exists.>

## <Body sections>

<Details, tables, commands, and examples.>

## Related documents

- [Documentation Index](INDEX.md)
````

## Related documents

- [Documentation Index](INDEX.md)
- [Project structure](architecture/project-structure.md)
- [Testing Strategy](quality/testing-strategy.md)
