# I-051 S2 — resume at start (plan)

Status: complete — agreed by the user 2026-11-24 and built (T-231). Changed from the plan: `resumes` is ignored, not refused, by older daemons (`Task` accepts unknown fields), so no migration guide was needed; the event is announced once a held notice is stored.

Builds [ADR-0017](../../docs/adr/0017-interrupted-work-resumes.md) decisions 1, 2, and 5 (gates after a restart and suspension are S3).

## Behavior

1. At `kotelid` start, before the leftover agent snapshots are removed, the daemon reads the `task_id` of each and keeps those tasks as **resume candidates**. Restoring task records still ends every unfinished task `Failed (interrupted)` as today (the record of what happened stays honest).
2. Once the runtime runs, each candidate that is a code worker whose checkpoint resumes (its edited files hash as recorded) is retried through the existing `retry_task_with(id, fresh = false)` path, so it resumes from its checkpoint as `task retry` does. Others stay interrupted; the daemon logs why (`no checkpoint`, `src/lib.rs changed`, `a coordinator`).
3. **No loop**: the retry carries `resumes: <original id>`. A candidate that itself carries `resumes` is not resumed again, so a task interrupted twice in a row waits for `task retry`.
4. **Notice**: when a resumed task ends, the daemon appends one message to the conversation in its `session`: role `user`, trust `untrusted_data`, source `task_notice`, text like `Task 1a2b… resumed after a daemon restart and merged: src/lib.rs` (or `…and failed: <reason>`). If a turn is running in that conversation, it is appended after the turn ends. It then publishes `ConversationNoticeAdded { session }` so clients that follow the conversation reload it.
5. Clients: the TUI and GUI show a `task_notice` message as a dim notice line, not as something the user typed (both read `source`, which every stored message already carries).

## Persisted and wire changes (ask first)

- **Task record**: `Task` gains `resumes: Option<TaskId>`, written only when set. A daemon older than this refuses a record that has it (unknown field), as with `plan` and `committed`. The conversation record needs **no** change: a notice is an ordinary `ChatMessage` (`trust` and `source` already exist), so ADR-0017's `notice` message kind is not needed and older daemons read such conversations; the ADR is amended to say so.
- **Event**: `ConversationNoticeAdded { session }`, additive; older clients skip unknown variants (S2b).

## Files

- `crates/application/src/daemon/bootstrap.rs`: collect candidates from snapshots; start resumes after the runtime runs.
- `crates/application/src/daemon/tasks.rs` (+ a small `resume_at_start.rs` beside it): choose and submit resumes; the notice watcher.
- `crates/application/src/daemon/chat/conversations.rs`: `append_notice` (waits for a running turn).
- `crates/shared/src/task.rs`: `resumes`; `crates/shared/src/event.rs`: the event.
- `apps/tui/src/…` and `apps/gui/src/…`: render `task_notice`; reload on the event.
- Docs: execution runtime (restart section, Status), conversational agent, event system, ADR-0017 amendment, a migration note in `docs/migrations/`, `CHANGELOG.md`.

## Tests (each seen failing first)

- Choosing candidates: resumes a clean checkpoint; skips changed files, no checkpoint, a coordinator, and a task that carries `resumes`.
- `append_notice`: appends to an idle conversation; waits for a running turn and lands after it.
- Task record round trip with and without `resumes`; event fixture.
- TUI/GUI: a `task_notice` message renders as a notice.
- **Live** ([live-check-delegation](../skills/live-check-delegation/SKILL.md)): a stub copy holds the worker's second model call; the driver kills `kotelid` (SIGKILL) during the hold, starts it again, and the task merges from its checkpoint, the conversation shows the notice (`koteli-cli conversation` / `chat --resume`), and the stub log shows the resumed conversation. A second check edits the target during the downtime and sees the task stay interrupted with the reason.
