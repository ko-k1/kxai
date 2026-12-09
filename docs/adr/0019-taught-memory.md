---
title: "ADR-0019: Taught Memory"
tags: [adr, decision, memory, sessions, preferences, instructions]
related: [0018-session-task-list.md, ../semantic/semantic-memory.md, ../agents/conversational-agent.md, ../quality/parity-baseline.md]
glossary: [Taught Memory]
priority: recommended
reading_order: 19
---

# ADR-0019: Taught Memory

Status: **Current — accepted decision; built: the files, `remember`, and the
memory in every turn and in a task's code workers (I-093 S2; its reviewer and
coordinator get none), and `/memory`, `memory.remove`, and the taught items in
`koteli-cli memory list` (S3); seen live on both models, P15 and P16 passing
with D23 ([parity baseline](../quality/parity-baseline.md#taught-memory-live-2026-12-09), S4)** as of 2026-12-09.
Amended 2026-12-09 (I-093 S4, D23): memory is sent as the user's own
instruction, not as untrusted data as decision 4 says: labelled untrusted, a
preference reached the next session and was refused as "reference only", which
koteli's rule for untrusted data tells a model to do. It is still labelled
`memory:user` or `memory:project`, bounded, ranked below the user's current
message and `AGENTS.md`, and grants no permission. D18–D20 of the
[agentic core reset](../../.agents/plans/2026-12-06-agentic-core-reset.md#decisions-for-the-user)
were decided by the user on 2026-12-08, and at the S1 checkpoint the user
chose to build it as designed. Built as decided, with one placement: the
sentence ranking memory below the user's message and `AGENTS.md` heads each
memory message rather than each profile's prompt, so every turn and worker
gets it ([conversational agent](../agents/conversational-agent.md#taught-memory)).

**Date:** 2026-12-08

## Context

The user found that memory "has no effect". koteli keeps two things
between sessions: the project root's `AGENTS.md`, given to every turn and
worker as untrusted guidance
([conversational agent](../agents/conversational-agent.md#project-instructions)),
and the project memory, recorded only from delegated tasks' outcomes,
mostly compiler failures ([semantic memory](../semantic/semantic-memory.md#what-exists-today)).
Nothing the user says reaches a later session, and there is no file for
the user's own preferences across projects.

The reference harnesses, from their installed files (2026-12-08):

| Harness | Instructions | Memory |
|---|---|---|
| opencode | the project's `AGENTS.md` | none in its runs; an opt-in shared workspace |
| Claude Code | `~/.claude/CLAUDE.md`, the repository's `CLAUDE.md`, `CLAUDE.local.md` | auto memory: a per-project directory with a `MEMORY.md` index the model writes and reads |
| Codex | `~/.codex/AGENTS.md` and the project's | memories consolidated from past sessions by model calls, and notes |
| pi | its agent directory's `AGENTS.md` for every folder, and the project's | none |
| Kilo | the project's `AGENTS.md` | memory operations (facts, decisions, constraints, corrections), "local recall context, not policy", below `AGENTS.md` |

S1 adds P15 (a preference for this project, checked in a new session) and
P16 (a preference for every project, checked in a new session in another
project) to measure whether a stated preference reaches the next session;
their results, and where each harness kept the preference, are in the
[parity baseline](../quality/parity-baseline.md).

## Decision

1. **Two files, two scopes** (D18). The user's memory,
   `~/.koteli/MEMORY.md`, applies in every project; the project's,
   `~/.koteli/runtime/<project-hash>/MEMORY.md`, applies in one, outside
   the repository and never committed. Each is plain Markdown the user can
   open and edit: one item a line, `- <text> (session <id>, <date>)`.
2. **The root writes it with one tool** (D19), `remember`, taking a scope
   (`user` or `project`) and one line of text, when the user states a
   preference, a correction, or a decision for later. It appends the item
   with the session and the date; an unknown scope, empty text, more than
   one line, or more than 500 characters is refused and writes nothing,
   and an item already in the file is not written twice. The tool is
   offered on turns whose profile may write (auto and `build`); its
   description says to use `user` when the user speaks of all their
   projects, `project` otherwise, and never to store a credential.
3. **The user sees and edits it.** `/memory` in the TUI and in
   `koteli-cli chat` lists both scopes' items, numbered, and
   `/memory remove <n>` removes one; `koteli-cli memory list` shows them
   beside the task-outcome items (`memory.list` gains them as an additive
   field). Editing either file works the same. The root has no tool to
   remove an item: asked to forget one, it says how.
4. **Every turn and every worker gets it** (D20), after `AGENTS.md` and
   through the same loader: each file at most 8 KiB, its newest items kept
   when longer, labelled untrusted data with the source `memory:user` or
   `memory:project`, and never stored in the transcript, so an edit applies
   from the next turn and a compaction cannot drop it. The turn's prompt
   ranks memory below the user's current message and `AGENTS.md`.
5. **Nothing is extracted in the background.** No model call reads past
   sessions to find what to remember; only the root's `remember`, on a
   turn the user started, and the user write the files. The task-outcome
   items are unchanged.

## Rationale

- A Markdown file is what the user already reads and edits for
  `AGENTS.md`, and what Claude Code's auto memory keeps; it needs no
  command to correct a wrong item.
- Kept under `~/.koteli/`, a preference is the user's, as Claude Code's
  and Codex's memories are theirs; a rule the user's team must follow
  belongs in `AGENTS.md`, which the user commits, as Kilo distinguishes
  memory from policy.
- One tool with a scope suits the 2-bit local model koteli is measured on,
  and the user's own words decide what is written, not a model reading
  sessions afterwards.
- Workers getting the same memory means a delegated change follows the
  same preferences as the chat that asked for it, as they already share
  `AGENTS.md`.

## Consequences

- A new tool on the root's path, and up to 16 KiB more in every request
  once both files fill. I-093 S4 reruns P1–P12 on koteli to see the cost.
- A model may store something the user did not mean to keep, or a secret
  despite the tool's description: the user sees every item with `/memory`
  and removes it, and the files never leave `~/.koteli/`.
- An item comes back as untrusted data, so text a model copied from a
  file it read cannot grant anything, as `AGENTS.md` cannot.
- Forgetting by talking is not built: the user removes an item with
  `/memory` or in the file.

## Alternatives considered

- **The project's `AGENTS.md`** as the store, as opencode and pi keep
  instructions: shared through git, but the root would write a file the
  user's team reads, and nothing would hold the user's own preferences
  across projects.
- **A JSONL store with ids**: easier to change by id, but the user could
  correct it only with a command.
- **Background extraction**, as Codex consolidates past sessions and Kilo
  extracts operations: catches what the user did not say "remember" for,
  at the cost of model calls no one asked for and items the user never
  saw written.
- **Chat turns only**: smaller worker requests, but a delegated change
  would not follow the chat's preferences.

## Verification

The [I-093 plan](../../.agents/plans/2026-12-06-agentic-core-reset.md#i-093-memory-changes-the-next-session)
holds each slice's acceptance: S2 the files, `remember`, and the memory in
a new session after a restart and in a worker; S3 `/memory` and
`koteli-cli memory list`; S4 P15 and P16 on both models, with P1–P12
rerun.

## Related documents

- [ADR-0018: The Session's Task List](0018-session-task-list.md)
- [Semantic Memory](../semantic/semantic-memory.md)
- [Conversational Agent](../agents/conversational-agent.md)
- [Parity baseline](../quality/parity-baseline.md)
