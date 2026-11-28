# I-073 S2 — domain spend limits (plan)

Status: done — agreed 2026-11-29; built and seen live (T-311).

Builds decisions 1–5 of the [design](../../docs/core/scheduler.md#domain-spend-limits-and-named-domains-design-i-073).

## Behavior

1. `UsageRecord` gains `domain: Option<String>` (serde default, skipped when none), set from `domain_of` when the record is written.
2. `koteli_core::domain_spend` (pure): `SpendLimits` (every domain's and per-domain `max_tokens`, `max_usd`, `window_hours`); `spent(domain, records, running, now, window)`, summing `total_tokens()` and the priced cost of each finished record whose `finished_at` is in the window and whose `domain` matches, plus the attempts running tasks of that domain already finished; `refusal(...)` → `None`, or `domain <d> spent <n> of <limit> tokens (or $x of $y) in the last <h> h; it frees from <time UTC>`, the time being when the oldest counted record leaves the window.
3. `[scheduler.spend]` and `[scheduler.spend.domains."<d>"]` parse into `SpendLimits`; 0 or absent is no limit.
4. `run_coding_task` refuses a delegation whose domain is spent, before the task is submitted (beside the existing high-risk refusal), reading the usage log and the runtime's running tasks; a log that cannot be read refuses nothing (logged).

## Files

`crates/core/src/{execution/usage_log.rs, domain_spend.rs, lib.rs}`; `crates/application/src/daemon/{config.rs, bootstrap.rs, chat/coding_task.rs}`; docs (scheduler "what exists today", configuration), `CHANGELOG.md`, trackers.

Persisted: the optional field (approved in S1). No wire change.

## Limits

The attempt a running task is in counts only once it ends: the runtime records an attempt's usage at its end. Recorded as missing.

## Tests (each seen failing first)

Spend sums only the domain's records in the window, running tasks' finished attempts included; tokens and dollars each refuse at the limit, not below; no limit refuses nothing; the refusal names spend, limit, and when it frees; an old record without `domain` counts toward none; config parsing; the delegation is refused before submission. **Live**: `[scheduler.spend] max_tokens` set just above one stub task's spend; the first delegation runs, the second is refused with the message, and after `window_hours` would pass (a small window), one runs again.
