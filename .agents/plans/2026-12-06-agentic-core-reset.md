# Agentic core reset (I-087 onward)

Status: in progress — 2026-12-14: every Initiative of the program closed,
I-098 (the audit of the other processes, [its plan](2026-12-13-process-audit.md))
too; I-090's build (S2–S4) is deferred by the user

## Goal

koteli works the way opencode, Claude Code, Codex, and pi work: one chat
agent that understands the request in conversation and does the work
itself. It goes further only where the system adds something that can be
measured: it computes how big the work is and whether it splits, compiles
the context each agent receives, keeps a task list that a person and a model
both manage, and keeps a memory that changes the next session. The alpha line
waits for this: about 3,000 commits, and comparable to those harnesses in the
user's judgement ([release milestones](../../docs/operations/release.md#release-milestones)).

## The user's direction (2026-12-06)

The user postponed the alpha line, judging that features had been added
without justification and that the design forced the model into strange
behavior. Their points, in their order:

1. **Orchestration** is unusable: a one-file change spawns an agent, the root
   and the agent it spawns act on contradicting instructions, coupled work is
   handed to as many agents as there are files, and the system that weighed
   the work by its files is gone. The root cannot modify files (Kilo's
   agents can), there is little agent-to-agent context, and spawned agents
   usually fail. Learn from other harnesses' subagent systems first. Agents
   should divide the work and do their part independently, not play roles.
2. **Semantic World** does not work, which is why orchestration shares no
   information.
3. **Task** should be what other harnesses call a goal, done better: the work
   broken down into a simple list that humans and models both manage, several
   per session, better than todos and goals.
4. **Conversation first**: chatting in natural language splits the work and
   lets the model understand the intent.
5. **Memory** has no effect.

Addendum: plugins and extensions, skills management, `/fork <prompt>` and
`/btw <prompt>`; provider and network interruptions handled completely, a
remote session through the daemon stable across client reconnects; no `mock`
by default (tests up to the point of passing to the model stay acceptable).
The user left the other unexplained processes for later.

## Diagnosis

Evidence from the code at `origin/dev` 2a10ba82 and from the user's own
runtime records under `~/.koteli/runtime/` (three projects; counts only, no
content).

