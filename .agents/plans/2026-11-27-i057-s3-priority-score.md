# I-057 S3 — the priority score (plan)

Status: done — agreed 2026-11-27; built and seen live (T-264).

Builds item 3 of the [scheduler design](../../docs/core/scheduler.md#domains-scoring-and-deadlock-design-i-057).

## Behavior

1. **Score** (`koteli-core::scheduler::ScoreParts`): `priority` `(255 - priority) * 1000`, `waited` 1 per minute queued (at most 600), `depth` 50 per ancestor the scheduler knows (from each queued or running task's `parent`), `dependents` 100 per registered task that depends on it, `risk` 75 elevated / 150 high (`brief.risk.level`), `deadline` 500 within 10 minutes / 200 within an hour; total is their sum. It replaces `(255 - priority) * 1000 + min(age_hours, 999)`; the queue is re-scored on each pass as today.
2. **Showing**: the scheduler reports each queued task's parts; the runtime snapshot carries them; the wire task summary gains optional `score` (`total` and `parts`, name and value); `koteli-cli task status` shows a queued task's `Score | 155062: priority 155000, waited 12, depth 50` (zero parts left out).

## Files

`crates/core/src/{scheduler.rs, runtime/{mod,lifecycle}.rs}`; `crates/application/src/daemon/tasks.rs`; `crates/protocol/src/task.rs`; the CLI's task status rows; docs (scheduler), `CHANGELOG.md`, trackers.

No persisted change; one optional wire field.

## Tests (each seen failing first)

Each part alone and the sum; the queue order follows the score (a dependency-bearing or high-risk task overtakes an earlier plain one; a long wait overtakes a newer task of equal parts); parts reach the snapshot and the wire; the status row. **Live**: with `workers = 1` and a held worker, three tasks queued behind it in arrival order (plain, plain, high-risk `src/auth.rs` with criteria): the high-risk one starts second; `task status` of a queued task shows its score.
