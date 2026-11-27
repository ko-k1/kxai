# I-059 S4c — `check_change` without waiting (plan)

Status: done — agreed 2026-11-27; built and seen live (T-274).

Builds the async tool dispatch part of item 6 of the [design](../../docs/mcp/architecture.md#peers-log-store-and-durable-inputs-design-i-059). Closes I-059.

## Behavior

1. `check_change` takes an optional `{"wait": false}`. Without it nothing changes (the worker waits for the build). With it, the tool checks the edits made so far in the background and answers at once: "check started on the edits so far; its result arrives before a later turn". It counts toward the attempt's 5 checks; while one background check runs, another `wait: false` is answered "a check is already running" (no second build slot).
2. Before each later model turn, a finished background check's result joins that turn as a message from koteli (`check_change result, started without waiting: …`, the same text a waiting call returns).
3. When the worker answers "done" while its background check still runs, the worker waits for it: a failed check sends the errors back for one more turn (as a waiting call would have shown them); a passed one lets the answer stand.
4. The background check belongs to the attempt: it is cancelled when the attempt ends, and its outcome counts in the attempt's `change_checks` as a waiting call's does.

## Files

`crates/agents/src/{check_change.rs, lib.rs, worker/{context,events,mod}.rs}`; `crates/application/src/agent/factory.rs` (hand the attempt's background checks to the worker); docs (the worker tool list in the agents docs, MCP architecture's built note), `CHANGELOG.md`, trackers.

No persisted or wire change; the tool's input schema gains an optional field.

## Tests (each seen failing first)

A `wait: false` call returns at once and the result reaches the next turn; a second one while the first runs is refused; the limit counts it; "done" with a running failing check gets one more turn with the errors, with a passing one ends; the outcome is in `change_checks`; dropping the attempt cancels the check. **Live**: the stub worker calls `check_change {"wait": false}` on a scratch Rust project with a compile error; the next request it gets carries the check's errors; the task's `change_checks` counts it.