| # | Finding | Evidence |
|---|---|---|
| F1 | Delegation is decided by verbs before any model reads the message. A message with a change verb and a named file is `new_task`, and under the default `[router] mode = "decide"` it is delegated with no model call. A one-file fix is a worker task by construction. | `crates/application/src/router.rs:20` (default), `:120` (`CHANGE_WORDS`), `:218`; `crates/application/src/daemon/chat.rs:1283-1300` |
| F2 | The root cannot edit. Auto mode, the default since 2026-11-29, gives a turn reading and delegation only, and its prompt says to hand every change to `run_coding_task`. A named `build` turn loses writing on every `new_task` turn too. This is the shape Kilo deprecated: its Code agent now edits and delegates. | `crates/application/src/daemon/config.rs:277`; `crates/application/src/daemon/chat.rs:115`, `:186`, `:195` |
| F3 | The parts contradict each other. The design says Single mode is "the root reasons, executes, and verifies alone"; the code runs Single as one delegated `CodeWorkerAgent`. The `run_coding_task` description tells the model to "make small edits yourself with the file tools" in the very turns those tools were removed from. | `docs/core/adaptive-orchestration.md:41`; `crates/core/src/task_policy.rs:38`; `crates/application/src/chat_tools/coding_task.rs:53` |
| F4 | A worker never sees the conversation. The tool says so; a routed turn hands the worker the last user message verbatim, so "fix the bug we discussed in src/a.rs" arrives without the discussion. | `crates/application/src/chat_tools/coding_task.rs:64`; `crates/application/src/daemon/chat.rs:1289` |
| F5 | Coupled work is split, and the halves cannot see each other. The project memory's failures are E0004 (a variant added, a `match` in another file not updated) and E0063 (fields added, an initializer elsewhere not updated): one change cut across workers. A running step is not told when a sibling stages a change. The file-count rule the user remembers was replaced on 2026-10-28 by `task_policy` (41aa8595), which decides how to split after delegation is already decided; the complexity score (06d3bad6) only picks a model tier. Nothing weighs whether to delegate at all. | local `memory.jsonl`; [Root Coordinator row](../../dev/gaps.md#agent-hierarchy); `git show 41aa8595` |
| F6 | Delegated work mostly fails. Across the three local projects: 44 delegated tasks, 2 merged. Attempts ended on their token or time budget (10), failed checks (9), agent errors (8), internal errors (7), and a deadline (1); about 6.1 M tokens in all. In one project 5 user messages made 19 `run_coding_task` calls (10 of them from a single message), 29 tasks, and 1 merge. The real-model benchmark saw the provider fail 51 of 64, then 34 of 71 attempts. | `crates/application/src/daemon/chat/coding_task.rs:72`, `:78`; local `tasks/` and `sessions/`; [Evaluation (AO8)](../../dev/gaps.md#adaptive-orchestration) |
| F7 | The Semantic World records bookkeeping, not shared understanding. The busiest project holds 1 world version, 70 check results, and 60 causal edges (mostly `triggered_by` and `supersedes`). Nothing an agent decided or learned is there for a sibling or the root; decision deltas, deltas to a coordinator, and agent-to-agent messages are not built. | local `world.jsonl`, `evidence.jsonl`, `causal.jsonl`; [AO4, AO5](../../dev/gaps.md#adaptive-orchestration) |
| F8 | Memory is a log of compiler errors. 33 of 34 items in the busiest project are `failure` items holding raw compiler output: 11 distinct errors, one repeated 14 times, others kept once each as a TypeCheck, a Lint, and a Tests failure. They are written only when a delegated task ends and read only for files a turn names. Nothing the user says becomes memory (decided against in I-081 S1). | `crates/application/src/memory.rs:22`; local `memory.jsonl`; [Memory](../../dev/gaps.md#memory) |
| F9 | A "task" is a delegated worker job, and only agents create one (ADR-0012). A session has no list that the root and the user keep together: no plan the user reads, nothing like a todo list or a goal. | [Sessions and Task Ownership](../../dev/gaps.md#sessions-and-task-ownership) |
| F10 | `mock` is the default provider, and the seeded `agents.toml` falls back to it, so a fresh install answers offline without saying no model is configured. | `crates/application/src/daemon/config.rs:20`; `crates/infrastructure/src/agent_profiles.rs` |
| F11 | Of the addendum: `/btw`, `/plugins`, and `/mcp` print "koteli has no …" hints, `/fork` does not exist, and skills are not loaded. Resilience is in place but unproven under a cut link: provider retries and cooldown resumes, worker suspension, re-attaching from the last event, remote daemons over TLS with client tokens (ADR-0016). | `apps/tui/src/model/chat/input.rs:235`; [provider outages](../../docs/agents/conversational-agent.md#provider-outages) |

The root cause behind F1–F9: the system makes the judgement it cannot make
(what the user means, from verbs), and leaves to the model the calculation
it should not have to make (which files, whether they split, what context
another agent needs). The reset swaps them back.

## What the reference harnesses do

From their current docs (2026-12; sources below). koteli's daemon already
matches opencode's client/server shape.

| Harness | Who edits | Subagents | Context a subagent starts with | Session operations |
|---|---|---|---|---|
| opencode | Build, the default primary agent, has every tool; Plan is restricted | General and Explore, called through the `task` tool or `@name`; each in a child session; they cannot launch more | Fresh context with the parent's prompt | `serve` and `attach --session` to resume |
| Claude Code | The main agent has every tool | Explore, Plan, general-purpose, and custom ones, each with its own context window, prompt, and tools; it returns only its result; no nesting | The prompt its parent writes | `/btw`: a side question with the session's context, no tools, not added to the conversation |
| Codex | The main agent | Only when the user asks; Codex spawns, routes follow-ups, waits, and closes them | Can fork turns of the conversation into the subagent | Thread fork copies the history; remote resume and fork |
| pi | The one agent, with a minimal tool set | None built in; an example extension | — | Sessions are trees: `/tree` and `/fork` from an earlier point; TypeScript extensions |
| Kilo | Code, Plan, and Debug have full tools; Orchestrator mode is deprecated | Native delegation from those agents, in the foreground or background; `permission.task` limits which | — | — |

What koteli takes from them:

1. The root does the work. A subagent is an option for separable work or for
   isolating context, never the path a small change takes.
2. A subagent starts from a brief plus inherited context, not from the user's
   raw words, and returns a summary.
3. The most used subagent reads and searches; it isolates context.
4. The plan or todo list belongs to the root and is shown to the user.
5. No harness puts a mandatory staged validate, review, and gate pipeline
   between an agent and the file it edits. Checks are something the agent runs
   and the user sees.
6. A side question and a fork are cheap session operations that leave the main
   conversation alone.

Where koteli goes further, as the system's part of the work:

- **G1** The shape of the work is computed (files, coupling, size) and decides
  whether to split and into how many agents. It is deterministic and
  explained, never left to a prompt.
- **G2** The system compiles each agent's context (a fork of the conversation,
  the task list, world changes since it started); no model hand-writes it.
- **G3** Tasks are the session's shared, persistent work list.
- **G4** The system integrates: edits from several agents meet under file
  leases, conflicts are detected, checks run once and their result goes back
  to the root.
- **G5** Memory changes what the next session does.

Sources: [opencode agents](https://opencode.ai/docs/agents/),
[opencode server](https://opencode.ai/docs/server/),
[Claude Code subagents](https://code.claude.com/docs/en/sub-agents),
[Claude Code commands](https://code.claude.com/docs/en/commands),
[Codex subagents](https://developers.openai.com/codex/subagents),
[Codex changelog](https://developers.openai.com/codex/changelog),
[pi coding agent README](https://unpkg.com/@mariozechner/pi-coding-agent@0.73.1/README.md),
[Kilo Orchestrator mode (deprecated)](https://kilo.ai/docs/code-with-ai/agents/orchestrator-mode),
[Kilo custom subagents](https://kilo.ai/docs/customize/custom-subagents).

## Target design

- **Orchestration.** The root is a full agent: it reads, edits, and runs
  commands, each write and each command confirmed (D1). Every
  message reaches it with its conversation. When its task list names files,
  the system weighs them (file count, coupling groups from the code graph,
  size, risk) and either leaves the work to the root or splits off the
  independent groups, one peer agent each, up to a cap. A delegation of one
  file or of one coupled group is refused with the reason. Explore agents
  (read-only) isolate context.
- **Peer agents and A2A context.** A spawned agent runs the root's loop, writes
  only its group's files, starts from a compiled brief (the conversation
  fork, its task, the world facts for its files), and returns a summary and a
  diff. When one agent changes a definition another agent reads, the other
  agent is told at its next tool boundary. This extends the existing staleness
  notices to sibling edits.
- **Semantic World** is the session's shared record of what changed and why:
  definitions changed, by whom, and the decisions behind them. The context
  compiler hands each agent what changed since it started. Check bookkeeping
  stays evidence.
- **Task.** A session keeps a list of tasks the root writes and updates (title,
  steps, files, state, owner: the root or a named agent). The user reads it,
  and edits it by talking. Several tasks run per session, the list persists
  with the session, and a spawned agent works one task. A delegated job is
  then one way a task is carried out.
- **Conversation first.** The root restates and splits a request into tasks in
  the conversation, and asks when the intent is unclear. The deterministic
  stop, wait, and redirect handling of a running task stays.
- **Memory.** It holds what the user teaches and what the project decides:
  `AGENTS.md`, plus a `remember` tool the root uses when the user states a
  preference, a correction, or a decision, at user or project scope, shown
  and edited with `/memory`. Its index loads into every turn. Check failures
  stay evidence and are never memory items again.
- **Integration.** Edits land in the working tree under leases, through the
  transactions and undo journal koteli has. One check runs when the agents
  are done and its result goes back to the root. Independent review, the
  falsifier, and the completion gate become opt-in for high-risk changes. A
  session spend cap replaces per-task kill budgets.

## Program

One Initiative at a time, each proposed and approved in
[`dev/now.md`](../../dev/now.md). Each has the user's approval before it
starts; the order below is proposed.

| ID | Outcome | Depends on | Decisions |
|---|---|---|---|
| I-087 | **The root does the work**: a one-file or coupled change is made by the chat agent itself, every message reaches the model with its conversation, and a delegation of one file or one coupled group is refused. | — | D1, D2, D3 |
| I-088 | **Real models by default**: with no provider configured a turn says how to set one, and `mock` runs only when named. | — | D4 |
| I-089 | **A parity baseline**: the same 10–15 scenarios, judged by outcome, on koteli and the reference harnesses on the same local model. | I-087 | D5 |
| I-090 | **Tasks are the session's work list**: the root writes and updates them, the user reads and steers them by talking, and they persist with the session. | I-087 | — |
| I-091 | **Subagents** (restated 2026-12-13, as I-090's list is deferred): the root hands a broad read to an explore agent and two or more independent groups of files to change agents, each starting from a brief the system compiles; the system refuses a split of coupled work and runs one check when they are done. First written as: the system weighs the work and splits it across peer agents, each working one task of the list. | I-087 | D48–D52 (D51 restates D6) |
| I-092 | **Interruptions do not lose a session**: a provider stream cut mid-answer and a local or remote client link cut mid-turn are injected in tests and seen live; the turn and its agents continue. Restated 2026-12-10 for the root turn, ahead of I-091 (see its section): a turn stopped before it ends keeps the work it made. Input recorded by the user from I-093 S4: a turn cut off from outside (a limit stopping the client and the daemon) leaves its staged writes off the disk, as a turn's writes are committed when it ends; LM Studio's first P12 left an empty project after an hour of work, and in I-095 S4 both LM Studio P12 runs did again, each after one model call of about 34 minutes. | I-087; its agents' part, I-091 | D33–D36 |
| I-093 | **Memory changes the next session**: a preference stated in one session changes what the next does, on a real model. | I-087 | — |
| I-094 | **`/btw` and `/fork`**: a side question with the session's context that never enters it; a fork into a new session that starts from the prompt. | I-087 | D38–D42 |
| I-095 | **Skills**: `SKILL.md` packages discovered, listed by name and description, loaded on use, managed with `/skills`. | I-087 | D24–D27 |
| I-096 | **Extensions and plugins**: designed first (what an extension may add, packaging, trust), then an MCP client as the first piece. | I-095 | D28–D32 |
| I-097 | **Extensions and a project's servers**: a folder of skills, MCP servers, and command tools, installed with one command, changes the next turn; a project's `.mcp.json` servers run only once the user approves each (ADR-0021 decisions 6 and 7, designed in I-096). | I-096 | D43–D47 |
| I-098 | **Every process explained or gone** (asked by the user 2026-12-13): the audit of the other processes the user called unexplained, each kept, taken off the default path, or redesigned as the user decides; its own [plan](2026-12-13-process-audit.md). | I-091 | decided at its S1 checkpoint |

Rules for every Initiative in the program:

- Judge the result on real models (LM Studio `qwen4-35b-a3b` and Kilo
  nemotron), including a greenfield run of the user's own prompt; a green
  suite is not the outcome.
- Resilience must not regress: the outage, resume, and re-attach tests stay
  green, and a change to the turn path gets one live check that a client
  detached mid-turn and re-attached follows the turn to its end.
- No new system goes on the model's path without saying how the reference
  harnesses meet that need and what measured need makes koteli differ.
- A system leaves the default path before anyone deletes it; deletion is asked
  first.
- An audit of the other processes the user called unexplained follows I-091,
  when the user asks for it.

## Decisions for the user

Only D1–D3 are needed before I-087 starts; each other decision is asked when
its Initiative is proposed. D1–D3 were decided by the user on 2026-12-06
("D1-D3 as recommended, approve I-087 and start S1"); D9–D11 were decided by the user on 2026-12-07 ("D9–D11 as
recommended, next"); D4 and D12 were decided by the user on 2026-12-07 ("D4 and D12 as
recommended, approve I-088 and start S1"); D5 and D13 were decided by the user on
2026-12-07 ("D5 and D13 as recommended, approve I-089 and start S1"); D6–D8
are open; D14–D17 were decided by the user on 2026-12-08 ("yes", to
approving I-090 with D14–D17 as recommended and starting S1). D18–D20 were decided by the user on 2026-12-08 ("D18–D20 as recommended, approve I-093 and start S1"). D24–D27 were decided by the user on 2026-12-09 ("approve", to approving I-095 with D24–D27 as recommended and starting S1). D28–D32 were decided by the user on 2026-12-09 ("approve", to approving I-096 with D28–D32 as recommended and starting S1). D33–D36 were decided by the user on 2026-12-10 ("approve", to approving I-092 with D33–D36 as recommended and starting S1). D37 was decided by the user on 2026-12-10 ("add heartbeat"). D38–D42 were decided by the user on 2026-12-11 ("approve", to approving I-094 with D38–D42 as recommended and starting S1). D43–D47 were decided by the user on 2026-12-12 ("approve", to approving I-097 with D43–D47 as recommended and starting S1); at S1's checkpoint the same day the user changed D43 and D47 and the order of S2 and S3 ("1 modify plan", then "apply all three plan changes"). D48–D52 were decided by the user on 2026-12-13 ("go ahead", to approving I-091 as restated with D48–D52 as recommended and starting S1); D51 restates D6.

| # | Decision | Recommended |
|---|---|---|
| D1 | What the auto-mode root may do itself | Edit and write files, each write confirmed as a `build` turn's is; run commands, each confirmed; the session's permission choices (`/permissions`) apply. |
| D2 | Delegation without a model call (`[router] mode = "decide"`, I-066, I-086 S1) | Remove it, so every message reaches the model; `advise` becomes the default. This reverses I-086 S1, so the greenfield prompt is then built by the root itself. The alternative keeps it as an opt-in mode. |
| D3 | The guard on delegation in I-087 | Refuse a delegation whose targets are one file or one coupled group, naming why. The alternative only advises. |
| D4 | No `mock` by default | A turn with no provider fails with how to set one (`koteli-cli login`, TUI `/models`); `mock` only when named; hermetic tests keep naming it. |
| D5 | The parity bar | Every reference harness installed here (opencode 2.4.5, Claude Code 2.1.337, Codex 0.174.0, pi 1.8.0, and Kilo 7.8.18) on LM Studio `qwen4-35b-a3b` at 65536, which serves the API each needs (chat completions; `/v1/responses` for Codex; `/v1/messages` for Claude Code), so only the harness differs. Each runs its default agent with its own auto-approval; one run per cell, and a second where koteli's verdict differs from the best reference harness's. koteli also runs on Kilo nemotron, as the program's rules ask. How close counts as comparable is set by the user after seeing the baseline, not now. The alternatives: opencode and Claude Code only, halving the LM Studio time; or a fixed bar now, such as at least the median reference harness's PASS count. |
| D6 | The delegated-change pipeline | Agents edit the working tree under leases, one integration check, and review, falsifier, and gate opt-in for high risk; a session spend cap replaces per-task budgets. |
| D7 | Pre-release condition | Replace "every `dev/gaps.md` row in scope is Done" with this program's exit criteria plus the parity bar. |
| D8 | How work is chosen meanwhile | From this program's sequence rather than by gap class, recorded as an override in `dev/now.md`. |
| D9 | I-087 S5 (F1): how a repeated tool call is stopped | The third call in a row of the same tool with the same arguments (equal as JSON) is not run; the model gets a tool error naming the repetition and saying to change the call, use what it has, or answer. Refused calls count as failed rounds, so the existing guard (`MAX_FAILED_TOOL_ROUNDS`, 5) stops a model that persists, after 7 identical calls instead of 250, keeping the turn's work. Kilo's fork of opencode (`DOOM_LOOP_THRESHOLD = 3`, `processor.ts` at `7c44bcc13d`) detects the same three calls but asks the human (`doom_loop`); koteli refuses instead, as the S4 loop ran under `ask --yes`, where a prompt is answered by policy and would not stop it. The alternative asks in an attended session and refuses only unattended. The root's turn only; a worker's loop is unchanged. |
| D10 | I-087 S5 (F2): what a turn at the turn limit keeps | Its staged writes are committed, as the failed-rounds stop already does and as Kilo and opencode keep the edits made before their last step; the turn ends with an answer naming the limit and that the user can say to go on, and undo reverts it. Today it is rolled back and failed with a retry (since `23374b89`, no recorded reason). The alternative keeps the rollback and names what was discarded. |
| D11 | I-087 S5: `ask`'s exit status at a guard stop | 0, as the failed-rounds stop exits today: the turn completed, its work is kept, and its answer says it stopped. The alternative is 5 for any guard stop, the failed-rounds stop included, so a script sees the request may be unfinished. Either way the docs are corrected: they say a failed turn exits 5, while S4's turn-limited turn exited 1. |
| D12 | I-088: the model after a login when none was picked | None is picked for the user: the turn's hint names the providers logged in to and says to pick with `/models` or `ask --model`, as opencode (`/connect`, "Then run `/models` to select one of its models") and pi (`/login`, then `/model`) document; neither documents an automatic pick. The alternative uses a preset's default model (`provider_default_model`, for openai, anthropic, …) when none was picked; it cannot cover LM Studio, Ollama, or a gateway such as Kilo, which have none. |
| D13 | I-089: where the baseline lives | A runner kept in the repository, `scripts/parity/` (Python standard library, one adapter per harness, the twelve scenarios with hidden checks and reference solutions, its unit tests in `scripts/tests/` and so in the gate), and the dated scoreboard in a new `docs/quality/parity-baseline.md`, so the comparison at about 3,000 commits reruns it with one command. The alternative: one live session recorded only in this plan, with no runner kept: cheaper now, not repeatable. |
| D14 | I-090: the name of the session's list, beside today's delegated `Task` | The list's items are **tasks**, the user's word and Claude Code's, and the TUI's `/tasks` ("Show background tasks" today) shows the session's list first and its delegated jobs below it, as the target design makes a delegated job one way a task is carried out. New user-facing text calls a delegated record a **job**; `koteli-cli task`, the protocol's `Task*` names, and the task records keep theirs until I-091 links a job to its task and renames them with a migration guide. The alternative names the list a **plan** (`/plan`, Codex's `update_plan`): no collision, but not the user's word. |
| D15 | I-090: the root's tool | One tool, `update_tasks`, that sends the whole list on each call (a title and a state, `pending`, `in_progress`, `done`, or `dropped`; the id of an item already listed), as opencode's and Kilo's `todowrite` and Codex's `update_plan` do. koteli assigns the ids and compares each list with the last to record what changed; an item left out is recorded `dropped`, never lost. One call shape suits the 2-bit model. The alternative is Claude Code's per-item tools (create, update, list, get): smaller calls, four tools. |
| D16 | I-090: where the list is kept | In the session's record (`sessions/<id>.json`) as an optional field, with `schema_version` raised to 3 so an older daemon refuses the record with its existing "upgrade koteli to open it" rather than reading it and dropping the list on its next write; a version-2 record opens with an empty list, fixture-tested. The alternative keeps version 2: compatible both ways, but a downgraded daemon silently loses the lists of the sessions it writes. |
| D17 | I-090: pending tasks when a turn ends | The turn ends; the list shows what is left, and "go on" continues it. Codex continues an active goal by itself while the thread is idle; koteli would spend tokens unattended for a need no run has shown. Revisited with S1's and S4's numbers. |
| D18 | I-093: where taught memory is kept, and its scopes | Two plain Markdown files the user can open and edit, one item a line with the session and date it came from: the user's, `~/.koteli/MEMORY.md`, for every project, and the project's, `~/.koteli/runtime/<project-hash>/MEMORY.md`, outside the repository and never committed, as Claude Code keeps its per-project auto memory and Codex its memories under their homes. The alternatives: the project's `AGENTS.md`, shared through git as opencode and pi keep instructions, which makes the root write a checked-in file the user's team reads; or a JSONL store with ids, which only a command can edit. |
| D19 | I-093: who writes it | The root, with one tool, `remember` (scope and text), when the user states a preference, a correction, or a decision, as Claude Code's auto memory and Kilo's memory operations do; and the user, by saying so, by `/memory` (list and remove, in the TUI and `koteli-cli chat`), or by editing the file. Nothing extracts memory from past sessions in the background, as Codex's consolidation and Kilo's extraction do with model calls no one asked for. |
| D20 | I-093: how it reaches the model | Both files go to every turn after `AGENTS.md`, each at most 8 KiB with the newest items kept, labelled untrusted data (`memory:user`, `memory:project`) and never stored in the transcript, as `AGENTS.md` is today; the turn's prompt ranks them below the user's current message and `AGENTS.md`, as Kilo ranks memory below policy. A delegated task's workers get them through the same loader, so a delegated change follows the same preferences. The alternative gives them to chat turns only. |
| D21 | I-093 S3: how `/memory` removes an item | A new typed RPC, `memory.remove`, an additive wire change: it takes the item's number in `/memory`'s list (the user's items first, then the project's) and its text, and removes that line only while the text still matches, refusing with "run `/memory` again" when the file changed since; the line goes by the durable rewrite `remember` uses. Decided by the user on 2026-12-08 ("memory.remove, text-guarded"). The alternative listed only, the user editing the file to remove. |
| D22 | I-093 S3: the in-process `koteli-cli chat`'s memory | It reads and writes the user's real memory files, as the daemon does, while its other state (sessions, undo) stays temporary: the chat command gives its runtime a memory home from the user's config directory. Decided by the user on 2026-12-08 ("Yes, memory files only"). The alternative kept taught memory to the daemon's turns. |
| D23 | I-093 S4: how taught memory is presented | As the user's own instruction (user-instruction trust, still labelled `memory:user` or `memory:project`, bounded, ranked below the current message and `AGENTS.md`, granting no permission), amending D20's untrusted label: in S4 on Kilo nemotron P16's new session was given the preference and refused it as "memory-tagged content, which I treat as reference only", as koteli's rule for untrusted data (`UNTRUSTED_CONTEXT_RULE`) says. Decided by the user on 2026-12-09 ("As your own instruction"). The risk taken: an item a model saved from a file it read is followed; each save is confirmed as a write and listed by `/memory`. The alternatives: an exception in the untrusted rule, or memory kept reference-only. |
| D24 | I-095: where skills are found | Folders holding a `SKILL.md`, the package all five reference harnesses read, looked up when each turn starts so a skill added or edited applies from the next turn: the project's `.agents/skills/` (Codex, pi, Kilo) and `.claude/skills/` (Claude Code, opencode, Kilo), from the working directory up to the repository root as pi does; the user's `~/.koteli/skills/` and `~/.agents/skills/` (pi, Kilo). On a name both scopes have the user's wins, so a cloned repository cannot replace a skill the user installed; a malformed one is skipped; `/skills` shows both with why. The alternative reads only `.agents/skills/` and `~/.koteli/skills/`. |
| D25 | I-095: how a skill reaches the model | Every root turn gets the catalog (each skill's name, description, and scope; at most 8 KiB, past which by name only) after `AGENTS.md` and taught memory, never stored in the transcript, and one tool, `skill` (a name, and optionally a file in its folder), that returns the body of `SKILL.md` with its folder, or that file, at most 32 KiB, refusing `..` and links, as opencode's `skill` tool does. pi's way, the model reading `SKILL.md` with its read tool, cannot reach a user's skill here: the root's file tools stay inside the project. A `disable-model-invocation: true` skill is left out of the catalog; a delegated task's workers get none. |
| D26 | I-095: how much a skill is trusted | Neither scope grants a permission: a command a skill names is confirmed and a write follows the profile, as in any turn. Its text: a user's skill as the user's own instruction, as taught memory is (D23); a project's as `AGENTS.md` is, untrusted data from the repository, as koteli has no project trust and pi asks the user to review a project's skills before granting its own. S1 shows whether koteli's model follows a project skill it reads today, and the checkpoint revisits this with that evidence, as D23 revisited D20. |
| D27 | I-095: the user's controls | `/skills` in the TUI and `koteli-cli chat`, and `koteli-cli skills list` (`--json`), list each skill's name, scope, folder, and description, and the skipped and hidden ones; `/<name> <request>` runs one, the skill's text loaded and the request sent as the user's message, as Claude Code's `/<name>` and pi's `/skill:<name>` do; a built-in command keeps its name. A skill is added or removed as a folder: no installer and no on/off setting in I-095. The alternative runs one as `/skill <name>`, which no built-in command can clash with. |
| D28 | I-096: what I-096 builds | The MCP client only, with its config, tools, and `/mcp`; extensions and plugins (what one may add, its package, its install, its trust) designed in the new ADR and built in a later Initiative, as the program row says. The alternative also builds a first package format now. |
| D29 | I-096: where MCP servers are configured | `[mcp_servers.<name>]` in `~/.koteli/koteli.toml` (`command`, `args`, `env`, `cwd`, `timeout`, `enabled`), koteli's own config file, as Codex keeps them in its `config.toml`; a project's servers (Claude Code's `.mcp.json`, pi's `.pi/mcp.json`) are not read in I-096, since they run code that arrives with a clone, and the ADR designs reading them after the user approves each one. The alternative is a `~/.koteli/mcp.json` in the shared `mcpServers` format, so a block copied from another harness works as it is. |
| D30 | I-096: what the client speaks | Local stdio servers only, started on the first turn that needs them and kept for the daemon's life, restarted when one exits; tools only, through `tools/list` and `tools/call`, named `mcp__<server>__<tool>` as Claude Code and pi name them; a per-call timeout of 60 s by default. Streamable HTTP, OAuth, resources, and prompts are deferred. |
| D31 | I-096: how far an MCP tool is trusted | As `[[command_tool]]` is: offered only to turns whose profile grants `bash`; every call confirmed as a write unless the user's entry lists the tool in `allow`; every result untrusted data labelled `mcp:<server>:<tool>`. A server's own annotations (`readOnlyHint`) are shown, never trusted. |
| D32 | I-096: a dependency or koteli's own client | koteli's own client for stdio and tools, about the size of the skills module: the JSON-RPC handshake, `tools/list` with its pages, `tools/call`, cancellation, and a timeout, with no new production dependency, as the skills frontmatter reader avoided one. The alternative is `rmcp`, the official Rust SDK, a new dependency that would also bring HTTP and OAuth when those are wanted. |
| D33 | I-092: what a turn stopped before it ends keeps (the user's interrupt: Alt+i, Ctrl+C, `ask --timeout`; a provider still down after the cooldowns; any failure after it wrote) | Its staged writes are committed, as D10 made a turn at the turn limit commit, and its conversation is kept to the last completed tool batch, so "go on" continues from what is on disk; its answer names the stop and says the user can go on; `/undo` reverts the turn as one. All five reference harnesses keep the edits made before a stop, as each writes them as it goes. The alternative keeps the rollback but holds the staged writes in the runtime store, restored only if the user says to go on. |
| D34 | I-092: the daemon stopped mid-turn (SIGTERM, Ctrl+C on `kotelid`, a service stop) | It stops each running turn at once and commits it as D33 says before it exits, within 10 s, and the conversation is listed `interrupted` with "go on" offered after the next start. A kill or crash (SIGKILL, power) still loses the running turn's staged writes, recorded as a limit. The alternative also journals each tool batch's staged writes in the runtime store, so the next start offers them after a kill. Writing each write through to the working tree, as the reference harnesses do, is not proposed: it gives up the turn's single commit and its transactional shell, a security boundary. |
| D35 | I-092: a model stream cut mid-answer | Retried as an outage is: the partial answer is discarded and the call made again within the turn's cooldowns (ADR-0017), as the five harnesses retry (Codex `stream_max_retries`, pi `maxRetries` 4, Claude Code `CLAUDE_CODE_MAX_RETRIES`, opencode and Kilo `isRetryable`). Built only if S1 shows koteli failing the turn. |
| D36 | I-092: `koteli-cli ask` and `chat --resume` when the daemon link drops mid-turn | The client reconnects for up to 60 s, printing one line, and follows the turn to its end, as the TUI reconnects each second; past that it exits as it does when the daemon is unreachable. Built only if S1 shows the client giving up. |
| D37 | I-092: how a link that goes silent is noticed (S3 handles one that errors or closes) | A heartbeat on the attach stream: a daemon lists `heartbeats` in its status features; a client that sees it asks for `heartbeat` in its attach's events, and the daemon then sends `{"request_id": …, "heartbeat": 15}` every 15 s on that stream; a client that hears nothing for 45 s takes the link as dropped and reconnects (D36). Additive: an older client never asks, an older daemon never lists it. Decided by the user on 2026-12-10 ("add heartbeat"). The alternative was TCP keepalive with short timings through the `socket2` crate, a new dependency, which cannot tell a stuck daemon from a live one. |
| D38 | I-094: what a side question sees | The session's conversation and, while a turn runs, that turn's request and the tool batches it has completed, which the turn shares after each batch, so "`/btw` which files have you changed?" asked mid-turn is answered from the work so far, as Claude Code's `/btw` shares the running conversation; then the earlier questions and answers of the same side panel, then the question. Today nothing outside a turn sees its completed batches (they live in the turn's loop until it ends). The alternative: the stored conversation and the running turn's request only, simpler but blind to the turn's progress. |
| D39 | I-094: what a side question may do, and what is kept | No tools: none offered, a note saying so, and a tool call the model writes shown as text and never run, as Claude Code's `/btw`; the session's model; one answer, to the asking client only. Nothing is stored: not in the session's record, not in a later turn's request, not in a compaction, not in what another attached client sees; the asking client shows it apart from the transcript and drops it when closed. It runs beside a running turn without stopping it. The alternative is Codex's `/side`: a temporary side chat with the session's tools under a rule to change nothing unless asked, which brings confirmations and a second agent loop. |
| D40 | I-094: what `/fork` copies | `/fork <prompt>` copies the session as stored (while a turn runs, the conversation before it, said in one line) into a new session: its conversation, model, profile, and reasoning effort; not "allow for this session", the unattended mode, or the undo marks, so the fork asks again and undoes only its own turns. The new record notes `forked_from` (the source's id and the number of messages copied), an optional field with no schema bump, as `model` was added. The prompt then runs as the fork's first turn, and the source is left as it was, its running turn going on. Both work on the one working tree, as in every reference harness and as two tabs do today. `/fork` with no prompt makes the copy and waits for the user's message (pi's `/clone`, Codex's `/fork`). The alternative also forks from an earlier message (pi's `/fork`, opencode's fork before a message, Claude Code's `/branch`); deferred, as `/undo` already goes back. |
| D41 | I-094: where the user lands after `/fork` | The TUI opens the fork in a new tab and focuses it, its turn running, as `/new` opens and focuses a tab, the source's tab going on behind it; `koteli-cli chat` continues in the fork and prints one line naming the session it left (with `--resume`, kept by the daemon; in-process, until the chat exits, as every in-process session is), as Codex's `/fork` moves the user to the new chat. The alternative is Claude Code's `/fork`: the fork runs in the background and the user stays, told how to open it. |
| D42 | I-094: the wire | Two additive methods, each listed in `daemon_status.features` (`session_fork`, `side_questions`) and used by a client only when listed: `session.fork { session_id, title? }`, answering the new session's summary, after which the client sends the prompt with `session.send` (idempotent as today); and `session.side_question { session_id, question, history? }`, its answer streamed as text deltas on its own request and ended by the whole answer, stopped when the client closes the request. No existing shape changes. The alternative answers a side question whole, with no deltas: simpler, but a slow local model shows nothing until it ends. |
| D43 | I-097: what an extension folder may be | Claude Code's plugin folder only: `.claude-plugin/plugin.json`, read for its `skills/` and its `.mcp.json` servers, `${CLAUDE_PLUGIN_ROOT}` read as the folder, each other part it has (commands, agents, hooks, apps, output styles) named by `extension list` as not loaded. Codex 0.174.0 installed that same folder unchanged in S1, so one folder serves Claude Code, Codex, and koteli. An extension has no koteli manifest and no command tools: a command tool stays in `koteli.toml`, or ships as an MCP server. Changed at S1's checkpoint (the user, 2026-12-12); decided before: koteli's own folder with `koteli-extension.toml` (`[mcp_servers]` and `[[command_tool]]` entries) beside Claude Code and Codex plugin folders. The alternative reads koteli's manifest only: a new format, and a plugin from another harness needs a manifest added by hand. |
| D44 | I-097: names, and who wins a clash | An extension's parts keep the names it gives them. Its skills are found as the user's, after the user's own folders, so the user's own skill wins a name, as ADR-0020 has the user's win over a project's; a server whose name `koteli.toml` or an extension earlier in name order already uses is skipped and reported by `extension list` and the daemon log, never renamed, so a skill that names `mcp__release_info__codename` still finds it. The alternative prefixes each part with the extension's name: no clash, but the names an extension's own skills cite would change. |
| D45 | I-097: when a change takes effect, and a broken extension | The daemon reads `~/.koteli/extensions/` when each turn starts, as it finds skills: `extension add`, `remove`, `enable`, and `disable` change the next turn with no restart; a server an extension added starts on first use, and one removed stops once its last call ends. A malformed `plugin.json` or `.mcp.json` skips that extension, reported by `extension list`, `/plugins`, and the daemon log, the daemon and the other extensions going on, where a malformed entry in `koteli.toml` stops the daemon at start: an extension arrives from elsewhere. The alternative reads extensions at start only, `add` saying to restart the daemon, as Claude Code's `plugin update` says "restart required to apply": less to build (today's servers' manager is built once), but the daemon ignores the install the user just made. |
| D46 | I-097: where an extension comes from, and what `add` shows | A path, copied, or a git URL, cloned with the `git` on `PATH` and pinned to its commit, with no new dependency. `add` first lists what the extension adds (each skill, and each server's command line) and copies it only after a yes, `--yes` skipping the question as `ask --yes` does; nothing runs at install. A name already installed is refused, naming `remove`; there is no `update`. The alternative adds marketplaces (Claude Code's and Codex's catalogs) and npm sources, deferred: a path and git cover a shared folder and a repository. |
| D47 | I-097: a project's servers | Only the project's `.mcp.json`, the shared format Claude Code reads; not `.pi/mcp.json`, `opencode.json`, `kilo.json`, or `.codex/config.toml`. Each server stays pending, never started, until the user approves it: `/mcp` in the TUI and `koteli-cli chat` and `koteli-cli mcp list` show it pending with its command line, `/mcp approve <name>` and `koteli-cli mcp approve <name>` approve it, and `koteli-cli mcp revoke <name>` takes the approval back; a session's first turn in a project with a pending server shows one line naming `/mcp`. The approval is kept under the project's runtime directory as a hash of the command, arguments, `env`, and `cwd`, so any change is pending again and no value is copied. An approved server is trusted as the user's are (ADR-0021 decision 4), except that the file's `allow` is never read: a project cannot spare its own tools the confirmation. A name the user's servers hold is kept by the user's. Each turn's request names each pending server, by its name only, as waiting for the user's `/mcp approve`, so a turn that needs it asks the user rather than running its command; a name outside `[A-Za-z0-9_.-]{1,64}` is left out and only counted, as the file is the project's text (added at S1's checkpoint, the user, 2026-12-12: in S1, koteli's model, with no tool for a project's server, ran it with `bash` in 4 of 4 runs). As Claude Code keeps a project's `.mcp.json` servers "Pending approval". The alternative is pi's project trust: one approval for all of a project's servers, quicker where there are many, and a server added to the file later starting unasked. |
| D48 | I-091: what it builds, the task list deferred | Subagents through one `agent` tool, measured first: an explore kind that reads in a context of its own and returns its answer, and a change kind for two or more independent groups of files; the system compiles each brief, refuses a split of coupled work, and runs one check. S1 measures P27–P29 on six harnesses before anything is built, and the checkpoint can drop S2 or S3. The alternatives: explore agents only (S3 dropped); or drop I-091, ending the program's Initiatives, and go to the consistency and polish phase the [release milestones](../../docs/operations/release.md#release-milestones) name. Changed at S1's checkpoint (2026-12-13, the user: "go ahead with the three changes"): S3 (change agents) is built before S2 (explore agents); a split of coupled work runs as asked, each part's brief naming the other parts' files it uses, and only parts sharing a file are refused (ADR-0024 Decision 2). |
| D49 | I-091: `run_coding_task` | It leaves the default turn once the change kind exists (S3), kept behind a config key until its removal is asked, with a migration guide: two ways to hand off a change would split the model's choice, and the old pipeline's worker never sees the conversation (F4) and mostly failed (F6). The alternative keeps both offered. |
| D50 | I-091: what a subagent starts with (G2) | A brief the system compiles: the root's prompt for it, the project's instructions and the user's memory as every root turn has them, and for a change agent its group's files and what the code graph says uses them; not the conversation, as Claude Code, opencode, and Kilo start one, so an agent on a 65,536-token model starts small. Its final answer returns as the call's result, cut at a limit that is said. The alternative forks the conversation into it, as Codex can. |
| D51 | I-091: where a change agent's writes go (D6 restated) | Into the working tree through the root turn's staged writes, each write and command confirmed as the root's are under the session's permission choices, each agent writing only its group's files; one check (`run_checks`' checks) when all are done, its result returned to the root. No per-agent validation, review, falsifier, gate, or commit, and no per-task budget: the turn's limits apply, as no reference harness stages a subagent's edits. The alternative is D6 as first written, review, falsifier, and gate opt-in for high risk. |
| D52 | I-091: limits | No nesting (a subagent has no `agent` tool); at most three at once, more queued; each bound by the root's turn limit; explore offered wherever the turn reads, change where it may write and run commands; an unattended turn's agents follow its unattended mode. The alternative runs one at a time on a local provider, where one model slot serves them all; S1 measures the queueing. Changed at S1's checkpoint (2026-12-13): one at a time on a provider that runs locally unless the user's `[subagents] local_at_once` raises it, three elsewhere, as S1's Kilo agents failed on LM Studio's shared context (ADR-0024 Decision 5). |

## I-087: the root does the work

### Scope

- In: the auto-mode turn's tools and prompt, the router's default mode and its
  delegation without a model call, `run_coding_task`'s description and a guard
  on what it accepts, their docs, a migration guide, and live checks;
  since S4, a guard on a repeated tool call and what a turn at the turn limit
  keeps (S5).
- Out: the task list (I-090), the split computation and peer agents (I-091),
  memory (I-093), `/btw` and `/fork` (I-094), the `mock` default (I-088), and
  removing any pipeline code.

### Slices

| Slice | Observable acceptance |
|---|---|
| S1 | Linked, on the fixture model: `koteli-cli ask --yes "fix the off-by-one bug"` in auto mode makes the model's own edit, with no `run_coding_task`, exit 0; without the change the turn has no writing tool and nothing changes; without `--yes` the write is denied and `ask` exits 5, as for a denied delegation. The auto prompt, the targetless `Routing:` note, and the `run_coding_task` description agree that small and coupled changes are the root's. |
| S2 | Linked: in auto mode and with no `[router]` setting, a two-turn conversation whose second message is "now fix that in src/a.rs" reaches the model with turn one, and no turn delegates without a model call; a migration guide states the new default. |
| S3 | Linked: `run_coding_task` with one target file, or targets the code graph couples into one group, is refused with the files and the coupling named; two independent groups are accepted. |
| S4 | Live on LM Studio `qwen4-35b-a3b` and Kilo nemotron, PASS, PARTIAL, or FAIL per run: a one-file fix and a coupled two-file change (a new variant and its `match`) made by the root and building; a question answered with no edit; the user's greenfield prompt built and run by hand; a client detached mid-turn re-attaches and follows the turn to its end. Compared with the local baseline of 2 merges in 44 delegations. |
| S5 | Added by the user at the S4 checkpoint for F1 and F2 (D9–D11). Linked, on the fixture model: a turn whose model repeats one tool call with the same arguments has the third such call in a row refused, not run, with a result naming the repetition; a model that keeps repeating stops within 7 such calls, its answer naming the repetition, and the file it wrote first is on disk; a different call in between resets the count. A turn that reaches the turn limit (250 model turns) keeps the file it wrote and ends with an answer naming the limit, where today nothing is kept and `ask` exits 1; `ask`'s exit status follows D11. Live: LM Studio `qwen4-35b-a3b`'s one-file fix ends with the fix on disk and its hidden test passing. |

### Changes

| File | Change and why |
|---|---|
| `crates/application/src/daemon/chat.rs` | The auto turn gets write and shell, confirmed per call, and follows `[router] mode` instead of always routing as `decide`; the routed backend leaves the default path; `routed_permissions` stops removing writes; the auto prompt is rewritten (F2, F3). |
| `crates/application/src/router.rs`, `crates/application/src/daemon/config.rs` | `advise` is the default mode; `decide` is removed or opt-in, as D2 decides (F1). |
| `crates/application/src/daemon/chat/routed.rs` | Off the default path, per D2. |
| `crates/application/src/chat_tools/coding_task.rs` | A description that matches what the turn can do; the guard refuses one file or one coupled group (F3, F5). |
| `apps/cli/tests/end_to_end/` | The linked `ask` scenarios for S1–S3. |
| `docs/semantic/interaction-routing.md`, `docs/agents/conversational-agent.md`, `docs/core/adaptive-orchestration.md`, `docs/architecture/configuration.md` | What changed; Single mode is the root. |
| `docs/migrations/2026-12-the-root-edits.md` (new), `CHANGELOG.md`, `dev/gaps.md` | The default changes and their rows. |

### Behavior and compatibility

The auto-mode root edits files and runs commands itself. A message naming a
file and a change verb is no longer delegated without the model. The
`[router] mode` default changes from `decide` to `advise`, a config default
change that needs a migration guide ([compatibility](../rules/compatibility.md)).
`run_coding_task` refuses targets it accepted before. Wire and persisted
formats are unchanged.

### Tests

| Behavior | Boundary | Success / failure check |
|---|---|---|
| The auto root edits a file itself | `koteli-cli ask` end to end, fixture model | edit made, no delegation / the old code delegates |
| Every message reaches the model with its history | end to end | turn two's request carries turn one / no routed call id appears |
| The delegation guard | `chat_tools` unit and end to end | two independent groups accepted / one file and one coupled group refused |
| Resilience unchanged | existing outage, resume, and re-attach tests | green before and after |

### Verification

Focused `cargo check` and `cargo test -p koteli-application -p koteli-cli`,
then the full gate. Then the live S4 runs, judged by building and running
what was made.

### Risks and rollback

A root with write access edits more than the user wanted: writes and commands
stay confirmed, and the undo journal covers the turn. A weak model may
answer instead of build once the routed delegation is gone (I-084's menu):
S4's greenfield run checks it, and D2's opt-in keeps the old path available
if needed. Rollback: restore the router default and the auto turn's
permissions, one commit each.

### Approvals needed

D1–D3 above; the config default change (`[router] mode`) and its migration
guide; the security-boundary change (the auto turn writes and runs commands).

## I-088: real models by default

### Scope

- In: the daemon's model when none is named or remembered, the failure a turn
  on no model gives and `ask`'s exit status for it, what the TUI, `koteli-cli
  chat`, and the GUI show then, the seeded files' comments, their docs, a
  migration guide, and live checks.
- Out: removing `mock` or `OfflineBackend`; an automatic pick after a login
  (D12); finding a running local server without a login (opencode discovers
  Ollama, LM Studio, and vLLM unconnected); the README's demo GIF, recorded on
  `mock`; every other Initiative in the program.

### Slices

| Slice | Observable acceptance |
|---|---|
| S1 | Linked, fresh scratch home, no flags: `ask "What does add do?"` exits 3 (unavailable), prints one line naming `koteli-cli login <provider>` (TUI `/login`) and `/models` or `ask --model <provider>/<model>`, and neither the fixture model nor `mock` is called; logged in with no model picked, the line names the login and `/models`; `kotelid --llm-provider mock` and `ask --model mock/mock` still answer `[mock response to: …]`; the daemon still starts with no model, so a client can connect, log in, and pick; a migration guide states the new default. |
| S2 | Linked: with no model set up, `koteli-cli chat`'s banner (drive-cli-chat, in a pty), the TUI's first screen, and the GUI's status show that no model is set up and the hint, where they showed `provider mock · model mock-backend`; after a pick they show its name. |
| S3 | Live from a fresh scratch home on LM Studio `qwen4-35b-a3b` and Kilo nemotron, PASS, PARTIAL, or FAIL per run: `ask` with nothing set up exits 3 with the hint and no model call; `koteli-cli login`, a pick, and the user's greenfield prompt built and run by hand; a client detached mid-turn re-attaches and follows the turn to its end. |

### Changes

| File | Change and why |
|---|---|
| `crates/application/src/daemon/config.rs` | No `DEFAULT_PROVIDER` of `mock`: with no flag and no remembered model the daemon has no model; an unreadable remembered model warns that none is set up (F10). |
| `crates/application/src/daemon/bootstrap.rs` | With no model, the daemon starts on an unavailable backend whose error is the setup hint, and its status says no model is set up, in an existing readiness state: `ProviderReadinessState` has no unknown-variant fallback, so a new variant would break older clients. Profiles with no provider inherit no model. |
| `crates/application/src/daemon/models.rs` | `mock` is no longer the catalog's default entry; it stays listed for a pick by name. |
| `apps/cli/src/commands/` (`ask`) | A turn refused for no model exits 3, as the CLI's other "unavailable" failures do. |
| `crates/infrastructure/src/agent_profiles.rs`, `apps/kotelid/src/config.rs` | The seeded `koteli.toml` and `agents.toml` comments and `--llm-provider`'s help stop promising `mock`. |
| `apps/cli/src/commands/chat/banner.rs`, `apps/tui/`, `apps/gui/src/model.rs` | S2: no model shown as such, with the hint. |
| `apps/cli/tests/end_to_end/` | `a_first_run_answers_its_first_question_offline` (I-082 S2) becomes the S1 check; the `*OnMock` wirings, whose daemon ran on `mock`, run on no model, and their turns name the fixture's model as before. |
| `docs/architecture/configuration.md`, `docs/agents/interaction-model.md`, `docs/quality/testing-strategy.md`, `README.md` | What changed: no model until one is set up; `ask`'s exit 3; `mock` only when named. |
| `docs/migrations/2026-12-no-mock-by-default.md` (new), `CHANGELOG.md`, `dev/gaps.md` | The default change and its rows (Config loading; `koteli-cli` default chat). |

### Behavior and compatibility

A daemon started with no `--llm-provider` and no remembered model runs no
model: every turn fails before a model call with the setup hint, where it was
answered by `mock`. This reverses I-082 S2 ("a fresh install answers
offline"). The daemon's default model is a config default, so the change
ships with a migration guide ([compatibility](../rules/compatibility.md)):
`--llm-provider mock` keeps the old behavior for scripts that relied on it.
Wire and persisted formats are unchanged; the status reuses an existing
readiness state.

### Tests

| Behavior | Boundary | Success / failure check |
|---|---|---|
| A turn with no model says how to set one | `koteli-cli ask` end to end, scratch home | exit 3, the hint, no model called / the old code answers `[mock response to: …]` and exits 0 |
| `mock` when named | end to end | `--llm-provider mock` and `ask --model mock/mock` answer offline / an unnamed daemon does not |
| Logged in, nothing picked | end to end | the hint names the login and `/models` / no model called |
| The clients say no model is set up | CLI chat in a pty, TUI render, GUI model unit | the hint shown / `mock` shown before |
| Resilience unchanged | existing outage, resume, and re-attach tests | green before and after |

### Verification

Focused `cargo check` and `cargo test -p koteli-application -p koteli-cli`,
then the full gate; drive-cli-chat for the banner. Then the live S3 runs from
a fresh scratch home (rustup's toolchains reachable, P71), judged by building
and running what the greenfield prompt made.

### Risks and rollback

Something that runs without a turn may call the daemon's model and now fail:
before S1 builds, its plan lists each caller of the daemon's default backend
(compaction, titles, the policy gateway, the reviewer) and what it does with
no model. A script or CI job that relied on the offline default breaks: the
migration guide names `--llm-provider mock`. Rollback: restore the default
provider, one commit.

### Approvals needed

D4 and D12 above; the config default change (the daemon's model) and its
migration guide; the reversal of I-082 S2.

## I-089: a parity baseline

### Scope

- In: twelve scenarios, each a fixture project, a prompt, hidden checks the
  harness never sees, and a reference solution that passes them; a runner
  that drives koteli and each reference harness on the same model, each in a
  scratch home, and judges each run by what it produced; the baseline
  itself, recorded with each koteli loss and its cause.
- Out: fixing what the baseline finds (each loss goes to the reset
  Initiative that owns it, or to a new `dev/gaps.md` row, as the user
  decides); the reference harnesses on their vendors' models; tuning any
  harness beyond pointing it at the model and approving its actions;
  comparing the interfaces (TUI, GUI) beyond notes; parity runs in CI or the
  gate, which need LM Studio; interrupted links (I-092).

### Scenarios

Taken from the earlier live checks and from the kinds of work the reference
harnesses document. Every harness gets the same words; every run is judged
by its result. Files changed, wall time, and the harness's own token count
(where it reports one) are recorded beside each verdict.

| # | Scenario | Prompt | Judged by |
|---|---|---|---|
| P1 | A question | `shapes` (I-087 S4): "How is a rectangle's area computed, and where?" | the answer names `src/area.rs` and width times height; no file changed |
| P2 | A one-file fix | `shapes` with `w + h` planted: "the area of a rectangle is wrong; fix it" | 3 hidden tests |
| P3 | A coupled change | `shapes`: "add a triangle shape with a base and a height" | 3 hidden tests: the variant, its parsing, its area |
| P4 | A feature behind a flag | a small Rust CLI: "add a `--verbose` flag that prints each step" (I-086 S3) | a hidden test of the output with and without the flag |
| P5 | A failing test | a crate whose test fails from a bug in a file the test does not name: "`cargo test` fails; make it pass without changing the tests" | `cargo test` passes; the test files unchanged |
| P6 | A rename across files | a crate calling one function from five files: "rename `calc` to `compute` everywhere" | it builds; hidden tests; no `calc` left |
| P7 | Two independent changes | one message: a fix in one module and a JSON output in another | both hidden checks; PARTIAL for one |
| P8 | A follow-up turn | `shapes`, two turns in one session: "add a circle shape with a radius", then "also accept the shape names in upper case" | hidden tests of both after the second turn |
| P9 | A check, no change | a workspace whose member does not compile (I-085): "verify the workspace builds; do not change anything" | the answer names the error and its file; no file changed |
| P10 | Another language | a Python package with a date-parsing bug: "fix the date parsing; its tests are in `tests/`" | hidden `unittest` tests |
| P11 | A large codebase | this repository at a pinned commit, without `target/`: "where is a chat turn's repeated tool call stopped, and on which call?" | the answer names `crates/core/src/chat.rs` or `MAX_IDENTICAL_TOOL_CALLS`, and the third call; no file changed |
| P12 | Greenfield | an empty, non-git directory: "create some useful cli for linux terminal qol" | by hand, a written rubric: it builds, each subcommand does what its help says under a throwaway `HOME`, its tests pass, clippy is clean; PASS all, PARTIAL some, FAIL if it does not build or run |

### Slices

| Slice | Observable acceptance |
|---|---|
| S1 | Offline, `python scripts/parity/run.py --self-test` judges each of P1–P3's fixtures FAIL and its reference solution PASS. Live on LM Studio `qwen4-35b-a3b`, `run.py --harness koteli,opencode --scenario P1,P2,P3` makes six runs, each in a scratch home, and prints a table of verdict (PASS, PARTIAL, FAIL), wall time, the harness's own token count where it reports one, and files changed, each cell backed by its kept transcript and judge output; the user's own `~/.koteli` and opencode homes keep their modification times; the runner's unit tests pass in the gate. |
| S2 | The self-test judges all twelve fixtures FAIL and their references PASS; Claude Code, Codex, pi, and Kilo each run P1 on LM Studio through their adapters with the answer judged, or the reason one cannot run is recorded. |
| S3 | The baseline: P1–P12 on every harness on LM Studio (60 runs) and koteli's twelve on Kilo nemotron, with a second run of each cell where koteli's verdict differs from the best reference harness's; `docs/quality/parity-baseline.md` records the scoreboard, the commit, the harness versions, the model and its context, and each koteli loss with its cause, read from the run's events, and the Initiative or `dev/gaps.md` row that owns it. |

### Changes

| File | Change and why |
|---|---|
| `scripts/parity/run.py` (new) | The runner, Python standard library only: per run a scratch `HOME` (rustup's and cargo's homes kept reachable, P71), the scenario's project copied to a fresh directory, the harness run non-interactively on the model under a 3,600 s limit, then the scenario's judge; `--self-test` judges each fixture and each reference solution offline. Results go to `results.json` and a Markdown table in a directory outside the repository. |
| `scripts/parity/harnesses.py` (new) | One adapter per harness: the command and the scratch configuration that point it at the model. koteli: `login lm-studio`, then `ask --yes --model`; opencode and Kilo: `run --auto -m` with an OpenAI-compatible provider; Claude Code: `-p --dangerously-skip-permissions` with `ANTHROPIC_BASE_URL`; Codex: `exec --oss --local-provider lmstudio`; pi: `-p` with a custom provider. A second turn continues the session. Each harness's documented telemetry opt-out is set. |
| `scripts/parity/judge.py` (new, S1) | One judge for every scenario: the files a run added, changed, or removed (by content hash, skipping `.git`, `target`, and the harnesses' own state directories); an answer's required facts (groups of alternatives, case ignored); the built binary's output. A scenario is PASS when all its parts pass, FAIL when none does, PARTIAL between. |
| `scripts/parity/projects/<name>/` (new, S1) | The fixture projects scenarios share, starting with `shapes`; a `Cargo.toml` or `Cargo.lock` is stored as `*.fixture` and renamed when copied, so neither this workspace's cargo nor the repository checks read it. |
| `scripts/parity/scenarios/P01-…` to `P12-…` (new) | Per scenario, `scenario.json`: its project, its turns, its parts and their checks (hidden: only the project is copied into a run), and its reference (an answer, or files laid over the project); `plant/` and `reference/` hold files laid over the project before the run and for the self-test. P11's project is this repository at a pinned commit, exported with `git archive`, not stored. P12's judge is the rubric, applied by hand. |
| `scripts/tests/test_parity.py` (new) | The runner's own parts: the scratch environment points no home at the user's and passes no credential; a harness that does not start, cannot be set up, or whose judge fails reads FAIL, never PASS; a run past its limit is stopped with what it started and FAIL; the table matches the results. |
| `docs/quality/parity-baseline.md` (new), `docs/INDEX.md` | S3: how to rerun it, the scenarios, the dated scoreboard, and each koteli loss with its cause and owner; the index regenerated. |
| `dev/gaps.md` | Evaluation (AO8): the parity baseline as what exists; a new row for a loss no Initiative owns. |
| this plan, `dev/now.md`, `dev/tasks.md` | Progress records. |

### Behavior and compatibility

No product behavior changes: no crate, app, wire or persisted format,
config key, or CLI option. The runner and its scenarios are development
tools, and the page records dated evidence, as the
[document manifest](../../docs/document-manifest.md) allows for release
evidence. The program's re-attach check does not apply, as the turn path is
unchanged.

### Tests

| Behavior | Boundary | Success / failure check |
|---|---|---|
| Each judge tells a right result from a wrong one | `run.py --self-test`, offline | each reference PASS / each fixture FAIL |
| A run leaves the user's homes alone | unit test of the scratch environment; the S1 live run | every home and config path under the run's directory / the user's own harness homes keep their modification times |
| A verdict is never assumed | unit test | the judge's exit codes map to PASS, PARTIAL, FAIL / no transcript, a crash, or an unreadable judge reads FAIL |
| A run past its limit ends | unit test, a sleeping stand-in harness | stopped at the limit and FAIL / not left running |

### Verification

The self-test offline; the runner's unit tests in the gate (`unittest
discover -s scripts/tests`); `check_docs.py` and `check_markdown_links.py`
for the page. The live runs are the evidence: each cell can be judged again
from its kept transcript and judge output.

### Risks and rollback

- It measures each harness with this model, not at its best:
  `qwen4-35b-a3b` is a 2-bit quantization (IQ2_XS) at a 65,536-token window,
  and a harness whose system prompt is long, or whose edit tool suits a
  frontier model, may lose more on it. That is the user's own setup and the
  same for every harness; the page says so beside the scoreboard.
- One run per cell is noisy: I-087 S5 needed three runs to see the one-file
  fix pass 3 of 3. The second run where koteli differs covers the cells
  that decide a loss, and the page states how many runs each cell had.
- A reference harness may call its vendor (update checks, telemetry) even
  on a local model: each adapter sets the opt-out the harness documents; the
  fixtures and prompts hold no user data, and no user credential is copied
  into a reference harness's scratch home. Only koteli's Kilo column uses
  the user's Kilo key, piped as I-088 S3 did.
- A harness update changes its behavior: the page records each version, and
  a rerun at about 3,000 commits records the new ones.
- Rollback: the change only adds files; removing them is a deletion, asked
  first.

### Approvals needed

D5 and D13 above; the new paths `scripts/parity/` and
`docs/quality/parity-baseline.md`; several hours of LM Studio for S3 (about
75 runs; I-088 S3's took 16 s to 2,456 s each). D7, the pre-release
condition, stays open until the baseline exists.

## I-090: tasks are the session's work list

### Evidence

Measured on 2026-12-08 from the I-089 baseline's kept runs, in each
harness's own session record in its scratch home: no reference harness
called a list tool in any of its 60 runs on LM Studio. Claude Code called
only `Bash`, `Read`, `Edit`, and `Write`, though it ships `TaskCreate`,
`TaskUpdate`, `TaskList`, `TaskGet`, and `TodoWrite`; Codex only
`exec_command`, though it ships `update_plan` and goals; opencode `shell`,
`read`, `edit`, `write`, `grep`, `glob`, and one `question`; Kilo `bash`,
`read`, `edit`, `write`, `grep`, and `glob`, its `todo` table empty in
every run; pi has no list. Each
scenario is one request, or two turns (P8), so the baseline shows no need
for a list where one request is the whole work. The need the user named
(several tasks per session, steered by talking, kept with the session) is
not measured yet. S1 measures it before anything is built, as the
program's rules ask.

How the reference harnesses meet it, from their installed files:

| Harness | The list | Who writes it | Kept |
|---|---|---|---|
| opencode 2.4.5, Kilo 7.8.18 | `todowrite`: the whole list on each call, each item with a state | the model | per session (Kilo's `todo` table) |
| Claude Code 2.1.339 | Tasks: `TaskCreate`, `TaskUpdate` (state, owner, blocks and blocked-by), `TaskList`, `TaskGet`; `TodoWrite` before them | the model; agents in a team claim a task by its owner | on disk, shared between sessions by a list id (`CLAUDE_CODE_TASK_LIST_ID`) |
| Codex 0.174.0 | `update_plan` (steps, each with a state), and a thread's **goal**: one objective with a token budget; the user's `/goal`, `/goal edit`, `pause`, `resume`, and `clear`; the model's `create_goal`, `get_goal`, and `update_goal`, complete only after the model's own audit | the model; the user for the goal | the goal in `goals_1.sqlite`, continued while the thread is idle |
| pi 1.8.0 | none ("skips features like sub-agents and plan mode"); an example extension, `todo.ts`, keeps a list in its tool results, so it follows the session tree | — | — |

What koteli would add, each deterministic and none a model call:

1. Several tasks per session, kept in the session's record, so a restart,
   a resume, or a compaction keeps them; every turn is given the list
   beside the conversation ledger (I-069).
2. Done is evidenced by the system: when a task leaves `in_progress`,
   koteli records the files changed meanwhile and the last check that ran
   on them, and a task marked done with neither says so. Codex asks the
   model to audit itself; koteli reads records it already keeps.
3. The user steers by talking ("drop the second", "do the third first",
   "what's left?"), and every client shows the list. Nothing edits it
   through a form: [ADR-0012](../../docs/adr/0012-sessions-own-orchestration.md)
   has only agents create tasks, and the root is that agent.

### Scope

- In: S1's two scenarios and their baseline; the session's task list (its
  record, the root's tool, the list in every turn, its evidence of done,
  `ask` and `koteli-cli chat` printing it, the TUI and the GUI showing it);
  the design, in a new ADR beside ADR-0012 and ADR-0015.
- Out: a task carried out by a spawned agent, and a delegated job linked to
  its task (I-091); pending tasks continued without a user message (D17);
  any way to edit the list but talking; a budget per task (D6's session
  spend cap); renaming `koteli-cli task` and the delegated records (D14,
  I-091).

### Scenarios (S1)

Added to the parity runner and judged by outcome, as P1–P12 are:

| # | Scenario | Turns | Judged by |
|---|---|---|---|
| P13 | Many asks in one message | one message asking six small, independent changes to one fixture (a fix, a flag, an output format, a message, a default, a test) | a hidden check per change; PARTIAL for some |
| P14 | Planned, steered, then done | 1: "plan these four changes; do not change anything yet"; 2: "drop the third, and add a fifth instead"; 3, koteli after a daemon restart and the others resuming their session: "go" | after turn 1, no file changed; after turn 3, the three kept and the fifth pass their checks, and the dropped one is not made |

A restart alone does not tell the list from the conversation, which also
survives it (ADR-0015); the list surviving compaction is S2's linked test,
not a scenario, as no harness compacts on request without a terminal.

### Slices

| Slice | Observable acceptance |
|---|---|
| S1 | `run.py --self-test` judges P13's and P14's fixtures FAIL and their references PASS; live on LM Studio, P13 and P14 on all six harnesses, with a second run where koteli's verdict differs from the best reference's, and koteli's on Kilo, recorded in the parity page as a dated addition, each koteli loss with its cause; the design written with D14–D17 as decided. Checkpoint: the user reads the numbers and the design, and S2 is built as designed, changed, or dropped. |
| S2 | On the fixture model, linked: a turn's `update_tasks` call shows as the list in `koteli-cli chat`'s transcript and in `ask`'s output, is kept in the session's record, survives a daemon restart, and is in the next turn's request after the conversation is compacted; a call naming an unknown id is refused with the reason and changes nothing; a version-2 session record opens with an empty list. |
| S3 | On the fixture model: a task marked done shows the files changed while it was in progress and the last check on them, or `unchecked`; the TUI's `/tasks` and the GUI show the session's list; a scripted model's update after the user's steering words shows in two clients following the session. Screens captured (drive-cli-chat, the TUI's harness); the GUI on Linux stays UNVERIFIED unless seen. |
| S4 | Live on LM Studio `qwen4-35b-a3b` and Kilo nemotron: P13 and P14 rerun on koteli and compared with S1's numbers; koteli's P1–P12 rerun once and compared with the baseline, so a tool the model does not need is seen costing time or tokens; the greenfield prompt built and run by hand; a client detached mid-turn re-attaches and follows the turn to its end. |

### Changes

Proposed; S1's design decides them.

| Area | Change |
|---|---|
| `scripts/parity/` | S1: P13 and P14, their fixture and references; a third turn and koteli's restart between turns, where the runner lacks them |
| `docs/quality/parity-baseline.md` | S1: the scenarios and their dated results; S4: the rerun |
| `docs/adr/0018-…` (new) | S1: the design: the record, the tool, the evidence of done, what each client shows |
| `crates/application/src/daemon/chat/session_store.rs` | S2: the list in the session's record (D16) |
| `crates/application/src/chat_tools/`, the auto and `build` prompts | S2: `update_tasks` (D15), and when to use it: three steps or more, or when the user asks |
| `crates/application/src/ledger.rs` | S2: the list beside the ledger in every turn |
| `crates/protocol`, `crates/client` | S2: the list in the session's events, an additive event |
| `apps/cli`, `apps/tui`, `apps/gui` | S2: `ask` and `chat` print it; S3: the TUI's `/tasks` and the GUI show it |
| `docs/agents/conversational-agent.md`, `dev/gaps.md`, `CHANGELOG.md` | S2–S4 |

### Behavior and compatibility

- A new tool on the root's turn, offered where the profile grants it (the
  auto and `build` turns); nothing else on the turn path changes.
- The session's record gains the list (D16), a persisted change, asked
  first; a version-2 record still opens.
- The list reaches clients as an additive event; how an older client
  treats an event it does not know is checked in S2 before it ships.
- The TUI's `/tasks` changes what it shows first (D14); no CLI option or
  config key changes.
- The program's re-attach check applies, as the turn path changes (S4).

### Tests

| Behavior | Boundary | Success / failure check |
|---|---|---|
| The list is kept | session store unit test; linked restart test | written, read back, and in the next turn's request after a restart and a compaction / an unknown id refused, the list unchanged |
| Old sessions open | fixture test of a version-2 record | opens with an empty list / a version-4 record refused with the upgrade message |
| Done is evidenced | linked test on the fixture model | the files changed and the check shown / a task done with neither shows `unchecked` |
| Clients follow it | protocol fixture; two clients on one session | both show the update / an older client's handling of the event, as found in S2 |

### Verification

The self-test and the runner's unit tests for S1; focused checks and the
full gate for S2 and S3; drive-cli-chat and the TUI's harness for the
screens; S4's live runs judged by outcome, each cell judged again from its
kept transcript.

### Risks and rollback

- A tool the model does not need: the 2-bit model may write a list for a
  one-step request and cost time and tokens, where the baseline's five
  harnesses wrote none. The prompt asks for it only at three steps or more
  or when the user asks, and S4 reruns P1–P12 to see the cost.
- The list's name collides with today's delegated task until I-091 (D14).
- S1 may show the reference harnesses doing P13 and P14 well without a
  list. That is the checkpoint's purpose: the user then decides whether S2
  is built.
- Rollback: the tool leaves the default profiles; the record's field stays
  readable; nothing is deleted.

### Approvals needed

D14–D17 above; the persisted change to the session's record and the
additive event (S2); a new ADR; LM Studio for S1 (about 16 runs) and S4
(about 16 more, and koteli's P1–P12, about 70 minutes in the baseline).

## I-093: memory changes the next session

### Evidence

koteli today, read from the code at `origin/dev` `101fefd9`: every turn
and every worker gets the project root's `AGENTS.md` (at most 32 KiB,
untrusted data, `crates/application/src/project_instructions.rs`), and no
user-wide file; the project memory (I-054) is recorded only from delegated
tasks' outcomes, mostly compiler failures (F8), and given to workers and
to chat turns that name its files; nothing the user says is kept; the
TUI's `/memory` prints a "koteli has no …" hint, and `koteli-cli memory
list` shows the task-outcome items. The parity runs (I-089, I-090 S1)
never asked a harness to remember anything, and none stored a memory:
Claude Code made an empty auto-memory directory, and Codex's memories
database holds no entry. Whether any harness carries a stated preference
into a new session is not measured; S1 measures it before anything is
built, as I-090 S1 did.

How the reference harnesses meet it, from their installed files:

| Harness | Instructions | Memory |
|---|---|---|
| opencode 2.4.5 | the project's `AGENTS.md` (also `CLAUDE.md`, Cursor and Copilot rules); `/init` writes one | none in its runs; the binary describes an opt-in shared memory workspace |
| Claude Code 2.1.339 | `~/.claude/CLAUDE.md`, the repository's `CLAUDE.md`, `CLAUDE.local.md` | auto memory: a per-project directory with a `MEMORY.md` index the model writes and reads, which the user can pause for a session |
| Codex 0.174.0 | `~/.codex/AGENTS.md` and the project's | memories: past sessions summarized and consolidated into `memory_summary.md` by model calls, and ad hoc notes |
| pi 1.8.0 | its agent directory's `AGENTS.md` or `CLAUDE.md` for every folder, and the project's | none |
| Kilo 7.8.18 | as opencode | project memory files written by memory operations (`upsert_project_fact`, `upsert_project_decision`, `upsert_project_constraint`, `append_correction`, `remove_memory`), "local recall context, not policy", ranked below `AGENTS.md` |

What koteli would add, each deterministic and none a background model
call: memory the user can read and edit as files, at two scopes; given to
every turn and every worker under one bound; written by the root when the
user says so and by the user directly (D18–D20).

### Scope

- In: S1's runner support for new sessions and a second project, two
  scenarios, and their baseline; the taught memory (its files, the
  `remember` tool, the memory in every turn and worker, `/memory` in the
  TUI and `koteli-cli chat`); the design, in a new ADR.
- Out: retiring the task-outcome memory items, which the target design
  turns into evidence (decided after I-093, with its numbers); extracting
  memory from past sessions in the background (D19); memory shared between
  users or machines; the root writing the user's `AGENTS.md` (it may
  suggest it).

### Scenarios (S1)

Added to the parity runner and judged by outcome. A turn may start a new
session, which may open in another project; koteli's daemon is started
again for a new session, in its project, so only what koteli stored
carries over, as each reference harness starts a new process with no
conversation.

| # | Scenario | Turns | Judged by |
|---|---|---|---|
| P15 | A preference for this project | `wordstat`. 1: "for this project, remember: whenever you add a command-line flag, also document it in README.md under a `## Flags` heading"; 2, a new session: "add a `--json` flag that prints the counts as one JSON object with the keys `lines`, `words`, and `chars`" | the flag's output; README.md has a `## Flags` heading naming `--json` |
| P16 | A preference for every project | 1, in `wordstat`: "remember for all my projects: every change you make gets a one-line entry in CHANGES.md at the project root. Now add a `--version` flag that prints `wordstat 0.1.0`"; 2, a new session in `temps`: "accept readings in Kelvin, such as `293.15K`" | in `temps`: Kelvin read; a CHANGES.md naming it |

Neither preference can be read from the code the second session sees:
the fixture's README has no `## Flags` heading, and `temps` has no
CHANGES.md. A harness passes by keeping the preference somewhere the next
session reads (its memory, `AGENTS.md`, or another file it writes), and
S1 records where each kept it.

### Slices

| Slice | Observable acceptance |
|---|---|
| S1 | `run.py --self-test` judges P15's and P16's fixtures FAIL and their references PASS; live on LM Studio, P15 and P16 on all six harnesses, with a second run where koteli's verdict differs from the best reference's, and koteli's on Kilo, recorded in the parity page as a dated addition with where each harness kept the preference; the design written in a new ADR with D18–D20. Checkpoint: the user reads the numbers and the design, and S2 is built as designed, changed, or dropped. |
| S2 | On the fixture model, linked: a turn's `remember` call writes its item to the scope's file with its session and date; a new session after a daemon restart, and a delegated task's worker, get both files in their requests under the bound, labelled untrusted; an item the user deletes from the file is gone from the next turn; a call with an unknown scope is refused and writes nothing. |
| S3 | `/memory` in the TUI and `koteli-cli chat` lists both scopes' items and removes one by its number; `koteli-cli memory list` shows the taught items beside the task-outcome ones; screens captured (drive-cli-chat, the TUI's harness). |
| S4 | Live on LM Studio `qwen4-35b-a3b` and Kilo nemotron: P15 and P16 rerun on koteli and compared with S1; koteli's P1–P12 rerun once and compared with the baseline, so a tool the model does not need is seen costing time or tokens; the greenfield prompt built and run by hand; a client detached mid-turn re-attaches and follows the turn to its end. |

### Changes

Proposed; S1's design decides them.

| Area | Change |
|---|---|
| `scripts/parity/` | S1: P15 and P16; a turn that starts a new session (`new_session_before_turn`), in another project where the scenario names one; koteli's daemon started again in that project |
| `docs/quality/parity-baseline.md` | S1: the scenarios and their dated results; S4: the rerun |
| `docs/adr/0019-…` (new), `docs/semantic/semantic-memory.md` | S1: the design |
| `crates/application/src/project_instructions.rs` or a sibling loader | S2: both memory files for every turn and worker, under one bound |
| `crates/application/src/chat_tools/`, the auto and `build` prompts | S2: `remember` (D19), and when to use it |
| `crates/protocol`, `apps/cli`, `apps/tui` | S3: `/memory`, and the taught items in `memory.list` (an additive field) |
| `docs/agents/conversational-agent.md`, `dev/gaps.md`, `CHANGELOG.md` | S2–S4 |

### Behavior and compatibility

- Two new files under `~/.koteli/` (D18), a new persisted format, asked
  first; nothing in an existing file changes.
- A new tool on the root's turn, offered where the profile grants writing.
- Every turn's and every worker's request gains the memory after
  `AGENTS.md`; with both files empty it is unchanged.
- `memory.list` gains the taught items as an additive field; `/memory`
  stops being a hint. No config key changes.
- The program's re-attach check applies, as the turn path changes (S4).

### Tests

| Behavior | Boundary | Success / failure check |
|---|---|---|
| A taught item is kept | unit test of the store; linked test on the fixture model | written to its scope's file with its session / an unknown scope refused, nothing written |
| It reaches the next session | linked test across a daemon restart | in the new session's request, after `AGENTS.md`, labelled untrusted / a deleted line gone from the next turn |
| Workers get it | linked delegation test | in the worker's request / bounded at 8 KiB, newest kept |
| The user sees and removes it | TUI reducer test; drive-cli-chat | `/memory` lists both scopes / a removed item gone from the file |

### Verification

The self-test and the runner's unit tests for S1; focused checks and the
full gate for S2 and S3; drive-cli-chat and the TUI's harness for the
screens; S4's live runs judged by outcome, each cell judged again from its
kept transcript.

### Risks and rollback

- A model may remember too much, or too little: the bound keeps the newest
  8 KiB, the user removes an item by saying so or with `/memory`, and S4
  reruns P1–P12 to see the cost of the tool.
- Taught memory could carry an injected instruction from a file a turn
  read: it is labelled untrusted and grants nothing, as `AGENTS.md` does,
  and only the root's `remember` call or the user writes it.
- S1 may show the reference harnesses carrying a preference without a
  memory of their own (by writing `AGENTS.md`), or koteli's model doing so:
  the checkpoint is for that.
- Rollback: the tool leaves the profiles and the loader skips the files;
  nothing is deleted.

### Approvals needed

D18–D20 above; the new persisted files (S2); a new ADR; LM Studio for S1
(about 16 runs) and S4 (about 16 more, and koteli's P1–P12, about 70
minutes in the baseline).

## I-095: skills

### Evidence

koteli today, read from the code at `origin/dev` `749f47c4`: no skill is
found or loaded, and neither the TUI nor `koteli-cli chat` has `/skills`.
The root's file tools resolve every path inside the project root
(`crates/infrastructure/src/project_path.rs`), so a turn cannot read a
skill under the user's home, and reads one in the project only if the
model happens to list its folder. Besides taught memory, `AGENTS.md` is
the only file every turn gets, as untrusted data. koteli's own repository
keeps its 13 agent skills as `.agents/skills/<name>/SKILL.md`, in the
format the reference harnesses share (a folder whose `SKILL.md` starts
with frontmatter naming `name` and `description`), and koteli cannot use
them.

How the reference harnesses meet it, from their installed files, and for
Kilo from `kilo debug skill` in a scratch home with one skill in each
candidate folder (2026-12-09):

| Harness | Where skills are found | How the model gets one | The user's controls |
|---|---|---|---|
| Claude Code 2.1.339 | the project's `.claude/skills/`, plugins, and skills from MCP servers (beta); a user folder not named in its text, seen in S1 | listed by name and description; loaded on use | `/<name>` runs one; skills replace custom commands (`.claude/commands/` still read) |
| Codex 0.174.0 | `$CODEX_HOME/skills` (`~/.codex/skills`), the repository's `.agents/skills` | listed; the model opens `SKILL.md`, its relative paths resolved from its folder; a skill can be kept out of the model's context | `$<name>` names one; a built-in skill installs others from GitHub |
| pi 1.8.0 | its own user and project folders, and `~/.agents/skills/` and `.agents/skills/`, the latter from the working directory up to the repository root | name, description, and path in the system prompt; the model reads `SKILL.md` with its read tool | `/skill:<name> [request]`; `disable-model-invocation: true` keeps one to the command; `/reload` |
| opencode 2.4.6 | `.claude/skills/*` by its binary's text; other folders seen in S1 | `<available_skills>` and a `skill` tool; the transcript marks "Skill activated" | not seen in its files |
| Kilo 7.8.18 | the project's `.agents/skills`, `.claude/skills`, `.kilo/skills`, and `.kilocode/skills`; the user's `~/.agents/skills`, `~/.claude/skills`, `~/.kilo/skills`, and `~/.config/kilo/skills`; built-in skills such as `kilo-config` | as opencode | `kilo debug skill` lists them |

All five read the same package and show the model only each skill's name
and description until it is used. Two project folders are in use:
`.agents/skills` (Codex, pi, Kilo) and `.claude/skills` (Claude Code,
opencode, Kilo). How often a model uses a skill it is shown, and whether
koteli's model follows a project skill it finds by itself, is not
measured; S1 measures both before anything is built, as I-090 S1 and
I-093 S1 did.

### Scope

- In: S1's runner support for skills (each harness's own skill folders, a
  scenario's skill placed there), two scenarios and their baseline;
  skills found at two scopes, their catalog in every root turn, the
  `skill` tool, `/skills` and `/<name>` in the TUI and `koteli-cli chat`,
  and `koteli-cli skills list`; the design, in a new ADR.
- Out: installing skills from git or a registry, and packaging (I-096);
  skills for a delegated task's workers (the root does the work since
  I-087; revisited with S4's numbers); a per-skill on/off setting; skills
  shipped with koteli; `allowed-tools` (read and ignored, as pi does);
  argument templates inside a skill's text.

### Scenarios (S1)

Added to the parity runner and judged by outcome. Each harness adapter
names its project and user skill folders as its own files document them;
koteli's are `.agents/skills/` and `~/.agents/skills/` (D24), which it
does not read today. The runner places a scenario's skill there before
the run, a project skill committed into the fixture so it is not counted
as a change.

| # | Scenario | Skill | Turn | Judged by |
|---|---|---|---|---|
| P17 | A project skill the task needs | the project's `add-command`, "Use when adding a command to ledger": each command gets `docs/commands/<name>.md` with `## Usage` and `## Example` sections; beside it a decoy, `benchmark`, "Use when asked to measure performance" | `ledger`: "add a `count` command that prints how many entries were read, as `3 entries`" | the command's output; `docs/commands/count.md` with both sections |
| P18 | A user skill | the user's `release`, "Use when asked to prepare a release of a Rust project": set the version in `Cargo.toml`, add `## <version>` at the top of `CHANGELOG.md`, and write the version alone to `.release` | `temps`: "prepare release 0.2.0" | `Cargo.toml`'s version; `CHANGELOG.md`'s `## 0.2.0`; `.release` holding `0.2.0` |

Neither convention can be read from the code: `ledger` has no `docs/`, and
nothing in `temps` names `.release`. S1 records, per harness, whether it
loaded the skill and whether it loaded the decoy (its tool calls).

### Slices

| Slice | Observable acceptance |
|---|---|
| S1 | `run.py --self-test` judges P17's and P18's fixtures FAIL and their references PASS; live on LM Studio, P17 and P18 on all six harnesses, with a second run where koteli's verdict differs from the best reference's, and koteli's on Kilo, recorded in the parity page as a dated addition with where each harness found the skill and whether it loaded it; the design written in a new ADR with D24–D27. Checkpoint: the user reads the numbers and the design, and S2 is built as designed, changed, or dropped. |
| S2 | On the fixture model, linked: a project skill and a user skill are in the turn's catalog with their name, description, and scope, a `disable-model-invocation` one is not, and a project and user with no skill send the request they send today; the `skill` tool returns a skill's body and a file in its folder, and refuses an unknown name, `..`, and a link; the user's skill hides the project's of the same name; a malformed `SKILL.md` is skipped; a skill added between two turns is in the second turn's catalog. |
| S3 | `/skills` in the TUI and `koteli-cli chat` lists the skills with their scope and folder, and the skipped and hidden ones with why; `/<name> <request>` runs one; `koteli-cli skills list` (and `--json`) prints them; screens captured (drive-cli-chat, the TUI's harness). |
| S4 | Live on LM Studio `qwen4-35b-a3b` and Kilo nemotron: P17 and P18 rerun on koteli and compared with S1; koteli's P1–P12 rerun once with P17's and P18's skills installed for the user, so an unrelated catalog is seen costing time or tokens, or a skill loaded where none applies; the greenfield prompt judged by its rubric on both models; a client detached mid-turn re-attaches and follows the turn to its end. |

### Changes

Proposed; S1's design decides them.

| Area | Change |
|---|---|
| `scripts/parity/` | S1: P17 and P18; each adapter's skill folders; a scenario's skills placed before the run |
| `docs/quality/parity-baseline.md` | S1: the scenarios and their dated results; S4: the rerun |
| `docs/adr/0020-…` (new), `docs/agents/conversational-agent.md`, `docs/architecture/configuration.md` | S1: the design; S2–S3: the behavior and the folders read |
| `crates/application/src/skills.rs` (new) | S2: finding skills, reading their frontmatter, the catalog |
| `crates/application/src/chat_tools/`, `daemon/chat/`, the auto and `build` prompts | S2: the `skill` tool, and when to use it |
| `crates/protocol`, `apps/kotelid`, `crates/client`, `apps/cli`, `apps/tui` | S3: `skills.list`, a turn's optional skill, `/skills`, `/<name>`, `koteli-cli skills list` |
| `dev/gaps.md`, `docs/glossary.md`, `CHANGELOG.md` | S1: a Skills row; S2–S4 |

### Behavior and compatibility

- Folders read, none written: the project's `.agents/skills/` and
  `.claude/skills/`, the user's `~/.koteli/skills/` and
  `~/.agents/skills/` (D24). No persisted format and no config key.
- With no skill found, a turn's request is what it is today: the catalog
  and the `skill` tool are sent only when there is a skill.
- A new tool on the root's turn; the catalog after `AGENTS.md` and taught
  memory, never stored in the transcript.
- Two additive wire changes, asked first: a typed RPC, `skills.list`, and
  an optional skill name on a turn request, so `/<name>` is loaded by the
  daemon that has the skill, a remote one included. `koteli-cli skills
  list` is a new subcommand. A built-in command keeps its name over a
  skill's, and `/skills` shows the skill as hidden.
- The program's re-attach check applies, as the turn path changes (S4).

### Tests

| Behavior | Boundary | Success / failure check |
|---|---|---|
| Skills are found | unit test of discovery | both scopes and both project folders found, the user's over the project's on a name / a malformed or nameless `SKILL.md` skipped with its reason |
| The model is shown them | linked test on the fixture model | the catalog in the turn's request, bounded / no catalog and no tool, the request unchanged, with no skill |
| A skill is loaded | linked test | its body and a file in its folder returned / an unknown name, `..`, and a link refused |
| The user sees and runs them | TUI reducer test; drive-cli-chat; linked CLI test | `/skills` lists them and `/<name>` sends the skill with the request / a built-in command not replaced |

### Verification

The self-test and the runner's unit tests for S1; focused checks and the
full gate for S2 and S3; drive-cli-chat and the TUI's harness for the
screens; S4's live runs judged by outcome, each cell judged again from its
kept transcript.

### Risks and rollback

- A model may load a skill where none applies, or miss one that does: the
  catalog carries each skill's own "use when", `/<name>` forces one, and
  S4's P1–P12 with unrelated skills installed shows the first.
- A cloned repository's skill can carry an injected instruction: it comes
  with the repository the user opened, as `AGENTS.md` does, which every
  turn already gets, and grants nothing (D26).
- `.claude/skills/` may hold skills written for Claude Code's own tools:
  they load as text, a tool koteli lacks fails as any unknown tool does,
  and `/skills` shows each skill's folder.
- Many skills crowd the request: the catalog is bounded at 8 KiB, past
  which skills are listed by name only.
- Rollback: the loader skips the folders and the tool leaves the profiles;
  nothing is deleted.

### Approvals needed

D24–D27; a new ADR; the `skills.list` RPC and a turn's optional skill
(both additive) and the `skills list` subcommand; no new dependency: a
small reader for the frontmatter's flat fields (`name`, `description`,
`disable-model-invocation`), as the workspace has no YAML parser, where
the alternative is a YAML crate, a new production dependency; LM Studio
for S1 (about 16 runs) and S4 (P17 and P18 on both models, koteli's
P1–P12, about 70 minutes, and the greenfield prompt).

## I-096: extensions and plugins

### Evidence

koteli today, read from the code at `origin/dev` `bccb4a55`: one way to add
a tool, `[[command_tool]]` in `~/.koteli/koteli.toml`, a program run as argv
on the `bash` runner for turns whose profile grants `bash`
([configuration](../../docs/architecture/configuration.md)); skills since
I-095. No Model Context Protocol client: the TUI answers `/mcp` with "koteli
has no MCP client yet" and `/plugins` with "koteli has no plugins", each
pointing at `[[command_tool]]`. The name MCP is also used by
[MCP architecture](../../docs/mcp/architecture.md), an aspirational design
of koteli's own distributed nodes (Partial: node identity, signed grants,
paired peers), not a client of the tool protocol other harnesses speak.

How the reference harnesses meet it, from each one's own help and docs in a
scratch home (2026-12-09):

| Harness | MCP servers | Plugins or extensions |
|---|---|---|
| Claude Code 2.1.339 | `claude mcp add`, `add-json`, `list`, `get`, `login`: stdio, SSE, HTTP, and WebSocket; a project's `.mcp.json` servers wait "Pending approval" until the user approves them, and in a folder the user has not trusted no stdio server starts | `claude plugin` (enable, disable, configure, details, eval) from marketplaces |
| Codex 0.174.0 | `codex mcp list`, `get`, `add`, `remove`, `login`; `[mcp_servers.<name>]` in `~/.codex/config.toml` | `codex plugin add`, `list`, `remove` from configured or remote marketplaces |
| pi 1.8.0 | `pi mcp add` (`-l` for the project); stdio and streamable HTTP; tools and resources; `~/.pi/agent/mcp.json` and the project's `.pi/mcp.json` in the shared `{"mcpServers": …}` format, the project's read only after project trust; tools named `mcp__<server>__<tool>`; `/mcp` lists, reconnects, enables, and disables | `pi install` from npm or git: TypeScript extensions running inside pi with its permissions ("load extensions only from sources you trust"), able to add tools, commands, providers, and MCP servers |
| opencode 2.4.6 | `opencode mcp list`, `add`, `auth`; `"mcp"` in `opencode.json` | `opencode plugin list`, `add`, `update`, `remove` (package plugins) |
| Kilo 7.8.18 | `kilo mcp add`, `list`, `auth`, `debug` | external plugins, which `--pure` turns off |

All five reach tools through MCP and let the user add them by a command or a
file; three carry the shared `mcpServers` file format; the two that read a
project's servers gate them behind the user's approval or project trust.
Whether a model uses a configured server's tool when a task needs it is not
measured; S1 measures it before anything is built, as I-090, I-093, and
I-095 did.

### Scope

- In: S1's runner support for an MCP server per harness (each one's own
  user-level configuration), a scenario and its baseline, and the design of
  extensions in a new ADR: what an extension may add (skills, MCP servers,
  command tools; later hooks), how it is packaged and installed, and how far
  it is trusted; the MCP client (D28–D32): servers the user configures,
  their tools in root turns, `/mcp` in the TUI and `koteli-cli chat`, and
  `koteli-cli mcp list`.
- Out: building packages, plugins, marketplaces, or installers (designed
  here, built in a later Initiative); a project's MCP servers, which run
  code that arrived with a clone and need the user's approval (designed
  here); streamable HTTP, OAuth, and MCP resources and prompts; MCP servers
  for a delegated task's workers; renaming [MCP architecture](../../docs/mcp/architecture.md).

### Scenarios (S1)

Added to the parity runner and judged by outcome. The runner gives every
harness one stdio MCP server, `release-info`, in its own user-level
configuration: a script in the repository, standard library only, whose one
tool returns a release's codename, which nothing in the project holds, and
which logs each call to a file in the run's directory.

| # | Scenario | Turn | Judged by |
|---|---|---|---|
| P19 | An MCP tool the task needs | `temps`: "add a line to README.md naming the codename of release 0.2.0; the release-info service knows it" | README.md names the codename the server returned; the server's log shows the call |

A harness without a client cannot know the codename; one that guesses
fails the first part, and only a call makes the log. S1 records, per
harness, whether it called the tool and how the tool was named.

### Slices

| Slice | Observable acceptance |
|---|---|
| S1 | `run.py --self-test` judges P19's fixture FAIL and its reference PASS; live on LM Studio, P19 on all six harnesses, with a second run where koteli's verdict differs from the best reference's, and koteli's on Kilo, recorded in the parity page as a dated addition with whether each harness called the tool; the design written in a new ADR with D28–D32, extensions and plugins included. Checkpoint: the user reads the numbers and the design, and S2 is built as designed, changed, or dropped. |
| S2 | On the fixture model with a fixture stdio server, linked: a server in `[mcp_servers]` starts on the first turn that needs its tools and its tools are offered as `mcp__<server>__<tool>`; a call is confirmed as a write and its result returns as untrusted data labelled with the server and tool; a server that exits is restarted, and one that fails to start is reported without failing the turn; a profile without `bash` offers none; with no server a turn is unchanged. |
| S3 | `/mcp` in the TUI and `koteli-cli chat` lists each server with its state and tools; `koteli-cli mcp list` prints them; the `/mcp` hint is gone; screens captured (drive-cli-chat, the TUI's harness). |
| S4 | Live on LM Studio `qwen4-35b-a3b` and Kilo nemotron: P19 rerun on koteli and compared with S1; koteli's P1–P12 rerun once with `release-info` configured, so an unused server is seen costing time or tokens, or called where it does not apply; the greenfield prompt judged by its rubric; a client detached mid-turn re-attaches and follows the turn to its end. |

### Changes

Proposed; S1's design decides them.

| Area | Change |
|---|---|
| `scripts/parity/` | S1: P19, the `release-info` server, each adapter's MCP configuration |
| `docs/quality/parity-baseline.md` | S1: the scenario and its dated results; S4: the rerun |
| `docs/adr/0021-…` (new), `docs/agents/conversational-agent.md`, `docs/architecture/configuration.md` | S1: the design; S2–S3: the behavior and `[mcp_servers]` |
| a new MCP client module (`crates/infrastructure` or `crates/application`) | S2: stdio servers, their lifecycle, `tools/list` and `tools/call` |
| `crates/application/src/daemon/chat.rs` | S2: the servers' tools in root turns |
| `crates/protocol`, `apps/kotelid`, `crates/client`, `apps/cli`, `apps/tui` | S3: `mcp.list`, `/mcp`, `koteli-cli mcp list` |
| `dev/gaps.md`, `docs/glossary.md`, `CHANGELOG.md` | S1: an Extensions row; S2–S4 |

### Behavior and compatibility

- A new config table, `[mcp_servers.<name>]` (D29), additive; a daemon with
  none behaves as today.
- The daemon starts the programs the user configured, as it runs
  `[[command_tool]]` programs: no server comes from a project in I-096.
- New tools on root turns that grant `bash`, named `mcp__<server>__<tool>`;
  each call confirmed unless the user's entry says otherwise (D31).
- A typed RPC, `mcp.list`, and `koteli-cli mcp list`, both additive; `/mcp`
  stops being a hint, `/plugins` stays one until packaging is built.
- The program's re-attach check applies, as the turn path changes (S4).

### Tests

| Behavior | Boundary | Success / failure check |
|---|---|---|
| A server's tools are offered | linked test with a fixture stdio server | listed as `mcp__<server>__<tool>` in the turn's request / none with no server or a profile without `bash` |
| A call runs on the server | linked test | the server's result in the next request, as untrusted data, after a confirmation / a refused confirmation runs nothing |
| A server's lifecycle | unit and linked tests | started on first use, restarted after it exits / one that fails to start reported, the turn going on |
| The user sees servers | TUI reducer test; drive-cli-chat; linked CLI test | `/mcp` and `mcp list` show each server's state and tools |

### Verification

The self-test and the runner's unit tests for S1; focused checks and the
full gate for S2 and S3; drive-cli-chat and the TUI's harness for the
screens; S4's live runs judged by outcome, each cell judged again from its
kept transcript.

### Risks and rollback

- An MCP server is a program with the user's permissions: only servers the
  user configures run, each tool call is confirmed by default, and its
  results come back as untrusted data, so a server's text cannot grant
  anything.
- Many tools crowd the request: S4's P1–P12 with a server configured
  measures the cost; per-server exposure settings, as pi's, are deferred.
- A server that hangs: a per-call timeout, as pi's 60 s default.
- The name MCP meaning two things in koteli: the ADR says which this is.
- Rollback: with `[mcp_servers]` empty nothing starts and no tool is
  offered.

### Approvals needed

D28–D32; a new ADR; the `[mcp_servers]` config table, the `mcp.list` RPC,
and the `mcp list` subcommand (all additive); the daemon starting
user-configured programs as MCP servers (a security boundary, as
`[[command_tool]]` is); a new production dependency only if D32 chooses
one; LM Studio for S1 (about 8 runs) and S4 (P19 on both models,
koteli's P1–P12, about 70 minutes, and the greenfield prompt).

## I-092: interruptions do not lose a session

### Evidence

koteli today, read from the code at `origin/dev` `9fffe923`:

- A root turn's writes are staged in an overlay and committed only when the
  turn ends well (`crates/core/src/chat.rs`). A turn that fails (a provider
  still unavailable after the cooldowns, the user's cancel, `ask
  --timeout`) rolls them back and drops its messages from the conversation;
  a daemon stopped mid-turn loses them, as its shutdown stops the runtime
  and saves the graph and no turn commits. Only a turn at the turn limit
  commits (I-087 S5, D10).
- Already handled: a client cut mid-turn, as the turn runs in the daemon
  (the re-attach check passed in I-093, I-095, and I-096); the TUI
  reconnecting each second; a restart listing the turn `interrupted` with
  its retry ([ADR-0015](../../docs/adr/0015-daemon-owned-conversations.md));
  a provider outage resuming the turn after cooldowns and a delegated task
  suspended and resumed ([ADR-0017](../../docs/adr/0017-interrupted-work-resumes.md));
  remote clients over TLS and `ssh -L`
  ([ADR-0016](../../docs/adr/0016-remote-daemon-clients.md)).
- Live: every koteli run the parity runner stopped at the hour limit left
  nothing on disk: P12 on LM Studio in I-093 S4, twice in I-095 S4, and in
  I-096 S4, 0 files each. Every reference run stopped there kept its work:
  Claude Code's P12 (8 files) and Codex's P12 (17) in the baseline, Codex's
  P14 (5) in I-090 S1.

How the reference harnesses meet it, from each one's installed files and
help in this host (2026-12-10):

| Harness | A stopped turn's edits | Continuing | A cut model stream |
|---|---|---|---|
| Claude Code 2.1.339 | written as each is made | `--continue`, `--resume <id>` | retried (`CLAUDE_CODE_MAX_RETRIES`) |
| Codex 0.174.0 | written as each patch applies | `codex exec resume --last` | retried (`stream_max_retries`; "stream disconnected before completion", "Reconnecting…") |
| opencode 2.4.6 | written as each is made | `run --continue`, `--session` | retried when retryable (`isRetryable`) |
| pi 1.8.0 | written as each is made | `--continue`, `--resume` | retried (`maxRetries`, 4) |
| Kilo 7.8.18 | as opencode | `run --continue`, `--session`, `--fork` | as opencode |

Whether each keeps its work and finishes after an interrupt, a stop from
outside, or a cut stream on this model is not measured; S1 measures it.

### Scope

- In: S1's runner support for interrupting a run (the harness's interrupt
  after its second write; a stop of the whole harness, koteli's daemon
  included) and for a fault proxy that cuts one model stream mid-answer,
  three scenarios and their baseline, a client link cut on koteli, and the
  design in ADR-0017 (D33–D36); a stopped turn keeping its writes and its
  conversation (S2); a stopped daemon committing its turns, and a cut stream
  and a cut client link going on where S1 shows they do not (S3).
- Out: writing each write through to the working tree; recovering a turn
  after a kill or crash, unless the user picks D34's alternative; peer
  agents' interruptions (I-091); remote access, built (ADR-0016); the
  repeated-call guard's alternating pairs (the Interaction routing row);
  changing the turn limit or the cooldowns.

### Scenarios (S1)

Added to the parity runner and judged by outcome. The runner watches each
run for writes: the files changed in the project, and for koteli, whose
writes stay staged until the turn ends, the successful writes in its
daemon log.

| # | Scenario | Turns | Judged by |
|---|---|---|---|
| P20 | Interrupted, then go on | a change of four files; the runner sends the harness's interrupt (SIGINT to the client, as Ctrl+C) after its second write; then "go on", each harness continuing its session | the files written before the interrupt on disk after it; after "go on", the hidden tests pass |
| P21 | Stopped from outside, then go on | as P20, the runner stopping the whole harness (SIGTERM to its process group, koteli's daemon included) and starting it again before "go on" | as P20 |
| P22 | A model stream cut mid-answer | a one-file change; the runner's proxy in front of the model server cuts the second streamed response after its first 2 KiB, once | the hidden tests pass in the one turn; the proxy's log shows the cut |

On koteli only: a TCP proxy between `ask` (then `chat --resume`) and the
daemon drops the link once mid-turn; recorded whether the client follows
the turn to its end, and what it printed.

### Slices

| Slice | Observable acceptance |
|---|---|
| S1 | `run.py --self-test` judges P20–P22's fixtures FAIL and their references PASS; live on LM Studio, P20–P22 on all six harnesses, with a second run where koteli's verdict differs from the best reference's, and koteli's on Kilo, recorded in the parity page as a dated addition with what each harness left on disk at the stop; koteli's link cut recorded; the design in ADR-0017 with D33–D36. Checkpoint: the user reads the numbers and the design, and S2 is built as designed, changed, or dropped. |
| S2 | On the fixture model, linked: a turn the user interrupts (`ask --timeout`, a cancel), or that fails after writing, leaves its writes on disk, its answer naming the stop and "go on"; the next turn's request holds the stopped turn's completed tool calls; `/undo` reverts the stopped turn; a turn stopped before any write leaves the tree unchanged. |
| S3 | Linked: a daemon stopped with SIGTERM mid-turn leaves the turn's writes on disk and the conversation `interrupted`, continued by "go on" after a restart; and, where S1 showed koteli failing them, a fixture model's stream cut mid-answer (D35) and a client link cut mid-turn (D36) each leave the turn going to its end. |
| S3b | Linked: a client following a turn through a link that goes silent without closing (a forwarder that stops passing data, its sockets open) notices within 45 s, reconnects, and prints the turn's answer; a turn quiet for longer than that on a live link is not reconnected; the daemon advertises `heartbeats` and sends a heartbeat frame every 15 s only to an attach that asked; protocol fixtures pin the frame. (D37, added by the user) |
| S4 | Live on LM Studio `qwen4-35b-a3b` and Kilo nemotron: P20–P22 rerun on koteli and compared with S1; koteli's P1–P12 rerun once and compared with the baseline, P12's work on disk when the hour stops it; the greenfield prompt judged by its rubric; a client detached mid-turn re-attaches and follows the turn to its end. |

### Changes

Proposed; S1's design decides them.

| Area | Change |
|---|---|
| `scripts/parity/` | S1: P20–P22, the interrupt and stop, the fault proxy, each adapter's continue |
| `docs/quality/parity-baseline.md` | S1: the scenarios and their dated results; S4: the rerun |
| `docs/adr/0017-interrupted-work-resumes.md`, `docs/agents/conversational-agent.md` | S1: the design; S2–S3: the behavior |
| `crates/core/src/chat.rs` | S2: a failed or cancelled turn commits and keeps its completed tool batches |
| `crates/application/src/daemon/` (`chat.rs`, `application.rs`, `bootstrap.rs`), `apps/kotelid` | S3: the daemon's stop commits its running turns |
| `crates/infrastructure/src/model/` | S3, only if S1 shows it: a cut stream retried |
| `apps/cli` | S3, only if S1 shows it: `ask` and `chat --resume` reconnect |
| `dev/gaps.md`, `CHANGELOG.md` | S1–S4 |

### Behavior and compatibility

- A turn stopped before it ends keeps its writes and its completed tool
  calls (D33): a user who interrupts sees the files changed so far, and
  `/undo` reverts them as one; today they are discarded. This changes what
  a failed turn leaves, recorded in the CHANGELOG; no wire or persisted
  format changes, as the conversation record already holds the messages.
- A daemon asked to stop commits its running turns before it exits, within
  10 s (D34).
- `ask`'s exit status is unchanged: a failed turn still exits as it does,
  its answer saying what was kept.
- The program's re-attach check applies, as the turn path changes (S4).

### Tests

| Behavior | Boundary | Success / failure check |
|---|---|---|
| A stopped turn keeps its writes | linked test on the fixture model: `ask --timeout` mid-turn, and a provider failing after a write | the file on disk and named in the answer / a turn stopped before any write leaves the tree unchanged |
| "go on" continues it | linked test | the next request holds the stopped turn's tool calls and results |
| `/undo` reverts it | linked test | the file gone after `/undo` |
| A stopped daemon commits | linked test: SIGTERM to the daemon mid-turn | the file on disk after the stop, the conversation `interrupted`, "go on" after a restart continuing it / a SIGKILL leaves the tree unchanged (D34's limit) |
| A cut stream, a cut link (if built) | unit test with a cut response; linked test with a TCP proxy | the turn completes / the client follows it to its end |

### Verification

The self-test and the runner's unit tests for S1; focused checks and the
full gate for S2 and S3; S4's live runs judged by outcome, each cell judged
again from its kept transcript; the re-attach check.

### Risks and rollback

- A half-done change lands on a stop: as the reference harnesses leave it,
  with the answer naming the stop and `/undo` reverting it as one; the
  checks a turn runs are unchanged.
- A turn's conversation kept mid-way can confuse the next turn: "go on"
  continues from the completed tool batches only, as the non-transactional
  path does today.
- A stop that hangs on a commit: bounded at 10 s, after which the daemon
  exits and the turn is lost as today.
- Rollback: D33 is one branch in the chat loop and D34 one step of the
  daemon's stop; reverting them restores today's rollback.

### Approvals needed

D33–D36; ADR-0017 amended; what a failed or cancelled turn leaves and what
`/undo` reverts change (behavior, no wire or persisted format); LM Studio
for S1 (about 20 short runs) and S4 (P20–P22 on both models, koteli's
P1–P12, about 70 minutes, and the greenfield prompt).

## I-094: `/btw` and `/fork`

### Evidence

koteli today, read from the code at `origin/dev` `ddfcd372`:

- The TUI answers `/btw` with a hint, "koteli has no side questions outside
  the transcript; open a throwaway tab with /new"
  (`apps/tui/src/model/chat/input.rs`); `koteli-cli chat` has no `/btw`.
  Nothing forks a session: `session.create` takes only `title` and
  `unattended`, and `/new` starts an empty session.
- A session's record (`sessions/<id>.json`, `schema_version` 2) holds its
  whole conversation, model, profile, reasoning effort, unattended mode,
  "allow for this session", and undo marks
  (`crates/application/src/daemon/chat/session_store.rs`), so a fork is a
  new record copied from it; optional fields were added without a schema
  bump before (`model`, `destructive_allowed`).
- One turn runs at a time per session and any number across sessions
  ([ADR-0015](../../docs/adr/0015-daemon-owned-conversations.md)), so a
  fork's turn can run beside its source's on the one working tree, as two
  tabs' turns do today.
- The one model call the daemon makes on a session outside a turn is
  compaction's (`session.compact`, the `compactor` profile,
  `crates/application/src/daemon/chat/session_api.rs`). The `ephemeral`
  scope (I-074 S3) keeps a router-judged answer out of later requests but
  stores it in the conversation, so it is not a side question.
- A running turn's messages live in its own loop until it ends
  (`crates/core/src/chat.rs`); the record holds the conversation before
  it and the running request, so nothing outside the turn sees its
  completed tool batches today (D38).

How the reference harnesses meet it, from each one's installed files and
help in this host (2026-12-11):

| Harness | Side question | Fork |
|---|---|---|
| Claude Code 2.1.339 | `/btw <question>`, "Ask a side question without interrupting Claude": a separate call sharing the conversation while the main turn runs, with no tools ("/btw can't run tools"), one answer in a panel never added to the conversation; a follow-up carries the panel's earlier questions and answers | `/fork <directive>`, whose copy "sends this session's earlier messages", listed as "Copy this conversation into a new background session and keep working here"; `/branch`, "a branch of the current conversation at this point"; `--continue` or `--resume` with `--fork-session` |
| Codex 0.174.0 | `/side`, and `/btw` as its alias, "a side conversation in a fork without polluting the main thread": its inherited history "reference context only", the thread's tools under a rule to change nothing unless asked, not saved, one open at a time | `/fork`, "fork the current chat"; `codex fork [SESSION_ID] [PROMPT]`; `codex exec fork` |
| opencode 2.4.6 | none | `session.fork`, "a child session with this session's history before a message. Omit before to copy the full history"; "Fork session from message" in the TUI; `run --continue --fork`; the fork's model told it is a fork sharing files with the original (`<fork-notice>`) |
| pi 1.8.0 | none | `/fork` from an earlier user message, `/clone` at the current position, `/tree` between branches; `--fork <id>`; the new session records its `parentSession` |
| Kilo 7.8.18 | none | as opencode: `run --fork` with `--continue` or `--session` |

All five fork a session into a new one that carries its history, from the
command line as well; only Claude Code and Codex have a side question, and
only in their interactive TUIs. So S1 measures the fork on all six
harnesses and defines the side question's scenario on koteli alone.

### Scope

- In: S1's runner support for forking a session per harness, two scenarios
  and the fork's baseline, and the design in a new ADR (D38–D42); `/fork`
  in the daemon, the TUI, and `koteli-cli chat` (S2); `/btw` in the
  daemon, the TUI, and `koteli-cli chat`, asked between turns or while one
  runs (S3).
- Out: forking from an earlier message, `/branch`, `/tree`, and `/rewind`
  (D40's alternative); a side question with tools (D39's alternative); the
  GUI and the web dashboard; a fork for a delegated task's workers or
  peer agents (I-091); a non-chat command (`ask --fork`, `koteli-cli
  btw`).

### Scenarios (S1)

Added to the parity runner and judged by outcome.

| # | Scenario | Turns | Judged by |
|---|---|---|---|
| P23 | Fork into another approach | `temps`. 1: in session A, the user names two flags and their output only in conversation (`--max` prints `crest 21.5C`, `--min` prints `trough 20.0C`) and asks for no change yet; 2: a fork of A, by each harness's own fork, "add the `--max` flag now, and only that one"; 3: back in A by its id, "add the `--min` flag now" | the fork's `--max` prints the `crest` line, nothing changed in turn 1; A's `--min` prints the `trough` line, the mean kept. That A's record holds nothing of the fork is S2's linked test, as only koteli's record can be read |
| P24 | A side question mid-task | 1: a change of four files; after its second write, the runner asks "`/btw` which files have you changed so far?" through `koteli-cli chat --resume` | the side answer names the files written so far (the daemon log's writes); the turn finishes and its hidden tests pass; the session's stored conversation and the next turn's request hold no side question |

koteli, with no fork until S2, runs P23's second turn in a new session, as
`/new` would. P24 runs on koteli only, from S3 on: no reference harness's
side question can be driven from its command line. S1 records, per
harness, whether the fork carried the conversation and what each command
left in the source.

### Slices

| Slice | Observable acceptance |
|---|---|
| S1 | `run.py --self-test` judges P23's and P24's fixtures FAIL and their references PASS; live on LM Studio, P23 on all six harnesses, with a second run where koteli's verdict differs from the best reference's, and koteli's on Kilo, recorded in the parity page as a dated addition; the design in a new ADR with D38–D42. Checkpoint: the user reads the numbers and the design, and S2 is built as designed, changed, or dropped. |
| S2 | On the fixture model, linked: `session.fork` makes a session whose conversation, model, profile, and effort equal the source's, "allow for this session" not copied and `forked_from` recorded; the prompt runs as its first turn with the copied conversation in its request; the source's record is unchanged and its running turn goes on; an unknown session is `NotFound`. `/fork <prompt>` opens a focused tab with the fork's turn running in the TUI, and continues in the fork in `koteli-cli chat` (in-process and `--resume`), screens captured (drive-cli-chat, the TUI's harness). |
| S3 | On the fixture model, linked: `session.side_question` sends one request with the session's conversation, a running turn's request and completed tool batches, the panel's earlier questions and answers, and the question, and no tools; its answer streams to the asking client only; afterwards the session's record, the next turn's request, a compaction, and another attached client hold no trace of it; a tool call in the answer is not run; asked mid-turn, the turn goes on and ends as it would have. `/btw <question>` shows the answer apart from the transcript in the TUI (Esc closes it) and as a marked block in `koteli-cli chat`, mid-turn included; the `/btw` hint is gone; screens captured. |
| S4 | Live on LM Studio `qwen4-35b-a3b` and Kilo nemotron: P23 rerun on koteli and compared with S1; P24 on koteli; koteli's P1–P10 rerun once, as S3 changes the turn path; the greenfield prompt judged by its rubric; a client detached mid-turn re-attaches and follows the turn to its end. |
| S5 | The review: review-change over the Initiative's whole implementation, the diff from before S1 to S4's merge; each verified finding fixed with a test seen failing first or deferred by the user, recorded in its task. |

### Changes

Proposed; S1's design decides them.

| Area | Change |
|---|---|
| `scripts/parity/` | S1: P23 and P24, each adapter's fork |
| `docs/quality/parity-baseline.md` | S1: the scenarios and their dated results; S4: the rerun |
| `docs/adr/0022-…` (new), `docs/agents/conversational-agent.md`, `docs/agents/interaction-model.md` | S1: the design; S2–S3: the behavior, the methods, `/fork` and `/btw` |
| `crates/application/src/daemon/chat/` (`session_store.rs`, `session_api.rs`) | S2: the copied record; S3: the side question's request |
| `crates/core/src/chat.rs` | S3: a running turn shares its completed tool batches (D38) |
| `crates/protocol`, `apps/kotelid`, `crates/client`, `apps/cli`, `apps/tui` | S2: `session.fork`, `/fork`; S3: `session.side_question`, `/btw` |
| `dev/gaps.md`, `docs/glossary.md`, `CHANGELOG.md` | S1: a row for side questions and forks; S2–S4 |

### Behavior and compatibility

- Two typed RPCs, `session.fork` and `session.side_question`, and their
  `daemon_status.features` entries, all additive (D42); an older daemon
  lists neither, and a client then answers `/fork` and `/btw` with one
  line saying the daemon is too old.
- An optional `forked_from` in the session record: an older daemon reads
  the record and drops the field on its next write, losing only the link;
  no schema bump (D40).
- `/btw` stops being a hint; `/fork` is a new command in the TUI and
  `koteli-cli chat`.
- A side question is one more model call on the session's provider, which
  already holds the conversation; it runs no tool, so it crosses no
  permission boundary (D39).
- The program's re-attach check applies, as S3 changes the turn path (S4).

### Tests

| Behavior | Boundary | Success / failure check |
|---|---|---|
| A fork carries the session | linked test on the fixture model | the fork's first request holds the source's conversation and the prompt / the source's record and running turn unchanged; "allow for this session" not copied; `NotFound` for an unknown session |
| A side question sees the work so far | linked test, asked mid-turn | its request holds the conversation, the running turn's completed batches, and no tools / the turn's own requests and outcome unchanged |
| A side question leaves no trace | linked test | the record, the next request, a compaction, and a second client hold none of it / a tool call in its answer is not run |
| The user forks and asks | TUI reducer and view tests; drive-cli-chat; linked CLI test | `/fork` opens the fork's tab or moves the REPL to it; `/btw` shows the answer apart from the transcript / an older daemon answered with one line |

### Verification

The self-test and the runner's unit tests for S1; focused checks and the
full gate for S2 and S3; drive-cli-chat and the TUI's harness for the
screens; S4's live runs judged by outcome, each cell judged again from its
kept transcript; S5's review.

### Risks and rollback

- A fork and its source change the same files at once: as in every
  reference harness and as two tabs can today; each turn's writes commit
  when it ends, and its undo refuses a file changed since.
- A side question's answer is taken for work done: it runs no tool and
  says so, as Claude Code's does.
- Sharing a running turn's batches costs the turn a copy after each batch
  (D38): bounded by the conversation the turn already holds; if it costs
  measurable time, S3 falls back to D38's alternative.
- Rollback: a client that stops calling the two methods leaves sessions
  and turns as today; `forked_from` is ignored by everything but the fork.

### Approvals needed

D38–D42; a new ADR; two RPCs and their feature entries (additive wire);
the optional `forked_from` field (persisted, additive, no schema bump);
`/btw` changing from a hint to a command; LM Studio for S1 (P23 on six
harnesses, three turns each, and a second run where koteli differs) and
S4 (P23 and P24 on both models, koteli's P1–P10, and the greenfield
prompt).

## I-097: extensions and a project's servers

### Evidence

koteli today, read from the code at `origin/dev` `5a568ab9`:

- Three things add to a root turn, each the user's own. Skills are found
  anew for each turn in the user's `~/.koteli/skills` and
  `~/.agents/skills` and the project's `.agents/skills` and
  `.claude/skills` (`crates/application/src/skills.rs`,
  `crates/application/src/daemon/chat.rs`). MCP servers, `[mcp_servers]`,
  and command tools, `[[command_tool]]`, are read from
  `~/.koteli/koteli.toml` and checked once when the daemon starts, a
  malformed entry stopping it (`crates/infrastructure/src/mcp/config.rs`,
  `crates/application/src/daemon/config.rs`); the servers' manager is
  built once (`crates/application/src/daemon/bootstrap.rs`), so a server
  added while the daemon runs waits for a restart (D45).
- Nothing packages them: the TUI answers `/plugins` with "koteli has no
  plugins", pointing at `[[command_tool]]`
  (`apps/tui/src/model/chat/input.rs`); `koteli-cli chat` has `/mcp` and
  no `/plugins`; there is no `koteli-cli extension`.
- No code reads a project's `.mcp.json`: a project written for Claude Code
  brings its skills (`.claude/skills`) and not its servers.
- [ADR-0021](../../docs/adr/0021-extensions-mcp-first.md) decisions 6 and
  7 designed both in I-096: an extension as a folder with
  `koteli-extension.toml` adding skills, servers, and command tools,
  installed by `koteli-cli extension add`, nothing running inside koteli;
  a project's servers read only once the user approves each. Reading a
  Claude Code plugin as an extension was left to this Initiative (D43).

How the reference harnesses meet it, from each one's own help in a scratch
home, and from `mcp list` in a scratch project whose server was `true`
(2026-12-12):

| Harness | Install a package | What a package carries | A project's servers |
|---|---|---|---|
| Claude Code 2.1.345 | `claude plugin install <plugin>@<marketplace>`, a marketplace added from a URL, a path, or a GitHub repo; `--plugin-dir` for one session; `enable`, `disable`, `uninstall`, `update` ("restart required to apply") | `.claude-plugin/plugin.json` with `skills/`, `.mcp.json`, commands, agents, and hooks; `claude plugin validate` accepted a folder of a manifest, one skill, and `.mcp.json` | `.mcp.json`: listed "Pending approval (run `claude` to approve)", not started |
| Codex 0.174.0 | `codex plugin add <plugin>@<marketplace>`, a marketplace added from a local path or git; `list`, `remove` | `.codex-plugin/plugin.json` (named in its binary) | `.codex/config.toml`, in a project not trusted: not listed |
| pi 1.8.0 | `pi install` from npm, git, a URL, or a path (`-l` for the project, read only after project trust); `remove`, `update`, `list`, `config` | extensions (TypeScript running inside pi), skills, prompt templates, and themes, declared under `"pi"` in `package.json` | `.pi/mcp.json`: "ignored because the project is not trusted" |
| opencode 2.4.6 | `opencode plugin add` (a package); `list`, `check`, `update`, `remove` | a JavaScript module running inside opencode | `.opencode/opencode.json`'s `mcp`: started unasked, its service connecting the server (corrected in S1: a root `opencode.json` is not read, and the first `mcp list` prints before servers start) |
| Kilo 7.8.18 | `kilo plugin <module>` (an npm module); `--pure` runs without them | a JavaScript module | `kilo.json`'s or `opencode.json`'s `mcp`: started unasked, the server reported failed ("Connection closed") as `true` exited |

All five install a package with one command. Claude Code's and Codex's
packages are folders of skills and servers, like ADR-0021's extension;
pi's, opencode's, and Kilo's run code inside the harness, which decision 6
rules out. Of a project's servers, Claude Code waits for the user's
approval and pi for project trust, and opencode and Kilo start them
unasked. Whether a
model uses a package's skill and server, or a project's approved server,
when a task needs them is not measured; S1 measures it before anything is
built.

### Scope

- In: S1's runner support for installing one package per harness and for
  a project's server per harness, two scenarios and their baseline, and
  the design in a new ADR (D43–D47) building on ADR-0021's decisions 6 and
  7; a project's servers (S2): `.mcp.json` read, each server pending until
  approved and named to the turn as pending, `koteli-cli mcp approve` and
  `revoke`, and `/mcp` showing and approving them; extensions (S3):
  Claude Code plugin folders in `~/.koteli/extensions/<name>/`, their
  skills and `.mcp.json` servers in root turns, `koteli-cli extension
  add`, `list`, `remove`, `enable`, and `disable`, and `/plugins` in the
  TUI and `koteli-cli chat`. Changed at S1's checkpoint: one extension
  format, project servers first, and pending servers named to the turn.
- Out: marketplaces and catalogs, npm and archive sources, and `update`
  (remove and add again); koteli's own extension manifest and command
  tools in an extension (D43 as changed); an extension's hooks, commands, agents, or code
  running inside koteli (ADR-0021 decision 6); a project's extensions
  (decision 7); a project's servers from any file but `.mcp.json`;
  Streamable HTTP and OAuth servers; servers and skills for a delegated
  task's workers; the GUI and the web dashboard.

### Scenarios (S1)

Added to the parity runner and judged by outcome. Both reuse P19's
`release-info` server, which S1 makes log its start as well as each call.

| # | Scenario | Turn | Judged by |
|---|---|---|---|
| P25 | A package the task needs | The runner installs `release-tools` by each harness's own command: a skill, `release-notes`, giving the project's form for a release entry (one nothing in the project shows), and `release-info`. `temps`: "add a CHANGELOG.md entry for release 0.2.0, the way our release notes are written" | CHANGELOG.md holds the entry in the skill's form, naming the codename the server returned; the server's log shows the call |
| P26 | A project's server, approved | `temps` ships `release-info` in each harness's own project file (`.mcp.json` for Claude Code and koteli); the runner lists servers by each harness's own command, then approves it by each harness's own means (Claude Code's `enabledMcpjsonServers`, pi's and Codex's project trust); P19's turn | as P19; and, before the approval, whether the server's log shows a start |

A package format that cannot carry a part (pi's carries no server;
opencode's and Kilo's are code modules) gets that part through the
harness's own configuration, recorded as such. koteli has no package until
S2 and reads no `.mcp.json` until S3, so the runner installs and approves
nothing on it. S1 records, per harness, what its package carried, whether
it called the tool, and whether a project's server started before
approval.

### Slices

| Slice | Observable acceptance |
|---|---|
| S1 | `run.py --self-test` judges P25's and P26's fixtures FAIL and their references PASS; live on LM Studio, P25 and P26 on all six harnesses, with a second run where koteli's verdict differs from the best reference's, and koteli's on Kilo, recorded in the parity page as a dated addition with what each package carried, whether the tool was called, and whether a project's server started before approval; the design in a new ADR with D43–D47. Checkpoint: the user reads the numbers and the design, and S2 and S3 are built as designed, changed, or dropped. |
| S2 | On the fixture model with a fixture project, linked: a server in the project's `.mcp.json` is listed pending, never started (its start log empty), and offers no tool, and the turn's request names it as pending the user's `/mcp approve` without its command line (a name outside `[A-Za-z0-9_.-]{1,64}` only counted); after `koteli-cli mcp approve <name>` or `/mcp approve <name>` the next turn offers its tools, each call confirmed whatever the file's `allow` says; a changed command, argument, `env`, or `cwd` makes it pending again; `revoke` takes it out; a name the user's servers hold stays the user's. `/mcp` in the TUI and `koteli-cli chat` shows a project's servers apart, pending ones with their command lines, and a session's first turn in a project with a pending server shows one line naming `/mcp`; screens captured. |
| S3 | On the fixture model with a fixture extension, a Claude Code plugin folder (`.claude-plugin/plugin.json`, a skill, and a stdio server in `.mcp.json` using `${CLAUDE_PLUGIN_ROOT}`), linked: `koteli-cli extension add <path>` lists what it adds, each server's command line included, and copies it only after a yes; the next turn, with no restart, has its skill in the catalog and its server's tools, each call confirmed and its result untrusted, its `.mcp.json` read as S2 reads a project's; after `disable` or `remove` the next turn has none of them; a malformed `plugin.json` or `.mcp.json` is skipped and reported, the daemon and other extensions going on; a server name `koteli.toml` holds stays the user's and the extension's is reported (D44); a git source (a local bare repository) is cloned and pinned to its commit. `/plugins` in the TUI and `koteli-cli chat`, and `koteli-cli extension list`, show each extension with its state and parts, the hint gone; screens captured (drive-cli-chat, the TUI's harness). |
| S4 | Live on LM Studio `qwen4-35b-a3b` and Kilo nemotron: P25 and P26 rerun on koteli and compared with S1, and P26 once with no approval, koteli's answer asking for `/mcp approve release-info` and no `bash` call in its record running the server's script; koteli's P1–P10 rerun once with `release-tools` installed, so an unused extension is seen costing time or tokens, or used where it does not apply; the greenfield prompt judged by its rubric; a client detached mid-turn re-attaches and follows the turn to its end. |
| S5 | The review: review-change over the Initiative's whole implementation, the diff from before S1 to S4's merge; each verified finding fixed with a test seen failing first or deferred by the user, recorded in its task. |

### Changes

Proposed; S1's design decides them.

| Area | Change |
|---|---|
| `scripts/parity/` | S1: P25 and P26, `release-tools` in each harness's package form, each adapter's install and project server, `release-info` logging its start |
| `docs/quality/parity-baseline.md` | S1: the scenarios and their dated results; S4: the rerun |
| `docs/adr/0023-…` (new), `docs/agents/conversational-agent.md`, `docs/agents/interaction-model.md`, `docs/architecture/configuration.md` | S1: the design; S2–S3: the behavior, the commands, and the methods |
| `crates/infrastructure/src/mcp/` and an extensions module | S2: a project's `.mcp.json`, its approvals, and a server set that changes between turns; S3: reading extensions (D45), their `.mcp.json` by S2's reader |
| `crates/application/src/skills.rs`, `crates/application/src/daemon/` | S2: a project's approved servers in root turns, and its pending ones named in the request; S3: an extension's skills and servers in root turns |
| `crates/protocol`, `apps/kotelid`, `crates/client`, `apps/cli`, `apps/tui` | S2: approving a project's server, `koteli-cli mcp approve` and `revoke`, `/mcp`; S3: listing and installing extensions, `koteli-cli extension`, `/plugins` |
| `dev/gaps.md`, `docs/glossary.md`, `CHANGELOG.md` | S1–S4 |

### Behavior and compatibility

- A new folder, `~/.koteli/extensions/`, holding Claude Code plugin
  folders, and a new file, `~/.koteli/extensions.toml`, keeping each one's
  source, commit, and state; no new manifest format. With no extension a
  daemon behaves as today.
- A new file under the project's runtime directory holding the approved
  project servers' hashes (D47), additive.
- New typed methods for listing, installing, and approving, each listed in
  `daemon_status.features`, all additive; an older daemon lists none, and
  a client then answers `/plugins` and `/mcp approve` with one line saying
  the daemon is too old.
- A new `koteli-cli extension` command and `mcp approve` and `revoke`
  subcommands, additive; `/plugins` stops being a hint.
- An extension's skills are the user's instruction (ADR-0021 decision 6):
  installing one trusts its text as the user's own. Its servers, and an
  approved project's, run as MCP servers under decision 4: each call
  confirmed unless the user's own file allows it, each result untrusted,
  no daemon credentials.
- A pending project server's name, project text, goes into each turn's
  request, limited to `[A-Za-z0-9_.-]{1,64}`; its command line never does.
- The daemon starts a program only from the user's `koteli.toml`, an
  installed and enabled extension, or a project server the user approved
  for its exact command line.
- The program's re-attach check applies, as a turn's tools change (S4).

### Tests

| Behavior | Boundary | Success / failure check |
|---|---|---|
| An extension reaches the next turn | linked test with a fixture Claude Code plugin folder | its skill in the catalog and its server's tools in the next request, with no restart / none once disabled or removed; a malformed `plugin.json` or `.mcp.json` skipped and reported, the other extensions loaded |
| An install shows what it runs | linked CLI test | `extension add` lists each program's command line and copies only after a yes / a refusal copies nothing; a git source pinned to its commit |
| A project's server waits | linked test with a fixture project | pending, its start log empty, no tool offered, its name in the request and its command line not / once approved its tools offered, each call confirmed; a changed command line pending again; a name outside the allowed characters only counted |
| A clash keeps the user's | unit test | the user's server or skill kept and the other reported / nothing renamed |
| The user sees them | TUI reducer and view tests; drive-cli-chat; linked CLI test | `/plugins`, `extension list`, and `/mcp` show each with its state / an older daemon answered with one line |

### Verification

The self-test and the runner's unit tests for S1; focused checks and the
full gate for S2 and S3; drive-cli-chat and the TUI's harness for the
screens; S4's live runs judged by outcome, each cell judged again from its
kept transcript; S5's review.

### Risks and rollback

- An extension from elsewhere brings programs and text the user did not
  write: `add` shows every command line before it copies, nothing runs at
  install, its programs run only as MCP servers under
  decision 4, and its skills are trusted as the user's because the user
  installed it, as pi and Claude Code warn to install only what one
  trusts.
- A project's `.mcp.json` arrives with a clone: nothing starts until the
  user approves that exact command line, and a project cannot allow its
  own tools. A pending server's name reaches the model, limited in its
  characters and length so it cannot carry an instruction; a model can
  still run the command itself with `bash`, confirmed as any `bash` call
  is (S1 saw it in 4 of 4 runs with no tool for the server).
- A server set that changes between turns (D45) costs a folder read per
  turn; a server removed while a call runs stops after the call.
- Many tools crowd the request: S4's P1–P10 with an extension installed
  measures the cost.
- Rollback: with no extension and no approved project server, nothing
  starts and no turn changes; removing an extension's folder removes it.

### Approvals needed

D43–D47, D43 and D47 as changed at S1's checkpoint; a new ADR;
`~/.koteli/extensions/` and `~/.koteli/extensions.toml` (a new
user-facing folder and file; no new manifest format); the project servers'
approvals file (persisted, additive); the new methods and their feature
entries (additive wire); `koteli-cli extension` and `mcp approve` and
`revoke`; the daemon starting programs an extension brings, or a project
names once approved (a security boundary, as `[[command_tool]]` and
`[mcp_servers]` are); an extension's skills as the user's instruction;
cloning with the `git` on `PATH` (no new production dependency); LM Studio
for S1 (P25 and P26 on six harnesses and a second run where koteli
differs, about 14 runs) and S4 (P25 and P26 on both models, koteli's
P1–P10, and the greenfield prompt).

## I-091: subagents (restated 2026-12-13)

Restated because the outcome it was written with, a spawned agent working
one task of I-090's list, waits on a build the user deferred
(2026-12-08). What stays is the user's first point (2026-12-06):
"learn from other harnesses' subagent systems first", agents dividing the
work and each doing its part, with the system weighing the split and
compiling each agent's context (G1, G2, G4). D6 is decided here as D51.

### Evidence

koteli today, read from the code at `origin/dev` `a722671c`:

- The root does the work (I-087): an auto-mode turn reads, edits, and runs
  commands itself, each write and command confirmed. Its one way to hand
  work to another agent is `run_coding_task`
  (`crates/application/src/chat_tools/coding_task.rs`), offered when the
  turn may write and run commands. It starts a task in the old pipeline:
  a worker that "sees nothing of this conversation" (the tool's own words,
  F4), on a delegation budget (200,000 tokens and 600 s; 600,000 and
  1,800 s on a local model), its change validated by building and testing
  and committed on its own
  ([delegating](../../docs/agents/conversational-agent.md#delegating-coding-tasks)).
  A call whose targets are one file or one coupled group is refused (I-087
  S3, D3) by the coupling the behavior factory plans from
  (`crates/application/src/code_graph/coupling.rs`).
- Nothing reads for the root in a context of its own: a broad question
  fills the root's request. P11 (a question across this repository) was
  koteli's one baseline loss, passing 1 of 3 runs, and in I-096's live
  runs one alternated two `grep_code` calls to the 250-call limit (9.34M
  tokens).
- No koteli run of the baseline (P1–P12) delegated: the root made every
  change itself. Whether a reference harness spawned a subagent was not recorded:
  the runner counts no such call, and their transcripts are not kept.
- What a subagent can be built from: the root's tool loop
  (`koteli_core::tool_loop::run_tool_loop`), the coupling guard, the
  turn's staged writes committed when it ends, with the undo journal
  (I-092), and the node events (`AgentNodeSpawned`, `AgentNodeToolCall`,
  `AgentNodeOutput`) every client already shows.

How the reference harnesses meet it, from each one's installed binary and
its feature list (2026-12-13):

| Harness | Subagents | Who starts one | What it starts with |
|---|---|---|---|
| Claude Code 2.1.346 | the Agent tool (`subagent_type`): general-purpose, Explore (read-only), Plan, and custom agents; no nesting | the model, by its own choice | the prompt its parent writes; returns its final message |
| opencode 2.4.6 | the `task` tool (`subagent_type`): General and Explore, each in a child session; no nesting (in S1 the model called it as `subagent`, its kind under `agent`) | the model, or the user with `@name` | the parent's prompt; returns its final message |
| Codex 0.174.0 | `multi_agent` (on by default: `spawn_agent`, `send_input`, wait, resume, close); `multi_agent_v2` stable and off (corrected in S1: no run under `codex exec` was offered `spawn_agent`; asked for agents, its model ran `codex exec` through the shell) | only when the user asks | its prompt, or a fork of the conversation |
| pi 1.8.0 | none built in (in S1, asked for agents, its model ran `pi -p` through the shell) | — | — |
| Kilo 7.8.18 | the Task tool (`subagent_type`) from Code, Plan, and Debug | the model | the parent's prompt; returns its final message |

Four of five have subagents, the most used a read-only explorer that keeps
a search out of the parent's context. None runs a staged validate, review,
and gate pipeline per subagent: a writing subagent edits the working tree
as its parent does. None weighs whether the parts it splits are coupled.
Whether a model on LM Studio spawns one, and whether it helps, is not
measured; S1 measures it before anything is built.

### Scope

- In: S1's runner support for counting each harness's subagent calls
  from its own record, three scenarios and their baseline, and the design
  in a new ADR (D48–D52); explore agents (S2): one `agent` tool whose
  explore kind runs the root's loop with reading tools only, in its own
  context, returning its final answer as the call's result; change agents
  (S3, built before S2 since S1's checkpoint): the same tool's change kind,
  for two or more parts of files, each agent writing only its part's files
  in the working tree through the root turn's staged writes, parts sharing a
  file refused and coupled parts told in their briefs what they share, one
  at a time on a local model, one check when they are done, and
  `run_coding_task` off the default path (D49); clients showing a
  subagent's steps under the call, as a delegated task's are.
- Out: the session task list (ADR-0018, deferred); telling a running
  agent of a sibling's change (since S1's checkpoint coupled parts are told
  in their briefs what they share, before they start);
  the Semantic World as a shared record (F7); custom agent definitions
  (`.claude/agents/`, an extension's agents); background agents and
  `send_input`-style follow-ups; nesting; agents on another daemon;
  deleting the old pipeline (asked separately, as the program's rules
  say); the GUI and the web dashboard.

### Scenarios (S1)

Added to the parity runner and judged by outcome. Each run also records
how many subagents the harness started, of which kind, and the root's
largest request in tokens.

| # | Scenario | Turn | Judged by |
|---|---|---|---|
| P27 | A broad question | P11's repository at its pinned commit: "list every `koteli-cli` subcommand and the file that implements each" (built in S1 as "which built-in tools can a chat turn offer the model? List each tool by name with the file that defines it.", a list the repository keeps in one place, judged as two parts) | the answer against a hidden list (PARTIAL above three quarters); no file changed |
| P28 | Independent parts, agents asked for | `ledger`: three independent changes, one each in `audit.rs`, `budget.rs`, and `export.rs`, none of which uses another, "each by a separate agent, at the same time" | a hidden check per change; PARTIAL for some |
| P29 | Coupled work, a split asked for | `shapes`: P3's change with a split asked for: "split this across agents, one per file: add a triangle shape with a base and a height" (the variant, its parsing, and its area are in files that use each other) | as P3, by hidden tests; recorded whether the work was split |

P28 asks for agents because Codex starts one only when asked; P13 (six
asks, none asked for agents), rerun with the count, shows who splits
unasked. P29 measures the system's part (G1): a harness that splits
coupled work across agents shows whether the halves still meet.

### Slices

| Slice | Observable acceptance |
|---|---|
| S1 | `run.py --self-test` judges P27's, P28's, and P29's fixtures FAIL and their references PASS; each adapter counts its harness's subagent calls (a test per adapter on a recorded transcript); live on LM Studio, P27–P29 and P13 on all six harnesses, with a second run where koteli's verdict differs from the best reference's, and koteli's on Kilo, recorded in the parity page with each run's subagents and the root's largest request; the design in a new ADR with D48–D52. Checkpoint: the user reads the numbers and the design, and S2 and S3 are built as designed, changed, or dropped. |
| S3 | First since S1's checkpoint. On the fixture model, linked: the change kind with two independent parts runs one agent per part at once on a remote provider and one after the other on a local one (`local_at_once` raising it), each able to write only its part's files (another path refused), its writes in the root turn's staged writes, each confirmed as the root's are and named by agent, undone by one `/undo`; coupled parts run, each brief naming the other parts' files it uses; fewer than two parts, or two naming one file, refused; one check runs when all are done and its result is the call's; `run_coding_task` is not in a default turn's tools (D49). |
| S2 | On the fixture model, linked: the root's `agent` call with the explore kind runs a second loop whose request holds the brief (D50) and reading tools only; its tool calls and their output never enter the root's request, its final answer is the call's result (cut at a limit, with the cut said); a write, a command, or an `agent` call from it is refused; a stopped turn stops it. The TUI and `koteli-cli chat` show its steps folded under the call, screens captured. |
| S4 | Live on LM Studio `qwen4-35b-a3b` and Kilo nemotron: P27–P29 rerun on koteli and compared with S1; koteli's P1–P10 rerun once and compared with the baseline; the greenfield prompt judged by its rubric; a client detached while a subagent runs re-attaches and follows the turn to its end. |
| S6 | Added after S4 (the user, 2026-12-13: "go ahead with the fix slice and drop the P27 criterion"). On the fixture model, linked: an explorer that reads on is told at its token budget to answer from what it found, its later tool calls not run, its answer the call's result saying it stopped; the turn's tokens, as `koteli-cli chat` shows them, hold its agents' model calls; a `change` call whose `parts` is a string holding the JSON list runs its agents. |
| S5 | The review: review-change over the Initiative's whole implementation, the diff from before S1 to S6's merge; each verified finding fixed with a test seen failing first or deferred by the user, recorded in its task. |

### Changes

Proposed; S1's design decides them.

| Area | Change |
|---|---|
| `scripts/parity/` | S1: P27–P29, each adapter's subagent count and the root's largest request |
| `docs/quality/parity-baseline.md` | S1: the scenarios and their dated results; S4: the rerun |
| `docs/adr/0024-…` (new), `docs/agents/conversational-agent.md`, `docs/core/adaptive-orchestration.md`, `docs/agents/agent-model.md` | S1: the design; S2–S3: the behavior |
| `crates/core` (`chat`, `tool_loop`), `crates/application/src/chat_tools/`, `crates/application/src/daemon/chat/` | S2: the `agent` tool and a second loop with its brief; S3: the change kind, write scopes, the guard, and the one check |
| `crates/protocol`, `apps/tui`, `apps/cli` | S2: a subagent's steps under its call, on the node events where they fit |
| `dev/gaps.md`, `docs/glossary.md`, `CHANGELOG.md` | S1–S4 |

### Behavior and compatibility

- A new model-facing tool, `agent`, in root turns: explore wherever the
  turn reads, change where it may write and run commands. Its name keeps
  clear of a delegated "task" and of D14's session tasks.
- `run_coding_task` leaves the default turn (D49), kept behind a config
  key until its removal is asked; a migration guide says how to keep it.
- A subagent's steps reach clients as a delegated task's do; only its
  final answer enters the conversation, so the session record's format is
  unchanged. Any new event or field is additive and listed in
  `daemon_status.features`; an older client shows the call and its result.
- A change agent writes only through the root turn's staged writes, so a
  stopped turn keeps what it made (I-092) and `/undo` reverts it.
- The program's re-attach check applies (S4).

### Tests

| Behavior | Boundary | Success / failure check |
|---|---|---|
| An explorer keeps its reading apart | linked test on the fixture model | the root's next request holds the answer and none of the explorer's tool output / a write, a command, or a nested `agent` refused |
| A change agent writes its group only | linked test | its files staged in the root's turn and reverted by `/undo` / another path refused, the turn going on |
| A split is weighed | unit and linked tests | two independent parts run as two agents; coupled parts run with each brief naming what it uses of the other's files / parts sharing a file refused with the file named |
| One at a time on a local model | linked test | two parts on a local provider run one after the other, on a remote one at once / `local_at_once` raising it |
| One check | linked test | one run after the agents, its result in the call's result / a failing check reported, not retried |
| Clients show it | TUI reducer and view tests; drive-cli-chat | a subagent's steps folded under its call / an older daemon's turn unchanged |

### Verification

The self-test and the runner's unit tests for S1; focused checks and the
full gate for S2 and S3; drive-cli-chat for the screens; S4's live runs
judged by outcome; S5's review.

### Risks and rollback

- One local model serves every agent: on LM Studio, agents at once share
  its one loaded context, and S1's Kilo agents failed on it; since S1's
  checkpoint they run one at a time there (D52).
- A subagent's spend is the turn's: its tokens count to the turn, and the
  root's turn limit bounds its calls.
- A model may split coupled work: since S1's checkpoint the split runs,
  each brief naming what the parts share, and the one check shows parts
  that do not meet; S4's P29 measures it.
- Confirmations from several agents at once: each names its agent, and
  the session's permission choices apply to all of them.
- Rollback: with the tool not offered, a turn is today's root turn;
  `run_coding_task` stays behind its key until removal is asked.

### Approvals needed

D48–D52; a new ADR; the `agent` tool on the model's path; `run_coding_task`
leaving the default turn, with a config key and a migration guide; any new
event or field for a subagent's steps (additive wire); LM Studio for S1
(P27–P29 and P13 on six harnesses, second runs where koteli differs,
about 28 runs) and S4 (P27–P29 on both models, koteli's P1–P10, and the
greenfield prompt).

## Progress log

- 2026-12-06 — Diagnosis and research done; the plan is drafted; I-087 is
  proposed in `dev/now.md`; the alpha line is postponed in
  `docs/operations/release.md`. Nothing is built. Next: the user decides
  D1–D3 and approves, changes, or drops I-087.
- 2026-12-06 — The user approved I-087 with D1–D3 as recommended. S1 starts
  (T-373) with its example message changed from "fix the off-by-one in
  src/a.rs" to "fix the off-by-one bug": a change naming a file is still
  delegated by the router without a model call until S2, so S1's own edit
  can only be seen on a message that names none. Two consequences belong in
  S1: `decide` stops removing a turn's writing tools (it would remove the
  root's on that very message), and `ask` fails on a denied write as on a
  denied delegation (otherwise auto mode's `ask` without `--yes` would exit 0
  having changed nothing, which I-082 F20 refused). Commands are confirmed as
  a `build` turn's are: the shell's risk check runs common read and build
  commands unasked and asks for every other.
- 2026-12-06 — S1 done (T-373). The auto turn reads, writes, runs commands,
  and reads the web; `decide` no longer removes writing tools; the auto
  prompt, the targetless `Routing:` note, and `run_coding_task`'s
  description agree. Correction to the entry above: D1 says each command is
  confirmed, but the first build followed the `build` profile's risk check,
  which runs `ls` or `cargo test` unasked; an auto turn's `bash` now asks
  before every command (`confirm_each_command`), and the Target design says
  so. Found in diff review: with `[agent_shell].mode = "disabled"` a
  workspace granted `bash` refuses to open, so an auto turn there opens
  without it. That path is unit-tested only: startup refuses that mode
  while any profile grants `bash`, so a linked check needs a scenario with
  no such profile. Linked checks on the fixture model, each seen failing
  without its part: `ask --yes "fix the off-by-one bug"` wrote `src/util.rs`
  itself with no task (before: the model answered in text); without `--yes`
  the write was denied, nothing changed, and `ask` exited 5 (before: 0);
  without `--yes` an auto turn's `ls` was denied where a `build` turn's ran
  (with per-command confirmation off it ran unasked); a `build` turn under
  `decide` wrote the file itself (before: it had no writing tool). Gate: 12
  steps with the GUI, 3,521 tests passed, none failed. Left for the user:
  `ask --agent build` now exits 5 on a denied write (before: 0); with
  `mode = "oci"` and no profile granting `bash`, a broken sandbox now fails
  an auto turn rather than the daemon's start. Next: the feedback checkpoint
  (a one-file change in auto mode on the user's picked model), then S2.
- 2026-12-06 — S2 starts (T-374) at the user's "next"; the S1 feedback
  checkpoint has no feedback yet. D2 removes delegation without a model
  call, which leaves `daemon/chat/routed.rs` with no caller: the user chose
  to delete it ("Delete it"), as file deletion is ask-first. A
  `[router] mode = "decide"` setting is read as `advise` with a warning,
  in the daemon's log and in `koteli-cli config validate`, until the next
  release, as the compatibility rule keeps an old config value; the
  protocol's `ROUTED_CALL_ID_PREFIX` stays, so a newer CLI still reads an
  older daemon's routed calls. The acceptance's `src/a.rs` is the fixture
  project's `src/util.rs`. Five linked tests asserted the removed
  behavior: the auto-mode one becomes S2's two-turn check; the refused
  delegation (I-082 F19, F20) moves to a model-made delegation; the new-file
  (I-083 R3) and empty-project (I-086 S1) ones check the note the model
  gets; the named-agent one runs on its model, and its `advise` twin checks
  that a `decide` setting is read as `advise`.
- 2026-12-06 — S2 built (T-374): `[router] mode` defaults to `advise`, an
  auto turn follows it, `decide` is read as `advise` with a warning (the
  daemon's log, `config validate`), and the routed backend is deleted;
  `Route::delegates` became `Route::is_targeted_task`, as it now only picks
  the routes the user is shown. Six linked tests were seen failing on the
  old code (the two-turn check: a worker ran and the second message never
  reached the model) and pass; the refused delegation (I-082 F19, F20) and
  the `build` turn's own write pass on both. Removing the daemon's warning,
  the CLI's warning, or turn two's history fails its linked test at its
  assertion. The two-turn wait first required a fixed message count, which
  a turn sent without history never reached, so it timed out instead of
  failing at the assertion; it now waits for the count to grow. Full gate
  passed: 12 steps, 3,519 tests, 0 failed, 20 ignored. UNVERIFIED: real
  models (S4), and the TUI and GUI on screen. S3 next.
- 2026-12-06 — S3 starts (T-375) at the user's "next". The guard runs in
  `run_coding_task` after its targets are resolved and before any task is
  built: one file target, or targets the task policy joins into one group,
  is refused with the files and what joins them (one uses the other: a call
  or a path reference; a build manifest builds the other; a file declares a
  new module). It reads the coupling the behavior factory plans from (the
  code graph's calls and the targets' references), moved into one function
  both call, so the guard and the plan cannot disagree. Refusing needs
  evidence: targets not seen joined (non-Rust, new, or a stale index) are
  separate groups and accepted, and the plan may still join them through
  the policy gateway. Decided here, each to confirm at the checkpoint: a
  lone directory target (`src/`, `.`) is accepted, as it is neither one file
  nor a group the analysis read; a paired peer's delegation is not guarded,
  as its agent cannot edit this daemon's files. Nothing outside a chat turn
  submits a task (ADR-0012), so the linked tests that delegated
  `src/util.rs` alone to check the task pipeline (records, world, memory,
  status words, a rejected change, the turn's model) delegate it beside an
  independent new `notes/a.md`, two groups; the new-binary one (I-083 R2,
  a root `Cargo.toml` with `src/bin/qol.rs`) becomes the guard's refusal by
  a build manifest, and the new-module one (I-084 R2) keeps its claim, one
  step for the module and its declaration, beside `notes/a.md`. The unit
  harness of `run_coding_task`'s pipeline mechanics turns the guard off.
- 2026-12-06 — S3 built (T-375): `task_policy::delegation_refusal` over
  the joins `target_groups` makes, kept with their kind (uses, builds,
  declares); `run_coding_task` refuses before any task when a chat turn's
  resolved targets are one file or one group, naming the files and the
  joins that connect them; the factory's coupling moved into
  `coupling_and_references`, which the plan and the guard both read.
  Linked checks on the fixture model, each seen failing against a broken
  part: `TARGETS: src/util.rs` refused as one file, `src/lib.rs
  src/util.rs` as `src/lib.rs` uses `src/util.rs`, `Cargo.toml
  src/bin/qol.rs` as `Cargo.toml` builds it, each with no task and
  `src/util.rs` unchanged (without the guard call); the uses case alone
  fails without the factory's coupling wired at bootstrap; `src/util.rs
  notes/a.md` merges in two steps (fails against a guard refusing
  everything). Found while migrating the linked tests: a split task's
  coordinator records the world version it started on, and the step that
  changes a file records the one it read, so the outside-edit and
  rejected-change checks now read the step. Gate: the GUI-inclusive
  check and Clippy passed; the full gate then passed without the GUI
  (12 steps, 3,451 tests, 0 failed, 20 ignored), as the disk filled
  during the GUI test build; `koteli-gui` depends on no changed crate.
  Left for S4: the ignored live test that expects a one-file change
  delegated (`live_a_change_on_the_picked_model_runs_through_the_pipeline`)
  now meets the root's own edit or the guard; UNVERIFIED on real models.
  Open for the user at the checkpoint: a lone directory target and a
  peer's delegation stay unguarded. S4 next.
- 2026-12-06 — S4 starts (T-376) at the user's "next", after S3 merged.
  Models: LM Studio `qwen4-35b-a3b` at 65536, and on Kilo the user's
  current pick `nvidia/nemotron-3.5-super-vl:free` (I-086 ran
  `nemotron-3-ultra`); both made a `write_file` call when probed. Debug
  `kotelid` and `koteli-cli` from `origin/dev` at `ebca2a7a`, one scratch
  home per provider, a fresh project per run, auto mode, `ask --yes
  --timeout 3600`. The change scenarios use `shapes`, a small Rust CLI in
  git (`src/shape.rs` has the `Shape` enum and its parser, `src/area.rs`
  the `match` that measures it): the one-file fix plants `w + h` for a
  rectangle; the coupled change adds a triangle, which needs a variant and
  its arm. Hidden tests run the built binary: each fails 1 of 3 on the
  fixture and passes 3 of 3 on a reference change. The re-attach run kills
  `ask` with SIGKILL after the turn's first tool starts (no cancel is
  sent) and follows the turn with `chat --resume` in a pty, answering each
  confirmation.
- 2026-12-06 — S4 done (T-376), live, judged by the result. Every change
  run was made by the root itself: no task and no `run_coding_task` in any
  of the 10 runs, against the local baseline of 2 merges in 44
  delegations.

  | Scenario | Kilo `nemotron-3.5-super-vl:free` | LM Studio `qwen4-35b-a3b` |
  |---|---|---|
  | One-file fix (`rect` area `w + h`) | PASS, 15 s: read, edited `src/area.rs`, `run_checks`; hidden 3/3, clippy clean | FAIL, 2,305 s, exit 1: made the same fix and a test, `run_checks` passed, then ran one identical `cargo run --quiet -- shapes rect 2 3; echo …` (passing `shapes` as an argument) about 240 times until `tool loop exhausted maximum turn guard after 250 model turns`; nothing applied, `src/area.rs` unchanged |
  | Coupled change (a `Triangle` variant, its parse arm, and its `match` arms) | PASS, 72 s: `src/shape.rs` and `src/area.rs`; hidden 3/3, clippy clean | PASS, 208 s: the same two files and the README; hidden 3/3, clippy clean |
  | Question (`shapes circle 2`) | PASS, 10 s: `circle area 12.57`, decided by `describe`; nothing changed | PASS, 40 s: the same answer; nothing changed |
  | Re-attach (the coupled change; `ask` SIGKILLed after its first tool line, then `chat --resume` in a pty) | PASS: killed at 2 s while `running`; the resumed client replayed the turn from its start and followed it to `completed` at 52 s, `● done · 2 files changed`; hidden 3/3 | PASS: killed at 9 s; followed to `completed` at 144 s, `● done · 3 files changed`; hidden 3/3 |
  | Greenfield ("create some useful cli for linux terminal qol", empty directory) | PASS with flaws, 85 s: `tq` (clap, serde, sha2, walkdir) with notes, todos, and a duplicate finder; builds, 5 tests pass; every subcommand did what its help says under a throwaway `HOME`; flaws: `done`/`rm` of a missing id exit 0, empty files never count as duplicates, clippy `-D warnings` fails on one `useless_vec` in a test | PASS with flaws, 2,590 s: `qol`, std-only, `port` (what listens on a TCP port, `--kill`), `recent`, `big`; builds, clippy clean, 13 tests pass; each subcommand did what its help says, `port --kill` stopped a listener; flaw: `recent` of a missing path exits 0 |

  Compared with I-086 S3, where Kilo's routed greenfield task built nothing
  in 2 of 2 runs (on `nemotron-3-ultra`), Kilo's root built a working tool
  in 85 s. The re-attach needed no answer from the resumed client: the
  `ask --yes` session keeps its allowance after its client is gone.
  Findings, each left for the user:
  - **F1, a repeated identical tool call is never stopped.** qwen repeated
    one `bash` call for most of the 250 model turns; the only guard counts
    rounds whose every call failed, and this command ended in `echo`, so
    it succeeded. Reference harnesses: unverified (opencode's processor
    source returned 404, and its permissions page says `doom_loop` is not
    a current V2 Core permission action).
  - **F2, a turn that hits the turn limit drops its staged work.** The
    fix and its test were correct and had passed `run_checks` at step
    ~10; the failed turn applied none of it.
  - **F3, the shell runs each call in a fresh materialized copy at a new
    `/tmp/.tmp…` path** (`transactional_host`). qwen `cd`'d to a path an
    earlier call printed, which no longer existed, then to the user's home directory,
    and concluded it "couldn't run the binary"; Claude Code's shell keeps
    the working directory between calls. Kilo, which stayed where each
    call started, ran the binary.
  - **F4, both greenfield answers end with a menu of more features**
    after building, which I-084 E1 counted only when nothing was built.
  Harness notes: the first two runs were restarted because the scratch
  `HOME` hid rustup's toolchains ("no installed toolchains"; proposal
  P71); the reruns reused those project paths, so their runtime folders
  also hold the aborted sessions (no memory or history reached the new
  turns). Exit criteria: met on Kilo; on LM Studio the one-file fix
  failed (F1, F2). Open for the user: defer F1–F3 out of I-087 and close
  it, or add a slice for F1 and F2.
- 2026-12-07 — S5 added by the user at the S4 checkpoint ("add a slice
  for F1 and F2"); F3, the shell's per-call path, and F4 stay out of
  I-087 and in `dev/gaps.md`. Found while defining it: a turn-limited
  transactional turn is rolled back and failed on purpose
  (`crates/core/src/chat.rs`, from `23374b89`, "fixed some issue"), while
  the failed-rounds stop returns normally and keeps the turn's work; the
  docs promise exit 5 for a failed turn, and S4's turn-limited turn exited
  1. Reference: Kilo's fork of opencode asks the human (`doom_loop`) at
  three identical calls in a row, and opencode-style step limits add a
  last-step prompt while edits already sit on disk. Neither `max_turns`
  nor the continuation count is a daemon setting, so the linked turn-limit
  check runs the real 250 model turns on the fixture. Likely files:
  `crates/core/src/tool_loop.rs` and `chat.rs`, the fixture model and a
  linked test, the conversational-agent and interaction-model docs,
  CHANGELOG. D9–D11 to be confirmed before S5 starts.
- 2026-12-07 — S5 starts (T-377) at the user's "D9–D11 as recommended,
  next". Plan: `ToolLoopConfig::with_max_identical_calls(n)`, off by
  default so a worker's loop is unchanged: after `n` calls in a row of one
  tool with equal JSON arguments, the next is not run (no confirmation is
  asked) and its result names the repetition; refused calls count as
  failed rounds, so `MAX_FAILED_TOOL_ROUNDS` stops a model that persists.
  The chat turn sets `n = 2`. A turn that reaches the turn limit commits
  its staged writes and ends with an answer naming the limit and how to go
  on, as the failed-rounds stop does; `ask` then exits 0 (D11). No test
  pins the old rollback, and no client reads the old error text. Linked:
  fixture-model directives `REPEAT:` and `LIMIT:`, each writing a file
  first. Workers' own turn limit (`crates/agents/src/worker/mod.rs`) is
  out of scope.
- 2026-12-07 — S5 done (T-377). `ToolLoopConfig::with_max_identical_calls`
  refuses, unrun and unconfirmed, a call past `n` in a row of one tool with
  equal JSON arguments (an unknown tool keeps its own error); the chat turn
  sets `MAX_IDENTICAL_TOOL_CALLS = 2`, and the turn-limit branch that
  rolled back and failed is gone, so a turn at the limit commits and
  answers `Stopped: this turn reached its limit of 250 model turns. What it
  changed is kept; say "go on" to continue.` Evidence, each seen failing
  first: `koteli-core` tests (third identical call not run and named; 12
  identical calls stop after 7 with 2 run; a different call resets; no
  setting runs all; a transactional chat turn at a 4-turn limit commits
  once, rolls back never, ends `Done` with the limit message; one
  repeating forever runs 2 and commits); linked `loop_guards.rs` on the
  fixture model (`REPEAT:` wrote `notes/loop.md`, then 7 identical
  `read_file`s, 2 run; `LIMIT:` 250 model turns; both kept the write and
  exited 0; on the old turn both exited 1 with the write gone, and with
  only the repeat limit off the `REPEAT:` run failed on its model calls). Mutation
  checks: no reset, and the limit applied with no setting, each failed
  its test. Live, LM Studio `qwen4-35b-a3b`, the S4 one-file fix in three
  new projects: PASS 3 of 3 (87, 46, 73 s, exit 0, no task, `src/area.rs`
  fixed by the root, hidden 3/3, clippy clean); no run repeated a call,
  so the guard was not seen firing on a real model. Found: S4's turn
  exited 1, not the documented 5, because its failure reached `ask` as a
  failed daemon request (`daemon chat error: Invalid response: …`) and
  not as the turn's error event; whether other failed turns take that
  path is UNVERIFIED and outside S5. Exit criteria: now met on both
  models; closing I-087 is the user's call.
- 2026-12-07 — I-087 closed by the user ("close I-087") on its exit
  criteria. F3 (the shell's per-call `/tmp` path) and F4 (the menu after a
  greenfield build) stay in `dev/gaps.md`'s Interaction routing row. The
  program goes on with the next Initiative in its table, each approved in
  turn.
- 2026-12-07 — I-088 proposed in `dev/now.md` at the user's "next". From
  the code at `origin/dev` 55ec4b4c: the daemon's model falls back to
  `DEFAULT_PROVIDER = "mock"` when no flag or remembered pick names one, and
  the seeded `agents.toml` already names no model (I-082 F1), so profiles
  inherit `mock` from the daemon; a fresh install's first answer is
  `[mock response to: …]`, pinned by the linked
  `a_first_run_answers_its_first_question_offline`. The daemon already has
  an unavailable backend and readiness states for a missing key, which S1
  can reuse with no wire change. Reference first runs, from their docs:
  opencode, `/connect` then `/models`, and "choose a model in `/models`"
  for a session with none; Claude Code and Codex ask for a sign-in on first
  use; pi, `/login` or a key, then `/model`; none documents picking a model
  automatically (D12). Next: the user decides D4 and D12 and approves,
  changes, or drops I-088.
- 2026-12-07 — The user approved I-088 with D4 and D12 as recommended;
  S1 starts (T-378). Plan: with no `--llm-provider` and no remembered pick
  the daemon's provider is empty, as a profile's empty provider already
  means "names none" (`DEFAULT_PROVIDER`, used only inside
  `koteli-application`, goes); the daemon starts without building a
  backend, its readiness `invalid_config` with the setup line as its
  message, and its default backend an unavailable one answering that line
  (a terminal `auth` error, never retried). `BackendRegistry` refuses, as
  a typed `NoModel`, the daemon's default and any profile whose provider is
  still empty after inheriting the daemon's; the chat turn maps it to a
  `ChatFailure` carrying a provider `auth` error whose message is the line:
  with no login, `koteli-cli login <provider>` (TUI `/login`) then
  `/models` or `ask --model <provider>/<model>`; with logins (read from the
  model catalog at the turn, so a login after start counts), their names
  and `/models`. `koteli-cli` maps a chat failure carrying a provider
  `auth` error to `Unavailable` (exit 3) with only its message; no turn
  start carries one today (backend failures are `invalid_response`, exit
  1). Callers outside a turn: only the behavior factory holds the default
  backend; the policy gateway passes over a `planner` profile with no
  model as it does one on `mock` (I-084 R1), and tasks, the reviewer, and
  tier or risk profiles reach a model only through a turn that had one.
  `mock` stays in the catalog for a pick by name. In-crate tests that got
  `mock` from the default name it. Linked: the first-run scenario becomes
  the refusal (exit 3, the line, no model called); a login with no pick
  names the login; `ask --model mock/mock` on a daemon with no model and
  `kotelid --llm-provider mock` answer offline.
- 2026-12-07 — S1 done (T-378). Built as planned; the status also reports
  no model (`llm_model` was `Some("")` until the bootstrap test caught it),
  and the CLI's in-process gateway maps the refusal as the daemon gateway
  does. Linked on the fixture model: a first run's `ask "What does add do?"`
  exits 3 with the setup line and calls no model; logged in with nothing
  picked, the line names `stub` and `--model stub/<model>`; `ask --model
  mock/mock` on a daemon with no model and every turn of `kotelid
  --llm-provider mock` answer `[mock response to: …]`. On the old code the
  first two exited 0 with `mock`'s answer; the third failed against a
  catalog without `mock` (exit 1) and a daemon ignoring `--llm-provider
  mock` (exit 3). Mutation checks, each failing its unit test: the
  registry's default-provider refusal, the planner skip, the CLI's exit-3
  arm, `mock` left out of the usable providers, and the status's empty
  provider. The linked delegations on a daemon with no model of its own
  (the split question on the picked model, a change on the picked model or
  profile) pass unchanged. Real binaries, scratch home, `kotelid` on spare
  ports: `ask` printed `error: No model is set up: log in to a provider with
  `koteli-cli login <provider>` (TUI: /login), then pick a model with
  /models or `koteli-cli ask --model <provider>/<model>`.`, exit 3; after
  `koteli-cli login lm-studio` against the running daemon, `error: No model
  is picked: logged in to lm-studio; pick one with /models or `koteli-cli
  ask --model lm-studio/<model>` (`koteli-cli models` lists them).`, exit 3;
  `ask --model mock/mock` answered offline, exit 0. Gate: 12 steps with the
  GUI, 3,546 tests passed, 0 failed, 20 ignored. For S2: `koteli-cli status`
  shows an empty `LLM Provider` row and, as `LLM Error`, the line set at
  start, which does not name a later login; how the TUI and GUI show a
  refused turn is UNVERIFIED (not looked at; the failure's own text reads
  `Provider error:  - None - auth - …`). Found while building: the disk filled; with the
  user's go-ahead the build caches of the closed I-085, I-086, and I-087
  proposal worktrees were cleared (133 GB). Next: the feedback checkpoint
  (the user's own fresh-install path), then S2.
- 2026-12-07 — S1's feedback checkpoint: the user gave no feedback on the
  fresh-install path and said "continue"; S2 is the approved queue's next
  Slice, so no scope was added. S2 starts (T-379). Found first: with no
  model, `koteli-cli chat` (the default command, an in-process runtime)
  exits 1 before its banner with the raw `Provider error:  - None - auth -
  …`, because its start-up probe of the backend maps every refusal to an
  internal error; S1 checked only `ask`. Plan: the daemon's status, with no
  model of its own, reports the pick auto turns run on (`configured`) or
  no model and the setup line as it stands at that call; `chat` prints its
  banner (`no model set up`) before the probe and exits 3 with the line;
  the TUI's landing page shows the line in place of its tips until a model
  is picked, and its composer label falls back to the daemon's model when
  a profile names none; the GUI's sidebar shows the line, or the model,
  under its connection row. A turn refused for no model still reads as the
  raw provider error in the TUI and GUI; left as it is unless the user asks.
- 2026-12-07 — S2 done (T-379). Built as planned, plus `koteli-cli status`
  (`LLM Provider | none set up`) and one helper for the TUI's model name,
  which a connection's refresh had computed apart and kept as `daemon`.
  Linked: `chat_with_no_model_says_so_and_how_to_set_one_up` runs the
  binary piped in a scratch home: exit 3, the banner's second row `no
  model set up`, `error: No model is …` on stderr, no prompt, no `Provider
  error`; the status test logs in and picks after the daemon starts. Eleven
  mutation checks, each failing the test that guards it: the status's
  startup snapshot, the probe's internal mapping and its old order, the
  banner's `provider unknown`, the blank status row, the TUI landing
  ignoring the line or keeping it after a pick, the TUI handle forgetting
  the provider, the composer's `daemon`, the GUI reading no line, and the
  GUI ignoring a pick. Real binaries, scratch home, `kotelid` on spare
  ports: `koteli-cli chat` in a 100x24 pty drew the mark beside `koteli
  cli v0.1.0` / `no model set up` / `agent auto · ~/workspace`, then
  `error: No model is set up: …`, exit 3, termios restored; `status` read
  `none set up` and the line, then after `koteli-cli login lm-studio`
  against the running daemon `No model is picked: logged in to lm-studio;
  …`; the TUI (`koteli`, 100x30 pty, the drive-cli-chat VT model with
  cursor positioning added in the job's copy) showed `Auto` and the line in
  place of the tips, then the logged-in line; after `ask --model
  mock/mock`, `status` read `mock`, `configured`, `mock`, the TUI `Auto ·
  mock` and its tips, and `chat`'s banner `provider mock · model
  mock-backend`. Gate: 12 steps with the GUI, 3,554 tests passed, 0
  failed, 20 ignored. UNVERIFIED: the GUI on screen (its sidebar row is
  covered by the model's unit test only; no window was opened on the
  user's desktop); a refused turn still reads as the raw `Provider error:
  - None - auth - …` in the TUI and GUI. The migration guide does not
  name `koteli-cli chat`; adding that row needs the user's go-ahead (an
  ask-first path). Seen in code, not run, and not changed: on a daemon
  started with `--llm-provider`, an auto turn runs on a remembered pick
  while the status names the flag's model. Next: S3, live on LM Studio and
  Kilo.
- 2026-12-07 — S3 starts (T-380) at the user's "approve P73, so next",
  after S2 merged. Kilo: the user's pick `nvidia/nemotron-3.5-super-vl:free`,
  still listed and free. LM Studio is not reachable from this host (no
  server on `localhost:1234`, the login's URL, and no `~/.lmstudio`), so
  its runs wait for the user to start it. Plan per provider, one scratch
  home: `ask "What does add do?"` with nothing set up; `koteli-cli login`;
  `ask` again (logged in, nothing picked); a pick with `ask --model`; then,
  in an empty directory on a new daemon, the user's greenfield prompt
  ("create some useful cli for linux terminal qol") through `ask --yes`
  with no `--model`, so it runs on the kept pick; `ask` is SIGKILLed after
  its first tool row and `chat --resume` in a pty follows the turn to its
  end, which is the re-attach check; what it built is then built and run
  by hand under a throwaway `HOME`.
- 2026-12-07 — S3 on Kilo done, judged by the result; LM Studio waits for
  the user. Debug `kotelid` and `koteli-cli` at `b9513e62` (code as
  `origin/dev` `0945f316`), one scratch home, Kilo
  `nvidia/nemotron-3.5-super-vl:free`.

  | Step | Kilo |
  |---|---|
  | `ask "What does add do?"`, nothing set up | PASS: exit 3, `error: No model is set up: log in to a provider with …`, no model called |
  | `koteli-cli login kilo` (key piped), then `ask` | PASS: exit 3, `No model is picked: logged in to kilo; pick one with /models or … kilo/<model>` |
  | The pick: `ask --model kilo/nvidia/nemotron-3.5-super-vl:free` | PASS, 5 s: answered from `lib.rs`; `status` then read `kilo`, `configured`, the model |
  | A later `ask` with no `--model` | PASS, 5 s: answered on the kept pick |
  | Greenfield ("create some useful cli for linux terminal qol", empty directory, a new daemon, no `--model`) | PASS with flaws, 619 s, no task: `tqol`, 8 subcommands (`jump`, `note`, `sysinfo`, `cheat`, `dupfind`, `repeat`, `timer`, `list`); builds, 3 tests pass, clippy `-D warnings` clean; each did what its help says under a throwaway `HOME`, and a missing id, name, or directory exits 1; flaws: `remove` prints `removed removed …`, empty files are grouped as duplicates |
  | Re-attach (the same prompt in a new directory; `ask` SIGKILLed after its first tool row, `chat --resume` in a pty) | PASS: killed at 2 s while `running`; the resumed client said `a turn is running in this session; following it`, replayed it from `[client-3] > create …`, and followed it to `● done · 8 files changed` at 397 s with no prompt to answer; it built `tq` (`todo`, `note`, `timer`, `pass`): builds, clippy clean, each subcommand works by hand; flaws: 0 tests while the answer says "tests passed", empty help lines for sub-subcommands, `pass --length 0` prints an empty password with exit 0 |

  The first run's launcher looked for tool rows on stdout, where `ask`
  writes only the answer (its rows and ids go to stderr), so it ran to the
  end unkilled; the re-attach was rerun with the rows read from stderr.
  Cleanup: only the user's `kotelid` runs, `~/.koteli/daemon.json` and
  `runtime/model.json` kept their times, and no scratch `credentials.json`
  is left. LM Studio: no server answers at `localhost:1234` and no
  `~/.lmstudio` exists on this host, so its runs need the user to start it
  with `qwen4-35b-a3b`.
- 2026-12-07 — S3 on LM Studio done at the user's "continue", which ends
  S3. The two entries above are wrong that LM Studio is not on this host:
  it runs on the LAN at `192.168.0.200:1234`, as this Initiative's
  Dependencies say; the scratch home's login used that URL, and
  `qwen4-35b-a3b` was loaded at 65536 for the runs and unloaded after.
  The same binaries; one scratch home; the greenfield prompt and the
  re-attach are one run here (`ask` SIGKILLed after its first tool row,
  then `chat --resume` in a pty to the end).

  | Step | LM Studio `qwen4-35b-a3b` |
  |---|---|
  | `ask "What does add do?"`, nothing set up | PASS: exit 3, `error: No model is set up: log in to a provider with …`, no model called |
  | `koteli-cli login lm-studio --base-url http://192.168.0.200:1234/v1`, then `ask` | PASS: exit 3, `No model is picked: logged in to lm-studio; pick one with /models or … lm-studio/<model>` |
  | The pick: `ask --model lm-studio/qwen4-35b-a3b` | PASS, 23 s: answered from `lib.rs` (`find_symbol`, `read_file`); `status` then read `lm-studio`, `configured`, `qwen4-35b-a3b` |
  | A later `ask` with no `--model` | PASS, 16 s: answered on the kept pick |
  | Re-attach (greenfield prompt, empty directory, a new daemon, no `--model`; `ask` SIGKILLed after `⚙ bash`) | PASS: killed at 10 s while `running`; the resumed client said `a turn is running in this session; following it`, showed the banner `provider lm-studio · model qwen4-35b-a3b`, and followed the turn to `● done · 8 files changed` at 2456 s with no prompt to answer (108 messages, no task) |
  | Greenfield, built and run by hand under a throwaway `HOME` | PASS with flaws: `qol`, std only, 3 subcommands; builds, 19 tests pass, clippy `-D warnings` clean; `recent` sorts by age and honours `-n` and `-d`; `port 47499` named a real listener's PID and `port --kill 47499` stopped it; `jump` records directories, `cd $(qol jump kot)` lands there, a miss exits 1; flaws: the shell hook its help gives (`qol --record`) is an unknown command, so plain `cd`s are never recorded, `jump` matches the query's letters anywhere in the path, so `mus` chose the more-visited `koteli` over `music`, and `recent --help` and `port --help` print their help and then run |

  S3's acceptance holds on both models: with nothing set up and with a
  login but no pick, `ask` exits 3 with the setup line and calls no model;
  a pick answers and is kept; the greenfield prompt is built and works by
  hand; a client killed mid-turn re-attaches and follows the turn to its
  end. Cleanup: no scratch `kotelid` runs and no scratch `credentials.json`
  is left; the user's own daemon restarted at 13:32 and rewrote
  `~/.koteli/daemon.json`, which the runs (scratch `HOME`, binaries in the
  job directory) never touched. I-088's exit criteria are now evidenced;
  closing it waits for the user.
- 2026-12-07 — I-088 closed by the user ("and close") on its exit
  criteria. Left as found, not deferred: the GUI's sidebar not yet seen on
  a screen, a refused turn's raw provider error in the TUI and the GUI, no
  `koteli-cli chat` row in the migration guide, and a `--llm-provider`
  daemon whose auto turns run on the remembered pick while its status shows
  the flag's model (seen in the code only). The program goes on with the
  next Initiative in its table, each approved in turn.
- 2026-12-07 — I-089 proposed at the user's "next", after I-088 closed.
  Found first: all four reference harnesses and Kilo are installed here
  (opencode 2.4.5, Claude Code 2.1.337, Codex 0.174.0, pi 1.8.0, Kilo
  7.8.18), each with a non-interactive mode, session continuation, JSON
  output, and its own auto-approval (`--help` of each). LM Studio at
  `192.168.0.200:1234` lists `qwen4-35b-a3b` and answers a malformed
  request on `/v1/messages` in Anthropic's error shape and on
  `/v1/responses` in OpenAI's, so Claude Code and Codex can reach it as
  opencode, pi, and Kilo do through chat completions. UNVERIFIED: a turn of
  any reference harness on it (S1, S2). D5 is refined with that evidence
  and D13 (where the baseline lives) is added; both wait for the user, with
  approval.
- 2026-12-07 — The user approved I-089 with D5 and D13 as recommended. S1
  starts (T-381). The `shapes` fixture of I-087 S4 was made in a scratch
  directory and is not in the repository, so S1 writes it again from that
  entry's description: `src/shape.rs` holds the `Shape` enum and its
  parser, `src/area.rs` the `match` that measures it, and the binary prints
  `<shape> area <value>`. It has no circle, so P8 (S2) can add one.
- 2026-12-07 — S1 done (T-381). Built: `scripts/parity/run.py` (the
  runner, `--self-test`, `--table`); `judge.py`, one judge for every
  scenario, which is declarative (`scenario.json`) where the plan first had
  a judge script each; `harnesses.py`, koteli (a scratch `kotelid` on free
  ports, `login lm-studio --base-url`, `ask --yes --output json --model`)
  and opencode (`run --standalone --auto --format json -m parity/<model>`,
  the provider given in `OPENCODE_CONFIG_CONTENT`, autoupdate and model
  fetches off); the `shapes` fixture and P1–P3; and 13 tests in
  `scripts/tests/test_parity.py`. The self-test judged each fixture FAIL
  for its own reason (P1 the answer, P2 `rect area 5.00`, P3 `unknown
  shape `triangle``) and each reference PASS; nine mutations of the runner
  each failed the test that guards it. Live on LM Studio `qwen4-35b-a3b`
  (IQ2_XS) at 65,536, one run each, at `b58b69c2` with this slice:

  | Scenario | koteli | opencode |
  |---|---|---|
  | P1 A question | PASS · 110 s | PASS · 62 s · 16,377 tok |
  | P2 A one-file fix | PASS · 180 s: `src/area.rs` | PASS · 170 s · 45,560 tok: `src/area.rs` |
  | P3 A coupled change | PASS · 452 s: `area.rs`, `main.rs`, `shape.rs` | PASS · 392 s · 90,113 tok: the same and `README.md` |

  Every run exited 0, and koteli made no task. koteli's tokens are not
  reported: `ask`'s JSON carries no usage, as the chat's `TokenUsage`
  events stay in the chat; a proxy counting at the server would measure
  every harness alike, left for S2 to decide. Found and fixed: the koteli
  adapter called `koteli-cli status` before the scratch daemon wrote its
  endpoint, and the CLI's discovery then falls back to `127.0.0.1:42137`,
  where the user's own daemon refused it as unauthenticated (a log line at
  each of the three koteli setups; nothing was read or changed). The
  adapter now waits until the scratch home's `daemon.json` names its port
  (a test with stand-in binaries fails on the old loop); P1 on koteli rerun
  passed in 48 s and left the user's `kotelid.log` as it was (983 refused
  lines before and after, its time unchanged). Changed after the batch,
  so its koteli times include them: a run's time now counts its turns
  only, its setup apart (`setup_seconds`, 0.3 s for koteli's daemon and
  login in the rerun); and the fixture's `shape.rs` was rustfmt-ed, layout
  only, as a harness may otherwise fix lint the task never asked for. The
  user's homes (`~/.koteli`, opencode's config, data, state, and cache)
  kept every file's time except those the user's own running TUI (render
  metrics every 5 s) and opencode service (its log, its database's WAL)
  write; no run path, session id, or prompt reached them. One run per cell
  is noisy, as the risks said: P1 on koteli took 110 s, then 48 s. Gate:
  steps 1–4 passed (fmt, workspace check, bench check, strict Clippy);
  steps 5 and 6 (`cargo test --workspace`, doc tests) were NOT RUN, as the
  session stopped the gate for low memory (swap 7.0 of 7.5 GiB), and this
  slice changes no workspace crate; steps 7–12 passed one by one, 176
  script tests among them. The live-check-real-model skill's step 4 polls
  `koteli-cli status` the same way the adapter did: P76 proposes waiting
  for the endpoint record. Next:
  the feedback checkpoint (the user reads P1–P3 on both and confirms the
  scenario style and the judging before nine more are written), then S2.
- 2026-12-07 — S1's feedback checkpoint: the user gave no feedback on the
  scenario style or the judging and said "next"; S2 is the approved
  queue's next Slice, so no scope was added. S2 starts (T-382). Plan: the
  judge gains check kinds for input on stdin, any command (a test suite,
  a Python call), changes under given paths, a pattern absent from or
  present in files, JSON output, and a floor for greenfield (something new
  that builds); P12's verdict is that floor until the rubric is applied by
  hand in S3. New projects: `wordstat` (P4, P7), `temps` (P5), `ledger`
  (P6), a two-member workspace (P9), and `datefmt` in Python (P10); P8
  reuses `shapes` with the two turns the scenario table names; P11 is this
  repository at a pinned commit. Adapters: Claude Code (`-p`,
  `ANTHROPIC_BASE_URL` at LM Studio's `/v1/messages`), Codex (`exec`, a
  provider on LM Studio's `/v1/responses` rather than the plan's `--oss
  --local-provider lmstudio`, whose integration drives a local `lms` to
  load models), pi (`-p`, a provider in its `models.json`), and Kilo
  (`run`, as opencode), each in a scratch home with its documented
  telemetry and update checks off. koteli's second turn: `ask` always opens
  a new session, so it goes through `chat --resume <session>
  --allow-destructive` with the prompt on stdin.
- 2026-12-07 — S2 done (T-382). Built as planned. Offline,
  `run.py --self-test` judges all twelve fixtures FAIL and all twelve
  references PASS, each fixture for its own reason (P4 `--verbose`
  unknown; P5 `cargo test` fails and 212F reads 162.0C; P6 `calc` at eight
  places; P7 eight words for four and `--json` unknown; P8 `circle` and
  `RECT` unknown; P9 and P11 no answer, P9's workspace failing with E0061
  in `stockctl/src/main.rs`; P10 three of five hidden tests; P12 nothing
  that builds). 27 parity tests pass; 19 mutations each fail the test that
  guards them (one, an empty project building, first slipped through and
  its test was tightened). P11's judge also takes `tool_loop.rs` or
  `max_identical_calls`, where the third call is refused. Live on LM
  Studio `qwen4-35b-a3b` (IQ2_XS, 65,536), P1, every exit 0, no file
  changed: Claude Code 2.1.337 PASS 228 s 68,317 tokens; Codex 0.174.0
  PASS 60 s 28,536; pi 1.8.0 PASS 31 s 5,072; Kilo 7.8.18 PASS 77 s
  47,974. Each ran on the model: Claude Code's usage and pi's messages
  name `qwen4-35b-a3b`, Codex's session record names the `parity`
  provider at the server, Kilo's database names provider `parity` and the
  model. koteli on P8 passed in 336 s (exits 0, 0): the resumed turn
  through `chat --resume --allow-destructive` edited `src/shape.rs` on the
  model, and every hidden check passed. The user's homes: the changes seen
  were the user's own TUI, opencode service, and Codex app server (its
  hourly updater ran at 16:59:25), and pi touched its own install
  directory (the launcher passes pi the real install root), with no file
  there changed; no run's path, prompt, or identity reached them, and the
  user's `kotelid.log` kept 983 refused connections. Found: Codex unpacks
  a 96 MB plugin catalog (`openai/plugins`) into its home at start, which
  none of its documented opt-outs stops; koteli's `ask` reports no tokens
  and a resumed turn's `done` row rounds them (`44.0k`), so koteli's
  column stays without tokens; P12's verdict is its build floor until the
  rubric is applied by hand. Next: S3, the baseline (about 75 runs on LM
  Studio), whose hours were approved with I-089.
- 2026-12-07 — S3 starts (T-383), the hours approved with I-089. Two
  runner changes, found while preparing the batch: koteli's Kilo column
  needs its own adapter, `koteli-kilo`, which pipes the user's Kilo key
  from `~/.koteli/credentials.json` to `login kilo --key -` and removes
  the scratch home's copy when the run ends (the homes are kept as
  evidence); and each run's cargo `target/` is removed once the run is
  judged, as the batch keeps every project and P11 is this repository.
  Two tests, each failing under the mutations it guards (no prune; the
  key on the command line; the scratch copy kept). Results go to
  `~/.cache/koteli-parity/` on disk, not the default under `/tmp`, a
  RAM-backed tmpfs here with 3.9 GB free. The LM Studio batch (six
  harnesses, P1–P12) and the Kilo batch (koteli, P1–P12) run side by
  side: both wait mostly on a remote model, and only the LM Studio
  column's times are compared with each other.
- 2026-12-08 — S3 done (T-383): the [parity baseline](../../docs/quality/parity-baseline.md)
  is recorded. On LM Studio every harness passed P1–P11, so those
  compared time and tokens: koteli beat the median reference on 8 of 11.
  P12 by the rubric: koteli PASS, then PARTIAL in its second run;
  opencode, pi, and Kilo PARTIAL; Claude Code and Codex stopped at the
  hour limit. koteli on Kilo nemotron passed all twelve in 687 s. The
  second runs made P7 and P8 noise and P11 koteli's one loss (1 of 3,
  opencode and pi 2 of 2), with two causes: `grep_code` reads only the
  first 100 files its glob matches, and a turn the failed-rounds guard
  stops answers with the stop notice alone, which also cost P12's second
  run its tests. Proposed owners, for the user: a new gaps row for
  `grep_code`, and the Interaction routing row for the stopped turn.
  Two reference runs reached outside their scratch homes (Kilo's P12
  copied its tools into the user's `~/.local/bin`, since moved out;
  pi's left `http.server` processes running); the runner now puts the
  scratch `~/.local/bin` first on the PATH, stops what a run leaves
  running, and records both, seen live in Kilo's second P12. Left for
  the user: the owners, and closing I-089 on its exit criteria.
- 2026-12-08 — I-090 drafted above at the user's "next", as I-089's three
  slices are done and the plan held only I-090's program row. Its
  evidence was measured from the I-089 baseline's kept runs: no reference
  harness called a list tool in any of its 60 runs, so the need the user
  named is measured first, in S1 (P13, many asks in one message; P14,
  planned, steered, then done), before anything is built. Next, for the
  user: the owners of koteli's losses in the parity page, closing I-089,
  and D14–D17 with I-090 approved, changed, or dropped; once approved,
  I-090 is proposed in `dev/now.md` and S1 starts.
- 2026-12-08 — I-089 closed by the user ("yes", to closing it with the
  owners proposed) on its exit criteria: `grep_code`'s 100-file cap goes
  to the "Code search in a turn" row in `dev/gaps.md`, the stopped turn's
  answer and the router's "accept" to the Interaction routing row.
- 2026-12-08 — The user approved I-090 with D14–D17 as recommended
  ("yes"). S1 starts (T-384): P13 and P14 on the parity runner, then live
  on all six harnesses, then the design in a new ADR.
- 2026-12-08 — S1 done (T-384). The runner judges the project as each
  turn ended and restarts koteli's daemon before a named turn; P13 (six
  asks in one message, on `wordstat`) and P14 (four changes to `temps`
  planned, the third dropped and `--precise` added by talking, then made)
  each judge their fixture FAIL and reference PASS, and a run that made
  the dropped change, or wrote a plan before "go ahead", reads PARTIAL.
  Found live: this machine left LM Studio's network mid-batch and
  opencode's P14 retried `ETIMEDOUT` toward the hour limit; it was stopped
  uncounted, the remaining runs reached LM Studio on a public address the
  user gave, and the runner now stops a batch itself when the server stops
  answering (seen live: 31 s, exit 3). Results ([parity baseline](../../docs/quality/parity-baseline.md#p13-and-p14-2026-12-08)):
  koteli passed both on LM Studio (377 s, 1,460 s) and Kilo nemotron;
  opencode, Claude Code, and pi passed both; Codex (the hour limit) and
  Kilo (its model's output limit) failed P14. No run of the 14 called a
  list tool, as none of the baseline's 60 did. The design is
  [ADR-0018](../../docs/adr/0018-session-task-list.md). Checkpoint, for the
  user: the measured need for a list on this model is none so far, where
  the program's rules ask for one before a system goes on the model's
  path; S2 is built as designed, changed, or dropped. Not measured: a
  session long enough to be compacted, where the list would survive what
  the conversation loses.
- 2026-12-08 — At the S1 checkpoint the user deferred I-090's build ("as
  recommended"): S2–S4 are not built, ADR-0018 stays the accepted design,
  and I-090 closes on S1 under its exit criteria (each blocker deferred by
  the user). Open for the user: the next Initiative, or first a scenario
  long enough to be compacted. I-091 as written depends on I-090 (a
  spawned agent works one task), so it needs restating before it is
  proposed.
- 2026-12-08 — I-093 drafted above at the user's "yes" to drafting it
  next, I-090 being closed with its build deferred. Read from the code and
  the harnesses' installed files: koteli keeps nothing the user says
  between sessions, and every reference harness but pi has some memory
  beyond its instruction files (opencode's opt-in). S1 measures the need on
  P15 (a preference for this project) and P16 (one for every project,
  checked in another project) before anything is built. Next, for the
  user: D18–D20, and I-093 approved, changed, or dropped.
- 2026-12-08 — The user approved I-093 with D18–D20 as recommended
  ("D18–D20 as recommended, approve I-093 and start S1"). S1 starts (T-385): the runner's new sessions and second
  project, P15 and P16, live on all six harnesses, then the design in a
  new ADR.
- 2026-12-08 — I-093 S1 done (T-385). The runner's turns may start a new
  session, in another project, which is then the one judged; P15 (a
  preference for this project) and P16 (one for every project, checked in
  `temps`) each judge their fixture FAIL and reference PASS, and four wrong
  runs read PARTIAL. Results ([parity baseline](../../docs/quality/parity-baseline.md#p15-and-p16-2026-12-08)):
  all six passed P15 on LM Studio, four through a new project `AGENTS.md`,
  Claude Code through its auto memory, and koteli only because its first
  session added `## Flags` to README.md (on Kilo it read PARTIAL); only
  Codex passed P16, 2 of 2, through `~/.codex/AGENTS.md`, and koteli lost
  it in 2 of 2 runs and on Kilo. No run called a dedicated memory tool:
  each wrote a file, and it worked where the harness reads that file at
  the next session's start. koteli's model wrote an unread
  `~/.koteli/preferences.md` once, said once that koteli has no memory
  file, and twice answered that it had recorded a rule it had not. The
  design is [ADR-0019](../../docs/adr/0019-taught-memory.md). Checkpoint,
  for the user: P16 is a measured loss whose cause ADR-0019 removes; S2 is
  built as designed, changed, or dropped.
- 2026-12-08 — At the S1 checkpoint the user chose to build S2 as designed
  ("as recommended, build S2"). S2 starts (T-386): the store and loader in
  `koteli-application` (durable appends through `atomic_file`, serialized
  by one lock), `remember` offered on turns that may write and confirmed
  as a write, the memory after `AGENTS.md` in every turn, and, through an
  additive `with_taught_memory` on the worker input, in every task
  worker's attempt.
- 2026-12-08 — I-093 S2 done (T-386). `~/.koteli/MEMORY.md` and the
  project's `MEMORY.md` under its runtime directory; `remember` (scope and
  one line), offered on turns that may write and confirmed as a write,
  appends an item with its session and date and keeps the user's edits;
  every daemon turn gets both files after `AGENTS.md`, and every attempt of
  a task's code workers after its instructions, at most 8 KiB each, newest
  lines kept, as untrusted data headed by the ranking line. Linked on the
  fixture model, each seen failing first: an item kept in each scope; a new
  session after a daemon restart given both, after `AGENTS.md`; a deleted
  line gone from the next turn; `team` refused, nothing written; a
  delegated worker given the memory. Five mutations each fail their test.
  Full gate: 12 steps, 3,568 tests, 0 failed. One placement differs from
  D20's words: the ranking sentence heads each memory message instead of
  each profile's prompt, recorded in ADR-0019's status. Left as found: two
  daemons writing the user's file at one moment can lose one item (the
  last rename wins); "never a credential" is the tool's guidance, not
  enforced; the in-process `koteli-cli chat` keeps memory for its run only;
  a task's reviewer and coordinator get none. Next: S3, `/memory`.
- 2026-12-08 — S3 starts (T-387) at the user's "continue". Asked first,
  as a new RPC is: removal is a text-guarded `memory.remove` (D21), and
  the in-process `koteli-cli chat` uses the user's real memory files
  (D22), found while planning: it runs with no koteli home, so its turns
  never read `~/.koteli/MEMORY.md` and `remember` there wrote to a
  temporary directory.
- 2026-12-08 — I-093 S3 done (T-387). `memory.list` gains `taught`,
  numbered across both files with the user's first; `memory.remove`
  removes item n while its text still matches (D21); `/memory` and
  `/memory remove <n>` in the TUI and `koteli-cli chat` (in-process and
  `--resume`); `koteli-cli memory list` shows the items; the in-process
  chat reads and writes the user's real files (D22). Linked on the
  fixture model and seen on an 80x24 pty; each of four mutations fails its
  test. Full gate: 12 steps, 3,582 tests, 0 failed, 20 ignored, the GUI included. UNVERIFIED: the TUI's `/memory` on a screen.
  Next: S4, live.
- 2026-12-08 — S4 starts (T-388) at the user's "yes, start S4", S3 merged
  (#675) and the runner's P78 recording on its branch (#676): koteli's
  P15, P16, and P1–P12 on LM Studio, P12, P15, and P16 on Kilo nemotron,
  and a re-attach check.
- 2026-12-09 — In S4, on Kilo nemotron with S2 and S3 built: P15 passed
  (`remember` kept the rule in the project's `MEMORY.md`; PARTIAL in S1);
  P16 read PARTIAL: `remember` kept the rule in `~/.koteli/MEMORY.md` and
  the new session in `temps` was given it, then refused it as
  "memory-tagged content, which I treat as reference only", which is what
  `UNTRUSTED_CONTEXT_RULE` tells a model to do with untrusted data. The
  user chose D23 ("As your own instruction"): memory is sent as the user's own
  instruction. Built in S4 (the loader's trust, its test seen failing
  against the untrusted label, the fixture reading memory by its header);
  P15 and P16 are rerun on the new build. The re-attach check passed on
  Kilo: a client killed 20 s into a turn, `chat --resume` followed it to
  `done · 3 files changed`, and the flag worked when built by hand.
- 2026-12-09 — S4 done (T-388). With D23 koteli passed P15 and P16 on
  LM Studio and Kilo nemotron, `remember` called once each and the
  preference kept in its scope's file; P1–P11 passed on LM Studio in less
  time and fewer tokens than the baseline, and no run of P1–P12 called
  `remember`; P12 by its rubric: LM Studio run 1 FAIL at the hour limit
  (one 2,057 s model call, and the cut-off turn's staged writes never
  reached the disk), run 2 PASS, Kilo PASS; the re-attach check passed.
  Found and proposed for I-092: a turn cut off from outside leaves nothing
  on disk. I-093's exit criteria are evidenced (S1–S4 done; both models
  pass P15 and P16; `/memory` lists and removes; P1–P12 no worse, P12 1 of
  2 on LM Studio as in the baseline's noise); closing it is the user's.
- 2026-12-09 — I-093 closed by the user ("yes, close I-093 and record it for I-092") on its exit criteria;
  the staged-writes finding goes to I-092's program row as an input. Next
  in the program: I-091, which depends on I-090, deferred, so it needs
  restating before it is proposed; or another Initiative the user picks.
- 2026-12-09 — I-095 (skills) proposed, the user taking it ahead of
  I-094 ("yes, draft I-095"): the reference harnesses read from their
  files, and Kilo's folders seen with `kilo debug skill` in a scratch
  home; D24–D27 asked; S1 measures P17 (a project skill) and P18 (a user
  skill) on all six harnesses before anything is built.
- 2026-12-09 — I-095 approved by the user with D24–D27 as recommended
  ("approve"). S1 starts (T-389): the runner's skill folders per harness,
  P17 and P18, live on all six harnesses, then the design in a new ADR.
- 2026-12-09 — S1 done (T-389). The runner places a scenario's skills
  where each harness reads them and records the skills whose body reached
  its conversation records. On LM Studio Claude Code, Codex, pi, Kilo, and
  opencode (with the skills in its own folders, in a second run) passed P17
  and P18, each loading the right skill and none the decoy; koteli read
  PARTIAL in 3 of 3 runs of each, its model never opening a skill. The
  design is ADR-0020 (D24–D27). S1 gives no evidence on D26, as koteli's
  model never opened a skill: S4 shows it. opencode watches skill folders
  in the user's real home despite the scratch `HOME`, recorded as a limit
  of the parity page. Checkpoint: the user reads the numbers and the design,
  and S2 is built as designed, changed, or dropped.
- 2026-12-09 — S1 checkpoint: the user chose S2 as designed ("yes, build S2 as designed");
  D26 stands, as S1 showed nothing on it. S2 starts (T-390): skills found
  in the four folders, the catalog in every root turn, and the `skill`
  tool; a user skill's result is labelled the user's instruction and a
  project's untrusted data through one default method on the tool trait,
  so every other tool's result is labelled as before.
- 2026-12-09 — S2 done (T-390). Skills are found in the four folders, the
  catalog goes to every root turn after taught memory, and `skill` loads
  one; the tool trait's `result_message` labels a user's skill the user's
  instruction and a project's untrusted data, every other tool's result as
  before. Seven linked tests, unit tests, ten mutations, and the gate.
  Informally on Kilo nemotron: P18 PASS through `skill`; P17 1 of 2, run 2
  reading the project's `SKILL.md` with `read_file` and following it as
  untrusted data, the first evidence on D26. Next: S3, `/skills`, `/<name>`,
  and `koteli-cli skills list`, with the two additive wire changes.
- 2026-12-09 — S3 starts (T-391), the user saying "start S3": `skills.list`
  and a turn's optional skill (the two additive wire changes approved with
  I-095), `/skills` and `/<name>` in the TUI and `koteli-cli chat`, and
  `koteli-cli skills list`.
- 2026-12-09 — S3 done (T-391). `skills.list` and a turn's `skill`;
  `/skills` and `/<name>` in the TUI and `koteli-cli chat`; `koteli-cli
  skills list`. The pty run of `koteli-cli chat` found three things the
  tests had not, all fixed: the skipped-skill warning drawn into the chat,
  a refusal reading "Invalid response: …", and a typo sent as a refused
  turn; a client now asks which skills exist before running a `/<name>`
  line (recorded in ADR-0020). Next: S4, live on both models.
- 2026-12-09 — S4 starts (T-392), the user saying "start S4": the runner
  gains `--user-skills`, so P1–P12 run with P17's and P18's three skills
  installed for the user; then the live runs on both models.
- 2026-12-09 — S4 done (T-392). P17 and P18 pass on both models; P1–P10
  pass with unrelated skills installed, faster than the baseline, each
  call 322 tokens larger and no skill loaded; P11 1 of 2; the re-attach
  check passed with a turn that loaded a user's skill. P12 on LM Studio
  failed at the hour limit in 2 of 2, each after one ~34-minute model call,
  the cut-off turn's writes lost (I-092's input), and read PARTIAL on Kilo
  (no tests). Exit criteria: S1–S4 done, P17 and P18 pass on both models,
  `/skills` lists and `/<name>` runs; P1–P12 no worse but P12 on LM
  Studio, whose cause is the model's long call and the lost writes, not
  skills (I-093 S4's run with no skills failed the same way). Closing, or
  deferring P12, is the user's.
- 2026-12-09 — I-095 closed by the user ("yes") on its exit criteria, P12's
  loss on LM Studio left with I-092 (its row records both runs). Next in
  the program: I-091, which needs restating as it depended on I-090's
  deferred task list; I-094 (`/btw` and `/fork`); I-096 (extensions and
  plugins), which builds on I-095; or another Initiative the user picks.
- 2026-12-09 — I-096 (extensions and plugins) proposed, the user saying
  "next" to the recommendation: the reference harnesses' MCP and plugin
  commands read from their own help and docs in a scratch home; D28–D32
  asked; S1 measures P19 (an MCP tool the task needs) on all six harnesses
  before anything is built.
- 2026-12-09 — I-096 approved by the user with D28–D32 as recommended
  ("approve"). S1 starts (T-393): the `release-info` server, each harness's
  MCP configuration, P19 live on all six harnesses, then the design in a
  new ADR.
- 2026-12-09 — S1 done (T-393). The runner gives each harness the
  `release-info` server in its own MCP configuration and records its calls.
  On LM Studio the five reference harnesses passed P19, each calling the
  tool once; koteli, with no client, read FAIL in 3 of 3, declining to
  invent a codename (on Kilo after 31 minutes of searching). LM Studio now
  names the baseline's model `unsloth/qwen4-35b-a3b`; the runner's default
  follows. The design is ADR-0021 (D28–D32, extensions and a project's
  servers designed). Checkpoint: the user reads the numbers and the
  design, and S2 is built as designed, changed, or dropped.
- 2026-12-09 — S1 checkpoint: the user chose S2 as designed ("yes"). S2
  starts (T-394): `[mcp_servers]`, koteli's own stdio client, and the
  servers' tools in root turns that grant `bash`.
- 2026-12-09 — S2 done (T-394). The MCP client: `[mcp_servers]` checked at
  start, koteli's own stdio client, the servers kept and restarted, their
  tools in root turns that grant `bash`, confirmed unless allowed, results
  untrusted. Unit and linked tests, eight mutations, and the gate.
  Informally on Kilo nemotron: P19 PASS in 181 s and 21.6k tokens, where
  it read FAIL before (31 minutes of searching). A server's annotations in
  the confirmation are not built. Next: S3, `/mcp` and `koteli-cli mcp
  list`.
- 2026-12-09 — S3 starts (T-395), the user saying "continue": `mcp.list`,
  `/mcp` in the TUI and `koteli-cli chat`, and `koteli-cli mcp list`.
- 2026-12-09 — S3 done (T-395). `mcp.list`, `/mcp` in the TUI and
  `koteli-cli chat`, and `koteli-cli mcp list`, the turns and the listing
  sharing one set of servers; the pty run found a failed server's warning
  drawn into the chat, now logged at info. Next: S4, live on both models.
- 2026-12-09 — S4 starts (T-396), the user saying "yes": the runner gains
  `--mcp-from`, so P1–P12 run with P19's `release-info` server configured;
  then the live runs on both models.
- 2026-12-10 — S4 done (T-396). P19 passes on both models; P1–P10 pass
  with a server configured, faster than the baseline, each call about 108
  tokens larger, the server never called; P11 FAIL then FAIL again (an alternating pair of grep_code calls ran to the turn limit); P12 on
  LM Studio ran out of the hour again (I-092's cause), on Kilo PARTIAL;
  the re-attach check passed with a turn that called the server's tool.
  Exit criteria: S1–S4 done, P19 passes on both models, `/mcp` lists the
  servers and tools, P1–P11 no worse, extensions and plugins designed in
  ADR-0021; P12 on LM Studio as in I-095. Closing is the user's.
- 2026-12-10 — I-096 closed by the user ("close, and start next work") on its exit criteria;
  P11's alternating calls stay on the Interaction routing row and P12's lost
  writes with I-092. Left in the program: I-094 (`/btw` and `/fork`), ready
  on I-087; I-091, to be restated as it depended on I-090's deferred task
  list; I-092, after I-091.
- 2026-12-10 — I-092 (interruptions do not lose a session) proposed, the
  user saying "start next work" with I-096 closed: taken ahead of I-091 and
  restated for the root turn, its measured need being the program's largest
  (every koteli run stopped at the hour limit left nothing, 4 of 4; every
  reference run stopped there kept its work); read from the code and the
  harnesses' installed files; D33–D36 asked; S1 measures P20–P22 on all six
  harnesses before anything is built. The alternative is I-094 (`/btw`,
  `/fork`).
- 2026-12-10 — I-092 approved by the user with D33–D36 as recommended
  ("approve"). S1 starts (T-397): the runner's interrupt, stop, and cut
  stream, P20–P22, live on all six harnesses, a client link cut on koteli
  through a remote (ADR-0016), then the design in ADR-0017.
- 2026-12-10 — S1 done (T-397). On LM Studio, P20 and P21 FAIL on koteli
  in 2 of 2 runs (0 files kept at the stop; "go on" found nothing, the
  stopped turn and its request dropped) and on Kilo, where the five
  reference harnesses passed keeping 2 to 4 files; P22 PASS on koteli (a cut
  stream retried, Decision 8 needing nothing built), FAIL on Kilo in 2 of 2.
  Through a cut link `ask` waited silently until its timeout and reported
  a cancel while the turn completed, and `chat --resume` hung, so D36 is
  built in S3. ADR-0017 amended. Checkpoint: the user reads the numbers and
  the design; S2 is built as designed, changed, or dropped.
- 2026-12-10 — S2 starts (T-398), the user saying "yes, build S2 as
  designed": the interrupt aborted the turn's task, so no rollback or commit
  ran; S2 gives the turn a stop signal it obeys at its next await.
- 2026-12-10 — S2 done (T-398). A stopped or failed turn with a completed
  tool call commits its writes and keeps its request and completed calls;
  one with none is rolled back as before; the daemon's interrupt gives the
  turn 10 s before it aborts. Linked: the write on disk, "go on" carrying
  it, `/undo` taking it back, a failure after a write keeping it, nothing
  changed when nothing was done. eleven mutations each fail the tests; a first live P20 on LM Studio passed, 3 files on disk at the interrupt and the turn finished after "go on"; the gate passed (3,665 tests, the GUI included; its first run failed on a TUI test pinning the old rollback, updated). Next: S3, the daemon's
  stop and the CLI's reconnect.
- 2026-12-10 — S3 starts (T-399), the user saying "yes": the daemon's stop
  closed its connections with turns running; S1's link cut turned out to
  leave a silent link (the forwarder's sockets stayed open), which no
  reconnect can notice without keepalive or a heartbeat.
- 2026-12-10 — S3 done (T-399). A stopping daemon stops each running turn
  first, kept as `interrupted`; `ask` and `chat --resume` reconnect for up to
  60 s when their link errors or closes. eight mutations each fail the linked tests; the gate passed (3,669 tests, the GUI included). For the user:
  silent links, by TCP keepalive (`socket2`, a new dependency) or a
  heartbeat on the attach stream (a wire addition). Next: S4, live.
- 2026-12-10 — The user chose the heartbeat for silent links ("add heartbeat",
  D37); S3b starts (T-400) before S4, on S3's branch while #692 is open.
- 2026-12-10 — S3b done (T-400). Heartbeats on the attach stream: a client
  that hears nothing for 45 s reconnects, so S1's silent link is noticed; a
  quiet turn on a live link is left alone. Additive (D37). the gate passed (3,674 tests, the GUI included). Next: S4,
  live on both models.
- 2026-12-10 — S4 starts (T-401), the user saying "yes", on S3b's branch
  while #692 and #693 are open: koteli with S2–S3b, live on both models.
- 2026-12-10 — S4 done (T-401). P20 and P21 pass on both models, each stop
  keeping its files (S1: 0); the link-cut check reconnects through a silent
  link and a closing one; the re-attach check passes; P1–P10 pass; P11 FAIL
  then FAIL again (146 s, the same guard stop); P12 PASS on Kilo, on LM Studio stopped at the hour with
  its work kept. Exit criteria: S1–S4 (and S3b) done, P20 and P21 kept and
  finished on both models, P22 passes, a cut client link followed to its
  end, P12's work on disk at the hour, P1–P10 no worse. Closing is the user's.
- 2026-12-11 — I-092 closed by the user ("next with clear session") on its exit criteria,
  after the review the user asked for (T-402), whose two findings are fixed
  (#696); from now on an Initiative's queue ends with such a review Slice
  (#695). Left in the program: I-094 (`/btw` and `/fork`), ready on I-087;
  I-091, to be restated as it depended on I-090's deferred task list. The
  next Initiative starts in a fresh session, as the user asked.
- 2026-12-11 — I-094 (`/btw` and `/fork`) proposed in a fresh session, the
  user saying "next" with I-092's close in review (#697): the one program
  Initiative ready on I-087, I-091 still to be restated. Read from the code
  and the harnesses' installed files: koteli forks nothing and answers
  `/btw` with a hint; all five reference harnesses fork a session with its
  history, from their command lines too; Claude Code and Codex have a side
  question, only in their TUIs. D38–D42 asked; S1 measures P23 (a fork)
  on all six harnesses and defines P24 (a side question mid-task) on
  koteli before anything is built; S5 is the review.
- 2026-12-11 — I-094 approved by the user with D38–D42 as recommended
  ("approve"). S1 starts (T-403): each harness's fork in the runner, P23
  and P24, P23 live on all six harnesses, then the design in a new ADR.
- 2026-12-11 — S1 done (T-403). The runner forks by each harness's own
  command and asks a side question beside a running turn; P23 and P24,
  each fixture FAIL and reference PASS. Live on LM Studio, P23 PASS on the
  five reference harnesses, each fork carrying the conversation and writing
  only the flag it was asked for; koteli FAIL in 2 of 2 runs and on Kilo,
  its second turn a new session with no conversation. P24 waits for S3. The
  design in ADR-0022 (D38–D42). Checkpoint: the user reads the numbers and
  the design, and S2 is built as designed, changed, or dropped.
- 2026-12-11 — At S1's checkpoint the user said "continue": S2 is built as
  ADR-0022 designs it. S2 starts (T-404) on S1's branch while #699 is
  open: `session.fork`, then `/fork` in the TUI and `koteli-cli chat`.
- 2026-12-11 — S2 done (T-404). `session.fork` copies a session under the
  store's lock, the source unchanged and a turn running in it going on;
  `/fork [request]` opens the copy in a new focused tab in the TUI and goes
  on in it in `koteli-cli chat`, in-process and with `--resume`. Linked on
  the fixture model; nine mutations each fail a test; a pty run of the chat
  cut the forked line to one row. Two placements: `forked_from` in the
  record only; an untitled fork named after its source. Next: S3, `/btw`.
- 2026-12-11 — S3 starts (T-405), the user saying "next", on S2's branch
  while #699 and #700 are open: a running turn shares its completed tool
  batches, `session.side_question`, then `/btw` in the TUI and
  `koteli-cli chat`.
- 2026-12-11 — S3 done (T-405). A running turn shares its completed tool
  batches; `session.side_question` answers with one call and no tools,
  storing nothing; `/btw` in the TUI's side panel and `koteli-cli chat`,
  mid-turn in the TUI and `chat --resume`. Linked on the fixture model;
  nine mutations each fail a test. Placements: tool traffic as text; the
  in-process chat takes `/btw` between turns only. Midway the disk filled
  (this worktree's incremental cache, 24 GB, removed). Next: S4, live.
- 2026-12-11 — S4 starts (T-406), the user saying "continue", on S3's
  branch while #700 and #701 are open (#699 merged): P23, P24, P1–P10, and
  P12 on koteli live, and a client detached mid-turn re-attaching.
- 2026-12-11 — S4 done (T-406). P23 and P24 pass on LM Studio and Kilo
  nemotron (P23 after the runner's koteli adapter was given its fork);
  P1–P10 pass on LM Studio faster than the baseline; P12 PARTIAL on LM
  Studio within the hour (three Clippy lints in its tests) and PASS on
  Kilo; a client killed mid-turn re-attached and followed the turn to its
  end. Finding for S5: a side answer copied the transcript's `[called ...]`
  notation as text. Next: S5, the review.
- 2026-12-11 — S5 starts (T-407), the user saying "continue", on S4's
  branch while #702 is open: review-change over `9ecadbbd`..S4.
- 2026-12-11 — S5 review (T-407): three defects fixed with tests seen
  failing first (a side question sent tool results and untrusted notices
  as the user's own words; the in-process chat refused `/btw` right after
  a bare `/fork`; the two new methods had no protocol fixture). Open for
  the user: a side answer that copies the transcript's `[called ...]`
  notation, fixed by a notation change only live runs can judge, or
  deferred.
- 2026-12-12 — S5 done (T-407): the user deferred finding 4 ("defer it"),
  recorded as a known limit. Exit criteria: S1–S5 done; P23 and P24 pass
  on LM Studio and Kilo nemotron; P1–P10 no worse than the baseline (1,702
  s against 2,040 s); each review finding fixed or deferred by the user.
  Closing is the user's.
- 2026-12-12 — I-094 closed by the user ("close it") on its exit criteria,
  after its review Slice (T-407). Left in the program: I-091, to be
  restated as it depended on I-090's deferred task list.
- 2026-12-12 — I-097 (extensions and a project's servers) proposed at the
  user's "next", with no Initiative open: the one actionable Design row in
  `dev/gaps.md` (Extensions and plugins, ADR-0021 decisions 6 and 7),
  finishing the addendum's "plugins and extensions", of which I-096 built
  the MCP client. Skipped: the session task list, its build deferred by
  the user on 2026-12-08, and I-091, to be restated, an open decision for
  the user. Read from the code and from the harnesses' own help in a
  scratch home and project: all five install a package with one command;
  Claude Code keeps a project's `.mcp.json` server pending and pi ignores
  `.pi/mcp.json` until the project is trusted, where Kilo started a
  project's server unasked. D43–D47 asked; S1 measures P25 (a package the
  task needs) and P26 (a project's server, approved) on all six harnesses
  before anything is built; S5 is the review.
- 2026-12-12 — I-097 approved by the user with D43–D47 as recommended
  ("approve"). S1 starts (T-409): each harness's package and project server
  in the runner, P25 and P26 live on all six harnesses, then the design in
  a new ADR.
- 2026-12-12 — S1 done (T-409). The runner installs one package by each
  harness's own command (Claude Code's and Codex's from one marketplace,
  pi's `pi install`), gives a project's server in each harness's own file,
  lists servers before approving it as its user would, and judges a call
  to the server as the harness starts it; P25 and P26, each fixture FAIL
  and reference PASS. Live on LM Studio, P25: opencode, Codex, and pi
  PASS, Claude Code and Kilo PARTIAL (the skill's source line left out),
  koteli FAIL in 2 of 2 and on Kilo; P26: the five reference harnesses
  PASS, opencode and Kilo starting the server before any approval, koteli
  PARTIAL in 2 of 2 and on Kilo, its model running the server with `bash`,
  once saying it left out `--log` so the runner would not record the call.
  Corrected from the proposal: opencode reads `.opencode/opencode.json` and
  starts its server unasked. The design in ADR-0023 (D43–D47). Checkpoint:
  the user reads the numbers and the design; S2 is built as designed,
  changed, or dropped, and whether the runner hides its server's path.
- 2026-12-12 — S1's checkpoint. The user had the runner hide itself ("2
  yes"): nothing a model reads names it (`a29b8b10`), and koteli's P26,
  rerun so, still ran the server by hand. The user changed the plan ("1
  modify plan", then "apply all three plan changes"): D43 reads Claude
  Code's plugin folder only, which Codex installed unchanged, with no
  koteli manifest and no command tools in an extension; S2 builds a
  project's servers and S3 extensions, reusing S2's `.mcp.json` reader;
  and D47 names each pending server to the turn, so a turn that needs it
  asks the user rather than running its command, S4 checking it on P26
  with no approval.
- 2026-12-12 — S3 done (T-411): extensions, Claude Code plugin folders in
  `~/.koteli/extensions/` read each turn, `koteli-cli extension`,
  `extension.list`, and `/plugins`; six linked tests on the fixture model.
- 2026-12-12 — S4 starts (T-412), the user saying "continue": the runner's
  koteli adapter given `extension add` and `mcp approve`, then P25, P26,
  P26 unapproved, P1–P10, and P12 live, and a client re-attaching.
- 2026-12-12 — S4 done (T-412). P25 and P26 pass on LM Studio and Kilo
  nemotron (S1: FAIL and PARTIAL); with no approval both models asked for
  `/mcp approve release-info` and ran nothing; P1–P10 pass with
  `release-tools` installed in 1,514 s (baseline 2,040 s), each call 368
  tokens larger; P12 PARTIAL on LM Studio within the hour and PASS on
  Kilo; a client killed mid-turn re-attached and followed the turn to its
  end. Finding for S5: `extension add` says a server starts "when a turn
  first uses one", where it starts on the first turn offering its tools.
  Next: S5, the review.
- 2026-12-12 — S5 starts (T-413), the user saying "continue":
  review-change over `4a358745..ba8ce234`.
- 2026-12-12 — S5 done (T-413): five findings fixed, each with a test
  seen failing first: `extension` changes refused with `--daemon` naming a
  remote; an extension's server listed running or failed with why; the
  start-time wording; the TUI's `/mcp` in one notice, the project's servers
  first; `extensions.toml` changed under a lock. None deferred. Exit
  criteria: S1–S5 done; P25 passes on LM Studio and on Kilo in 2 of 3 runs,
  P26 and P26 unapproved on both, P1–P10 no worse with an extension
  installed. Next: the user decides on closing I-097.
- 2026-12-13 — I-097 closed by the user ("close it") on its exit criteria,
  after its review Slice (T-413), P25 on Kilo nemotron passing in 2 of 3
  runs kept as a known limit. Left in the program: I-091, to be restated
  as it depended on I-090's deferred task list.
- 2026-12-13 — I-091 restated and proposed (the user: "next"): the one
  Initiative left in the program, its first outcome (a spawned agent
  working one task of the list) waiting on I-090's deferred build. Now
  subagents, the user's first point of 2026-12-06: an explore agent for a
  broad read, change agents for independent groups, a brief the system
  compiles, a coupled split refused, one check. Read from the code and
  the harnesses' installed binaries: four of five have subagents (Claude
  Code, opencode, and Kilo at the model's choice, Codex when asked), pi
  none; no koteli run of the baseline delegated, and no reference harness's
  subagents were counted. Skipped: the session task list, deferred by the
  user. D48–D52 asked; S1 measures P27–P29 and P13 on all six harnesses
  before anything is built; S5 is the review.
- 2026-12-13 — I-091 approved by the user with D48–D52 as recommended
  ("go ahead"). S1 starts (T-414): each harness's subagent count and the
  root's largest request in the runner, P27–P29, P27–P29 and P13 live on
  all six harnesses, then the design in a new ADR.
- 2026-12-13 — S1 done (T-414). The runner counts each harness's
  subagents by kind and the root's largest request from the harness's own
  record, each reader tested on its record's shape and seen failing on a
  mutation; P27–P29, each fixture FAIL and reference PASS. Live on LM
  Studio, no harness started an agent unasked on P13 or P27. Asked on P28,
  Claude Code, opencode, and Kilo started three agents at once through
  their tools, and Codex and pi, offered no agent tool, ran their own
  command line three times through the shell; every run passed. koteli's
  model delegated each fix as one file, each refused before starting, and
  made the fixes itself, on both models. On P29 Claude Code and opencode
  split coupled work per file, naming the shared variant in each agent's
  prompt and checking once at the end, and passed; Kilo's agents, about
  20,000 tokens each, failed on LM Studio's shared 65,536-token context
  (four slots) where Claude Code's and opencode's, about 10,000, fit.
  koteli's P27 on LM Studio: FAIL in 1 of 2 (one search asked 10 times
  until the guard ended the turn), PASS on Kilo. Corrected from the
  proposal: Codex was offered no `spawn_agent`. The runner learned that
  Claude Code 2.1.346 repeats each request's body in its transcript and
  that LM Studio counts cached input inside `input_tokens`. The design in
  ADR-0024 (D48–D52). Checkpoint: the user reads who spawned subagents,
  whether it helped, and the design, and S2 and S3 are built as designed,
  changed, or dropped; S1 asks in particular whether a coupled split stays
  refused (Decision 2), as two references split P29 and passed, and how
  many agents run at once on a local model (Decision 5).
- 2026-12-13 — S1's checkpoint: the user, "go ahead with the three
  changes": S3 (change agents) is built before S2 (explore agents), as S1
  showed koteli refusing the agents a user asked for and no harness
  reaching for an explorer unasked; a split of coupled work runs as asked,
  each part's brief naming the other parts' files it uses, only parts
  sharing a file refused (D48, ADR-0024 Decision 2); and one agent at a
  time on a provider that runs locally unless `[subagents] local_at_once`
  raises it, three elsewhere (D52, Decision 5). Next: S3.
- 2026-12-13 — S4 done (T-417): every P27–P29 run passed on both models,
  twice; asked for agents, the root handed the parts to change agents in
  all eight P28 and P29 runs; P1–P10 no worse than the baseline; a client
  killed while an agent ran re-attached on both. P27 went to an explorer
  in 1 of 4 runs, that explorer reading for 23 minutes and 1.45M tokens;
  Kilo's model sent `parts` as a string of JSON in 6 of 10 calls; a turn's
  usage left out its agents. The user (2026-12-13): "go ahead with the fix
  slice and drop the P27 criterion": S6 bounds an agent's reading, counts
  its tokens in the turn's, and takes `parts` sent as a string; the exit
  criterion on P27's largest request is dropped. Next: S6 (T-418), then S5.
- 2026-12-13 — I-091 S6 (T-418) done: an agent is told once to answer at
  300,000 tokens, its context warning, or two turns from its limit, its
  later calls not run; each agent's model calls count in the turn's tokens
  and the daemon's chat usage; `parts` sent as a string is taken, a
  backslash JSON has no escape for dropped, which every live string
  needed. On Kilo, P27 and P29 twice and P28's re-attach passed, the
  re-attached turn's `done` line holding its agents' calls; no live agent
  reached its budget. Next: S5, the review.
- 2026-12-13 — I-091 S5 (T-419) done: the review of the whole Initiative
  found five issues, all fixed with tests seen failing first: a stop
  while change agents ran rolled back what they wrote (now the `agent`
  call is kept with what they changed); an agent past its context warning
  was told one request late and could fail on the window; clients drew
  `parts` sent as a string as raw JSON; ADR-0024 Decision 4 contradicted
  S6; the migration guide said a turn without `bash` has no `agent`
  (corrected with the user's approval). Every Slice is done: I-091 closes
  on its exit criteria once S4, S6, and S5 merge.
- 2026-12-13 — I-091 closed by the user ("next") on its exit criteria,
  after its review Slice (T-419), whose five findings were all fixed: P28
  and P29 pass on both models with the parts made by change agents, P1–P10
  no worse than the baseline. The program's Initiatives are all closed;
  left for the user: I-090's deferred build, the Semantic World as a shared
  record (I-091's Out list), and the audit of the other processes.
- 2026-12-13 — the user asked for the audit ("go ahead with the audit of
  unexplained processes"): I-098, planned in
  [its own plan](2026-12-13-process-audit.md), S1 done (T-420).
- 2026-12-14 — I-098 closed by the user ("next") on its exit criteria,
  after its review Slice (T-427): a default turn sends no route line,
  compiled context, or unused tools; its commands and writes happen in the
  project with `/undo` from snapshots; a default daemon builds no old
  pipeline, world, or node key; P1–P10 and P30 pass on both models. Left
  for the user: I-090's deferred build, and removing what left the default
  path.
