# I-072 S3 — steering kept across a restart (plan)

Status: done — agreed 2026-11-28; built and seen live (T-308).

Builds decisions 4–5, and the restart half of decision 2, of the [design](../../docs/core/execution-runtime.md#tools-without-waiting-and-steering-across-a-restart-design-i-072).

## Behavior

1. `koteli_core::execution`: a `ControlRequest` (`interrupt`, `take_control`) and two `CheckpointStore` methods, `set_control(task, Option<ControlRequest>)` and `control(task)`, defaulting to keeping nothing (as `append_ask` does).
2. `FileCheckpointStore` keeps it in `<task>.control.json`, `{"format": 1, "control": "interrupt"}`, replaced atomically (temp file, sync, rename), mode 0600; `None` deletes it; `remove` (the task settling) deletes it with the checkpoint and asks. A file with another format, or unreadable, is ignored with a warning (the worker runs as today).
3. The daemon's steer handler keeps `interrupt` and `take_control` before sending them, and clears on `release`; a failure to keep is logged, and the live worker is still steered.
4. A resume carries it to the retry's task id, as kept asks are carried (`Resumes::prepare`), and the factory hands it to the resumed worker, which starts `Interrupting` (so it pauses at its first boundary, publishing `Paused`) or `Controlled`.
5. A resumed worker whose conversation holds an `ask_human` asked without waiting and no answer to it is told once: `Your question asked without waiting ("…") got no answer before koteli restarted; decide yourself, and say what you assumed in your summary.` (from the checkpoint's messages; nothing new is stored).

## Files

`crates/core/src/execution/checkpoint.rs`; `crates/infrastructure/src/checkpoint_store.rs`; `crates/application/src/{daemon/agents.rs, agent/resumes.rs, agent/factory.rs}`; `crates/agents/src/worker/{context.rs, mod.rs, steering.rs}`; docs (execution runtime, the persisted-files list if one names `<task>.asks.jsonl`), `CHANGELOG.md`, trackers.

Persisted: the new file (approved in S1). No wire change.

## Tests (each seen failing first)

The store round-trips, clears, ignores another format, and `remove` deletes it; the steer handler keeps and clears; a resume carries it to the retry; a worker started with each request publishes `Paused` before its first model call or waits under control; the unanswered-question note appears once and not when the answer is in the conversation. **Live**: pause a running worker (`koteli-cli agent steer … interrupt` or the RPC), stop and restart the scratch daemon, and see the resumed worker paused, with no model call until `release`.
