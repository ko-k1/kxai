# I-072 S2 — `ask_human` without waiting (plan)

Status: done — agreed 2026-11-28; built and seen live (T-307).

Builds decision 1, and the in-attempt half of decision 2, of the [design](../../docs/core/execution-runtime.md#tools-without-waiting-and-steering-across-a-restart-design-i-072).

## Behavior

1. `ask_human` takes an optional `"wait": false`. With it, the tool reserves a question as today, starts the ask in a `BackgroundAnswers` holder owned by the attempt, and returns at once: `Asked without waiting: the human's answer joins a later turn; keep working on what does not depend on it.` A second question while one is pending is refused with that reason (no question spent).
2. The worker's next turn after the reply arrives gets `Answer to the question you asked without waiting ("<question>"): <the reply text as today>` with the turn's other messages.
3. An answer the worker gives while its question is pending waits for the reply, on the attempt's wait clock (not charged to the deadline), and gets one more turn with it; the deadline does not move while the worker works.
4. Dropping the attempt aborts the ask, which withdraws the question as cancelling a waiting attempt does; it stays counted. (The note to a worker resumed after a restart is S3, with the other restart behavior.)

## Files

`crates/agents/src/ask_human.rs` (the option, `BackgroundAnswers`, tests); `crates/agents/src/worker/{events.rs, context.rs, mod.rs}` (join the answer, as for background checks); `crates/application/src/agent/factory.rs` (hand the holder to the worker); docs (execution runtime "what exists today", worker agent tool list), `CHANGELOG.md`, trackers. No persisted or wire change.

## Tests (each seen failing first)

The tool returns at once with `wait: false` and the answer is taken later; a second pending question is refused without spending one; the worker's next turn carries the answer; an answer given while pending waits and gets the reply; dropping the holder aborts the ask. **Live**: the stub worker asks without waiting, writes its file on the next turn, and a later turn's request carries the human's answer, sent with `koteli-cli` while the task runs.
