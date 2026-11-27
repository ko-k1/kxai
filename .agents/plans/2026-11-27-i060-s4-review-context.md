# I-060 S4 — the reviewer's context through the Context Compiler (plan)

Status: done — agreed 2026-11-27; built and seen live (T-278).

Builds decision 6 of the [design](../../docs/semantic/context-compiler.md#the-first-compiled-projection-design-i-060): the reviewer is the second consumer. Closes I-060.

## Behavior

1. After the `change_review` question (task, criteria, disputes, changed files, unchanged), the reviewer's request carries a compiled context: a header (`review_context_header`) and, under one budget from the reviewer model's `context_window` (as for workers), in order: the project instructions (as today, now budgeted), the project memory of the changed files (`review_project_memory`: earlier failures and decisions on them), and the Semantic World facts about the definitions in the changed files (`review_world_facts`: their latest evidence, `STALE`/`UNKNOWN`).
2. The header states the world version and what was `Omitted`/`UNKNOWN`/`STALE`, the same compiler and lines as a worker's.
3. The reviewer's prompt is unchanged apart from one sentence: the hints are context about the files' history, not part of the change to judge.
4. Without a memory or a world (memory mode) only the instructions are compiled, as today.

## Files

`crates/application/src/agent/{reviewer.rs (the request; `ReviewModel.context_window`; `ReviewModels::hints` with an empty default), factory.rs (the hints: memory and world facts for the changed files, the world version)}`; docs (Context Compiler, adaptive orchestration's AO7 review), `CHANGELOG.md`, trackers.

No config, persisted, or wire change.

## Tests (each seen failing first)

The review request holds the question first, then the header and the sections in order with their sources; a budget too small leaves a section out and the header says so; no memory and no world: only the instructions; the factory's hints use the changed files, not the task's targets alone. **Live**: an elevated-risk task with acceptance criteria on the scratch project, the stub logging the review request: it carries the header, the project memory of the changed file, and its Semantic World facts.
