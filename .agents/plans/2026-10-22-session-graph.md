# Sessions own the graph; tasks come only from agents

Status: complete — 2026-10-26 (S1–S3; S3 merged in #40)

## Goal

A chat session is the frame of work. Its graph shows the orchestration
behind it: the session's chat agent as the root card, the tasks it
delegated, and the coordinators and workers under them, watched and steered
there. A task is a unit of work inside a session, and only agents create
tasks, by their own judgment. Global task and agent views stay as an
overview that names each task's session.

Decided with the user (2026-10-22): remove every way a human creates a task
directly; the session's chat agent is the root card; keep the global task
list and all-agents view as an overview.

## Today (checked in code)

- `Task` and `TaskSummary` carry no session. Delegation
  (`crates/application/src/daemon/chat/coding_task.rs`, `task_for`) builds a
  task through `SubmitTaskParams` and `build_task` and submits it straight to
  the runtime; the turn's `conversation_id` is in `start_agent_turn`
  (`daemon/chat.rs`) but never reaches the tool (`DelegatingTurn` has no id).
- Graphs scope by task or show everything; the chat agent is not a node.
- Eight human submit paths: TCP `submit_task` (`RpcMethod::SubmitTask`),
  `POST /api/tasks`, the dashboard's `+ New`, `DaemonClient::submit_task`,
  CLI `task create` (daemon and self-contained local gateway), the TUI
  submit form (`Mode::Submit`, `n`), and the GUI submit form. Only these
  call `TaskService::submit_task`. Retry re-submits a copy through the
  runtime directly.

## Phases (one PR each, in order)

### S1 — Tasks belong to a session (additive)

- `Task` gains `session: Option<String>` (serde default, the conversation
  id); `TaskSummary` gains the same, optional on the wire.
- Delegation threads the turn's `conversation_id` through `DelegatingTurn`
  and `RunCodingTask` into `task_for`. A coordinator's child tasks and a
  retry inherit their task's session (runtime child submission and
  `clone_for_retry`).
- The global task lists (web, TUI, GUI, CLI `task list`) show each task's
  session (short id) and nest child tasks under their parent.

### S2 — The graph is per session, rooted at the chat agent

- A session graph: a root card for the session's chat agent (title from the
  session, state from its turn), the agents of the tasks it delegated under
  it, and coordinators and workers below; task frames are not drawn (cards
  already name their task).
- TUI: each chat tab is a session; `/graph` (and `ctrl+g`) in a chat tab
  opens that session's graph. The root card's pane is the chat itself: it
  shows the turn's state and offers Interrupt (the existing turn cancel);
  Ask from the root focuses the chat composer. Worker steering is unchanged.
- Web: the sidebar lists sessions (from tasks' `session`, labelled by the
  first delegated task and a short id) plus the overview; a session opens
  its graph. The root card is read-only on the web (chat RPCs are TCP-only);
  its pane says to continue in the TUI.
- Overview: the all-agents canvas groups cards under one root per session.

### S3 — Remove human task creation (breaking; user-approved exception)

- Remove: `RpcMethod::SubmitTask` (old callers get a clear
  `method_removed: tasks are created by agents; ask in a chat` error for one
  migration release, then `method_not_found`), `POST /api/tasks` (405 with
  the same message for one release), `DaemonClient::submit_task`, the
  dashboard `+ New`, CLI `task create` (prints the same guidance and exits
  with the invalid-input status for one release), the TUI submit form and
  `n`, the GUI submit form, and `TaskService::submit_task`.
- Keep: `SubmitTaskParams` and `build_task` as delegation's internal
  validation (moved out of the public protocol if nothing else uses them);
  cancel and retry (human controls on agent-created tasks).
- Tests that submitted through the removed paths create tasks through the
  runtime in `test_support`. The two Windows ConPTY scenarios that press `n`
  are rewritten to delegate through chat with a tool-calling test model;
  they cannot be run here (Windows-only) and are marked so.
- `docs/migrations/2026-10-session-owned-tasks.md` (new guide): what was
  removed, the error each old caller now sees, and how to get the same
  outcome (ask a chat; scripts use `koteli-cli chat` with a prompt).

## Behavior and compatibility

- S1, S2: additive wire fields (`session` on `TaskSummary`, defaulting to
  none); no persisted schema changes beyond the in-memory journal.
- S3: breaks a public RPC, an HTTP route, a CLI command, and the client
  library. `.agents/rules/compatibility.md` allows breaks only for listed
  technical reasons and a product decision is not one, so this needs the
  user's explicit approval as an exception; it still ships the rule's
  migration guide, clear errors for one release, docs, and changelog.
