# I-074 S2 — interrupting a running task from chat (plan)

Status: done — agreed 2026-11-29; built and seen live (T-314).

Builds decisions 1–3 of the [design](../../docs/semantic/interaction-routing.md#scopes-and-interruption-design-i-074).

## Behavior

1. `injection::control_of(message)` (pure): `Pause` for a message that is only `stop`, `wait`, `pause`, `hold on`, `待って`, `止めて`, `ストップ` (after trimming, case, and a final `.`, `!`, `。`, or `！`); `Resume` for `go on`, `continue`, `resume`, `続けて`; `Redirect(rest)` for one starting with `instead,` / `instead:` / `代わりに` (and a non-empty rest); else none.
2. `injection::pick_steered(running, named)`: the task injection would pick, or `Ambiguous(ids)` when several run and none is named.
3. `CodingTaskPipeline::steer_worker(task, agent, control)`: a pause keeps `interrupt` (`set_control`) and sends `AgentSteer::Interrupt`; resume clears it and sends `Release`; redirect is a kept ask `The human redirects this task: <rest>` (through `ask_worker`). `CodingTaskRuntime` gains `steer(agent, AgentSteer)`.
4. `ChatService::inject` handles a control message before joining: it steers the picked task and appends the notice (`Paused task-… — send "go on" to continue`, `Resumed task-…`, `Redirected task-…: "<rest>"`), or with several running and none named appends `Which task? <ids>: name its file` and steers nothing; either way no new turn starts (the running turn's session is returned, `joined_task` set when one was steered).

## Files

`crates/application/src/daemon/{chat.rs, chat/injection.rs, chat/coding_task.rs, chat/coding_task/tests.rs}`; docs (interaction routing "what exists today", conversational agent), `CHANGELOG.md`, trackers. No persisted or wire change (the control file is I-072's).

## Tests (each seen failing first)

The phrase table (each word, punctuation, longer messages that are not control, redirect with and without a rest); the ambiguous pick; `steer_worker` sends and keeps each action. **Live**: a held stub worker; `conversation.send` "wait" → the worker is `paused` (`agent inspect`) with the notice in the conversation; "go on" → it runs and the task merges.
