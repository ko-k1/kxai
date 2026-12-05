# I-085: the whole workspace is checked, and asking for a check fails nothing

Status: complete — 2026-12-05

## Goal

Asked to check the project ("verify the workspace builds"), koteli runs the
project's own checks over every workspace member and answers with what they
found, with no worker, no failed task, and `ask` exiting 0. A delegated
change is judged by every member's build, lint, and tests, and fails only
on what it broke.

## Evidence

1. **E1, a check request fails as a change** (I-084 greenfield run on Kilo,
   2026-12-05, [I-084 plan](2026-12-05-i084-split-validates-its-claims.md)
   finding 4). The chat delegated "verify the workspace builds by running
   cargo check"; its worker wrote no file, failed `files_written`, and the
   turn exited 5 although the work it checked had merged. Why it can
   happen on every check request:
   - an auto turn may read but not write or run commands
     (`auto_turn_permissions`, `crates/application/src/daemon/chat.rs:157`),
     and its prompt hands every change to `run_coding_task` (`:166`), the
     only tool that runs anything;
   - the router classes "check", "verify", and "run" as no change
     (`CHANGE_WORDS`, `crates/application/src/router.rs:101`), so the
     request always reaches the chat model;
   - the workflow refuses an empty change before validation
     (`crates/infrastructure/src/workflow.rs:283`), and a worker's
     `check_change` says "nothing to check" until it writes;
   - I-025's design left a "nothing needed changing" outcome open "until
     evidence that legitimate no-ops are common" and asked "whether any
     user relies on delegating a report-only task"
     ([workflow](../../docs/core/workflow.md#an-attempt-that-wrote-no-file-design)).
     Auto mode (T-338, 2026-11-29) came after it.
2. **E2, checks build only the root package.** Reproduced 2026-12-05 on a
   scratch workspace whose root is a package (`app`, depending on
   `crates/used`, which has a failing test; `crates/member`, not a
   dependency, does not compile):

   | Command (koteli's today unless marked) | Exit | Saw |
   |---|---|---|
   | `cargo check --quiet` | 0 | nothing |
   | `cargo clippy --quiet --no-deps -- -D warnings` | 0 | nothing |
   | `cargo test --quiet` | 0 | 0 tests ran |
   | `cargo check --workspace --quiet` (proposed) | 101 | `E0308` in `member` |
   | `cargo test --workspace --quiet` (proposed, member fixed) | 101 | `t::fails` in `used` |

   koteli runs the first three unchanged at a root manifest
   (`CargoProject::args`, `crates/infrastructure/src/validation.rs:301`),
   and so do `check_change` (`:1388`) and the `test:` criteria listing
   (`:821`). Cargo selects only the root package of a non-virtual
   workspace, so a change to a member is `VERIFIED` uncompiled, the class
   of failure I-084 R3 fixed for an undeclared module.
3. **E3, a test already failing fails every change.** Only `Lint` compares
   with the project without the change (`base_denies_warnings`, I-083
   S11, `validation.rs:1257`); `Tests` does not (`:1290`). A test that
   fails outside a task's targets sends each change back as a soft
   failure its worker cannot fix, until the retries stop. This repository
   is such a project: its root is a virtual workspace that includes
   `apps/gui`, and `kotelid`'s `every_answer_keeps_its_code_and_message`
   fails in a workspace build with the GUI (recorded by I-084, not re-run
   here). E2's fix widens the tests that run, so it makes E3 more common.

## Scope

- In: validation's Cargo commands and the `Tests` result
  (`koteli-infrastructure`), a project-check port (`koteli-core`), a
  `run_checks` chat tool and the auto prompt (`koteli-application`), linked
  tests, and the docs, changelog, and trackers for them.
- Out: a "nothing needed changing" outcome for a delegated task (decision
  D3 below); a baseline for `TypeCheck` (a change may be the fix for a
  broken build); keeping a `run_checks` result as evidence in the world;
  non-Cargo projects' checks; `ask` exiting non-zero when a check fails
  (the turn answered; see D2); the greenfield `answer` routing gap.

## Slices

| Slice | Change | Observable acceptance | Task |
|---|---|---|---|
| S1 | Every Cargo check selects the whole workspace: `TypeCheck` `cargo check --workspace --quiet`, `Lint` `cargo clippy --workspace --quiet --no-deps -- -D warnings` (and its new-project form), `Tests` `cargo test --workspace --quiet`, the `test:` listing, and `check_change` | Real cargo, root-package workspace: a change that breaks a member the root does not depend on fails `TypeCheck` (passes today); a change that breaks a member's test fails `Tests` | to create |
| S2 | A test failing without the change does not fail it: when `Tests` fails, the same command runs on the project without the change in the same slot, and the change fails only for tests that failed with it and not without it; the others are named in the result ("already failing without this change: …"). `Tests` gains `--no-fail-fast` so one failing crate does not hide the rest | Real cargo: a change leaving a pre-existing failure as it was passes `Tests`, naming it; a change that also breaks another test fails, naming only that one; a project whose tests pass runs `cargo test` once | to create |
| S3 | `run_checks`: a chat tool that runs the project's enabled checks (S1's commands) on its current files in the warm validation slot, with no model, task, or change; offered wherever `run_coding_task` is (auto mode included) and confirmed like it; the result lists each check's outcome, time, command, and the failure's first lines. The auto prompt and `run_coding_task`'s description send a request to check, build, or test the project there | Linked, fixture model: an auto turn "verify the workspace builds" on a project with a broken member calls `run_checks`, its answer names the failing check, no task is created, `ask` exits 0; on a sound project every check reads passed | to create |

## Changes

| File | Slice | Change and why |
|---|---|---|
| `crates/infrastructure/src/validation.rs` | S1 | `--workspace` in `TYPECHECK_ARGS`, `LINT_ARGS`, `NEW_PROJECT_LINT_ARGS`, `TESTS_ARGS`, `check_change`'s `CHECK_ARGS`, and the `--list` lines (E2); unit tests on the lines `CargoProject::args` builds |
| `crates/infrastructure/src/validation.rs` | S2 | `Tests` failed → failed test names with and without the change (the Lint baseline's materialization), `--no-fail-fast`; tests |
| `crates/infrastructure/src/validation.rs` | S3 | `ProjectCheck` for `CommandValidationPipeline`: an empty change through the warm-slot path, Cargo checks only |
| `crates/infrastructure/tests/validation_corpus.rs` | S1, S2 | Real-cargo root-package scenarios (E2) and a pre-existing failing test (E3), each seen failing first |
| `crates/core/src/validation.rs` | S3 | New port `ProjectCheck::check_project(&self, waits) -> Result<Vec<ValidationResult>, SystemError>` |
| `crates/application/src/chat_tools/run_checks.rs` (new) | S3 | Definition, arguments (none, or a crate directory below a root with no manifest), result text |
| `crates/application/src/chat_tools/mod.rs` | S3 | `BUILT_IN_TURN_TOOLS`; offered where `run_coding_task` is (`delegation_granted`) |
| `crates/application/src/chat_tools/coding_task.rs` | S3 | Description: a check of the project is `run_checks`; this tool makes changes |
| `crates/application/src/daemon/chat.rs` | S3 | `AUTO_PROMPT` names `run_checks`; the turn gets the port |
| `crates/application/src/daemon/bootstrap.rs` | S3 | Hands the chat service the daemon's validation pipeline |
| `apps/cli/tests/end_to_end/fixture_model.rs`, a new `apps/cli/tests/end_to_end/project_checks.rs` | S3 | The fixture model calls `run_checks` when offered and asked to verify; the linked scenario |
| `docs/core/workflow.md` | S1, S2 | Current checks table and `check_change` lines; the Tests baseline |
| `docs/semantic/evidence-graph.md` | S1 | The exact command lines a chat turn's run must match (I-081 S3) |
| `docs/core/adaptive-orchestration.md` | S1 | The `test:` listing's command (the "what exists today" line, not the design's history) |
| `docs/agents/conversational-agent.md`, `docs/semantic/interaction-routing.md` | S3 | `run_checks` and what an auto turn can do |
| `CHANGELOG.md`, `dev/now.md`, `dev/tasks.md`, `dev/gaps.md` | all | Entries under `[Unreleased]`; trackers |

## Behavior and compatibility

- S1: a delegated change in a workspace whose root is a package is now
  built, linted, and tested across every member, so it can fail where it
  passed. Virtual workspaces (this repository's kind) already selected
  every member and see the same checks. A chat turn's run counts as a
  check only when it is exactly the project's command (I-081 S3): the old
  `cargo test --quiet` no longer counts, and the turn's note says which
  command does (`TurnChecks::narrowed_note`). Evidence already stored keeps
  its old lines. No wire, persisted, config, or CLI format changes.
- S2: a change can pass `Tests` while the project still has failing tests,
  named in the check's message and so in the delegation report, as Lint's
  lenient run is today.
- S3: a new built-in tool name. A `[[command_tool]]` already called
  `run_checks` would stop `kotelid` at start (`validate_command_tools`,
  `crates/application/src/daemon/config.rs:905`), as every earlier
  built-in tool's name would (D1). An auto turn can run the project's
  build and tests through it, as its delegated changes' validation
  already does.

## Tests

| Behavior (observable outcome) | Boundary | Success / failure check |
|---|---|---|
| A member the root does not depend on is compiled | integration (real cargo) | `validation_corpus`: broken member fails `TypeCheck` / sound member passes |
| A member's failing test fails `Tests` | integration (real cargo) | `validation_corpus`: broken member test fails / passes when fixed |
| A pre-existing failure does not fail the change | integration (real cargo) | unchanged failure passes, named / a new failure fails, only it named |
| An auto turn checks the project without a task | linked (`koteli-cli ask`, daemon, fixture model) | broken member: answer names `TypeCheck`, no task, exit 0 / sound: passed |
| `run_checks` is offered only with delegation authority | unit (`chat_tools`) | offered in auto and `build` / not in a read-only profile |

## Verification

Focused `cargo test -p koteli-infrastructure --test validation_corpus`,
`cargo test -p koteli-application`, `cargo test -p koteli-cli --test
end_to_end`; then `python .agents/skills/verify-change/scripts/gate.py`.
Live, by the [live-check-real-model](../skills/live-check-real-model/SKILL.md)
skill on Kilo `nvidia/nemotron-3-ultra-550b-a55b:free` and LM Studio
`qwen4-35b-a3b`, in auto mode, scratch root-package workspace with a broken
member: "verify the workspace builds" is answered through `run_checks` with
the member's error, no task, exit 0; and a delegated change to a member
with a hidden test merges only when that member compiles and the test
passes. Whether a real model picks `run_checks` over `run_coding_task` can
only be seen live.

## Risks and rollback

- Workspace-wide checks build and test more crates in a root-package
  workspace: slower, and nearer the per-check limit. The warm slot keeps
  builds; a timed-out check resumes twice (S3b), then skips or fails as
  today.
- Clippy over every member meets members' existing warnings: I-083 S11's
  baseline already judges such a change without `-D warnings`.
- S2's second test run costs time only when `Tests` failed; test names are
  parsed from cargo's output, so a harness that prints no names (a custom
  `harness = false` test) fails the change as today.
- Each slice is its own commit and pull request; reverting one restores
  the earlier lines.

## Approvals needed

- **D1, public API and config (S3):** the new `ProjectCheck` port in
  `koteli-core`; and the built-in name `run_checks`, which a
  `[[command_tool]]` of that name would now collide with (refused at
  start, as for earlier built-in tools; the compatibility rule's "accept
  old keys with a warning" would instead mean warning and dropping that
  command tool).
- **D2, security boundary (S3):** an auto turn, which runs no commands,
  gets `run_checks`, which runs the project's build scripts and tests (on
  the host, or in the `[validation] sandbox` if set), with the same
  confirmation as `run_coding_task` (`ask --yes`). A failed check is the
  answer, not a failed turn: `ask` exits 0.
- **D3, the no-change outcome:** recommended to leave the `files_written`
  refusal as it is, since S3 removes the observed cause, and to build a
  worker's validated "nothing needed changing" claim only if the live runs
  after S3 still show a model delegating a check. The alternative is to
  build it now as S4 (a worker tool, a workflow branch, a task that ends
  without a commit and is not failed).
- No new dependency, file deletion or rename, persisted schema, wire
  break, or migration guide.

## Progress log

- 2026-12-05 — Drafted from the user's "next is repo wide validate check
  and failure logic fixing" and I-084's left-as-found check-only failure.
  E2 reproduced on a scratch workspace (table above); E1 and E3 read from
  the code and I-084's records. Waiting for agreement on the plan and
  D1–D3.
- 2026-12-05 — Agreed by the user: "approve, D3 keep the rejection, go
  ahead with S1". D1 and D2 as stated; D3: the `files_written` refusal
  stays, and a no-change outcome is built only if live runs after S3 still
  show a model delegating a check. S1 starts as T-367.
- 2026-12-05 — S1 done (T-367). `TYPECHECK_ARGS`, `LINT_ARGS`,
  `NEW_PROJECT_LINT_ARGS`, `TESTS_ARGS`, `check_change`'s `CHECK_ARGS`
  carry `--workspace`; the `test:` listing is built from `TESTS_ARGS`.
  Seen failing first through `CommandValidationPipeline`: the corpus's
  root-package workspace got `TypeCheck` and `Tests` `Passed` for a member
  that did not compile; `check_change` `Passed` it (181 ms); `Lint` passed a
  member's `needless_return`; a member's `test:` criterion read "no test is
  named". All pass after the change. Live on a scratch `kotelid` with the
  live-check-delegation stub, a root-package workspace: a delegated change
  adding a type error to `crates/member/src/lib.rs` failed `TypeCheck`,
  `Lint`, and `Tests` with `E0308` at `crates/member/src/lib.rs:5:5`,
  `FAILED`, retries stopped after 2 attempts, `ask` exit 5, project
  unchanged; a comment-only change to the same member merged `VERIFIED`
  with every check passed, exit 0. Not run: the old binaries on the
  daemon (the "before" is the corpus's red run). Gate: `--exclude-gui`
  passed 12 steps; with the GUI, steps 1–4 pass and step 5 fails only in
  `kotelid`'s `every_answer_keeps_its_code_and_message`, already failing
  on `dev` (I-084, #631). Next: S2.
- 2026-12-05 — S2 starts as T-368 (the user: "go ahead with S2"), on a
  branch stacked on S1's #635. Two corrections to the plan, inside S2's
  agreed behavior: the delegation report shows a passed check's message
  only for the gate, criteria, and review checks
  (`report.rs:847`), so Lint's lenient note never reached it, and naming
  pre-existing failures there takes `Tests` (and `Lint`) in that rule;
  a `test:` criterion naming a test that failed must not read met once
  `Tests` passes over pre-existing failures, which takes an additive
  `criteria::failing_test_outcome` in `koteli-core`. The parser lives in a
  new `crates/infrastructure/src/validation/test_failures.rs`. Measured
  2026-12-05 (`cargo test --workspace --quiet --no-fail-fast`, two crates
  failing a test of the same name and an integration test): stdout holds
  one `test result: FAILED` section per failing binary with its
  `failures:` list, stderr one `error: test failed, to rerun pass
  \`-p a --lib\`` per failing binary in the same order.
- 2026-12-05 — S2 done (T-368). `TESTS_ARGS` gains `--no-fail-fast`;
  `validation/test_failures.rs` reads a failed run's failed tests by
  target; `tests_against_base` runs `Tests` on the project without the
  change (through `run_on_base`, which the Lint baseline now shares) only
  after `Tests` failed and its output could be read, and fails the change
  only for tests that failed with it and not without it; a passed `Tests`
  names the earlier failures, which the report quotes (with Lint's note),
  and `criteria::failing_test_outcome` makes a `test:` criterion on one
  of them unmet. Seen failing first: the corpus's
  `a_test_failing_without_the_change_does_not_fail_it` got `Tests` failed
  with `crates/legacy`'s panics for a change to `crates/member` and the
  criterion "not checked"; the report test said only "`Tests` passed".
  Live on a scratch `kotelid` (stub), `crates/legacy` failing
  `tests::already_fails`: a comment-only change to `crates/member` merged
  `VERIFIED`, exit 0, the report reading "`Tests` passed (already failing
  without this change, so they do not fail it: tests::already_fails
  (`-p legacy --lib`))"; a change adding a failing test was refused,
  exit 5, its `Tests` message "failed with this change:
  added::added_fails (`-p member --lib`)", its panic, then "already
  failing without it: tests::already_fails (`-p legacy --lib`)". Gate:
  `--exclude-gui` 12 steps passed; with the GUI step 5 fails only in
  `every_answer_keeps_its_code_and_message`, as on `dev`. Found, not
  changed: that refused task ran 4 attempts, not 2, because
  `re_evaluation::no_progress` compares messages exactly and a failed
  test's `thread '…' (<id>) panicked` line differs every run, so a
  repeated test failure never stops the retries early (before S2 too).
  Next: S3.
- 2026-12-05 — S3 done (T-369). Changed from the plan, inside D1:
  `ProjectCheck::check_project(&self, staged: &WorkspaceView, directory:
  Option<&str>) -> Result<ProjectChecks, SystemError>`. `staged` is the
  turn's uncommitted writes, since a `build` turn's file tools stage into
  its overlay and a check of the disk alone would pass without them. The
  result carries the manifest and each check's command line. `waits` is
  dropped: a chat turn has no task deadline to keep slot waits off. A
  failure keeps 40 output lines (the change check's bound), not
  validation's 8, and a timeout says it is no verdict on the project.
  `validate` and `check_project` share the slot acquisition
  (`build_site`). The tool lives in `chat_tools/run_checks.rs`
  (definition, arguments, text) and `daemon/chat/run_checks.rs` (offered
  with `delegation_granted` inside the task repository; a turn rooted
  below it defaults `directory` to its root). Seen failing first:
  - the three new corpus tests against a stub `check_project`;
  - the linked `checking_a_broken_project_answers_with_the_failed_check`
    on a `kotelid` that did not hand the chat service the check (the
    turn answered "fixture answer to: verify the workspace builds" with
    no check run);
  - a mutant dropping the turn-root prefix from staged paths.

  Gate: `--exclude-gui` 12 steps passed; with the GUI, step 5 fails only
  in `every_answer_keeps_its_code_and_message`, as on `dev`.

  Live, auto mode, `ask --yes`:
  - "verify the workspace builds" on a scratch root-package workspace
    whose member `crates/member` (no dependent) returned `"three"` from a
    `u8` function. Kilo nemotron-3-ultra and LM Studio `qwen4-35b-a3b`
    (loaded at 65536, then unloaded) each called `run_checks` and
    answered that `TypeCheck`, `Lint`, and `Tests` fail on
    `crates/member/src/lib.rs` with `E0308`; `task list` read "No
    tasks."; `ask` exited 0.
  - "add `pub fn clamp_percent(value: i32) -> u8` to
    `crates/member/src/lib.rs`" merged `VERIFIED` on both, every check
    passed; the hidden tests (2, kept outside the project) and
    `cargo clippy --workspace -- -D warnings` passed on both results.
    Validation records no command line, so that these runs built the
    member through `--workspace` rests on S1's live check and the code,
    not on these records.

  Exit criteria evidenced; waiting for the user to close.
- 2026-12-05 — closed by the user ("close it").