- With the offline `mock` provider no task ever starts (it never delegates),
  so task lists and graphs stay empty without a real or tool-calling model.

## Tests

- S1: delegated tasks, their children, and retries carry the session;
  `TaskSummary` round-trips with and without it; lists nest children.
- S2: session graph layout (root, delegated tasks, workers), TUI `/graph`
  from a chat tab, root pane interrupt, web session list and grouping.
- S3: each removed path answers with its guidance error; the method table,
  OpenAPI, and route tests follow; no production caller of the removed
  service remains (a boundary check in `scripts/`).

## Verification

Per phase: focused tests, `bun test`, the full gate; live against a daemon
on the fake OpenAI-compatible model extended to call `run_coding_task`
from chat, through the TUI in tmux and the dashboard in headless Chromium.

## Approvals needed

- S3's breaking removal as an exception to the compatibility rule.
- File deletions in S3: `apps/tui/src/view/submit.rs`,
  `apps/tui/src/update/submit.rs`, `apps/tui/src/model/submit.rs`,
  `apps/cli/src/commands/task/create.rs` (replaced by a short guidance
  stub), and the GUI submit form code in `apps/gui`.
- A new migration guide in `docs/migrations/`.

## Progress log

- 2026-10-22 — plan drafted on `feat/session-graph` (stacked on #36).
  Next: agreement.
- 2026-10-22 — agreed as drafted: S3 approved as an exception to the
  compatibility rule, with the listed file deletions and the new migration
  guide; the web root card is view-only. Next: S1.
- 2026-10-22 — the owner asked that the docs record their intent and the gap
  carefully so its meaning is not lost: ADR-0012 keeps their words verbatim,
  the glossary, vision, task-system, and roadmap name it, and
  `dev/gaps.md` lists every missing part.
- 2026-10-24 — S1 built. Changes from the draft: the runtime, not each agent,
  sets a child task's `parent` and session (overriding any claim), and tasks
  gain `parent` so lists can nest; one nesting rule, `task_tree` in the
  protocol crate (mirrored in `graph.js`), serves every list. Verified:
  core runtime 19, application task and delegation tests, protocol 7 task
  tests, CLI 71, TUI 626, GUI 26 (checked locally; the gate excludes it),
  bun 35. Next: S2.
- 2026-10-24 — S2 built. Changes from the draft: there is no chat-turn event
  on the bus, so the root's state is the turn's only in the TUI that runs
  the chat and is otherwise derived from its tasks (`working`/`idle`); the
  TUI has chat tabs, so `/graph` and Ctrl+G open the focused chat's session,
  and `g` in a session graph opens the overview (`/graph` used to). The root
  pane's interrupt reuses the chat's own (daemon cancel, then local abort)
  without arming. Verified: bun 41, TUI graph 47, live against a scratch
  daemon on the fake model — a TUI chat delegated, Ctrl+G showed root →
  coordinator → two workers, Enter opened the root pane, Alt+i interrupted
  a running turn, Tab returned to chat, `g` showed the overview; the
  dashboard in headless Chromium listed both sessions, drew each session's
  graph and the overview (2 roots, 8 cards), the root pane had no composer,
  no page errors. Live checks need a scratch `HOME`: the daemon reads
  profiles only from `HOME/.koteli`. Next: S3.
- 2026-10-26 — S3 built. Changes from the draft:
  - The removed RPC answers with the existing `method_not_found` code plus
    guidance, not a new code: old clients cannot parse an unknown code.
  - `SubmitTaskParams` became the application's `TaskRequest` (no serde,
    only the fields `build_task` reads). Tests start tasks through
    `DaemonApplication::create_test_task` behind a `test-support` feature.
  - `task create` parses any old invocation (hidden), so old flags still
    reach the guidance. `commands/task/args.rs`, which only mapped those
    flags, was deleted with it; it was not on the approved list.
  - The draft's "scripts use `koteli-cli chat` with a prompt" was wrong:
    that command takes no prompt and runs self-contained. The guide and the
    gaps say scripts have no replacement yet.
  - The ConPTY scenarios' `[n] new` waits were already stale (that hint
    shows only in developer mode) and now wait for the list's title.
  Verified: protocol, application, kotelid, client, CLI (unit and binary),
  TUI 630, GUI 24 (project flake), bun 41. Both rewritten acceptance
  scenarios pass on Linux through portable-pty with the harness's isolated
  `HOME` (not run on Windows ConPTY).
