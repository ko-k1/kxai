# Ask owns its tasks

Status: complete — 2026-10-26 (merged in #42)

## Goal

Close the `dev/gaps.md` row "Cancelling an asked turn's tasks": a script
that runs `koteli-cli ask` learns whether the work it asked for got done,
and stopping an `ask` stops that work.

## Today (checked in code)

- `run_coding_task` waits for its task to end
  (`crates/application/src/daemon/chat/coding_task.rs`, `settle`), so when a
  turn completes, the tasks it delegated have ended too.
- Cancelling the turn (`chat_session.cancel`) drops that wait; the task it
  submitted runs on. `ask --timeout` and Ctrl+C cancel only the turn.
- `ask` exits 0 whenever the turn completed, whatever its tasks' outcome.
- Every task the turn delegates, split children included, records the
  conversation id as its `session` (`TaskSummary.session`), so the CLI can
  find them with `task.list` alone — no protocol change.

## Behavior

- After the turn ends (completed or failed), `ask` lists the daemon's tasks
  whose `session` is the turn's. Text mode writes one stderr line per task:
  `task <id> <state>: <description>` (children indented under their
  parent). `--output json` adds `tasks`: the session's task summaries.
- Exit status: 5 (operation failed) when a root task of the session — one
  whose parent is not in the session — ended Failed; the message names it.
  Children are left out because the coordinator folds their outcome into
  their parent. Otherwise as today.
- `--timeout` and Ctrl+C cancel the turn, then cancel each of the session's
  tasks that has not ended (Waiting or Active) and write
  `cancelled task <id>` to stderr. A task that ends in between is not an
  error; another cancellation failure is a stderr warning, not a new exit
  status (3 for the timeout, 5 for Ctrl+C, as today).

Not changed: what a TUI interrupt does to delegated tasks (the daemon-side
question of whether cancelling a turn should cancel its tasks is left to a
later change; this one is CLI only).

Known limit: when the agent re-delegates after a failure and the second
task passes, the first is still a Failed root, so `ask` exits 5; the reply
and the `tasks` list show both.

## Files

- `apps/cli/src/gateway/mod.rs`: a `SessionTaskGateway` trait (`&self`
  `list_tasks`, `cancel_task`), since the turn's gateway is shared while it
  streams.
- `apps/cli/src/gateway/daemon.rs`: `DaemonChatGateway` implements it on the
  control connection; its frame-level test covers both calls.
- `apps/cli/src/commands/ask.rs`: collect and report the session's tasks,
  exit 5 on a failed root, cancel unfinished tasks on timeout and Ctrl+C.
- Docs: `docs/agents/interaction-model.md` (the `ask` paragraph),
  `dev/gaps.md` (row to Done), `CHANGELOG.md` (the unreleased `ask` entry).

## Tests

- Fake gateway with session tasks: a failed root exits 5 and is named; a
  failed child under a passed root does not; tasks of other sessions are
  ignored; JSON lists the session's tasks.
- The timeout cancels the turn and then each unfinished session task, not
  the ended ones.
- `DaemonChatGateway` sends `task.list` and `task.cancel` on the control
  connection.
- Live: scratch daemon on the fake model; `ask --yes` whose task fails
  (no `cargo` on PATH) exits 5 and lists it; `ask --yes --timeout 1` leaves
  no running task of its session.

## Compatibility

`ask` is unreleased (Unreleased in `CHANGELOG.md`): the JSON `tasks` field
is additive, and the exit-5 rule lands before any release.

## Progress log

- 2026-10-26 — drafted on `feat/ask-session-tasks`. Next: agreement.
- 2026-10-26 — agreed as drafted. Built. The exit decision is a function of
  the report (`outcome`) so it is unit tested.
- 2026-10-26 — live, the premise of the cancellation half was false: the
  daemon already cancels the task a dropped turn waits on (`CancelOnDrop` in
  `crates/application/src/daemon/chat/coding_task.rs`, since 59fdf54), and
  the runtime cascades to its children — the scratch daemon's log showed the
  root and both children Cancelled before `ask` listed them, so the PR #41
  finding (tasks run on after a cancelled turn) was wrong. The CLI cancel loop and
  `SessionTaskGateway::cancel_task` were removed again; the change is the
  task report and exit 5, and the docs that said tasks run on are corrected.
