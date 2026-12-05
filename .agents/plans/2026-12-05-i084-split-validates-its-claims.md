# I-084: a split change validates what it claims

Status: complete — 2026-12-05

## Goal

A rerun of the 2026-12-05 multi-agent live scenario on Kilo passes its hidden
tests: the policy gateway's split question reaches a real model, and no new
Rust file the build never compiled is called `VERIFIED`.

## Evidence (live runs, 2026-12-05)

Scratch `HOME` per run, the daemon started on `mock`, each turn naming its
model (`ask --model`), as the linked `Live` wiring does. Scenario: a small
`inv` crate (`src/lib.rs`, `item.rs`, `store.rs`, `report.rs`, `main.rs`)
and one request that changes those five files and adds `src/csv.rs`, declared
in `src/lib.rs` as `pub mod csv;`. Four hidden tests, added only after the
merge, pass on a reference fix.

| Run | Model | Exit | koteli said | Outcome |
|---|---|---|---|---|
| Multi-agent | Kilo `nvidia/nemotron-3-ultra-550b-a55b:free` | 0, 161 s | `VERIFIED` | FAIL: `inv::csv` does not exist (no `pub mod csv;`); with that one line the hidden tests pass 4/4 |
| Multi-agent | LM Studio `qwen4-35b-a3b` (32k) | 0, 773 s | `VERIFIED` after a re-plan | PASS: 4/4 hidden, 7 unit tests, clippy clean |
| Greenfield, the user's prompt | Kilo | 5, ~17 min | 4 of 7 tasks merged | PASS: `jump`, `hist`, `snip` build and work by hand |
| Greenfield, the user's prompt | LM Studio | 0, 74 s | no task | FAIL: answered with a menu, built nothing |
| Greenfield, "pick one yourself" | LM Studio | 3, 3600 s | 2 failed, 1 cancelled | FAIL: stall, then the 1800 s limit; nothing on disk |

Findings:

1. **R1, the split question goes to `mock`.** Both runs logged
   `gateway=failed: malformed answer: no JSON object gateway_tokens=10`.
   `ask_gateway` prefers the `planner` profile when one is declared; the
   seeded `[agent.planner]` names no provider, so bootstrap's
   `inherit_daemon_model` gives it the daemon's startup model, `mock`, while
   the turn and its workers run on the picked model (F21).
2. **R2, a new module is split from the file that declares it.** With the
   coupling unknown, `implementer_rules` split `[src/csv.rs]` from
   `[src/item.rs, src/lib.rs, src/main.rs, src/report.rs, src/store.rs]`,
   both steps started at once (`waits_for=0`). Neither can compile alone:
   `pub mod csv;` without the file is `E0583`, the file without the
   declaration is never built. The LM Studio worker asked the human which to
   do, kept the declaration, failed `TypeCheck`, and the re-plan joined the
   steps. The Kilo worker wrote "src/csv.rs is not in the list … I need to
   remove the `pub mod csv;` declaration from lib.rs for now".
3. **R3, `VERIFIED` without compiling.** The `src/csv.rs` step passed
   `TypeCheck` in 111 ms: no module declared it, so `cargo check` never read
   it. Kilo's five-file worker ran out of budget (169 906 of 166 658 tokens)
   with the declaration removed; the joined change compiled, so the parent
   merged `VERIFIED` and the report said "do not re-run the build or tests".
   The re-plan only fires when a check fails.
4. Not in this Initiative: a greenfield request names no file and routes
   `answer`, so whether anything is built is the chat model's choice; a
   delegated check-only task ("run cargo check") writes no file and fails
   `files_written`, failing the turn with exit 5.

## Scope

- In: the gateway's model (`koteli-application` factory), target grouping
  (`koteli-core` `task_policy`), the `TypeCheck` result (`koteli-infrastructure`
  validation), linked tests, and the docs, changelog, and trackers for them.
- Out: finding 4 (recorded in `dev/gaps.md`); widening a task's write scope
  to a declaring file it was not given; module rules for languages other
  than Rust; the reviewer profile.

## Slices

| Slice | Change | Task |
|---|---|---|
| S1 | `ask_gateway`: a `planner` profile on the offline `mock` model leaves the question to the task's own model when that one is not `mock` | T-364 |
| S2 | `task_policy::module_joins`: a Rust file `D/x.rs` or `D/x/mod.rs` joins the targets that may declare it (the `.rs` files directly in `D`, and `D.rs`), in grouping and ordering | T-365 |
| S3 | `TypeCheck` fails a newly created `.rs` file under a package's `src/` that no candidate parent declares, naming the parent; crate roots and `#[path`/`include!` parents exempt | T-366 |

## Changes

| File | Change and why |
|---|---|
| `crates/application/src/agent/factory.rs` | S1 rule and unit tests |
| `crates/core/src/task_policy.rs` | S2 `module_joins` in `target_groups` and `layer_group`, table-driven tests |
| `crates/infrastructure/src/validation.rs` | S3 undeclared-module check after a passing `cargo check`, tests on temp crates |
| `apps/cli/tests/end_to_end/main.rs` | S1 and S2 linked tests on the real binaries |
| `docs/core/adaptive-orchestration.md` | the gateway entry (S1), a module-joins entry beside the manifest joins (S2) |
| `docs/core/workflow.md` | the `TypeCheck` row (S3) |
| `CHANGELOG.md` | `[Unreleased]` entries |
| `dev/now.md`, `dev/tasks.md`, `dev/gaps.md` | the Initiative, its tasks, the AO rows, finding 4 |

