# I-051 S3 — suspend on provider outages (plan)

Status: complete — agreed by the user 2026-11-25 (suspended attempts recorded as `failed (provider)`) and built (T-232). The past-the-limit case is unit-tested only (no live run with a shortened limit, which would need a new setting).

Builds [ADR-0017](../../docs/adr/0017-interrupted-work-resumes.md) Decision 4. Decision 3 (a gate after a restart asked in the conversation) is split off to S3b: it needs a prompt outside any turn, a separate change.

## Today

An attempt whose model provider stays unavailable (after the HTTP client's own retries) ends the task `Failed (provider)`, keeping its checkpoint. Only `run_coding_task` resumes it, three times (30 s, 60 s, 60 s), as new retry tasks; a CLI task, or a task resumed at start (S2), just fails.

## Behavior

1. **The runtime suspends the task instead of failing it.** When an attempt fails with a provider-unavailable error and the task can continue (a code worker with a checkpoint), the runtime moves the task `Running -> Suspended` (an existing state), ends the attempt as `suspended (provider)` in its timing, and keeps the checkpoint.
2. **It tries again every 60 s for up to 30 minutes.** A runtime-owned timer queues the task again (`Suspended -> Queued`, a new allowed transition); its next attempt continues from the checkpoint (the path a stale-reads retry already uses), so that attempt's first model call is the probe. No extra probe request is sent. Each try that fails the same way suspends again; past 30 minutes since the first suspension, the task fails `Failed (provider)` as today.
3. **Suspended time is off the clock**: off the task's own time budget (as a human's gate answer is) and off `run_coding_task`'s wait deadline, so a turn waiting on a suspended task does not cancel it. The delegation's progress line says `suspended: the model provider is unavailable; trying again in 60s (until 14:32)`.
4. **Visible**: `task status`/`list` show `Suspended`; the TUI and GUI task views already render every task state; `TaskStateChanged`-style events are the existing ones (no new event).
5. `run_coding_task`'s own three cooldowns stay for what the runtime does not suspend (a split task's coordinator, a task without a checkpoint), unchanged.
6. A daemon stop while suspended: the task is restored interrupted and resumes at start (S2) like any other.

## Wire and persisted changes

- `TaskState` gains the transition `Suspended -> Queued` (no new value). Task records already accept `Suspended` (it is in `TaskState::ALL`). Attempt timing gains the outcome `suspended (provider)`: an additive enum value in the timing a task record keeps, which an older daemon refuses in that record (unknown variant) — ask: accept, or record it as `failed (provider)` to stay readable by older daemons.

## Files

- `crates/core/src/runtime/outcome.rs` (+ `mod.rs`, `dispatch.rs`, timing): the suspend branch, the timer, the 30-minute cap, time off the budget.
- `crates/shared/src/task.rs`: the transition.
- `crates/application/src/daemon/chat/coding_task.rs`: deadline off while suspended; the progress line.
- Docs: execution runtime (lifecycle, suspension section, Status), task system (states), conversational agent (provider outages), ADR-0017 status; `CHANGELOG.md`.

## Tests (each seen failing first)

- Runtime: a provider-unavailable attempt with a checkpoint suspends, not fails; the timer re-queues and the next attempt continues; a second outage suspends again; past the cap it fails as today; one without a checkpoint fails as today; a non-provider error never suspends.
- Transition table: `Suspended -> Queued` allowed, the rest unchanged.
- Pipeline: a suspended task's time does not count toward the wait deadline.
- **Live**: a stub copy answers 503 to worker calls for ~3 minutes, then recovers: `task status` shows `Suspended`, the delegation's progress says so, and the task then merges from its checkpoint; a second run keeps the stub down past a shortened cap (test-only setting) and sees `Failed (provider)`.
