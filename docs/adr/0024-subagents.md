---
title: "ADR-0024: Subagents"
tags: [adr, decision, agents, subagents, delegation, orchestration, context]
related: [0023-extensions-and-project-servers.md, ../agents/conversational-agent.md, ../core/adaptive-orchestration.md, ../agents/agent-model.md, ../quality/parity-baseline.md]
glossary: [Subagent]
priority: recommended
reading_order: 24
---

# ADR-0024: Subagents

Status: **Future — accepted decision; nothing built: I-091 S2 builds
explorers (the `agent` tool's `explore` kind), and S3 change agents (its
`change` kind) with `run_coding_task` off the default turn** as of
2026-12-13. D48–D52 of the
[agentic core reset](../../.agents/plans/2026-12-06-agentic-core-reset.md#decisions-for-the-user)
were decided by the user on 2026-12-13; whether S2 and S3 are built as
designed is the user's, at S1's checkpoint.

**Date:** 2026-12-13

## Context

Since I-087 the root does the work: an auto-mode turn reads, edits, and runs
commands itself, each write and command confirmed. Its one way to hand work
to another agent is `run_coding_task`
([delegating](../agents/conversational-agent.md#delegating-coding-tasks)),
offered where the turn may write and run commands. It starts a task in the
older pipeline: a worker that sees nothing of the conversation, only the
description and its target files, on its own budget, its change validated by
building and testing and committed on its own. A call whose targets are one
file, or files that use each other, is refused (I-087 S3), by the coupling
the behavior factory plans from. In the user's own runtime records before the
reset, 2 of 44 delegated tasks merged; in the parity baseline (P1–P12) no
koteli run delegated. Nothing reads for the root in a context of its own: a
broad question fills the root's own request, and P11, a question across this
repository, was koteli's one baseline loss.

The user asked, on 2026-12-06, that koteli "learn from other harnesses'
subagent systems first", agents dividing the work and each doing its part
rather than playing roles. What the reference harnesses do, read from each
one's installed binary and feature list
([I-091 evidence](../../.agents/plans/2026-12-06-agentic-core-reset.md#i-091-subagents-restated-2026-12-13)):
Claude Code 2.1.346 starts general-purpose, Explore (read-only), Plan, and
custom agents through its `Agent` tool, at the model's choice; opencode 2.4.6
starts General and Explore through `task`, each in a child session; Kilo
7.8.18 starts them through its Task tool; Codex 0.174.0's binary has
`spawn_agent`, offered to none of S1's runs; pi 1.8.0 has none. Each returns the
subagent's final message as the tool's result; none lets a subagent start
another; none stages a subagent's edits through a validate, review, and gate
pipeline; none checks whether the parts it hands out use each other.

Measured in S1 on LM Studio and Kilo
([parity baseline](../quality/parity-baseline.md#subagents-2026-12-13)): no
harness started a subagent unasked, on P13 or on P27, the broad question,
which each reference answered from its own searches with a largest request
of at most 35,560 tokens. koteli's P27 failed on LM Studio in 1 of 2 runs, by
asking for one search 10 times until its guard ended the turn, not on the
size of its requests. Asked for agents (P28), every reference harness started three at
once, one per fix: Claude Code, opencode, and Kilo through their agent
tools, and Codex and pi, offered none, through their own command line in
the shell. koteli's model delegated each fix as one file, and each was
refused. Asked to split coupled work (P29), Claude Code and opencode split
it per file, their roots naming the shared variant in each agent's prompt
and checking once at the end, and passed. On LM Studio, agents at once
share the model's one 65,536-token context: Claude Code's and opencode's,
of about 10,000 tokens each, fit beside the root; Kilo's, of about 20,000,
failed on it.

## Decision

1. **One tool, two kinds** (D48). Root turns get an `agent` tool. Its
   `explore` kind takes a `prompt` and runs an explorer: the root's own
   loop, in a context of its own, with the reading tools only (`read_file`,
   `search_files`, `grep_code`, and the code-graph tools), returning its
   final answer as the call's result. Its `change` kind takes `parts`, two
   or more, each a `prompt` and the `files` that part may create or change,
   and runs one change agent per part at once. Several `agent` calls in one
   response run at the same time.
2. **The system weighs a split** (D48, G1). A `change` call is refused,
   naming why, when it has fewer than two parts, when two parts name a file
   in common, or when a part's files use another part's, by the coupling
   `run_coding_task`'s guard reads today (the code graph's calls between the
   files, the paths their text names, and the build structure). Refused, the
   turn goes on and can make the change itself.
3. **What a subagent starts with** (D50, G2). A brief the system compiles,
   never the conversation: the root's prompt for it; the project's
   instructions and the user's memory, as every root turn has them; and for
   a change agent its part's files and, from the code graph, what outside
   them uses them. Its final answer is the call's result, cut at a limit
   that the result says; its tool calls and their output never enter the
   root's request.
4. **Where a change agent's writes go** (D51, restating D6). Into the
   working tree through the root turn's staged writes, as the root's own
   writes go: each write and each command confirmed as the root's are,
   under the session's permission choices, the confirmation naming the
   agent; a write outside its part's files refused. When every part is
   done, one check runs (`run_checks`' checks on the project with the
   turn's writes) and its result is the call's, with each agent's summary
   and the files it changed. No agent validates, is reviewed, or commits on
   its own, and none has a budget of its own: the turn's limits apply. A
   stopped turn keeps what its agents wrote (I-092), and `/undo` reverts it
   with the turn.
5. **Limits** (D52). A subagent has no `agent` tool. At most three run at
   once, more waiting their turn; each is bound by the root's turn limit.
   `explore` is offered wherever the turn may read, `change` where it may
   write and run commands; an unattended turn's agents follow its
   unattended mode.
6. **`run_coding_task` leaves the default turn** (D49) once `change` is
   built (S3), kept behind a configuration key until its removal is asked,
   with a migration guide saying how to keep it.
7. **What clients show.** A subagent's steps reach clients as a delegated
   task's do, folded under the call that started it; only its final answer
   enters the conversation, so the session record's format is unchanged.

## Rationale

- One tool with kinds is the shape the reference harnesses that have one
  give the model (`Agent`, `task`, `subagent`, `spawn_agent`, each with a
  type), so a model trained on them has seen it.
- An explorer keeps a search out of the parent's request, which on a
  65,536-token local model is the difference between an answer and a turn
  that runs out of room. S1 measured no harness using one on P27, whose
  largest requests stayed inside the window: it is for the question that
  would not.
- A change split per call cannot be weighed: each call would be one group.
  Taking the parts in one call lets the system check them against each
  other, the one thing no reference harness does, and what the reset's G1
  asks for.
- A brief, not the conversation, as Claude Code, opencode, and Kilo start
  one: the conversation would fill a small model's context before the agent
  reads a file, and the part's files and their users are what it needs.
- Writes through the root's staged writes reuse what makes a root turn safe
  (confirmation, undo, a stopped turn keeping its work) instead of the
  pipeline whose delegated tasks mostly failed.

## Consequences

- A new tool on the model's path, and a request a little larger for each
  turn that has it; S4's P1–P10 measures the cost.
- Agents at once share one local model: LM Studio, loaded with four
  slots, runs them at once in its one context, so the root's request and
  its agents' together must fit. In S1 three of about 10,000 tokens did,
  and three of about 20,000 failed on it; the brief's size and the cap of
  three decide which, and S4's runs show it.
- A change agent's confirmations arrive beside the root's and each other's,
  each naming its agent.
- `run_coding_task`'s pipeline (validation per task, review, the completion
  gate, the delegation budget) leaves the default path; its code stays
  until its removal is asked.
- The session's task list (ADR-0018) stays unbuilt: a subagent works a part
  the root names, not an item of a list.

## Alternatives considered

- **Explorers only** (D48's first alternative): smaller, and the measured
  need is clearest there; it leaves the user's "agents divide the work"
  undone.
- **Dropping I-091** (D48's second): the reset's last Initiative, closing
  the program; the root alone already passes P7, two independent changes.
- **Keeping `run_coding_task` beside `change`** (D49's): two ways to hand
  off a change split the model's choice, and the older one's worker never
  sees the conversation.
- **Forking the conversation into the subagent** (D50's), as Codex can:
  more context, at a cost a 65,536-token model cannot pay.
- **D6 as first written**: review, the falsifier, and the gate opt-in for
  high-risk changes; no reference harness stages a subagent's edits, and the
  one check gives the root what it needs to go on.
- **One agent at a time on a local provider** (D52's): no queueing, and no
  parallel work either; S1 and S4 measure the queueing.

## Verification

S1 (I-091, T-414): `run.py --self-test` judges P27–P29's fixtures FAIL and
references PASS; each adapter's subagent count and largest request is tested
on its harness's record, each test seen failing on a mutation; the live
results are in the [parity baseline](../quality/parity-baseline.md#subagents-2026-12-13).
S2 and S3 add linked tests on the fixture model; S4 measures P27–P29 on both
models.

## Related documents

- [Conversational agent](../agents/conversational-agent.md): `run_coding_task` today
- [Adaptive orchestration](../core/adaptive-orchestration.md): the older pipeline
- [Agent model](../agents/agent-model.md)
- [Parity baseline](../quality/parity-baseline.md)
- [ADR-0018: the session task list](0018-session-task-list.md)