## Behavior and compatibility

A turn on a picked model, on a daemon started on `mock`, has its split
question answered by that model; a new Rust module and its declaring target
are always one step; a new `.rs` file no module declares fails `TypeCheck`
instead of passing. No wire, persisted, config, or CLI change; check names
stay as they are.

## Tests

| Behavior | Boundary | Success / failure check |
|---|---|---|
| Gateway on the task's model when the planner is on `mock` | unit (`factory.rs`), linked | the task's backend answers / today: `failed: malformed answer` |
| A planner on a real model still answers | unit | the planner's backend is asked |
| Module joins | unit, table-driven | `src/x.rs`+`src/lib.rs`, `src/a/b.rs`+`src/a.rs`, `src/a/b.rs`+`src/a/mod.rs`, `src/a/mod.rs`+`src/main.rs` joined / `src/bin/x.rs`, `tests/x.rs`, non-`.rs` not joined |
| New module + `lib.rs` merge as one step | linked | one step, `Merged` / two steps |
| Undeclared new module fails `TypeCheck` | integration (temp crate, real cargo) | fails naming the parent / declared, crate roots, `#[path]` pass |

## Verification

Focused `cargo test -p koteli-core`, `-p koteli-infrastructure`,
`-p koteli-application`, the named `koteli-cli --test end_to_end` tests, then
`python .agents/skills/verify-change/scripts/gate.py`. Live, judged by the
result: the 2026-12-05 scenario on Kilo and LM Studio with the hidden tests
run after the merge, and a gateway question on a task the rules leave
unresolved answered on the picked model (`gateway=answered`, real tokens).

## Risks and rollback

S2 puts `lib.rs` and every new module of a large task on one worker, as the
manifest joins do. S3 can refuse an unusual module layout: the candidate
parents are loose and `#[path`/`include!` parents are skipped. Each slice is
one commit, reverted alone.

## Approvals needed

A new Initiative (I-084) in `dev/now.md`. Nothing else on the ask-first list.

## Progress log

- 2026-12-05 — drafted from the live runs above; agreed by the user ("yes"),
  S3 included.
- 2026-12-05 — S1 done (`05ed61f8`): unit tests seen failing first ("failed:
  malformed answer: no JSON object"; `Some("planner")` on `mock`), the
  linked `the_split_question_reaches_the_model_its_turn_chose` seen failing
  without the fix (the fixture saw no `gateway` question).
- 2026-12-05 — S2 narrowed while building: the candidate declaring files are
  `D/lib.rs`, `D/main.rs`, `D/mod.rs`, and `D.rs` only (every `.rs` in `D`
  would join sibling modules), and only a module the index has not read
  joins (`Coupling::indexed`, a new field of the in-process type, carried
  through a gateway answer). Joining every module made the crate root a hub
  and broke I-051 S4b's ordering (`lib.rs` waits for `parser.rs`), seen in
  `coupled_targets_share_a_plan_step_and_independent_ones_get_their_own`.
  Two factory tests used `src/lib.rs` as an arbitrary second file and were
  renamed to `src/api.rs`. The linked
  `a_new_module_and_its_declaration_merge_together` seen failing under
  sabotage (two steps); core 418, application 668 tests pass.
- 2026-12-05 — S3 done (`f851e737`): `a_new_rust_file_no_module_declares_fails_the_type_check`
  seen failing first (`Passed`); the exempt cases pass. Gate:
  `gate.py --exclude-gui` passed, 12 steps. With the GUI, step 5 fails in
  `kotelid`'s `every_answer_keeps_its_code_and_message` (from #631, already
  on `dev`): `gpui` turns on `serde_json/preserve_order` in a workspace
  build, so one params object keeps its key order; the test alone and
  `--exclude koteli-gui` pass. Not this branch's files; left for the user.
- 2026-12-05 — live reruns (the same scratch setup, the S1–S3 build):
  | Run | Model | Exit | Plan | Outcome |
  |---|---|---|---|---|
  | Multi-agent | Kilo nemotron-3-ultra | 0, 109 s | single, 1 attempt | PASS: `pub mod csv;` present, 4/4 hidden, clippy clean, binary prints category totals |
  | Multi-agent | LM Studio qwen4-35b | 0, 450 s | single, Lint retry (unused import) | PASS: 4/4 hidden, 7 unit tests, `clippy -D warnings` clean |
  | Two new docs files | Kilo | 0, 56 s | 2 steps, gateway `answered (low uncertainty)`, `gateway_tokens=603` | both files written, merged |
  Before: both multi-agent runs split into two parallel steps with
  `gateway=failed: malformed answer … gateway_tokens=10`; Kilo merged
  without the module. Exit criteria evidenced; closing is the user's call.
- 2026-12-05 — closed by the user ("close it").
