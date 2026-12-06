# I-086: a request to build something new is built, not answered

Status: complete — 2026-12-06

## Goal

A request to build or change something that names no file is delegated, on
every model. In an empty project the user's prompt ("create some useful cli
for linux terminal qol") starts a task over the project with no chat model
call. In a project with files the turn's model is told it is a change and
picks the targets itself. What the task makes is judged by building and
running it.

## Selection

`now.md` read `None` after I-085 closed. `gaps.md` has no Design or Not Yet
Documented row, so the class is Partial. Thirteen Partial rows have missing
parts that no deferral covers. Interaction routing is chosen under
[override](../../docs/quality/agent-development-flow.md#overrides) 4 because
the user's feedback is about this item. On 2026-12-01 they said that working
means their own greenfield prompt produces a runnable result (I-083's
outcome), and on LM Studio that prompt now builds nothing (E1). The other
candidates were skipped for these reasons:

- Task-to-model mapping: nothing further is designed for it, so it is not
  actionable.
- The Semantic World and Cognitive state rows' cognitive state (beliefs,
  hypotheses, plans, intents): [state model](../../docs/semantic/state-model.md)
  is Future with nothing built, so it needs a design first. No user-facing
  failure has been seen.
- Root Coordinator, Input messages (`spawn_subtask` without waiting),
  Context Compiler (`STALE` for other sources), Domain resource limits (a
  running attempt counted), Causal graph (other edge kinds), Evidence graph
  (peers, non-Cargo checks), Semantic blocks (renames that change the
  body), and the two Memory rows: internal depth with no recorded user
  feedback or observed failure. They rank below on tie-break 2 (direct user
  value) and were not examined further for actionability.

## Evidence

1. **E1: the same prompt gives opposite outcomes on two models.** In I-084's
   live runs on 2026-12-05
   ([I-084 plan](2026-12-05-i084-split-validates-its-claims.md)), the
   user's prompt in an empty directory went two ways. On Kilo nemotron the
   chat model delegated seven tasks; four merged and `jump`, `hist`, and
   `snip` built and worked by hand. On LM Studio `qwen4-35b-a3b` it answered
   with a menu of ideas in 74 s and started no task (FAIL). When the follow-up
   "pick one yourself" was delegated, it stalled and hit the 1800 s limit
   with nothing on disk. Whether anything is built is the chat model's
   choice.
2. **E2: the router tells the model the request is an answer.**
   `route_scanned` (`crates/application/src/router.rs:151`) sees `create` as
   a change word (`CHANGE_WORDS`, `:101`). A change with no named file is
   classed `answer` (`:202`), with the reason "asks to create but names no
   project file or definition" and scope `ephemeral`. So the auto turn's
   model reads `Routing: answer (asks to create but names no project file or
   definition; scope ephemeral)` ahead of the conversation
   (`crates/application/src/daemon/chat.rs:1248`), while its prompt says to
   hand every change to `run_coding_task` (`AUTO_PROMPT`, `:167`). The
   `ephemeral` scope also drops the request from later model calls once
   three newer requests follow it (I-074 S3), so a long build conversation
   can lose what was first asked.
3. **E3: the pieces of a deterministic delegation exist.**
   - Under `decide` and in auto mode, a `new_task` turn is answered by
     `RoutedDelegation` (I-066, `chat.rs:1267`), which calls
     `run_coding_task` with the message as the description and the router's
     targets, with no chat model call.
   - `run_coding_task` accepts `.` as the whole root
     (`well_formed_arguments_are_normalized`,
     `crates/application/src/chat_tools/coding_task.rs:317`).
   - `.` raises only `BroadScope` (`crates/core/src/task_risk.rs:115`), so
     it is `Elevated` and is not refused for lacking acceptance criteria.
   - The delegation is still confirmed by the user (or by `ask --yes`), and
     the path policy keeps `.git` and `.koteli` unwritable.
