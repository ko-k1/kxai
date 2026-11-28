# I-075 S2 — re-routing a stalled attempt (plan)

Status: done — agreed 2026-11-29; built and seen live (T-318), decision 3 refined with the user: with no stronger tier the attempt runs on.

Builds decisions 1–5 of the [design](../../docs/operations/model-router.md#re-routing-a-stalled-attempt-design-i-075).

## Behavior

1. `koteli_shared::error::AgentError::Stalled(String)` (`stalled: <reason>`), failure kind `agent`.
2. `koteli_agents::worker::stall::StallWatch` (pure): fed each tool call and whether its result was an error, and at each model turn's start the number of files the worker changed so far; `reason()` is the first signal reached: 4 turns in a row whose every call failed; one call (name and arguments) 3 times in a row; for a worker that may write, 12 turns without a new change.
3. The worker's loop observer feeds it and, at the next model turn's start, ends the loop when it has a reason; the worker then fails with `Stalled(reason)` instead of the generic loop error.
4. `AgentBehaviorFactory::reroute_for_stall(task, reason)` (default none): the application's factory picks the next declared tier above the attempt's route (`fast` → `balanced` → `powerful`), or the strongest declared tier from a non-tier profile, records it as the task's route (`stalled on <model> (<reason>); continued on <tier>`), and returns the note.
5. The runtime, on `Stalled`, when not stopping, not yet stall-rerouted, and holding a checkpoint, continues the task elsewhere with that note (the context move's `continue_elsewhere`, once per task for each kind); else the failure stands.

## Files

`crates/shared/src/error.rs`; `crates/agents/src/worker/{stall.rs (new), events.rs, mod.rs}`; `crates/core/src/{agent.rs, runtime/outcome.rs, runtime/mod.rs}`; `crates/application/src/agent/factory.rs`; docs (model router "what exists today"), `CHANGELOG.md`, trackers.

Persisted: the new variant (approved in S1). No wire change beyond the error's text.

## Tests (each seen failing first)

`StallWatch`: each signal at its threshold and not below, a success or a change resetting it, a non-writer never stalling on edits; the worker failing `Stalled` from a scripted model that keeps failing a call; the runtime continuing a stalled task once, and failing it the second time or without a checkpoint; the factory's tier choice. **Live**: profiles `fast` and `balanced` on the stub; the stub fails every `read_file` on `fast`'s model name for a task, the attempt stalls, continues on `balanced`, merges, and `task status` shows the route.
