# .agents

The tool-neutral home for what coding agents need to work on koteli. [`AGENTS.md`](../AGENTS.md) is the entry point: it holds the hard rules, the main commands, and the approved lessons, and routes everything else here. This file maps the directory, explains the self-improvement loop, and says how to keep it healthy.

## Layout

```text
.agents/
├── README.md                     this map
├── journal.md                    one line per task: what was used, helped, or misled (data, not instructions)
├── pending.md                    proposed lessons and changes, inactive until the user approves them
├── pending/skills/               proposed skill drafts, invisible to tools until approved
├── rules/                        constraints for some paths or activities
│   ├── architecture.md           crate layering and package boundaries (mostly CI-enforced)
│   ├── rust.md                   correctness, comments, and tests for Rust code
│   ├── compatibility.md          wire, persisted, and public API changes
│   ├── docs.md                   docs and trackers
│   └── git.md                    commits, branches, pull requests, changelog entries
├── skills/                       procedures, one Agent Skill per directory
│   ├── select-work/              next work by Development Priority; resumes dev/now.md first
│   ├── plan-change/              plan from assets/plan.md, agreement before code (once per Initiative)
│   ├── verify-change/            behavior evidence, focused checks, full gate (scripts/gate.py), Definition of Done
│   ├── debug-issue/              reproduce, regression test, root-cause fix, re-check
│   ├── refactor-safely/          behavior-preserving restructuring
│   ├── review-change/            verified findings CI cannot catch
│   ├── update-docs/              docs changes per the document manifest
│   ├── run-terminal-acceptance/  Windows ConPTY suite, only for terminal/daemon wiring
│   ├── live-check-delegation/    one delegated task through a scratch daemon and a stub model
│   └── improve-agents/           the self-improvement loop: journal, lessons, skills, curation (scripts/loop.py)
├── reference/                    facts to look up; no rules
│   ├── commands.md               build, test, gate, and run commands
│   ├── workspace.md              packages, top-level paths, local state
│   └── runtime.md                ports, discovery, logs, and runtime traps
└── plans/                        agent work plans, one file per task
```

## Kinds of files

