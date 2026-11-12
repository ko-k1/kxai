---
title: Document Manifest
tags: [documentation, manifest, template, llm, writing-guide]
related: [INDEX.md, architecture/project-structure.md, quality/testing-strategy.md]
priority: required
reading_order: 1
---

# Document Manifest

Status: **Current — documentation standard** as of 2026-11-11.

This manifest defines how to write documents in this repository so that LLMs
and humans can consume them with minimal context. When creating or modifying
any document, follow this manifest. `python scripts/check_docs.py` checks the
parts of it a script can decide ([checks](#index-and-checks)).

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
| `generated/` | Script output (`crate-dependencies.md`) and frozen evidence artifacts — never edit by hand; exempt from the required skeleton |
| `plans/` | Point-in-time plans (historical once complete — update links, never rewrite history) |

## One owner per fact

A fact that is written in two places will sooner or later be written two
ways. Each kind of fact below has one owner; every other file links to the
owner and does not restate it.

| Fact | Owner |
|------|-------|
| A page's title, tags, priority, and reading order | the page's frontmatter |
| How much of what a page describes is built | the page's `Status` line ([labels](#status-labels)) |
| What exists per component | [`dev/gaps.md`](../dev/gaps.md), whose sections link the pages they belong to |
| Which product phase is done | the [roadmap](vision/roadmap.md) |
| The list of pages | [`INDEX.md`](INDEX.md), generated from the pages |
| Build and test results | the gate's output; a page records them only as dated release evidence |
| The names the code declares (methods, routes, commands, events, config keys, errors, metrics, states, packages) | the code; one page documents each list and names every item ([code surfaces](#code-surfaces)) |

A `Status` paragraph speaks for its own page only. It does not list what is
built or unbuilt in other pages; it links them. The [glossary](glossary.md)
defines terms and reports no status: an entry carries no `(Future)`-style
tag and links the page whose `Status` line says how much is built.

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
3. A `Status` line directly under the title: `Status: **<label>** as of
   YYYY-MM-DD.`, or with a detail, `Status: **<label> — <detail>** as of
   YYYY-MM-DD.` The label is one of the four [status labels](#status-labels)
   and comes first; sentences may follow the date.
4. Body sections ordered for flow: goal and context first, details second,
   verification and limits last.
5. A `## Related documents` section with repository-local relative links.

## Status labels

The label says how much of what the page describes is built. It is the first
word of the `Status` line, so a reader and a script find it in the same place.

| Label | Means |
|-------|-------|
| `Current` | The page describes shipped behavior. Anything unbuilt sits in a section or sentence marked Future. |
| `Partial` | The page is a design of which part is built. The detail or the page says which part; the rest is read as a proposal. |
| `Experimental` | Built, but it may change or go away without a migration. |
| `Future` | Nothing the page describes is built. |

- An ADR's label describes the behavior it decides, with `accepted decision`
  in the detail: `Status: **Partial — accepted decision** as of ...`. The
  decision text stays immutable; the `Status` line follows the code.
- The date is the day the label was last checked against the code. Change it
  when you change the label or re-verify the page, not on every edit.
- A page labelled `Future` cannot own a `Done` row in
  [`dev/gaps.md`](../dev/gaps.md), and any other label needs at least one
  `Partial` or `Done` row there, when a section of the ledger names the page.

## Index and checks

[`INDEX.md`](INDEX.md) lists every page with its label, date, priority,
reading order, and tags. Its tables are generated: after adding or moving a
page, or changing its frontmatter or `Status` line, run

```bash
python scripts/check_docs.py --write-index
```

`python scripts/check_docs.py` is a gate step. It fails when a page lacks a
part of the [skeleton](#required-skeleton), when a `Status` line does not
start with one of the four labels or has no date, when a `related` path is
not a file, when a directory under `docs/` is missing from the
[placement table](#where-a-document-lives), when the index differs from the
pages, when a [`dev/gaps.md`](../dev/gaps.md) section breaks the two-way
rule under [status labels](#status-labels), when a glossary entry carries a
status tag, or when a [code surface](#code-surfaces) and its page disagree.
It cannot tell whether a label, a ledger row, or a sentence is true: that is
checked by the author against the code and by the reviewer.

## Code surfaces

Some lists are declared in the code and described in one page. When the code
gains a name, the page must name it in the same change, or the check fails:

| List | Page that names every item |
|------|----------------------------|
| RPC methods, HTTP routes, `koteli-cli` commands | [interaction model](agents/interaction-model.md) |
| `Event` variants | [event system](core/event-system.md) |
| Daemon config keys, `kotelid` options | [configuration](architecture/configuration.md) |
| Error variants | [error handling](quality/error-handling.md) |
| Metrics | [observability](operations/observability.md) |
| Task states | [task system](core/task-system.md) |
| Lifecycle states | [execution runtime](core/execution-runtime.md) |
| Packages under `crates/` and `apps/` | [project structure](architecture/project-structure.md) |

The method table and the list of config keys are held both ways: a name the
code no longer declares fails too. `SURFACES` in `scripts/check_docs.py`
says where each list is read from; when a source file moves or changes
shape the check fails until that entry is updated. The check proves a name
is present, not that what the page says about it is right.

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

Status: **Current — <what the page covers>** as of YYYY-MM-DD.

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
