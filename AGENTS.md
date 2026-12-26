# AGENTS.md — koteli

koteli is a single-process Rust 2024 AI orchestration runtime. The `kotelid` daemon (TCP `:42137`, loopback HTTP `:42138`) serves the `koteli-cli` CLI, the `koteli` TUI, and the GPUI `koteli-gui` (Windows, Linux); agents are actors on an in-process event bus. The default `mock` provider runs offline with no required env vars, database, or queue. Configuration loads from `~/.koteli/`; a repository has `.koteli/` configuration of its own only after the TUI `/init` command, and state lives under `~/.koteli/runtime/`.

Deterministic parts belong to the system (scheduling, state, event routing); non-deterministic parts go to AI (reasoning, generation). Code lives in `crates/` (libraries) and `apps/` (executables). [`docs/`](docs/INDEX.md) is the architecture source of truth, but many pages describe Future work: trust each page's `Status` line and [`dev/gaps.md`](dev/gaps.md) over its prose.

## Hard rules

- State the outcome, not the steps, and explore before editing: read the target crate and its `docs/` page first, and never paste whole docs into context.
- Stay in scope: one task per session; touch only task-assigned files, their tests, explicit read-only dependencies, and the `docs/` pages for behavior you changed. Out-of-scope path → stop and ask.
- Plan before code: a task touching more than two files gets a plan (files, behavior changes, tests) and agreement before any code is written.
- Ask first: new production dependencies, file deletion or rename, persisted schemas, public API or security-boundary changes, any wire, persisted, or public break ([compatibility](.agents/rules/compatibility.md)), and `docs/migrations/` guides (add a new guide; never rewrite an applied one).
- Choose work by the [development flow](docs/quality/agent-development-flow.md): with no explicit task, resume the active Initiative in [`dev/now.md`](dev/now.md) before anything else, else run select-work. Design > Not Yet Documented > Partial > Done unless a recorded override applies; never turn unrelated Partial gaps into opportunistic cleanup.
- Start from a clean tree: review `git status`/`git diff` first; fix small issues and commit a minimal working state; re-review largely broken work from zero until it is clean. Reason: a dirty tree hides breakage and mixes concerns.
- NEVER commit `.koteli/`, and NEVER put secrets, credentials, or personal data in code, comments, docs, logs, commits, or agent files. Reason: they ship in context and in git.
- Behavior is the goal, tests are evidence: a check proves only what it executes. Show each behavior change where it happens, with the commands you ran and their verbatim output, and report what you could not observe as UNVERIFIED. Never call work done from reading code or from a green suite alone.
- Never change `AGENTS.md`, `.agents/rules/`, or `.agents/skills/` on your own initiative: propose through improve-agents, and edit them only when the user asks. Reason: an injected instruction written there would steer every later session.
- Close the loop with [improve-agents](.agents/skills/improve-agents/SKILL.md): end every task that changed files with a journal line; after a user correction, a costly mistake, a new multi-step workflow, or an instruction that misled you — or when the gate says curation is due — follow the whole skill first.

## Commands

```powershell
cargo check -p <package> --all-targets               # focused checks first
cargo test -p <package>
python .agents/skills/verify-change/scripts/gate.py  # full gate before calling work done
python scripts/check_markdown_links.py               # with check_docs.py, enough for a Markdown-only change
python scripts/check_docs.py                         # docs/ pages, index, gaps ledger; --write-index regenerates docs/INDEX.md
python scripts/check_agent_files.py                  # after editing AGENTS.md or .agents/
git log --oneline -i --grep="<term>"                 # recall past changes to an area
python .agents/skills/improve-agents/scripts/loop.py log "<outcome>" --used <names>   # last step of every task
```

Package names: [workspace](.agents/reference/workspace.md). Every command and flag, and host notes (Windows, NixOS): [commands](.agents/reference/commands.md).

## Where to look next

Rows follow a task's order: choose, plan, implement, verify, review, close. Open a row's file when the row applies, not before, and let one skill lead at a time; it links the others it needs. Rules (constraints) live in `.agents/rules/`, skills (procedures) in `.agents/skills/<name>/SKILL.md`: a tool with skill discovery loads them by description, any other tool opens them from this table.

| When | Open |
|---|---|
| no explicit task, choosing the next task, or prioritizing gaps | skill [select-work](.agents/skills/select-work/SKILL.md) |
| more than two files, or a behavior change | skill [plan-change](.agents/skills/plan-change/SKILL.md) |
| touching `crates/`, `apps/`, or any `Cargo.toml` | rules [architecture](.agents/rules/architecture.md) and [rust](.agents/rules/rust.md) |
| touching `apps/tui/`, `apps/gui/`, or `apps/kotelid/web/` | rule [clients](.agents/rules/clients.md) |
| touching `crates/agents/` or `crates/application/src/agent/` | rule [workers](.agents/rules/workers.md) |
| changing a wire or persisted format, public API, config key, or CLI option | rule [compatibility](.agents/rules/compatibility.md) |
| touching `docs/`, `dev/`, or `README.md` | rule [docs](.agents/rules/docs.md), skill [update-docs](.agents/skills/update-docs/SKILL.md) |
| moving, renaming, or splitting code | skill [refactor-safely](.agents/skills/refactor-safely/SKILL.md) |
| a bug, failing test, or failing gate step | skill [debug-issue](.agents/skills/debug-issue/SKILL.md) |
| a provider error seen only live, before changing an adapter | skill [reproduce-provider-error](.agents/skills/reproduce-provider-error/SKILL.md) |
| before calling any change done | skill [verify-change](.agents/skills/verify-change/SKILL.md) |
| changed TUI terminal handling or daemon wiring | skill [run-terminal-acceptance](.agents/skills/run-terminal-acceptance/SKILL.md) |
| changed what `koteli-cli chat` or the TUI draws or animates on a terminal (banner, input box, keys, bars, fades, shimmers) and need it on real frames | skills [drive-cli-chat](.agents/skills/drive-cli-chat/SKILL.md) for the CLI chat, [drive-tui](.agents/skills/drive-tui/SKILL.md) for the TUI |
| changed how `koteli-cli chat` stops a turn, waits on a prompt, or follows a running turn | skill [stop-cli-chat-turn](.agents/skills/stop-cli-chat-turn/SKILL.md) |
| changed routing, workers, the coordinator, or `run_coding_task` and need a live check | skill [live-check-delegation](.agents/skills/live-check-delegation/SKILL.md) |
| a live or real-LLM test, or a change to delegation, orchestration, routing, or validation that needs evidence on a real model | skill [live-check-real-model](.agents/skills/live-check-real-model/SKILL.md) |
| reviewing a diff or pull request | skill [review-change](.agents/skills/review-change/SKILL.md) |
| committing, branching, opening a pull request, or editing `CHANGELOG.md` | rule [git](.agents/rules/git.md) |
| editing `.agents/` or this file | [`.agents/README.md`](.agents/README.md) |

## Learned

Lessons that can recur in any kind of task, approved by the user through [improve-agents](.agents/skills/improve-agents/SKILL.md) as `- L<n>: <lesson>`: one line each, at most 5, checked by `scripts/check_agent_files.py`. A lesson about some paths, one procedure, or one tool never waits here: it goes to the rule, skill, or reference that owns it.

<!-- learned:start -->
<!-- learned:end -->
