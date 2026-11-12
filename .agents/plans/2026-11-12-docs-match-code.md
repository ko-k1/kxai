# Documents match the code

Status: complete — 2026-11-12

## Goal

Every page under `docs/`, the README, and `dev/gaps.md` say what the code
does today, and the gate fails when the code gains a surface its owning page
does not name.

## Scope

- In: `docs/` pages that are not labelled Future, `README.md`, `dev/gaps.md`,
  `.agents/reference/workspace.md`, `scripts/check_docs.py` and its tests,
  the docs rule and the `update-docs` skill (one line each), two CLI help
  strings and their snapshot.
- Out: building anything to match a document; ADR decision text; migration
  guides; completed plans; Future pages; `dev/tasks.md`; removing
  `koteli-cli start` (a CLI break, a separate decision).

## Decisions (user, 2026-11-12, "approve")

1. Documents follow the code.
2. `scripts/check_docs.py` gains a code-surface check.
3. Glossary entries lose their status tags; the check rejects one.
4. The `task` and `agent` help strings name every subcommand (own commit).
5. One line each in `.agents/rules/docs.md` and `update-docs`.

## Findings

Drift sits in the older overview pages and the ledger's terse rows. Pages
maintained since October held up on every name and number sampled.

| Where | Claim | Code |
|---|---|---|
| architecture, glossary, roadmap, workflow, self-contained | the event journal and task state are volatile | `kotelid` keeps a file journal and task records under `~/.koteli/runtime/<project-hash>/` |
| architecture, glossary | no container sandbox exists | `bash` runs in OCI with `[agent_shell].mode = "oci"` |
| architecture, conversational-agent | crash residue is not replayed | `kotelid` undoes an interrupted commit at its next start |
| architecture, interaction-model, error-handling | the CLI binary is `koteli` | it is `koteli-cli`; `koteli` is the TUI |
| architecture, self-contained | the CLI has self-contained task paths | only `chat` builds a local runtime (`LocalGateway`); every other command needs the daemon |
| glossary, interaction-model (TUI, GUI), configuration (`--connect`), ledger TUI row | humans submit tasks | removed (ADR-0012) |
| README, project-structure | web and GUI graphs are planned; the TUI is the graph crate's one consumer | all three draw it; the daemon keeps it |
| conversational-agent | the GUI has no chat; three code-graph tools; one sub-task per target | GUI threads run daemon turns; four tools; one sub-task per plan step |
| agent-model, glossary, ledger | a worker takes one writable file; `AgentState` has 8 states | any number of targets; 9 variants, deprecated for `LifecycleState` |
| worker-agent, conversational-agent | tool lists | also `edit_file`, `check_change`, `spawn_subtask`, `dispute_review` |
| docs and ledger, about 20 places | `task.list`, `task.get` | the methods are `list_tasks`, `get_task` |
| interaction-model | method table | lacks `chat_agent.input` |
| event-system | the `Event` groups | lack 8 of 45 variants; `ChangeProposed` and `CommitRejected` are never published either |
| error-handling | the error hierarchy | lacks `TaskError::Interrupted`, `RepoError::PathRefused` |
| configuration | daemon flags | lack `--repository-mode` |
| observability | the warning box; the metrics table | graphs and per-agent metrics are built; lacks `koteli_connections_waiting`, `koteli_connections_evicted_total` |
| ledger, Workflow | `CommitProposal`/`CommitAccepted` events fire; `RollbackInitiated` | no `CommitProposal`; only `CommitAccepted` is published |
| ledger, TUI | keys, task table columns | `i` is gone, `g` and Delete exist; the table also has Session and Verified |
| project-structure | module listings | about 40 modules missing |
| glossary | about 25 entries | built things tagged Future or "not implemented" |

Read from the code, not run: `koteli-cli start` builds a runtime with no
listener, so nothing can reach it since task creation was removed.

## Changes

| File | Change and why |
|---|---|
| the pages named above | state what the code does; link the owner of a fact instead of restating it |
| `dev/gaps.md` | correct the rows above; check each row of the older sections |
| `scripts/check_docs.py`, `scripts/tests/test_check_docs.py` | code surfaces (RPC methods, HTTP routes, CLI commands, `Event` variants, daemon config keys and flags, error variants, metrics, task and lifecycle states, packages) must be named in their owning page; no status tag in the glossary |
| `docs/document-manifest.md`, `.agents/rules/docs.md`, `.agents/skills/update-docs/SKILL.md` | describe the new rules |
| `apps/cli/src/lib.rs`, `apps/cli/src/help_snapshot.txt` | help names every subcommand |
| `CHANGELOG.md`, `docs/INDEX.md` | entry; regenerated |

## Behavior and compatibility

`koteli-cli --help` names `cost`, `stats`, and `steer`. No wire, persisted,
config, or API change.

## Tests

| Behavior (observable outcome) | Boundary | Success / failure check |
|---|---|---|
| a surface the code has and its page lacks fails the docs check | unit (scratch repository) | one test per surface passing / one failing with the missing name |
| a source file the check cannot read fails, not passes | unit | a test per extractor |
| a status tag in the glossary fails | unit | passing and failing entry |
| the repository passes | integration | `test_repository_docs_pass` |
| help names every subcommand | unit | the long-help snapshot test |

## Verification

`python scripts/check_docs.py`, `python scripts/check_markdown_links.py`, the
script tests, each new rule disabled in turn, the check run against `master`
to show what it reports there, then the full gate.

## Risks and rollback

The extractors read Rust with regular expressions; a reformatted source
could hide a surface. Each extractor fails when it finds nothing. Roll back
by reverting the commits; nothing is persisted.

## Approvals needed

Given 2026-11-12: `.agents/rules/docs.md` and the `update-docs` skill. No
file is deleted or renamed.

## Progress log

- 2026-11-12 — audit done on 20 pages, the README, and the older ledger
  sections; plan agreed. Next: read the sampled pages (security, adaptive
  orchestration, repository, consistency, execution runtime, semantic
  indexing, compaction, web tools), then Part 1.
- 2026-11-12 — read the implemented sections of the security, repository,
  and consistency pages and all of semantic indexing, compaction, and web
  tools; they held, apart from small gaps (the `bash` arguments, the
  `empty_snapshot` method, the web cache's place, the tree-sitter C build).
  Not read line by line: the design-record sections of those pages, the
  adaptive orchestration page's "What exists today" (sampled for names and
  numbers only), and the execution runtime page past its lifecycle table.
  Found on the way: no code publishes a build or test event, so the progress
  stream never carried "build/test results". Part 1 landed as one commit,
  the check as a second (62 tests in its suite, 21 mutations all caught, 77
  problems reported on the tree before), the CLI help as a third. Review
  found three sentences of mine that overstated which commands need the
  daemon; corrected. Open: `koteli-cli start` runs a runtime nothing can
  reach; removing it is a CLI break for the user to decide.
