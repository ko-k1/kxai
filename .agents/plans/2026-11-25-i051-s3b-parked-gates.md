# I-051 S3b — a gate no turn waits on (plan)

Status: complete — approach chosen by the user 2026-11-25 ("Ask at your next message") and built (T-233).

Builds [ADR-0017](../../docs/adr/0017-interrupted-work-resumes.md) Decision 3.

- `ChatApprovals` refuses a gate only when no conversation owns the task. With one: an `automate` conversation decides by policy; otherwise the gate parks (per conversation), a notice is posted through a `NoticeBoard` (the S2 notice code, moved out of `ChatService` so the approvals share it), and the call waits up to 30 minutes.
- `run_turn` asks the parked gates of its conversation through the turn's prompt channel before its model runs; an unanswered prompt parks again.
- No wire or persisted change. The CLI's resume view shows notices as `·` lines.
- Tests: parked gate asked by the next turn (an ignored prompt parks again, an allow approves), a deny refuses, no turn within the limit refuses; the CLI notice line. Live: a resumed high-risk task parked its gate, `chat --resume` sent a message, answered `y`, and it merged.
