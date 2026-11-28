# I-063 S2 — a message joins the running task it names (plan)

Status: done — agreed 2026-11-28; built and seen live (T-287). Tasks are found by the conversation id (their `session`).

Builds decisions 1–4 of the [design](../../docs/semantic/interaction-routing.md#task-injection-design-i-063).

## Behavior

1. When a chat turn start or `conversation.send` finds the conversation's turn running (today `TurnInProgress`), the daemon first looks for an injection: the running tasks that turn delegated (tasks whose `session` is the running turn's), each with its targets and running worker. The pure rule picks one: not a question (the router's question test); a task whose targets the message names (`router::named_files`), the newest if several; else, with exactly one running task, that one. No pick: refused as today.
2. The picked task's running worker gets the message as a steering ask (`agent steer … ask`, kept across a restart). No worker at that moment: refused with `task-… is not working right now; try again when it is`.
3. The send succeeds without a new turn: the result is the running turn's session with `joined_task: task-…` (an optional field of `ChatSessionStartResult`), and the conversation gets one notice quoting the message — `Sent to task-…: "<text>" (its worker reads it before its next step)` — appended when the turn ends (the store's notice queue), so the running turn never takes it as its own input. (One notice rather than a stored user message, so the next turn does not read it as an unanswered request.)
4. `koteli-cli conversation send` prints `Sent to task-…` for such a result.

## Files

`crates/application/src/{router.rs (`is_question`), daemon/chat.rs (the injection before `TurnInProgress`), daemon/chat/coding_task.rs (`CodingTaskRuntime`: running tasks of a session, an ask), daemon/chat/injection.rs (the pure pick)}`; `crates/protocol/src/chat.rs` (`joined_task`) and its literals; `apps/cli/src/commands/conversation*.rs` (the line); docs (interaction routing, conversational agent), `CHANGELOG.md`, trackers.

Wire: the optional `joined_task`. No persisted change beyond the notice.

## Tests (each seen failing first)

The pick: named targets, the newest of several, the sole task, a question, nothing named with several; refusal when no worker runs; the start result's wire shape with and without `joined_task`; a send while a turn runs injects and returns `joined_task`, and the notice is queued. **Live**: a stub chat turn delegates a held task on `src/lib.rs`; `conversation send` "also handle the empty case in src/lib.rs" returns `Sent to task-…`; the worker's next request carries the text; after the turn the conversation shows the notice.
