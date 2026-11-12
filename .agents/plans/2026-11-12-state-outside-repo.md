# State outside the repository (I-016)

Status: in progress — 2026-11-12

## Goal

Working in a repository leaves no koteli state in it: the store, the web
cache, and the daemon's endpoint record live under
`~/.koteli/runtime/<project-hash>/`, a repository's `.koteli/` holds only
configuration that `/init` wrote, and `/init` also writes an instruction file
a turn loads. Design:
[state outside the repository](../../docs/architecture/configuration.md#state-outside-the-repository-design).

## Scope

- In: the six slices of I-016 in [`dev/now.md`](../../dev/now.md).
- Out: building a committed `.koteli/` (S6 is design only); moving the
  commit staging directory; what a snapshot copies; store retention; a purge
  command.

## Changes

S2, the store and the web cache:

| File | Change and why |
|---|---|
| `crates/infrastructure/src/repository/filesystem/mod.rs` | a constructor that takes the store's data directory; `try_create` keeps the layout beside the files for tools and tests |
| `crates/infrastructure/src/repository/filesystem/implementation.rs`, `store/snapshot.rs` | after a commit, rollback, or snapshot apply removes its staging directory, remove the `.koteli` directories left empty |
| `crates/infrastructure/src/repository/filesystem/recovery.rs` | read `commits.jsonl` from the given data directory, then from the old one |
| `crates/infrastructure/src/tools/web/cache.rs` | the daemon cache directory is given, not derived from the project |
| `crates/application/src/daemon/bootstrap.rs`, `daemon/chat.rs`, `chat_tools/mod.rs` | choose the state root (the home, or a temporary directory without one) and hand each repository its store directory |
| `docs/` (configuration, self-contained, repository model, web tools, README), `dev/gaps.md`, `CHANGELOG.md`, a new `docs/migrations/` guide | describe the new locations and what happens to an old store |

S3 to S6: planned when their turn comes, in this file's progress log.

## Behavior and compatibility

- A chat turn or task no longer creates `.koteli/store/` in the project.
  During a commit `.koteli/store/transactions/<id>` exists and is removed
  with its empty parents when the commit ends.
- An existing `.koteli/store/` is left as it is and no longer written,
  except for staging. An interrupted commit in it is still recovered.
- Snapshot ids from before a restart were already unusable after it, so no
  data is migrated.
- No wire change in S2. S3 changes where the endpoint record is written.

## Tests

| Behavior (observable outcome) | Boundary | Success / failure check |
|---|---|---|
| a repository given a store directory writes blobs, trees, and commits there | unit | objects exist under the given directory / none under `<root>/.koteli/store` |
| after a commit the project holds no `.koteli` | unit | directory absent after commit, rollback, and a failed commit |
| a project that has a `.koteli` with other files keeps it | unit | `koteli.toml` survives a commit |
| an interrupted commit is recovered with the store elsewhere, and one from the old layout too | unit | the recovery fixtures, both layouts |
| the daemon keeps the project clean | integration (daemon bootstrap with an execution home) | project directory listing before and after a turn |
| the same, live | runtime | scratch daemon, `koteli-cli ask`, `koteli-cli chat` |

## Verification

Focused `cargo test -p koteli-infrastructure` and `-p koteli-application`,
the live run on a scratch project and scratch home, then the full gate.

## Risks and rollback

- A missed caller keeps writing a store into the project: the live run and
  the bootstrap test list the project directory.
- Removing empty directories must never remove a directory with content:
  only `remove_dir` (which refuses a non-empty one) is used.
- Rollback: revert the commits; stores written under the home stay there,
  harmless.

## Approvals needed

Given 2026-11-12 ("confirm, cleanup with feat."): the persisted location
changes of S2 and S3 and their migration guide. Still to ask: building S6
(security boundary), and any other break found on the way.

## Progress log

- 2026-11-12 — Initiative recorded, S1 design written. The user's "with
  feat" is read as: the instruction-file feature (S5) belongs to this work;
  a committed `.koteli/` (S6) stays design-first. Next: S2.
- 2026-11-12 — S2 built. `try_create_with_store` and
  `recover_interrupted_with_store` in the filesystem repository; staging
  helpers in `repository/transaction.rs` create the staging directory with a
  retry and remove the empty `.koteli` chain after it; `StateRoot` in the
  application chooses the home or a temporary directory
  (`TemporaryRuntimeHome` lives in infrastructure, so the application gains
  no production dependency). `daemon_web_cache_dir` became
  `project_web_cache_dir` so a caller still passing a project root fails to
  compile. Verified by unit and bootstrap tests seen failing first, and
  live (delegated edit, no-change turn, `koteli-cli chat`). Not run live: a
  web fetch. Found on the way: a chat turn rooted in a subdirectory had its
  own store in that subdirectory, and still has its own staging directory
  there, which daemon-start recovery does not look at (unchanged). Next:
  S3, the endpoint record.
- 2026-11-12 — S2 merged (#233); the user approved it and P22. S3 built.
  The plan's "client hashes its start directory" would have added a
  hashing dependency to `koteli-client`; the client instead reads every
  `runtime/*/daemon.json` and matches the record's `project_root`, with
  links resolved, which also fixes a client in one project reaching the
  newest daemon of another. `kotelid` gets the directory through
  `ResolvedDaemonConfig::project_state_dir` (it may not depend on
  infrastructure). The user-wide record stays as the fallback. Verified by
  discovery tests (five mutations caught) and live with two daemons. Left
  as is: the GUI's manual-connect field still suggests
  `.koteli/daemon.json`. Next: S4.
- 2026-11-12 — S4 built: `/init` writes a project `koteli.toml` holding
  only `allow_destructive` (the one key a client reads from a project),
  the root `.agentignore`, and no `agents.toml` or prompts directory.
  Verified by an infrastructure and a TUI test, each seen failing against
  the old full template, and in the TUI through a pseudo-terminal (tmux is
  not installed here). Next: S5, the instruction file.
- 2026-11-12 — S5 built: `daemon::chat::instructions` reads the project
  root's `AGENTS.md` into an untrusted message (32 KiB, no links) and
  `GuidedChatBackend` sends it ahead of the conversation on every model
  call, so the stored transcript never holds it; `/init` writes a starting
  file. The guidance is per project root, not per turn root, and task
  workers do not get it (a later decision). Verified by unit and turn tests
  (six mutations caught) and live on a recording stub. Next: S6, the design
  of a committed `.koteli/`.
- 2026-11-12 — S6 designed (configuration page). Found while reading:
  "allow for this directory" in a TUI confirmation writes
  `allow_destructive = true` into the project's shared `.koteli/koteli.toml`
  and creates `.koteli/` without `/init`; recorded on the page and in the
  design. Waiting on the user's three decisions; the build needs its own
  approval (security boundary). Exit criteria otherwise met by S2 to S5.
- 2026-11-13 — S3 to S6 merged (#234). The user said "approve" to S6's
  three decisions, read as the recommended shape. S7 built it in the TUI
  (three levels, shared file may only tighten, notice when a chat starts),
  the TUI's approval path, and `/init`'s `.koteli/.gitignore`. Left open:
  `koteli-cli config show` naming each key's source, an output change.
  Verified by tests (six mutations caught) and in the TUI. All exit
  criteria evidenced; closing waits for the user's word.
