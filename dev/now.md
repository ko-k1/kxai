---
title: Now
description: The single active development Initiative and its slice queue, or None.
last_updated: 2026-11-12
---

# Now

The current development focus, owned here and nowhere else
([agent development flow](../docs/quality/agent-development-flow.md#tracker-ownership)).
An unassigned session resumes the Initiative below before selecting anything
else ([select-work](../.agents/skills/select-work/SKILL.md)). Status is
`proposed` until the user approves it, then `approved`; when its exit criteria
are evidenced, this section returns to `None` and the queue is removed.

## Initiative

- **ID**: I-016
- **Status**: approved (2026-11-12; "confirm, cleanup with feat.", after the comparison with other harnesses; read as: do the cleanup and the instruction-file feature together)
- **Outcome**: working in a repository leaves no koteli state in it. A chat turn or a task writes only the files it changes; the store, the web cache, and the daemon's endpoint record live under `~/.koteli/runtime/<project-hash>/`; a repository's `.koteli/` holds only configuration that `/init` wrote; and `/init` also writes an instruction file that koteli loads into a turn.
- **Why now**: the user's request (a user-specified task takes precedence over automatic selection). Seen live 2026-11-12: one chat turn that changed no file created `.koteli/store/` in a scratch project that had never run `/init`.
- **Source gaps**: [configuration levels](../docs/architecture/configuration.md#configuration-levels) and the store rows under [Repository](gaps.md#repository); the design is in the [configuration page](../docs/architecture/configuration.md#state-outside-the-repository-design).
- **Scope**: S1 the design. S2 the store and the web cache move out of the repository. S3 the endpoint record moves out. S4 `/init` writes only what a project can set. S5 an instruction file (`AGENTS.md`) that `/init` writes and a turn loads. S6 design only: a committed `.koteli/` with a trust step.
- **Non-goals**: building S6 before its decisions are accepted; moving the transaction staging directory (it must stay on the project's filesystem); changing what a snapshot copies; a purge command; retention for the moved store.
- **Decisions to make**: S6 changes a security boundary (project configuration from a cloned repository) and needs its own yes after its design. The migration guide for S2 and S3 is covered by this approval; any other persisted or wire break found on the way is asked first.
- **First Vertical Slice**: S2, seen on a scratch daemon: a chat turn that changes no file leaves the project directory as it was.
- **Dependencies**: none.
- **Verification**: unit tests per slice, each seen failing first; a live run on a scratch project and scratch home per slice; the full gate.
- **Feedback checkpoint**: after S2 (the first slice a user can see), and after S6's design.
- **Feedback**: 2026-11-12, after S2 merged (#233): "approve". 2026-11-13, after S3 to S6 merged (#234): "approve", read as accepting S6's recommended shape (option B, `.koteli/.gitignore`, approvals in `koteli.local.toml`); S7 builds it. The exit criteria are evidenced; the Initiative closes on the user's word.
- **Exit criteria**: on a scratch daemon and a scratch home, a chat turn and a delegated task that change files leave nothing in the project but those files; `.koteli/` appears only after `/init` and holds only configuration and the instruction file's pointer; a second client finds the daemon without a project `daemon.json`; an existing `.koteli/store/` with an interrupted commit is still recovered; pages and ledger updated; feedback recorded.
- **Plan**: [`.agents/plans/2026-11-12-state-outside-repo.md`](../.agents/plans/2026-11-12-state-outside-repo.md)

## Queue

| Slice | Observable acceptance | Task | State |
|---|---|---|---|
| S1 | The configuration page holds the design: today's behaviour with code citations and the live run, what five other harnesses do, options with trade-offs, the recommended shape per slice, constraints, unknowns, and the decisions the approval covers. | T-108 | done |
| S2 | Unit tests: a repository given a store directory keeps blobs, trees, and commits there and leaves no `.koteli` beside the files after a commit; an interrupted commit is still recovered, also one left by the old layout. Live: on a scratch daemon a chat turn that changes no file, and one that writes a file, leave no `.koteli` in the project; the store and web cache are under the scratch home. | T-109 | done |
| S3 | A daemon writes its endpoint record under the home's runtime directory for its project and none in the project; a client started in the project or a subdirectory finds it; a record an older daemon left in `.koteli/daemon.json` is still read. Live on two scratch projects with two daemons. | T-110 | done |
| S4 | `/init` writes a `koteli.toml` holding only the keys a project can set, no `agents.toml`, and the `.agentignore`; tests assert the files and that every key in the template is one the project level applies. Seen in the TUI. | T-111 | done |
| S5 | `/init` writes `AGENTS.md` when the project has none; a daemon turn rooted in a project with an `AGENTS.md` receives it as bounded, untrusted-labelled context; tests cover present, absent, oversized, and a link out of the project. Seen live: the turn's request holds the file's text. | T-112 | done |
| S6 | The configuration page holds the design for a committed `.koteli/`: which keys a project file may set, the trust step, the personal override file, and what stays ignored; options, constraints, unknowns, and the decisions to accept. No code. | T-113 | done |
| S7 | Build S6's accepted shape: the shared `.koteli/koteli.toml` may only tighten (a relaxing value is ignored with a notice), "allow for this directory" writes the personal `koteli.local.toml`, and `/init` writes `.koteli/.gitignore`; table-driven tests over the three levels; seen in the TUI. | T-114 | done |

## Last closed

I-015 (statistics over recorded tasks) closed 2026-11-11 on the user's
word. The user approved it with "approve all", accepting S1's
recommendations in advance. S1 (T-106) designed `koteli-cli task stats`
over `task.list` (option A). S2 (T-107) built `koteli_protocol::TaskStats`
and the command, with text and JSON output. Verified by unit tests over a
single-file task, a split task with a coupled step, a re-planned split, a
parent that failed after a sub-task merged, and a retried task, and live:
after a single-file and a three-target delegation, `task stats` counted 2
top-level tasks (single, small-multi-agent) and one coordinator with 3
steps. Not run live: a parent failing after its sub-task passed and a
rejected-then-retried task (the stub model cannot produce them; unit tests
cover both). Found live: after a daemon restart, plans are gone, so the
split numbers count only tasks since the last start. Feedback 2026-11-11:
the user closed it. Deferred: keeping plans in the task record (a
persisted format change, ask-first), in the AO8 row.

## Overrides in force

None
