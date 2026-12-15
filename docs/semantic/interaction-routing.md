---
title: Interaction Routing
tags: [semantic-world, interaction, routing, scope, interruption]
related: [semantic-world.md, state-model.md, cognitive-transaction.md, ../agents/interaction-model.md, ../adr/0006-chat-delegates-coding-tasks.md]
glossary: [Interaction Class, Task Injection]
priority: recommended
reading_order: 8
---

# Interaction Routing

Status: **Partial — design, proposed; a deterministic router that classes each chat turn and advises its model is built ([what exists today](#what-exists-today), I-056 S5), off unless `[router] mode = "advise"` since I-098 S2, and every message reaches the model (I-087 S2; from I-066 `decide` delegated a new task without one); [task injection](#task-injection-design-i-063) built (I-063 S2), and first for a message sent into a running turn, which joins the turn when no task takes it (2026-12-15), interruption from chat (I-074 S2), scopes that keep ephemeral turns out of later context (I-074 S3), and auto mode, the default when no agent is named, and its project checks (`run_checks`, I-085 S3) are built; a change naming nothing is a new task over the whole project in an empty one (I-086 S1) and one with no targets elsewhere (I-086 S2), which the turn's model makes itself or delegates (I-087 S1); an auto turn edits and runs commands itself (I-087 S1), and its delegation of one file or one coupled group is refused (I-087 S3)** as of 2026-12-15.

This page is part of the [Semantic World proposal](overview.md), accepted as the architectural direction by [ADR-0010](../adr/0010-semantic-world-direction.md). It describes intended behavior; the current runtime is described by the pages it links to.

## Purpose

The Interaction Layer is the boundary that converts human input into system-level interaction primitives.

It is not simply an LLM prompt classifier.

## Principle

Use deterministic parsing and state inspection first. Invoke an LLM only where semantic ambiguity requires it.

```text
User Input
   ↓
Parse
   ↓
Resolve Active Context
   ↓
Detect Target / Scope
   ↓
Semantic Interpretation if needed
   ↓
Route
```

## Interaction Classes

```text
Answer
Task Injection
New Task
World Mutation
Control / System Command
```

## Scope

```text
Ephemeral
Conversation
Task
Project
World
```

A simple conversational question can remain ephemeral and must not automatically pollute a long-running task.

## Simple vs Complex

Complexity is a routing property, not a personality trait of the model.

Examples:

```text
"Rustのtraitとは？"
→ Answer / Ephemeral

"READMEを修正して"
→ Task

"repository全体の認証を監査して"
→ Complex Task / Orchestration
```

The system should avoid invoking the full orchestrator for trivial interactions.

## Task Injection

A user may add work while a task is running.

The new request becomes a task or dependency rather than being appended blindly to the existing transcript.

## World Mutation

If an interaction changes authoritative state:

```text
Interaction
  ↓
World Mutation
  ↓
New World Version
  ↓
Impact Analysis
  ↓
Affected cognitive/task states
```

## Interruption

Interruption is not equivalent to cancellation.

An ephemeral interaction may run while a task continues.

A world mutation may invalidate only affected descendants.

## Return to Root

The runtime should not require:

```text
child completes
→ root resumes
```

Instead:

```text
World Change
→ dependency/impact analysis
→ unaffected tasks continue
→ stale tasks re-observe/rebase
→ invalid tasks suspend/replan
```

This makes interruption graph-based rather than stack-based.

## Scopes and interruption (design, I-074)

**Accepted by the user 2026-11-29 (I-074 S1), with every recommendation below. Decisions 1–3 built by S2, 4–5 by S3 ([what exists today](#what-exists-today)).**

### Evidence

- `router::route` classes a turn `new_task`, `answer`, or `control` (a
  client command) from its words and the project files and definitions it
  names (`crates/application/src/router.rs`); nothing records a scope.
- A message sent while the conversation's turn waits on a delegated task
  joins a running task as a steering ask (`injection::pick`: never a
  question; the newest task whose targets it names, else the only one).
- Steering `interrupt`, `release`, and `ask` exist, and an interrupt is kept
  across a restart (I-072 S3); nothing in chat sends them.
- A stored conversation message (`koteli_core::model::Message`) carries no
  scope; every later turn's request holds the whole history, and the
  compactor summarizes all of it.

### Decisions

1. **Interrupting words.** A message that is only a control phrase, after
   trimming, case and a final `.` or `!`, steers instead of joining:
   pause: `stop`, `wait`, `pause`, `hold on`, `待って`, `止めて`, `ストップ`;
   go on: `go on`, `continue`, `resume`, `続けて`. A message that starts
   with `instead,` / `instead:` / `代わりに` redirects: its rest goes to the
   worker as an ask `The human redirects this task: <rest>` (no pause, so the
   worker takes it before its next model call). Any longer message routes as
   today, so "stop using unwrap in src/a.rs" is a change, not a pause.
2. **Which task.** As injection picks one: the newest running task whose
   targets the message names, else the only one; with several and none
   named, nothing is steered and the conversation gets `Which task? <ids>:
   name its file`. A pause is the steering `interrupt` (kept across a
   restart), go on is `release`.
3. **What is shown.** A notice in the conversation (`Paused task-… — send
   "go on" to continue`, `Resumed task-…`, `Redirected task-…: "<rest>"`),
   and the worker's timeline shows the steering as today. It never cancels.
4. **Scopes.** Each routed turn's `Routing:` note gains its scope:
   `ephemeral` (an answer whose message names no project file or definition
   and joins no task), `project` (one that names some, or a new task), `task`
   (a message that joins, pauses, resumes, or redirects a task), and
   `conversation` (a client command).
5. **Ephemeral turns are kept out.** The user message of an ephemeral turn,
   and the answer to it, are marked (`scope: "ephemeral"`, an optional field
   on the stored message: a persisted, compatible addition). A later turn's
   request leaves out ephemeral exchanges older than its last 3 turns (a
   follow-up question still sees the answer it follows), and the compactor
   leaves them all out of what it summarizes; clients still show them.

### Decided

Decisions 1 to 5, accepted 2026-11-29, decision 5's persisted change (an
optional field on a stored message) among them.

## Summary

The Interaction Layer provides the human-to-runtime boundary, while the Semantic World and scheduler maintain long-lived task continuity.

## Deterministic router design (I-056)

**Accepted by the user 2026-11-27 (I-056 S1), with every decision below; built (S5), and `decide` delegating without a model call since I-066 (S5 first built it as withholding the turn's writing tools instead of delegating without a model call, agreed 2026-11-27); removed by I-087 S2, which reads `decide` as `advise`.**

### Evidence

- A chat turn delegates only when its model calls `run_coding_task`; the
  same message can be answered in one turn and delegated in the next, and
  nothing records why.
- The chat model sometimes edits files itself after being asked to delegate
  (the Kilo live check, T-247).

### Recommended shape

1. **Parse** the user's message deterministically: project files it names
   (paths that exist), definitions it names (entity ids by name in the
   Semantic World), and whether it asks for a change (an edit verb: add,
   change, fix, implement, refactor, remove, rename, update, write) or a
   question (`?`, how, what, why, explain, show).
2. **Route** to one class: `new_task` (a change that names an existing file
   or definition: targets are the named files and the files of the named
   definitions), `answer` (a question, or a change naming nothing), or
   `control` (a message starting with `/`, left to the client as today).
   Since I-083 R3 a change's targets also take the files it names that do
   not exist yet (`router::route_with_new_files`): a word that is a path
   with a `/`, or a name in backticks, ending in a file extension that
   starts with a letter, which the path policy lets a task write
   (`resolve_write`); never a URL, an absolute path, or one climbing out.
   WHY: a routed change is delegated with these targets and no model call,
   so a new file the router dropped (`src/stats.rs`, seen live) was one the
   worker could not write. A bare `Node.js` in prose is no file.
   Amended by I-086 (decided 2026-12-05, below): a change naming nothing
   is `new_task` too, over `.` in an empty project and with targets left to
   the turn's model elsewhere. WHY: in auto mode the class is the one
   signal the turn's model gets besides its prompt, and `answer` told it
   not to build; LM Studio answered the user's greenfield prompt with a
   menu of ideas ([I-086 plan](../../.agents/plans/2026-12-05-i086-a-request-to-build-is-built.md)).
3. **Advise, by default.** The turn's model receives a `Routing` note before
   the message (untrusted-data framing, like project instructions): the
   class, the targets, and the reason (`names src/math.rs and asks to fix
   add`); the chat client shows the same line. With `[router] mode =
   "decide"` a `new_task` turn calls `run_coding_task` itself with the
   message as the description and the routed targets, without a model call;
   `off` sends no note.

### Changes for the user to decide

- Config: `[router] mode = "advise" | "decide" | "off"` (default `advise`).
- Wire: the routing line as a turn notice (an existing notice kind).

### Decisions (accepted 2026-11-27)

1. The parse and the three classes above.
2. `advise` by default, `decide` and `off` by config.

Amended 2026-12-05 by the user (I-086 D1–D3), replacing decision 1's
"a change naming nothing is `answer`":

- D1: in an empty project, a change naming nothing is `new_task` with the
  target `.`, delegated as any routed change is (built, I-086 S1).
- D2: in a project with files, it is `new_task` with no targets, and the
  note tells the turn's model to choose them and delegate; scope `project`
  (built, I-086 S2).
- D3: a project is empty when its root holds nothing but entries whose
  names start with `.`.

Amended 2026-12-06 by the user (I-087 D2), replacing decision 2 and the
`decide` of item 3: every message reaches the turn's model, which makes the
change itself or delegates it; `advise` is the default, and `decide` is
read as `advise` with a warning (built, I-087 S2).

Amended 2026-12-13 by the user (I-098 S1's checkpoint, A1), replacing the
default of decision 2: `off` is the default, so a default turn's model gets
no route, the conversation no notice, and no turn is scoped ephemeral;
`advise` stays for a user who sets it (built, I-098 S2). WHY: no reference
harness sends the model a verdict about the user's message, and the router
scoped P8's follow-up "also accept the shape names in upper case" as an
ephemeral `answer`, which then left the model's later context.

## Task injection (design, I-063)

**Accepted by the user 2026-11-28 (I-063 S1), with every recommendation below (the trigger, a steering ask refused when no worker runs, no new turn with a notice). Built (S2, [what exists today](#what-exists-today)), with one notice quoting the message instead of a stored user message.**

### Evidence

- A conversation runs one turn at a time: a start or `conversation.send`
  while its turn runs is refused (`TurnInProgress`, `daemon/chat.rs`).
- A turn that delegates (`run_coding_task`) waits for the task's outcome,
  so while a task the user asked for runs, the conversation is busy and a
  correction ("also handle the empty case in `add`") is refused; sent from
  another conversation it becomes a second task on the same files, which
  waits on or conflicts with the first.
- A running worker takes a steering ask before its next model turn, kept
  across a restart (`agent steer … ask`, I-059 S4b); the router finds the
  files a message names (I-062 S2).

### Decisions

1. **When a message is an injection.** A `conversation.send` (or a chat
   turn start) for a conversation whose turn is running, whose message names
   a file or definition of a task that turn delegated and is still running,
   or, when that turn runs exactly one task, any message that is not a
   question. Otherwise the send is refused as today. Messages to other
   conversations are not injected (a non-goal).
2. **What it becomes.** A steering ask to that task's running worker, the
   user's words as they are; when the task has no worker running at that
   moment (being validated, reviewed, or between attempts), the send is
   answered `task-… is not working right now (validating); try again when it
   is` and nothing is delivered. *Alternative*: a follow-up task depending
   on the running one, which runs after it (no mid-flight change, but the
   first task may finish the wrong thing).
3. **What is shown.** No new turn and no model call: the send's result
   names the running turn's session and the task it joined (`joined_task`,
   an optional field of the start result), the conversation keeps the
   user's message and a notice `Sent to task-… (its worker reads it before
   its next step)`, and the turn's stream shows the worker's human message
   as it already does for steering.
4. **Several running tasks.** The one whose targets the message names; when
   it names files of several, the one started last; a message naming none,
   with several running, is refused as today.
5. **A question.** Never injected: it is refused while the turn runs, as
   today, and answered by the next turn (S3 checks it).

### Decided

- Decision 1 (the trigger), 2 (a steering ask, refusing when no worker
  runs), and 3 (no new turn; a notice), accepted 2026-11-28.
- Wire (accepted): an optional `joined_task` on the start result. No persisted change
  beyond the conversation's stored message and notice.

## What exists today

A chat turn can hand scoped coding work to the task pipeline through
`run_coding_task` ([ADR-0006](../adr/0006-chat-delegates-coding-tasks.md)).
The model still makes the call, but since I-056 S5 a deterministic router
(`koteli-application::router`) reads each fresh turn's last user message:
the project files it names (through the path policy), the Rust definitions
it names (from the Semantic World's entities), a change word, or a question
(a trailing `?` or a leading how/what/why/explain/show/where/which). It
classes the turn `new_task` (a change naming files or definitions; targets
are those files), `answer`, or `control` (`/…`), with a reason. In an empty
project, whose root holds nothing but dot-entries (`.git`, `.koteli`; a root
that cannot be listed counts as not empty), a change naming nothing is
`new_task` over `.`, the whole project, with the reason `asks to <verb> in
an empty project` and scope `project` (I-086 S1): "create some useful cli
for linux terminal qol" in a new directory reaches the turn's model as
project work over `.`, where it was an `answer` the model could build or
not. A question, a message with no change
word, and a change naming new files route as before. In a project with
files, a change naming nothing is `new_task` with no targets (I-086 S2),
with the reason `asks to <verb> but names no project file or definition`
and scope `project`, where it was an ephemeral `answer`: the turn's model
finds the files (`Route::is_targeted_task` holds only for a `new_task`
with targets). Under `[router] mode = "advise"` (the default until I-098
S2; unset, the mode is now `off`, [migration](../migrations/2026-12-a-plain-default-turn.md)), a
`Routing: …` note goes ahead of the
conversation on the turn's model calls (untrusted data, source `router`,
after the project instructions, never stored), and once a `new_task` turn
with targets ends the conversation gets a notice with the same line (one
with no targets, an `answer`, or a `control` turn gets none, so turns do not
crowd it and advice meant for the model is not shown as the user's). Every
message reaches the turn's model, which keeps what its profile grants and
makes a change itself or delegates it (I-087 S2). From I-082 S5 until then
the default was `"decide"`, under which a fresh `new_task` turn with
targets ran without a chat model call (I-066): a routed backend called
`run_coding_task` with the message and the routed files, so a follow-up
such as "now fix that in src/util.rs" reached a worker that saw none of
the turns before it, and a one-file change became a task. A `"decide"`
setting is now read as `"advise"`, and the daemon's log and
`koteli-cli config validate` warn of it (`[router] mode = "decide" is read
as "advise"`) until the next release
([migration](../migrations/2026-12-the-root-edits.md)). `"off"`
routes nothing. A retry is not routed.

Auto mode (the default since 2026-11-29, [migration](../migrations/2026-11-auto-mode-default.md)):
a turn whose profile is `auto` (`koteli_protocol::AUTO_AGENT`), or that names
none while `default_agent` is unset or `auto`, runs with no role profile and
is routed by `[router] mode`, as a named agent's turn is (I-087 S2;
until then as under `"decide"`, whatever the setting said). Since I-087 S1
its own tools read, write, and edit files, run commands, and read
the web, as a `build` turn's do, and each write and each command is
confirmed unless the session allowed them: unlike a `build` turn's, even a
command the shell's risk check runs unasked (`ls`, `git status`,
`cargo test`) asks (I-087 D1). Before, it could only read and delegate. On a
daemon whose `[agent_shell].mode` is `"disabled"` it has no shell. It may delegate with `run_coding_task` (its worker, checks,
review, and the user's approval of the delegation govern the task), but
a delegation whose targets are one file, or files that use each other, is
refused before any task starts, naming the files and what joins them, so
the turn makes that change itself (I-087 S3,
[the guard](../agents/conversational-agent.md#delegating-coding-tasks)), and
check the project with `run_checks`, which runs validation's build, lint,
and test checks on the files as they are, with no task, confirmed like a
delegation (I-085 S3). It runs on the daemon's model with a short prompt of
its own: make a change itself, small or with files that depend on each
other, and delegate only a change whose parts can be made independently;
check, build, or test the project with `run_checks` or a command; and
decide from the conversation which earlier messages belong to the new
request. Since I-087 S2 a change naming project files reaches it too,
with the turns before it. A
request to verify or check routes `answer` (no change word), so it reaches
the chat model, which picks the tool. A named agent runs on its profile.
Seen in linked tests on the real binaries
(`apps/cli/tests/end_to_end`): with no agent named, `now fix that in
src/util.rs` after `what does helper do` reached the model with the first
turn and its routing note, and no task started (I-087 S2; such a change
had merged without a chat model call); with `--agent build`, and with
`mode = "decide"` set, the model answered `change src/util.rs …` and no
task started; `verify the workspace builds` on a project that
did not compile ran `run_checks`, answered naming the failed `TypeCheck`,
started no task, and `ask` exited 0 (I-085 S3).

Task injection (I-063 S2): a chat turn start or `conversation.send` for a
conversation whose turn is running first looks at the unfinished tasks that
conversation delegated (and their descendants), each with its running
worker. A message that is not a question joins the newest task whose
targets it names, or, with exactly one running, that one: its running
worker gets the message as a steering ask (kept with the task across a
restart), the send returns the running turn's session with `joined_task`
and starts no turn, and the conversation gets a notice once the turn ends,
`Sent to task-…: "<message>" (its worker reads it before its next step)`;
`koteli-cli chat --resume` sends a line typed while it follows a running
turn at once (a line answering a prompt the turn waits on still answers
it; `/exit` ends the chat once the turn ends, other `/` commands are taken
after it) and prints `Sent to task-…` or `Not sent: …` (I-067 S2). With no worker running
at that moment the send is refused (`task-… is not working right now; try
again when it is`, conflict); a message that joins no task is refused as
before (`TurnInProgress`). Seen live (I-063 S3): a question sent while the
task runs is refused and never reaches the worker; once the turn has ended a
change request starts a new turn (no `joined_task`); a message naming the
file of a coordinated task joins the child step working on it, not the
coordinator (the newest task naming it); with several running and none
named, the send is refused. The client
surfaces (CLI, TUI, TCP, HTTP) are described by the separate
[interaction model](../agents/interaction-model.md).

A message sent into the running turn (`session.steer`, 2026-12-15; the TUI's
`Enter` while a turn runs) goes through injection first, with the same
picking, control phrases, and notices: a task that takes it answers
`joined: task` and the turn never sees it, and a task with no worker running
at that moment refuses it as above, so the TUI keeps it for the next turn.
What joins no task (a question, or a message naming no file while several
tasks run, as a coordinated task and its step do) joins the running turn
instead of being refused: the turn reads it before its next model call, or
after an answer it was writing, which then goes on to answer it; a turn
waiting on `run_coding_task` reads it once the task ends. Seen through the
TUI on a scripted model: `in src/a.rs, use a map instead`, sent while a
coordinated task's step on `src/a.rs` ran, joined that task; `use a map
instead` joined the turn after the task merged.


Scopes (I-074 S3): each routed turn's `Routing:` line ends with its scope
(`…; scope ephemeral)`): `ephemeral` for an answer naming no project file or
definition, `project` for one naming some or for a new task, `conversation`
for a client command (a message that joins or steers a task starts no turn
and gets the notice instead). When an ephemeral turn ends, its messages
(the question, the answer, any tool calls) are marked `scope: "ephemeral"`
on the stored message (`ChatMessage::scope`, absent when unset), and every
later request leaves them out once they precede the conversation's last 3
user requests (`scopes::ScopedChatBackend`, around the chat backend like the
guidance messages); `conversation.compact` leaves them out of what it
summarizes. The conversation, and what clients show, keep them. A plain word
names a definition only when it has at least 3 characters and is not a
common English word or a generic name (`the`, `what`, `new`, `get`, `main`,
…: `router::PLAIN_WORDS`); a word written as code (in backticks, or with
`::`, `_`, `()`, or an inner capital) always may, so "what is a trait?" is
`ephemeral` in a project with `fn a`, and "what does `a` return?" is not.

Interruption (I-074 S2): before joining, a message that is only a control
phrase (`injection::control_of`, after trimming, case, and a final `.`,
`!`, `。`, `！`) steers the task injection would pick instead: `stop`,
`wait`, `pause`, `hold on`, `待って`, `止めて`, `ストップ` pause its worker (the
steering `interrupt`, first kept in `<task>.control.json` so a resumed
worker stays paused); `go on`, `continue`, `resume`, `続けて` release it and
forget the kept pause; a message starting with `instead,`, `instead:`, or
`代わりに` hands its rest to the worker as a kept ask `The human redirects
this task: <rest>`, without a pause. The conversation gets `Paused task-… —
send "go on" to continue`, `Resumed task-…`, or `Redirected task-…:
"<rest>"`; with several tasks running and none named it gets `Which task?
<ids>: name its file` and nothing is steered. No turn starts, and nothing is
cancelled. A longer message routes as before.
## Related documents

- [Semantic World](semantic-world.md)
- [State Model](state-model.md)
- [Cognitive Transaction](cognitive-transaction.md)
- [Interaction model (client surfaces)](../agents/interaction-model.md)
- [ADR-0006: Chat turns delegate coding tasks](../adr/0006-chat-delegates-coding-tasks.md)