4. **E4: the routing design decided the opposite.** I-056's accepted
   decision 1 routes "a change naming nothing" to `answer`
   ([interaction routing](../../docs/semantic/interaction-routing.md#recommended-shape),
   item 2), accepted on 2026-11-27. Auto mode came two days later
   (2026-11-29). In auto mode the route class is the only signal the turn's
   model gets besides its prompt. Changing that decision is the user's call
   (D1, D2).

## Decisions for the user

- **D1: a change naming nothing, in an empty project** (S1).
  - Recommended: route it `new_task` with the target `.` ("asks to create
    in an empty project"; scope `project`). Under `decide` and in auto mode
    it is delegated with the message as the description and no chat model
    call, as a routed named-file change is today.
  - Alternative: leave it to the model with S2's note only. This is
    cheaper, but on LM Studio it may still answer (E1).
  - Not recommended: forcing the tool call (`tool_choice`). Support
    differs between providers and free gateway models.
- **D2: a change naming nothing, in a project with files** (S2).
  - Recommended: route it `new_task` with no targets. The turn keeps its
    chat model call, since there is nothing to delegate with. The note
    reads `Routing: new_task (asks to <verb> but names no project file or
    definition: choose its targets and delegate it; scope project)`, and
    under `decide` the turn loses its writing tools as any `new_task` turn
    does. `RoutedDelegation` runs only for a route with targets.
  - Alternative: keep `answer` (today).
- **D3: what empty means** (S1).
  - Recommended: the project root has no entry whose name does not start
    with `.`. A directory holding only `.git` or `.koteli` is empty, and a
    directory with a `README.md` is not.
  - Alternative: the code graph indexed no file.

## Scope

- In: the router and its call site (`koteli-application`), the routed
  delegation's guard, linked tests, the routing design and its "what exists
  today", and the changelog and trackers.
- Out:
  - planning a greenfield product into several steps before delegating it
    (the gateway or the chat model);
  - handing a routed task the conversation's earlier messages (routed
    named-file changes do not get them today either);
  - a question that names no question word ("tell me how to create …"),
    which the router already reads as a change;
  - the retries that a repeated test failure never stops early (I-085's
    left-as-found);
  - `kotelid`'s `every_answer_keeps_its_code_and_message` failing in a
    workspace build with the GUI.

## Slices

| Slice | Change | Observable acceptance | Task |
|---|---|---|---|
| S1 | D1 and D3: `route_with_new_files` takes whether the project is empty, and a change naming nothing there routes `new_task` with target `.`; the call site computes emptiness from the project root | Linked, fixture model: `ask --yes "create some useful cli for linux terminal qol"` in an empty directory merges one task with target `.`, no chat model call, exit 0; the same request in a project with files still reaches the chat model | to create |
| S2 | D2: elsewhere, a change naming nothing routes `new_task` with no targets and a note to choose them; scope `project`; `RoutedDelegation` and the turn-end notice only for a route with targets | Unit: the route table. Linked: in a project with files, "add a --verbose flag that prints each step" reaches the fixture model with that `Routing: new_task …` line, and the turn's stored messages carry no `scope: "ephemeral"` | to create |
| S3 | Live checks by [live-check-real-model](../skills/live-check-real-model/SKILL.md) | On LM Studio `qwen4-35b-a3b` and Kilo nemotron, the user's prompt in an empty non-git directory starts a task (no menu), and what it made is built and run by hand; S2's request in a small Rust project is delegated on both. PASS / PARTIAL / FAIL per run, and each failure past routing is named with its evidence | to create |

## Changes

| File | Slice | Change and why |
|---|---|---|
| `crates/application/src/router.rs` | S1, S2 | The empty-project input; the two new routes and reasons; table-driven unit tests for the user's prompt, "fix the build", and a question, in an empty project and in one with files |
| `crates/application/src/daemon/chat.rs` | S1, S2 | Emptiness of `workspace.project_root` at the routing call (`:732`); `RoutedDelegation` and the `new_task` notice only for a route with targets (`:1252`, `:1403`) |
| `crates/application/src/daemon/tasks.rs` | S1 | Added in S1 with the user's agreement: `validate_target` accepts a root-only target (`.`, `./`) as `.` again, before core's file-path rule |
| `apps/cli/tests/end_to_end/main.rs`, `harness.rs`, `fixture_model.rs` | S1, S2 | A scenario started in an empty project; the two linked tests, each seen failing first |
| `docs/semantic/interaction-routing.md` | S1, S2 | The router design's item 2 amended with D1–D3 and the date; "What exists today" |
| `docs/agents/conversational-agent.md` | S2 | What an auto turn does with a change naming nothing, if the page says it |
| `CHANGELOG.md`, `dev/now.md`, `dev/tasks.md`, `dev/gaps.md` | all | Entries under `[Unreleased]`; trackers; the Interaction routing row's Missing list |

## Behavior and compatibility

- S1: in an empty project, a change that names nothing starts a task over
  the whole project instead of a chat answer. It is confirmed as any
  delegation is. Without `--yes`, `ask` refuses it and says how to allow
  it, where today LM Studio replied with ideas.
- S2: elsewhere, the turn's model is told the request is a change and to
  choose its targets. Under `decide` and in auto mode it cannot write
  itself (auto turns never could). The request now stays in later model
  calls (scope `project`), which costs a few more tokens.
- No wire, persisted, config, or CLI change. `RouteClass` and the route
  line are in-process (no serde). The router functions are workspace-internal,
  with one production caller.

## Tests

| Behavior (observable outcome) | Boundary | Success / failure check |
|---|---|---|
| The user's prompt in an empty project is delegated over `.` with no model call | linked (`koteli-cli ask`, daemon, fixture model) | one merged task, target `.`, no chat call / today: a chat call, no task |
| The same prompt in a project with files reaches the model, told it is a change | linked | `Routing: new_task …` in the model's request / today: `Routing: answer …` |
| A targetless change's messages stay in later requests | linked or unit (`scopes`) | no `scope: "ephemeral"` / today: ephemeral |
| Questions and commands are unchanged | unit (router table) | `answer` and `control` as today, empty project or not |

## Verification

Run the focused tests (`cargo test -p koteli-application router`, and the
named `koteli-cli --test end_to_end` tests), then
`python .agents/skills/verify-change/scripts/gate.py`. The live checks (S3)
need LM Studio and the Kilo gateway. Whether a real model delegates a
targetless change it is told is a change (S2), and what a single worker
builds from a one-sentence description over `.` (S1), can only be seen
live.

## Risks and rollback

- **Misread requests.** A request in an empty directory that is not a
  build request but carries a change word ("write me a haiku") becomes a
  task. The user's confirmation is the guard; `ask --yes` runs it.
- **A thin description.** One worker gets the user's sentence and the
  whole root, so it may build little or stall, as the LM Studio follow-up
  did (E1). S3 judges this, and a plan step before delegating stays out of
  scope unless the user takes it in.
- **Rollback.** Each slice is its own commit and pull request; reverting
  one restores today's `answer` route.

## Approvals needed

- D1–D3: they change the routing decision the user accepted on 2026-11-27
  (I-056 decision 1).
- Security boundary (D1): a routed task gets write authority over the whole
  root without a model choosing it, inside the path policy and behind the
  user's confirmation.
- No new dependency, file deletion or rename, persisted schema, wire or
  public break, or migration guide.

## Progress log

- 2026-12-05 — Drafted by select-work after I-085 closed. E1 is read from
  I-084's records; E2–E4 are read from the code and the routing design on
  `origin/dev` at `9550c10d`. Waiting for agreement on the plan and D1–D3.
- 2026-12-05 — Agreed by the user: "approve". D1–D3 as recommended: in an
  empty project (only dot-entries at the root) a change naming nothing routes
  `new_task` over `.` and is delegated without a model call; elsewhere it
  routes `new_task` with no targets and the model picks them. S1 starts as
  T-370.
- 2026-12-05 — S1 built (T-370).
  - The router takes `ProjectState`, and in an empty project a change
    naming nothing routes `new_task` over `.` ("asks to create in an empty
    project", scope `project`). `project_state` in `daemon/chat.rs` lists
    the root, and a root it cannot list counts as not empty.
  - Seen failing first:
    - the router table (`left: Answer, right: NewTask`) and the emptiness
      test (`left: NotEmpty, right: Empty`);
    - the linked `a_build_request_in_an_empty_project_is_delegated_over_the_project`,
      which showed `the chat model was asked: ["chat answers \"fixture answer
      to: create some useful cli for linux terminal qol\""]`.
  - **E3 was wrong about `.`.** With the route in place, the linked test
    showed `The routed task did not run: the coding task was refused:
    target at index 0 must stay within the repository: Invalid repository
    path .: path targets repository-internal storage`.
    - Refactor `810f8609` (2026-10-13) gave `validate_target` core's
      `validate_workspace_path`, which normalizes `.` to an empty path and
      refuses it.
    - `run_coding_task` advertises `.`, and `target_includes_path`, the
      worker's scope, and the risk model all read it as the whole project,
      but every `.` delegation has been refused since that refactor.
    - My E3 had read only the argument normalization.
    - The user chose to fix it in S1: `validate_target` accepts a root-only
      target as `.`, and `..`, `/`, and `.koteli/store` stay refused (unit
      test seen failing first, `"." must be accepted`).
    - A worker under `.` still cannot reach `.git`, `.koteli`, or
      `.agentignore`: the agent ignore policy refuses them
      (`ignore_policy.rs:135`), not the path policy as E3 said.
  - Then both linked tests passed, and the full `end_to_end` suite passed:
    30 passed, 3 ignored live.
  - **New finding, not in scope:** while the routed task was refused, `ask`
    exited 0, because no task existed to fail and only the reply said it
    did not run. A refused routed delegation should likely exit 5 as a
    failed one does. Left for the user to decide.
  - **Noted, not changed:** `build` and `make` are not change words, so
    "build me a todo app" in an empty project still routes `answer`.
  - **Gate:**
    - `gate.py --exclude-gui` passed all 12 steps.
    - With the GUI, steps 1–4 passed and step 5 failed only in `kotelid`'s
      `every_answer_keeps_its_code_and_message`, already failing on `dev`
      (I-084).
    - `koteli-application` 680 passed; `end_to_end` 30 passed.
  - Next: S2.
- 2026-12-05, S2 (T-371), done:
  - **Built:**
    - The router classes a change naming nothing, in a project with
      files, as `new_task` with no targets. Its reason is `asks to <verb>
      but names no project file or definition: choose its targets and
      delegate it`, with scope `project`.
    - `Route::delegates()` (a `new_task` with targets) gates the routed
      backend, so a route with no targets keeps the turn's model call.
  - **Not in D2, my call:** the turn-end notice now goes only to a route
    with targets. Its line is advice to the model ("choose its targets"),
    and as a stored notice the user would read it as advice meant for
    them. The linked test asserts that no notice is stored.
  - **Tests seen failing first:**
    - Router unit tests: 4 failed on `left: Answer` / `left: Ephemeral`.
    - Linked test `a_change_naming_nothing_in_a_project_with_files_reaches_the_model_as_a_task`:
      - the fixture model received `Routing: answer (asks to add but
        names no project file or definition; scope ephemeral)`;
      - a temporary assertion showed the user's request stored with
        `scope: Some("ephemeral")`.
    - With the notice guard reverted, the notice assertion failed twice
      in a row, showing the stored `Routing: new_task (…)` notice.
  - **Harness additions:**
    - The fixture model logs each unwrapped `Routing:` note
      (`routing_notes()`).
    - `Scenario::only_session_messages()` reads stored messages over
      `conversation.get`.
  - **Behavior to note:**
    - "update ../etc/passwd" is now a `new_task` with no targets where it
      was an `answer`. The model is told to choose targets, but
      `validate_target` still refuses `..`, and under `decide` the turn
      has no writing tools.
  - **After the change:**
    - `koteli-application`: 681 passed.
    - `end_to_end`: 31 passed, 3 ignored.
  - **Gate:** `gate.py --exclude-gui` passed all 12 steps. With the GUI,
    step 5 failed only in `kotelid`'s
    `every_answer_keeps_its_code_and_message` (1 of 98), as on `dev`.
  - Next: S3.
- 2026-12-06, S3 (T-372), done:
  - **Setup:** debug `kotelid` and `koteli-cli` built from `origin/dev` at
    `323d5c32`; auto mode, `ask --yes --timeout 3600`; one scratch home per
    provider and a fresh project per run. LM Studio `qwen4-35b-a3b` loaded
    at 65536 and unloaded after; Kilo
    `nvidia/nemotron-3-ultra-550b-a55b:free`, the user's pick.
  - **Change scenario:** `wordstat`, a small Rust CLI in git. Its hidden
    test (plain output unchanged; `--verbose` before or after the file
    prints at least two more lines and the result) failed 2 of 3 on the
    fixture and passed 3 of 3 on a reference fix.
  - **Runs:**

    | Run | Model | Exit, time | Route and plan | Outcome |
    |---|---|---|---|---|
    | Greenfield 1 | Kilo | 5, 359 s | `new_task with targets .`, no chat call; single over `.`; 1 attempt | FAIL: the token budget ran out (202,015 of 200,000); `TypeCheck` failed on crates used but never declared (`reqwest`, `tokio`, `nix`, `crossterm`, …) and a `#[derive(Args)]` on a tuple struct; the retry refused (242 s left, the attempt took 358 s); nothing applied |
    | Greenfield 2 | Kilo | 5, 555 s | as above; 2 attempts | FAIL: each attempt ran out of tokens (204,104, then 201,480); `TypeCheck` failed both times on `sysinfo::{ProcessExt, SystemExt}`, an older API (I-083 F38); a third refused (46 s left); nothing applied |
    | Greenfield | LM Studio | 0, 588 s | as above; 1 attempt, 63,118 tokens | PASS: merged `VERIFIED`; `tq`, std-only, with `tree`, `big`, `count`, `path-add`; `cargo build` and `clippy -D warnings` clean; each subcommand, run by hand under a throwaway `HOME`, did what its help says, `path-add` idempotent; flaw: `count` exits 0 when a file is missing |
    | Change | Kilo | 5, 311 s | `new_task` with no targets; the chat model delegated `src/main.rs` | PASS: the first task failed `Criteria` on the chat model's own `pub: src/main.rs::main` (a binary's `main` is never public) and its retry stalled (`call_graph` 3 times); the chat model delegated again, merged `VERIFIED`; hidden 3/3, clippy clean, `--verbose` printed 5 step lines; exit 5 from the first task |
    | Change | LM Studio | 0, 419 s | as above, `src/main.rs` | PASS: merged `VERIFIED`; hidden 3/3 and 5 unit tests of its own, clippy clean; `--verbose` printed 3 step lines to stderr |

  - **Routing works on both models.** S1's route and S2's note were seen
    live, and no run answered with a menu. LM Studio, which answered the
    greenfield prompt with a menu on 2026-12-05 (E1), built a working tool,
    and delegated the targetless change when told it was one.
  - **Kilo's greenfield fails past routing (2 of 2), so the exit criteria
    are not met there:**
    - B1, the budget. A routed greenfield task is one worker over `.` on
      the remote delegated-task budget: 200,000 tokens and 600 s for the
      task (`TASK_MAX_TOKENS`, `TASK_MAX_DURATION` in
      `daemon/chat/coding_task.rs`; local providers get 600,000 and 1800 s
      since I-083 F31). nemotron spent the tokens on every attempt, and
      the time left could not cover another. Complexity scores `.` as one
      file (0.22, tier `fast`).
    - B2, code that does not build: crates never declared (run 1) and an
      older `sysinfo` API (run 2, I-083 F38, left as found).
    - B3, turns wasted: 6 and 10 `write_file` calls refused for sending the
      written stub as content (F36's refusal holds; each costs a turn).
    - Before S1 (E1), Kilo's chat model split the same prompt into seven
      tasks, four merged, and three tools worked. With S1 the sentence goes
      to one worker and nothing is built. S1 fixed LM Studio's outcome and
      lost Kilo's.
  - **Noticed:** the failure reads `Budget exceeded: duration limit 241,
    actual 358` when the token budget ran out first; `limit` is the time
    left and `actual` the shortest attempt.
  - Next: the user decides between deferring B1–B3 (closing on the exit
    criteria's "named and deferred") and a further slice.
- 2026-12-06 — closed by the user ("deferring"): B1–B3 deferred, kept in
  the Interaction routing row's Missing list.
