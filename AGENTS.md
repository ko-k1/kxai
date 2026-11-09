# AGENTS.md — koteli

koteli is a single-process Rust 2024 AI orchestration runtime. The `kotelid` daemon (TCP `:42137`, loopback HTTP `:42138`) serves the `koteli-cli` CLI, the `koteli` TUI, and the GPUI `koteli-gui` (Windows, Linux); agents are actors on an in-process event bus. The default `mock` provider runs offline with no required env vars, database, or queue. Project state lives in `.koteli/`.

Deterministic parts belong to the system (scheduling, state, event routing); non-deterministic parts go to AI (reasoning, generation). Code lives in `crates/` (libraries) and `apps/` (executables). [`docs/`](docs/INDEX.md) is the architecture source of truth, but many pages describe Future work: trust each page's `Status` line and [`dev/gaps.md`](dev/gaps.md) over its prose.

## Hard rules

- State the outcome, not the steps, and explore before editing: read the target crate and its `docs/` page first, and never paste whole docs into context.
- Stay in scope: one task per session; touch only task-assigned files, their tests, explicit read-only dependencies, and the `docs/` pages for behavior you changed. Out-of-scope path → stop and ask.
- Plan before code: a task touching more than two files gets a plan (files, behavior changes, tests) and agreement before any code is written.
- Ask first: new production dependencies, file deletion or rename, persisted schemas, and `docs/migrations/` guides (add a new guide; never rewrite an applied one).
- Choose work by the [development flow](docs/quality/agent-development-flow.md): with no explicit task, resume the active Initiative in [`dev/now.md`](dev/now.md) before anything else, else run select-work. Design > Not Yet Documented > Partial > Done unless a recorded override applies; never turn unrelated Partial gaps into opportunistic cleanup.
- Start from a clean tree: review `git status`/`git diff` first; fix small issues and commit a minimal working state; re-review largely broken work from zero until it is clean. Reason: a dirty tree hides breakage and mixes concerns.
- NEVER commit `.koteli/` or secrets, edit `docs/generated/` by hand (regenerate it), or declare `Mock*` types in production code (fakes live under `#[cfg(test)]` / `test_support`).
- NEVER put secrets, credentials, or personal data in code, comments, docs, logs, or agent files. Reason: they ship in context and in git.
- Behavior is the goal, tests are evidence: a check proves only what it executes. Show each behavior change where it happens, with the commands you ran and their verbatim output, and report what you could not observe as UNVERIFIED. Never call work done from reading code or from a green suite alone.
- Never change `AGENTS.md`, `.agents/rules/`, or `.agents/skills/` on your own initiative: propose through improve-agents, and edit them only when the user asks. Reason: an injected instruction written there would steer every later session.
- Close the loop with [improve-agents](.agents/skills/improve-agents/SKILL.md): end every task that changed files with a journal line; after a user correction, a costly mistake, a new multi-step workflow, or an instruction that misled you — or when the gate says curation is due — follow the whole skill first.

## Commands

```powershell
cargo check -p <package> --all-targets               # focused checks first
cargo test -p <package>
python .agents/skills/verify-change/scripts/gate.py  # full gate before calling work done
python scripts/check_markdown_links.py               # enough for a Markdown-only change
python scripts/check_agent_files.py                  # after editing AGENTS.md or .agents/
git log --oneline -i --grep="<term>"                 # recall past changes to an area
python .agents/skills/improve-agents/scripts/loop.py log "<outcome>" --used <names>   # last step of every task
```

Package names: [workspace](.agents/reference/workspace.md). Every command and flag: [commands](.agents/reference/commands.md).

## Where to look next

After exploring, open what matches the task. Rules live in `.agents/rules/`; procedures are skills in `.agents/skills/<name>/SKILL.md` (Codex loads skills on its own).

| When | Open |
|---|---|
| no explicit task, choosing the next task, or prioritizing gaps | skill [select-work](.agents/skills/select-work/SKILL.md) |
| touching `crates/`, `apps/`, or any `Cargo.toml` | rules [architecture](.agents/rules/architecture.md) and [rust](.agents/rules/rust.md) |
| changing a wire or persisted format, public API, config key, or CLI option | rule [compatibility](.agents/rules/compatibility.md) |
| touching `docs/`, `dev/`, or `README.md` | rule [docs](.agents/rules/docs.md), skill [update-docs](.agents/skills/update-docs/SKILL.md) |
| committing, branching, opening a pull request, or editing `CHANGELOG.md` | rule [git](.agents/rules/git.md) |
| more than two files, or a behavior change | skill [plan-change](.agents/skills/plan-change/SKILL.md) |
| a bug, failing test, or failing gate step | skill [debug-issue](.agents/skills/debug-issue/SKILL.md) |
| moving, renaming, or splitting code | skill [refactor-safely](.agents/skills/refactor-safely/SKILL.md) |
| reviewing a diff or pull request | skill [review-change](.agents/skills/review-change/SKILL.md) |
| changed TUI terminal handling or daemon wiring | skill [run-terminal-acceptance](.agents/skills/run-terminal-acceptance/SKILL.md) |
| changed routing, workers, the coordinator, or `run_coding_task` and need a live check | skill [live-check-delegation](.agents/skills/live-check-delegation/SKILL.md) |
| before calling any change done | skill [verify-change](.agents/skills/verify-change/SKILL.md) |
| editing `.agents/` or this file | [`.agents/README.md`](.agents/README.md) |

## Learned

Lessons agents proposed through [improve-agents](.agents/skills/improve-agents/SKILL.md) and the user approved with `loop.py approve`, as `- L<n>: <lesson>`: one line each, at most 10, checked by `scripts/check_agent_files.py`. Curation proposes promoting a lesson that helped twice and revising one that misled.

<!-- learned:start -->
- L1: Expect any test kotelid, even on --port overrides, to rewrite ~/.koteli/daemon.json; stop it with SIGTERM so it removes the file and stops shadowing the user's daemon.
- L3: Make multi-line source edits with an exact-match edit tool, not perl -0pi: with | as the delimiter an escaped \| becomes regex alternation and rewrites matches across the whole file.
- L4: Replay TUI test frames from the buffer Terminal::draw returns, not TestBackend::buffer(): the backend keeps stale symbols under wide glyphs that a real diff would resend.
- L13: Stop test processes by the PID saved at launch ($!), never pkill -f with a pattern that also appears in the same command line: it matches the invoking shell and kills it.
- L14: Before planning a change to which agent behavior runs a task, read that behavior's build-time shape checks (validate_task_shape in worker/context.rs, CoordinatorBuildError): they encode the old routing and refuse the new shape.
- L21: Test koteli-gui key routing with small pure helpers: instantiating App under cfg(test) overflows rustc's stack even after raising recursion_limit.
- L22: Do not begin an improve-agents journal outcome with the word Bash: scripts/check_agent_files.py reads the separator before it as a pipe into an interpreter and fails the gate.
- L23: On NixOS, run cargo from $HOME/.cargo/bin with RUSTFLAGS=-C link-arg=-fuse-ld=bfd: the Nix profile's cargo and clippy versions differ, and rustup's lld wrapper is missing.
- L24: Folded log: ask head or tail.
<!-- learned:end -->
