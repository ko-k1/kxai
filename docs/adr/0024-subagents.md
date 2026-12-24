---
title: "ADR-0024: Subagents"
tags: [adr, decision, agents, subagents, delegation, orchestration, context]
related: [0023-extensions-and-project-servers.md, ../agents/conversational-agent.md, ../core/adaptive-orchestration.md, ../agents/agent-model.md, ../quality/parity-baseline.md]
glossary: [Subagent]
priority: recommended
reading_order: 24
---

# ADR-0024: Subagents

Status: **Current — accepted decision; I-091 S3 built change agents (the
`agent` tool's `change` kind, Decisions 1–6 for it) with `run_coding_task`
off the default turn
([change agents](../agents/conversational-agent.md#change-agents)), and S2
explorers (its `explore` kind) with every agent's steps folded under its
call (Decision 7, [explorers](../agents/conversational-agent.md#explorers));
S4 measured them on real models
([subagents live](../quality/parity-baseline.md#subagents-live-2026-12-13)),
S6 bounded each agent's spend and counted its tokens in the turn's
(Decision 3), and S5's review fixed five findings; in place (I-098 S7, the
user's choice of 2026-12-14), a change agent's command that changed a file
outside its part keeps it, in the turn's `/undo` and named in its result and
the call's, since a command's snapshots cannot tell its change from a file
the user saved while it ran (Decision 4's refusal stays for its file tools
and for a command in a copy); a turn's requests carry the `agent` tool once
the turn loads it (I-103 S17)** as of 2026-12-24. D48–D52 of the
[agentic core reset](../../.agents/plans/2026-12-06-agentic-core-reset.md#decisions-for-the-user)
were decided by the user on 2026-12-13 and changed at S1's checkpoint the
same day ("go ahead with the three changes"): change agents built first,
coupled parts taken with their coupling in each brief (Decision 2), and one
agent at a time on a local model (Decision 5).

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
2. **The system weighs a split** (D48, G1; changed at S1's checkpoint). A
   `change` call is refused, naming why, when it has fewer than two parts
   or when two parts name a file in common; refused, the turn goes on and
   can make the change itself. Parts whose files use each other run as
   asked: the system finds their coupling as `run_coding_task`'s guard
   reads it today (the code graph's calls between the files, the paths
   their text names, and the build structure), and the brief of each such
   part names the other parts' files it uses and what of them, and says
   those files are being changed at the same time. The root's prompt for
   each part names any interface the parts share, as the tool's
   description asks; parts that still do not meet show in the one check
   (Decision 4).
3. **What a subagent starts with** (D50, G2). A brief the system compiles,
   never the conversation: the root's prompt for it; the project's
   instructions and the user's memory, as every root turn has them; and for
   a change agent its part's files, from the code graph what outside them
   uses them, and for coupled parts what Decision 2 names. Its final answer is the call's result, cut at a limit
   that the result says; its tool calls and their output never enter the
   root's request. Changed after S4 (2026-12-13, the user: "go ahead with
   the fix slice"), as an explorer read for 23 minutes and 1.45M tokens:
   an agent that has spent 300,000 tokens, whose request reaches the
   context warning, or that is two turns from its limit is told once to
   answer from what it has, its later tool calls not run, and its result
   says what it stopped at; its model calls count in the root turn's
   usage (S6).
4. **Where a change agent's writes go** (D51, restating D6). Into the
   working tree through the root turn's staged writes, as the root's own
   writes go: each write and each command confirmed as the root's are,
   under the session's permission choices, the confirmation naming the
   agent; a write outside its part's files refused. When every part is
   done, one check runs (`run_checks`' checks on the project with the
   turn's writes) and its result is the call's, with each agent's summary
   and the files it changed. No agent validates, is reviewed, or commits on
   its own; its one bound of its own is Decision 3's, beside the turn's
   limits. A stopped turn keeps what its agents wrote (I-092; from S5, an
   `agent` call stopped while they ran stays with a result naming what
   they changed), and `/undo` reverts it
   with the turn.
5. **Limits** (D52; changed at S1's checkpoint). A subagent has no
   `agent` tool. On a provider that runs locally (`provider_runs_locally`,
   as the delegation budget tells one today) one runs at a time, unless the
   user's `[subagents] local_at_once` raises it, because agents at once
   share its one loaded context; elsewhere at most three run at once. More
   wait their turn; each is bound by the root's turn limit.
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
  asks for. Weighing a coupled split means telling each part what it
  shares, not refusing it: on P29, Claude Code and opencode split coupled
  work when asked, their roots naming the shared variant in each prompt
  and checking once at the end, and passed, where a refusal leaves a user
  who asked for agents with none.
- One agent at a time on a local model: on LM Studio, S1's three Kilo
  agents of about 20,000 tokens each failed on the context they shared with
  the root, where three of about 10,000 fit; how large an agent's requests
  grow is not known when it starts.
- A brief, not the conversation, as Claude Code, opencode, and Kilo start
  one: the conversation would fill a small model's context before the agent
  reads a file, and the part's files and their users are what it needs.
- Writes through the root's staged writes reuse what makes a root turn safe
  (confirmation, undo, a stopped turn keeping its work) instead of the
  pipeline whose delegated tasks mostly failed.

## Consequences

- A new tool on the model's path, and a request a little larger for each
  turn that has it: S4 measured 54 tokens on P1's first request, the
  `agent` tool with both kinds less `run_coding_task`, and P1–P10 no
  slower than the baseline.
- On a local model agents run one after another by default, so a split
  there is no faster than the parts made in turn; what it keeps is each
  part's reading out of the root's request. A user whose loaded context
  holds more can raise `local_at_once`.
- Coupled parts can disagree on what they share; the one check shows it,
  and the root fixes or reports it as it would its own change.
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
- **Refusing coupled parts** (Decision 2 as first decided): the split is
  never made, so parts never disagree; but a user who asks for agents on
  coupled work gets none, and S1 saw such splits pass.
- **Three at once everywhere** (D52 as first decided): parallel work on a
  local model too; S1's Kilo agents failed on LM Studio's shared context.

## Verification

S1 (I-091, T-414): `run.py --self-test` judges P27–P29's fixtures FAIL and
references PASS; each adapter's subagent count and largest request is tested
on its harness's record, each test seen failing on a mutation; the live
results are in the [parity baseline](../quality/parity-baseline.md#subagents-2026-12-13).
S2 and S3 add linked tests on the fixture model. S4 (T-417) ran P27–P29
twice and P1–P10 and P12 once on LM Studio and Kilo, and a client killed
while an agent ran re-attached on each
([subagents live](../quality/parity-baseline.md#subagents-live-2026-12-13)):
every P27–P29 run passed; asked for agents, the root handed the parts to
change agents in all eight P28 and P29 runs (in one, after refused calls,
it made two of P29's four files itself), one after another on LM Studio
and at once on Kilo; P27 went to an explorer in 1 of 4 runs, whose
reading had no bound but its turn limit; Kilo's model sent `parts` as a
string of JSON in 6 of 10 calls, each refused. S6 (T-418) adds linked
tests on the fixture model: an explorer reading on is told at its budget
to answer, its next call not run; the turn's tokens in `koteli-cli chat`
hold the explorer's; `parts` sent as a string, backticks escaped as
every live one had them, runs its agents; and unit
tests for the loop's count, the context and turn-limit triggers, and the
daemon's usage, each seen failing on a mutation. On Kilo, P27 and P29
twice and P28's re-attach passed; the re-attached turn's `done` line held
its agents' calls, and no agent came near its budget
([after S6](../quality/parity-baseline.md#after-s6)).

S5 (T-419) reviewed the whole Initiative and fixed what it found, each
with a test seen failing first: a turn stopped while its change agents ran
rolled back what they wrote (now kept, linked); an agent past its context
warning was told one request late, and the reads of that round could fail
it on the window (now its calls are refused from that response on); and
clients drew a `change` call whose `parts` came as a string as its raw
arguments.

## Related documents

- [Conversational agent](../agents/conversational-agent.md): `run_coding_task` today
- [Adaptive orchestration](../core/adaptive-orchestration.md): the older pipeline
- [Agent model](../agents/agent-model.md)
- [Parity baseline](../quality/parity-baseline.md)
- [ADR-0018: the session task list](0018-session-task-list.md)
