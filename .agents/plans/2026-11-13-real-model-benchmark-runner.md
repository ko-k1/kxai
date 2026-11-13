# I-024 S2 — the orchestration benchmark runs against a real model

Status: complete — 2026-11-13

## Goal

`cargo test -p koteli-application orchestration_benchmark_live -- --ignored --nocapture`
runs task set 1 (the offline scenarios with no planted defect, starting with
*two independent files*) against the profile `~/.koteli` configures, under a
required dollar cap, and prints a scorecard row per scenario. With no profile,
key, price, or budget it refuses at once with the reason
([design](../../docs/core/adaptive-orchestration.md#recommended-shape-option-a-with-task-sets-1-and-2)).

## Scope

- In: test code in `koteli-application` under the benchmark module; `docs/core/adaptive-orchestration.md`; `dev/` trackers; `CHANGELOG.md` is not touched (no product behavior changes).
- Out: task set 2 and the S6 reading (S3); production code; new dependencies, CLI commands, RPCs, config keys, persisted formats; the offline benchmark's expectations.

## Changes

| File | Change and why |
|---|---|
| `crates/application/src/daemon/chat/coding_task/benchmark.rs` | Split `run` into a shared harness (repository seed, factory, runtime, workflow, review, gate, scripted human, delegation call, task snapshot) taking a `Models` choice: scripted (today's `ScriptedModels`, prices, counters) or live (a real backend, its profile with a per-task `budget-usd`, the user's prices, a deadline). The offline test's rows and assertions stay unchanged. `mod live;` |
| `crates/application/src/daemon/chat/coding_task/benchmark/live.rs` (new) | `LiveConfig::resolve(env lookup, profiles, prices)`: the profile named by `KOTELI_BENCH_PROFILE` (default `default`), a key from the profile or its provider's env names, a `[prices]` entry for its model, a positive `KOTELI_BENCH_BUDGET_USD`, `KOTELI_BENCH_REPEATS` (default 3), and `KOTELI_BENCH_DEADLINE_SECS` (default 600); each missing piece is a named refusal. A spend ledger that splits the cap into equal per-task shares and stops starting scenarios once the cap is reached. Aggregation per scenario (merged n of N, modes seen, ranges of retries, re-plans, model calls by role from task records, cost) and `TaskStats` over every task. A scorecard naming profile, provider, and model, never a key, written as JSON too when `KOTELI_BENCH_OUT` is set. Hermetic unit tests, plus the ignored `orchestration_benchmark_live` test, which loads `~/.koteli/.env`, profiles, and `[prices]` through the daemon's loaders. |
| `docs/core/adaptive-orchestration.md` | The Evaluation section and the design's status: what S2 built and how to run it. |
| `dev/gaps.md`, `dev/now.md`, `dev/tasks.md` | AO8's row, S2's state, T-128. |

## Behavior and compatibility

None user-visible: test code only. `KOTELI_BENCH_*` are test environment variables.

## Tests

| Behavior (observable outcome) | Boundary | Success / failure check |
|---|---|---|
| No profile, no key, no price for the model, or no or bad budget each refuses with its reason | unit (`live.rs`) | `refuses_without_*` tests / each error names the missing piece |
| The cap splits into per-task shares, and no scenario starts once the cap is spent | unit | `the_cap_*` tests |
| The scorecard row has mode, outcome, verification, retries, re-plans, model calls by role, and cost, with no key in it | unit (aggregation over fixed rows) | `scorecard_*` tests |
| The offline benchmark is unchanged | unit | `orchestration_benchmark` passes with the same rows |
| One scenario runs against the real model under the cap | live, ignored | `orchestration_benchmark_live -- --ignored --nocapture` output |

The unit tests are written first and seen failing first.

## Verification

Focused `cargo test -p koteli-application benchmark`, the full gate, and Clippy on latest stable. The live run needs a `[prices.models."ministral-3b-2512"]` entry in `~/.koteli/koteli.toml` and a budget from the user; until then the live run is UNVERIFIED, and only its refusal is shown.

## Risks and rollback

Changing `run` could change offline rows: the offline test asserts every row exactly, so any drift fails it. Rollback: revert the commit (test code only).

## Approvals needed

None on the ask-first list: no dependency, persisted format, public API, or file rename. The live run spends the user's money, and the user sets the budget (I-024's S3 decision).

## Progress log

- 2026-11-13 — P24 and P25 approved and applied (#262). Found: `~/.koteli/koteli.toml` has no `[prices]`, so the run refuses until the model is priced; `MISTRAL_API_KEY` is only in `~/.koteli/.env`, so the test loads it as the daemon does. Profile backends are built inside `BackendRegistry` and cannot be wrapped, so model calls by role come from the task records (`AttemptUsage`).
- 2026-11-13 — Built and verified. Unit tests seen failing first. Live run 1 found that outage resumes add top-level tasks the harness missed (fixed: every root summed, resumes counted, the cost checked against `task stats`). Run 2 found that the per-row worker-call check was wrong for an all-outage split (made run-wide). Run 3 passed: 18 of 18, $0.005040 of $0.085. Total spend about $0.013. Next: S3 (task set 2 on a real repository).