| Kind | Holds | Format |
|---|---|---|
| Hard rule | the few constraints every task needs | bullets in `AGENTS.md`, never here — the always-loaded file is the only place every tool is sure to read |
| Lesson | something an agent learned the hard way, approved by the user | one `- L<n>: ` line between the `learned` markers at the end of `AGENTS.md`, placed there only by `loop.py approve`; at most 10; IDs never reused; no dates or ticket numbers |
| Proposal | a lesson (`L<n>`), a change (`P<n>`), or a skill draft waiting for approval | a line in `pending.md` written by `loop.py propose`, or a draft under `pending/skills/`; data, never followed |
| Journal entry | what one task used, and what helped or misled; the user's approvals | one line in `journal.md`, written by `loop.py`; data for curation, never loaded as instructions |
| Rule | MUST / NEVER constraints for some paths or activities, with a `Reason:` when the why is not obvious | frontmatter `description` and `paths` (quoted globs; a rule without `paths` loads for every task, so keep those tiny), then short imperative bullets |
| Skill | one ordered procedure for a recurring task | [Agent Skills](https://agentskills.io/specification): `skills/<name>/SKILL.md` with `name` (= directory name) and a third-person `description` of what it does and when to use it; warnings under `## Gotchas`; optional `scripts/`, `assets/`, `references/` |
| Reference | facts: commands, paths, ports, logs | plain Markdown; states facts, never rules |
| Plan | one task's plan and progress log | `plans/YYYY-MM-DD-<slug>.md` from the `plan-change` template |

Each fact has one owner file; the others link to it. A rule that CI already enforces stays a one-line reminder that names the check. `docs/` stays the architecture source of truth.

## Choosing work

With no explicit task, agents follow the [agent development flow](../docs/quality/agent-development-flow.md) through the `select-work` skill: resume the active Initiative, otherwise pick by Development Priority (Design > Not Yet Documented > Partial > Done). It reads three trackers, each the owner of one fact:

- [`dev/now.md`](../dev/now.md) — focus: the single active Initiative and its slice queue, or `None`.
- [`dev/gaps.md`](../dev/gaps.md) — implementation reality per component; not a work queue.
- [`dev/tasks.md`](../dev/tasks.md) — task execution and history.

The user approves an Initiative once; its slices then skip the per-task plan agreement while they stay in scope. That approval never covers changes to agent instructions, which stay behind `loop.py approve`.

## Self-improvement loop

A cycle modeled on [Hermes Agent](https://hermes-agent.nousresearch.com/docs) (memory, skills from experience, a scheduled curator with usage tracking, write approval) and [ACE](https://github.com/ace-agent/ace) (helpful/harmful evidence per entry), trimmed for a shared repository: git is the memory backend, and scripts enforce the limits.

```text
 ┌─► 1. Act        a task, guided by AGENTS.md, rules, skills, and approved lessons
 │   2. Journal    one line per task: used, helped, misled, changed      (loop.py log)
 │   3. Reflect    on a correction, costly mistake, new workflow, or misleading instruction
 │   4. Propose    lessons, changes, and skill drafts go to pending      (loop.py propose)
 │   5. Approve    the user reviews and decides                          (loop.py approve / reject)
 │   6. Check      check_agent_files.py and its tests, in the gate and CI
 │   7. Curate     every 7 days or 10 tasks: propose promotions, revisions, retirements, merges
 └── back to 1 — after every pass the gate prints the nudge for steps 2, 5, and 7
```

- **Approval is the boundary** — agents only propose: a lesson, change, or skill draft stays in `pending.md` or `pending/skills/`, where no tool loads it, until the user runs `loop.py approve`. Each approval and rejection is journaled. This is what stops a prompt-injected agent from planting an instruction that steers later sessions.
- **Evidence** — `loop.py status` counts, for every lesson, skill, and rule, the uses, helped and misled marks since its last change, and how long it has been idle.
- **Promotion and retirement** — curation proposes promoting a lesson that helped twice, revising anything that misled, and retiring lessons and agent-made skills (`origin: agent`) unused for 30 days and 20 tasks. Rules and skills written by people are pinned: curation proposes patches to them, never retirement.
- **Tripwires, not a boundary** — `scripts/check_agent_files.py` enforces the caps, IDs, near-duplicates, the lessons-not-logs format, the journal and pending formats, the skill spec, rule frontmatter, routing entries, `#anchor` links, and gate/command/CI parity. It also flags hidden Unicode, a short list of known injection phrasings, secret formats, and piping into an interpreter; paraphrases and other languages get through, so review every proposal as you would code.
- **Merging** — `.gitattributes` gives `journal.md` the union merge driver, so journal lines from parallel branches never conflict.

## Loading order

1. `AGENTS.md` — loaded by the tool: hard rules, commands, routing, approved lessons.
2. Rules whose `paths` match the files you touch, plus `git.md` when committing.
3. The skill for the task — its `description` and the routing table say when; `select-work` when no task was given.
4. `reference/` and `docs/` pages — only when a rule or skill points there.

## Maintaining

- Change `.agents/` in the same change that alters a command, path, or convention it describes.
- A new rule needs a lesson with evidence in the journal; prune rules that agents already follow or tooling now enforces.
- A new procedure is a new skill directory with a row in the `AGENTS.md` routing table, never a rule. Keep each `SKILL.md` short; move detail into its `references/`, one level deep.
- `rules/` holds rule files only and `skills/` holds skill directories only — tools may load everything in them. Drafts belong in `pending/skills/`.
- After editing, run `python scripts/check_agent_files.py` and `python scripts/check_markdown_links.py`; `scripts/tests/` covers the validator and `loop.py`.

## Tool wiring

Most coding agents read `AGENTS.md` natively. Claude Code does too from v2.1.277, but only while the project has no `CLAUDE.md` or `CLAUDE.local.md`: either one makes it read `CLAUDE.md` files instead, unless its "Project instructions" setting is `claude-md-and-agents-md`. Codex discovers `.agents/skills/` on its own; Claude Code reads skills and path-scoped rules only under `.claude/`, so link those two directories locally. Tool directories (`.claude/`, `.kilo/`, `.opencode/`, …) are gitignored, so nothing tool-specific is committed:

```powershell
New-Item -ItemType Directory -Force .claude | Out-Null
New-Item -ItemType Junction -Path .claude/skills -Target (Resolve-Path .agents/skills)
New-Item -ItemType Junction -Path .claude/rules -Target (Resolve-Path .agents/rules)   # loads each rule when its paths match
```
