---
title: Repository Model
tags: [repository, snapshot, proposal, transaction, rollback]
related: [workflow.md, security-model.md, ../architecture/architecture.md]
glossary: [Repository, Snapshot, Change Proposal, Commit, Rollback]
priority: required
reading_order: 6
---

# Repository Model

Status: **Current** as of 2026-12-17. `kotelid` recovers a commit a crash
interrupted at its next start ([design](#recovering-an-interrupted-commit-design),
I-013 S2), including one by a chat turn rooted in a subdirectory, which
stages at the project root ([design](#commits-staged-outside-the-project-root-design),
I-017 S2). A daemon chat undo is such a commit. An interrupted
`FilesystemRepository::rollback` is recovered too (I-037 S1), though no
daemon path calls it today; one that replaces a directory is still refused,
and so is residue an older build left under a subdirectory.

## Ownership

The repository port is defined in `crates/core/src/repository.rs`. Concrete
filesystem and in-memory adapters live in `koteli-infrastructure`.

```rust
#[async_trait]
pub trait Repository: Send + Sync {
    async fn read_file(&self, path: &Path) -> Result<Vec<u8>, RepoError>;
    async fn write_file(&self, path: &Path, content: &[u8]) -> Result<(), RepoError>;
    async fn snapshot(&self, scope: &[PathBuf]) -> Result<RepoSnapshot, RepoError>;
    // A snapshot of no files; defaults to the whole-project snapshot.
    async fn empty_snapshot(&self) -> Result<RepoSnapshot, RepoError>;
    // A file's size told without reading it; defaults to `None`, unknown.
    async fn file_len(&self, path: &Path) -> Result<Option<u64>, RepoError>;
    async fn propose_change(&self, proposal: ChangeProposal) -> Result<(), RepoError>;
    async fn commit(&self, proposal_id: ProposalId) -> Result<CommitId, RepoError>;
    async fn rollback(&self, snapshot: RepoSnapshot) -> Result<(), RepoError>;
    async fn exists(&self, path: &Path) -> Result<bool, RepoError>;
    async fn glob(&self, pattern: &str) -> Result<Vec<PathBuf>, RepoError>;
    async fn diff(
        &self,
        from: &SnapshotId,
        to: &SnapshotId,
    ) -> Result<Vec<FileChange>, RepoError>;
}
```

There is no repository `delete_file`, `apply`, or `list_files` method. Deletion
is represented by a `FileChange` in a proposal.

`file_len` lets a reader skip a file too large for it without reading the
file: `grep_code` names a file over 1 MiB unread, so it holds none of it in
memory and spends none of its read budget (I-099 S3). It refuses what
`read_file` refuses: the agent policy refuses a hidden file's size and the
capability check one the agent may not read. The working tree and the
filesystem store tell it from the file's metadata; the in-memory store, a
staged base, and a worker's overlay from the content they would serve, a
staged or pinned version first, without recording a read; the other
wrappers pass it through. A repository that cannot tell answers `None`,
and the reader reads the file as before.

## Logical path contract

Every repository path is a portable, project-relative logical path. The shared
validator rejects:

- empty, absolute, prefixed, or parent-relative paths;
- `.koteli/store` with ASCII case-insensitive matching;
- non-Unicode components;
- Windows device/alternate-stream names and other non-portable components.

`FilesystemRepository` additionally resolves paths below one canonical root
and rejects symbolic links and Windows reparse points for repository
operations. Stored tree paths are revalidated when written and loaded, and
duplicate normalized entries make a tree corrupt rather than silently
overwriting one entry.

## Implementations

### `WorkspaceRepository`

`WorkspaceRepository` is a per-agent-turn in-memory overlay around another
`Repository`. Reads observe staged writes immediately, tombstones hide staged
deletions, and glob merges base and staged paths while removing tombstones.
The overlay records the original Blake3 hash on first mutation.

`WorkspaceTurnTransaction` clears the overlay at turn start. A writable turn
snapshots the policy-allowed project files; a read-only turn takes no snapshot
and fails its commit closed if it somehow stages a change. Ignored files,
`.git/`, and `.koteli/` are never read into the snapshot store. The transaction
extracts deterministic create/modify/delete changes on normal completion and
feeds them into the existing proposal/commit transaction, also when a turn stops
at its turn limit or a loop guard (I-087 S5). Provider failure or interruption
discards staged state. Optimistic conflicts are reported by logical path and
leave the project unchanged.

### `InMemoryRepository`

`InMemoryRepository` is the volatile adapter used by offline/self-contained paths
and tests. It implements:

- canonical path validation;
- Blake3 snapshot/file hashes;
- scoped snapshot and rollback;
- deterministic glob and snapshot diff;
- duplicate/rename proposal rejection;
- create/modify/delete preflight;
- optimistic original-hash conflict detection;
- atomic mutation after complete preflight.

It is volatile and is not a durability substitute for the filesystem adapter.

### `FilesystemRepository`

`FilesystemRepository` stores project files at the configured root and keeps
content-addressed blobs, trees, snapshots, and commit records in a store
directory its caller chooses (`try_create_with_store`). `kotelid` keeps it at
`~/.koteli/runtime/<hash of the root>/store/`, and a runtime without a home,
such as `koteli-cli chat`, in a temporary directory, so working in a project
leaves no state in it. The directory is created for the user alone (mode
0700 on Unix), because it holds copies of project files
([design](../architecture/configuration.md#state-outside-the-repository-design)).
`try_create` keeps the store beside the files, in `.koteli/store`, for tools
and tests that own the directory they work in. Transaction staging is
under the staging root, in `.koteli/store/transactions/<id>`, because staged
files are installed by `rename`; it exists only while a commit, rollback, or
snapshot apply runs, and the `.koteli` directories it leaves empty are
removed with it. The staging root is the repository's root unless
`with_staging_root` names a directory that holds it. `kotelid` opens every
chat turn and chat undo with the project root as staging root and the
project's store, so
a turn rooted in a subdirectory stages, and records its commits, where
start-up recovery looks. A manifest names its paths relative to the staging
root. A repository root on another filesystem than its staging root is
refused at open on Unix; elsewhere a cross-volume install fails its `rename`
and the commit restores its backups.

- Blob and tree IDs are 64-character hexadecimal Blake3 hashes.
- Loaded blob bytes and tree JSON are verified against their IDs.
- Repository traversal excludes the internal store and refuses link/reparse
  aliases.
- Glob and diff return repository-relative paths.
- Snapshot scope may contain files or directories; an empty scope or `.` means
  the complete visible repository tree.

Snapshot lookup metadata is currently process-local. Content/tree objects and
the commit JSONL are persisted, but reopening a repository does not reconstruct
all prior `RepoSnapshot` handles for rollback.

### `WorkingTreeRepository`

`WorkingTreeRepository` reads and writes the working tree directly, refusing a
path with a symbolic-link or reparse-point component as `PathRefused` (I-014
S2), and keeps no object store, so it never creates a project-local `.koteli`. Interactive chat
started in an arbitrary directory uses it: opening a conversation somewhere is
not a request to take ownership of that directory.

- Commits keep the optimistic-hash preflight, so a change whose `old_hash` no
  longer matches the file on disk is rejected as a conflict instead of
  overwriting a concurrent edit.
- Snapshots retain path/hash/size metadata only, and are released when the
  proposal built on them commits, so a long session does not accumulate one
  retained tree per turn.
- `rollback` and `diff` report that no history exists rather than approximating
  one. Callers needing undo use `FilesystemRepository`, whose content store
  keeps the bytes. The chat path does not: `WorkspaceTurnTransaction::rollback`
  discards its overlay without reaching the base repository.
- Commits are applied file by file, so an interrupted multi-file commit can
  leave earlier files written. `FilesystemRepository` is the failure-atomic
  adapter.

Callers select between the two by intent rather than by constructing an
adapter: `koteli_application::chat_tools::ChatWorkspaceStore` is `Project` for
a content-addressed store, which the daemon keeps outside the project, or
`WorkingTreeOnly` for this adapter.

## Change proposal contract

All concrete adapters validate proposals through `WorkspaceView` before
storing them:

- each normalized path may occur once;
- create must not have an original hash;
- modify and delete require an original hash;
- delete must have empty replacement content;
- rename is unsupported;
- new create/modify bytes receive an expected Blake3 hash.

Commit repeats filesystem preflight under the repository mutation lock:

- create fails if its target exists;
- modify/delete fail if the target is missing;
- original bytes must match `old_hash`;
- every new blob must satisfy the content-store limit before any project file
  changes.

A validation report is accepted only when its proposed-file hash map equals
the `WorkspaceView` hash map. This binds the bytes passed to commit to the
bytes materialized for validation.

## Multi-file transaction behavior

For a filesystem commit:

1. validate all paths, operation types, original hashes, and blob limits;
2. write `manifest.json` (each path, change type, old and new hash, its
   stage and backup names, and the directories it will create) into
   `.koteli/store/transactions/<id>` and sync it and the directory;
3. stage all new file bytes there;
4. move every modified/deleted original into that transaction directory;
5. install every staged file;
6. snapshot and record the resulting tree (a synced `commits.jsonl` line);
7. write a synced `done` marker, then remove the transaction directory and
   the `transactions`, `store`, and `.koteli` directories it leaves empty.

If an ordinary stage, backup, directory-create, install, or snapshot step
fails, installed files are removed and originals are restored in reverse
order. Fault-injection tests cover failure after one file has already been
installed.

A process or machine stop between steps 2 and 7 is recovered at the next
`kotelid` start, before any repository instance exists:
`FilesystemRepository::recover_interrupted_with_store` undoes an unfinished
commit from its manifest, or keeps it when it holds `done` or its proposal is
in `commits.jsonl` (the store's, or the one an older daemon kept in
`.koteli/store/`), and logs each transaction at `warn`
([design](#recovering-an-interrupted-commit-design)). Recovery decides every
file before changing any, and can run again after a stop of its own. It
refuses, changing nothing, when a file was edited after the stop, a backup
is missing, the manifest's version is unknown, or a directory has no
manifest (`SnapshotStore::apply`, a rollback that replaces a directory, or
an older daemon); then
`kotelid` does not start, as before. Any other open (`try_create`, as chat
turns use) still returns `RepoError::InterruptedTransaction` for a
non-empty transaction directory. Renames are synced on Unix only, so on
Windows a power loss is covered only as far as the file system orders its
metadata.

## Snapshot and rollback

`RepoSnapshot` records file entries and hashes for a scope. Rollback:

- accepts only a snapshot known to that repository instance;
- loads and hash-verifies every required blob before mutation;
- limits deletion/restoration to the recorded scope;
- preserves every affected current file before installing restored bytes;
- restores the pre-rollback state if an ordinary installation step fails;
- writes a manifest (operation `rollback`, its snapshot, and per path the
  change, the current and restored hashes, and its stage and backup names)
  before staging, and a synced `done` marker after its last install.

A process or machine stop before `done` is undone at the next `kotelid`
start, as for a commit: the project is put back as it was before the
rollback, and the log names the snapshot and each restored path; with
`done`, the rollback's result stays and only its leftovers are removed.
A rollback that finds a directory where the snapshot has a file, or a path
that is not a regular file, writes no manifest, so its residue is refused
as before (I-037 S1). No daemon path calls `rollback` today: a chat undo
commits the reverted files, and a chat turn that fails or is stopped
before any tool call, or a workspace rollback, only discards its uncommitted
overlay; a chat turn that fails or is stopped after one commits it (I-092
S2).

Unrelated files outside a scoped snapshot are left unchanged. Empty-directory
shape is not a first-class snapshot value; snapshots and diffs model files.

## Capability wrapper

`CapabilityEnforcer` wraps a `Repository` for agent-facing access. It checks
read/write/exists, filters glob output, checks every proposal operation, and
allows commit only for a proposal authorized through that wrapper.

Snapshot, rollback, and diff remain workflow/system operations rather than
independently scoped agent operations. See the
[security model](security-model.md) for this boundary and its limitations.

## Recovering an interrupted commit (design)

**Accepted by the user 2026-11-11 (I-013 S1), with the three recommended decisions; built for commits by I-013 S2 and for rollbacks by I-037 S1 (not for a rollback that replaces a directory).** Where this section's Evidence describes the code, it describes it before S2. A commit or rollback
stopped by a crash, a kill, or a power loss leaves the project either fully
before or fully after the change once `kotelid` starts again. The daemon
then serves the project and logs what it recovered. Today the leftover
files block the daemon from starting until someone recovers them by hand
([Multi-file transaction behavior](#multi-file-transaction-behavior)).

### Evidence

Code paths are in `crates/infrastructure/src/repository/`;
`implementation.rs` is `filesystem/implementation.rs`.

- **A commit's steps.** `FilesystemRepository::commit`
  (`implementation.rs:170`) checks every hash and stores each new blob in
  the content store (`:194-236`). It then creates
  `.koteli/store/transactions/<id>` (`:238-251`) and writes each new file
  there durably as `stage-<n>` (`:253-264`, `write_durable` syncs the file,
  `mod.rs:27`). Next it renames each modified or deleted original to
  `backup-<n>` (`:266-289`), and creates missing parent directories and
  renames each stage file into place (`:291-359`). Finally it snapshots the
  tree and appends a synced line to `commits.jsonl` (`:361-366`,
  `store/snapshot.rs:424-478`), then removes the transaction directory
  (`:392-397`).
- **Nothing on disk says what `<n>` was.** Which project path, change
  type, and parent directories each `stage-<n>` and `backup-<n>` belong to
  lives only in the running commit's memory (`staged`, `backups`,
  `created_dirs`). After a crash the residue cannot be mapped back to
  paths, so a recovery today could only guess.
- **What a stop leaves, step by step:**

  | Stopped during | Project | Residue |
  |---|---|---|
  | staging | unchanged | `stage-*` only |
  | backing up originals | some modified or deleted files are missing | `stage-*`, some `backup-*` |
  | installing | some new files in place, other changed files still missing | some `stage-*`, every `backup-*` |
  | snapshot or commit record | fully changed, no `commits.jsonl` line | every `backup-*` |
  | cleanup | fully changed and recorded | some or all `backup-*` |

  The last row still blocks startup, although the commit finished.
- **Renames are not made durable.** Stage files and blobs are synced, but
  no directory is synced after a rename. After a power loss (not a process
  kill) a rename may be undone, so on-disk state can sit between two rows
  of the table.
- **Rollback writes the same residue.** `rollback` (`implementation.rs:403`)
  backs up each affected path to `backup-<n>` and installs restored bytes
  (`:534-630`), with the same in-memory mapping. Chat undo calls it
  (`crates/application/src/chat_undo.rs:315`). `SnapshotStore::apply`
  (`store/snapshot.rs:279`) writes residue too, but has no production
  caller.
- **The refusal stops the daemon.** `try_create` refuses with
  `InterruptedTransaction` if `transactions/` holds any entry
  (`filesystem/mod.rs:75-97`; test `filesystem/tests.rs:334`). Daemon
  bootstrap opens the repository with `?`
  (`crates/application/src/daemon/bootstrap.rs:247`). Seen 2026-11-11 with
  a scratch project holding `.koteli/store/transactions/0192-residue/stage-0`:
  `kotelid` printed `Error: failed to initialize repository: Repository
  contains interrupted transaction state at …; inspect or recover it before
  reopening` and exited with code 1. No command or document says how to
  recover.
- **One daemon per project already.** The event journal's `journal.lock`
  (`std::fs::File::try_lock`, `crates/infrastructure/src/event_journal.rs:657`)
  is taken at `bootstrap.rs:202`, before the repository opens. A second
  daemon on the same project therefore stops before it reaches the
  repository.
- **Other instances open the same root while the daemon runs.** Chat turns
  build their own `FilesystemRepository` per turn
  (`crates/application/src/chat_tools/mod.rs:307`), and so does chat undo.
  Each instance has its own `mutation_lock`. A recovery run by every open
  could roll back a commit that another instance still has in flight.
- **What the task record says.** A task that was running when the daemon
  stopped is listed after restart as failed and interrupted
  ([task records](execution-runtime.md#task-records-and-restart)). Its
  completion was never reported, whichever row the crash hit.

### Options

| Option | For | Against |
|---|---|---|
| A. Write a manifest before the first rename; at daemon start, undo an unfinished transaction from it | The project ends as it was before, which matches the task record (interrupted, not done); every row of the table is recoverable from `backup-*` plus the manifest; idempotent, so a crash during recovery is safe | A change that had fully landed on disk but was not yet recorded (row 4) is undone; adds one persisted format |
| B. Same manifest; at start, finish an unfinished transaction | Validated work is not thrown away | Lands a change the task record calls interrupted, which no report, review, or gate answer covers after the restart; finishing rows 2-3 needs every `stage-*` file to have survived; an undo of a rollback would need finishing too |
| C. Same manifest; keep refusing, and add a `koteli-cli` recovery command that undoes or finishes | The operator decides | The daemon stays down until a human acts, and the command must run without the daemon |
| D. No manifest: infer the mapping from residue | No new format | Not possible: the mapping is not on disk |

### Recommended shape (option A)

1. **Manifest first.** Once staging is done and before the first rename,
   commit and rollback durably write `manifest.json` in the transaction
   directory and sync that directory. The manifest holds a schema version,
   the operation (`commit` or `rollback`), and per entry: path, change
   type, old and new Blake3 hash, and its `stage-<n>` and `backup-<n>`
   names. It also lists the parent directories the commit will create.
   Once the last step is durable (the `commits.jsonl` line for a commit,
   the last install for a rollback), a synced `done` marker is written
   before cleanup.
2. **Recover once, at daemon start.** Bootstrap holds the journal lock
   and then calls a new `FilesystemRepository::recover_interrupted`
   before `try_create`. Per-turn chat and undo opens never recover; they
   keep today's check.
3. **Undo is checked per file.** For a directory holding `done`, the
   residue is deleted. Otherwise, for each entry: a file whose hash is the
   new one is removed (or overwritten by its backup); a missing file
   whose backup exists gets the backup back; a file already holding the
   old hash is left alone. Created directories that end up empty are
   removed. Each step can be repeated, so a crash during recovery is
   recovered on the next start.
4. **Refuse what it cannot prove.** If an affected file holds neither
   hash (it was edited after the crash), or a needed backup is missing,
   nothing is changed. The daemon refuses to start as today, and the
   error names the path. A transaction directory without a manifest
   (snapshot apply, an older daemon) is refused as today too.
5. **Told, not silent.** Recovery logs at `warn` the transaction, its
   operation, and each restored path. Whether it also reaches clients or
   the audit trail is a decision below.

First build slice, observable acceptance: fault-injection tests stop a
commit after each step of the table and assert that `recover_interrupted`
leaves the project byte-equal to before, or, with `done`, to after. A
second recovery run is a no-op, and a file edited after the crash makes it
refuse without changing anything. Live: a scratch project holding a
manifest-backed residue from a commit stopped mid-install. `kotelid`
starts, logs the recovery, `git status` shows the original tree again,
and a delegated task commits normally afterwards.

### Constraints

- The manifest is a persisted format: it carries a schema version and
  pinned field names, and an unknown version is refused, never guessed at
  ([compatibility](../../.agents/rules/compatibility.md)).
- No new dependency: `std::fs::File::sync_all` for files, and the journal
  lock for exclusivity.
- Recovery reads and writes only paths named in the manifest, resolved
  through the project path policy, never following links
  ([security model](security-model.md)).
- Durable writes follow temp file, sync, rename
  ([Rust rules](../../.agents/rules/rust.md)).

### Unknowns

- **Directory sync on Windows.** Rust's standard library cannot open a
  directory handle to sync on Windows. Power-loss durability of renames
  there may need `FILE_FLAG_BACKUP_SEMANTICS` through `std::os::windows`,
  or may stay process-kill-only; the build slice must say which.
- **The race today.** A chat turn that opens the repository while the
  daemon's own instance has a commit in flight should already fail with
  `InterruptedTransaction`. Nothing has reproduced it yet. Hiding
  in-flight directories from per-turn opens may need a liveness signal,
  and is a separate fix.
- **Rollback's half.** Resolved by I-037 S1: a rollback backs up every
  affected current file as a commit backs up its originals, so the same
  per-file undo applies, with the current tree as the "old" side. Only a
  replaced directory, backed up whole, has no per-file undo.

### Decisions (accepted 2026-11-11)

1. Build option A.
2. The manifest's shape as in [Recommended shape](#recommended-shape-option-a),
   with a schema version and pinned field names.
3. Recovery is announced in the log only in the first build slice; a
   client event or audit record waits for a need.

## Commits staged outside the project root (design)

**Accepted by the user 2026-11-13 (I-017 S1), with all four decisions;
built by I-017 S2 for chat turns and S3 for a daemon chat undo, which
commits through the project's store and stages at the project root like
the turn it takes back.** Where this section's Evidence describes the code,
it describes it before S2. `kotelid` also recovers at
the project root when `repo_path` names another directory, since every chat
turn stages there. A commit that
a crash interrupts is recovered at the next `kotelid` start wherever its
repository is rooted. Today that holds only for a repository rooted at the
project root ([recovery](#recovering-an-interrupted-commit-design)).

### Evidence

- **A chat turn's repository is rooted where its client runs.**
  `koteli-cli ask` sends its working directory as the turn root
  (`apps/cli/src/commands/ask.rs:126`). The daemon accepts any directory
  inside the project (`confined_turn_root`,
  `crates/application/src/daemon/chat.rs:165`) and builds the turn's
  `FilesystemRepository` there (`chat_tools/mod.rs:317`). So every turn
  started from a subdirectory has its repository rooted in that
  subdirectory.
- **Staging follows the repository root.** A commit stages under
  `<root>/.koteli/store/transactions/<id>` (`TRANSACTIONS_DIR`,
  `crates/infrastructure/src/repository/transaction.rs:15`). Its manifest's
  paths are relative to that root (`filesystem/implementation.rs:766`).
- **So does the store.** The daemon gives the turn
  `StateRoot::open_store_dir(root)` (`daemon/chat.rs:496`), which is
  `~/.koteli/runtime/<hash of the root>/store`
  (`crates/application/src/daemon/state.rs:51`). A subdirectory turn
  therefore has a runtime directory of its own, and nothing under the
  project's runtime directory points to it.
- **Recovery looks at the project root only.** Bootstrap calls
  `recover_interrupted_with_store(project_root, project_store)` once
  (`daemon/bootstrap.rs:258`). The function itself takes any root and any
  commit logs (`filesystem/recovery.rs:154`).
- **Chat undo stages, and keeps its store, under the turn root.** Undo
  commits each record's inverse through `FilesystemRepository::try_create(root)`
  (`crates/application/src/chat_undo.rs:315`). Its blobs, snapshots, and
  commit log therefore go to `<root>/.koteli/store`, in the project. Each
  undo record keeps its root, and the daemon persists the records
  (`FileUndoJournal`, `chat_undo.rs:5`), at most 20 per conversation.
- **Only a top-level store is hidden.** `is_reserved_repository_path`
  reserves `.koteli/store/…` at the start of a path only
  (`crates/core/src/repository.rs:585`). Residue under
  `sub/.koteli/store/` is ordinary project content to the task repository
  and to a root turn. `/init`'s `.koteli/.gitignore` covers only the root's
  `.koteli/`.
- **Nothing else reads a store's commit chain.** Besides recovery, the
  commit log is read only to pick the next commit's parent
  (`store/snapshot.rs:428`). `SnapshotStore::log` has no production
  caller, and each snapshot record carries its own base path. Two
  repositories with different roots could share a store without a reader
  mixing up their trees.
- **Seen 2026-11-13** on a scratch home and project (offline `mock`
  provider), with `sub/.koteli/store/transactions/0192-residue/backup-0`
  left in place:
  - `kotelid` started. Its log had no line about recovery or the residue.
  - `koteli-cli ask "say hi"` from `sub/` failed: `failed to open project
    repository: Repository contains interrupted transaction state at
    …/proj/sub/.koteli/store/transactions/0192-residue; inspect or recover
    it before reopening` (exit 1). The same command from the project root
    answered `[mock response to: say hi]`.
  - `git status --porcelain -uall` listed
    `?? sub/.koteli/store/transactions/0192-residue/backup-0`.
  - The runtime directory held two project keys: the project's, and one
    holding only a `store` for `sub/`.

  A real crash at that point would also leave the turn's change half
  installed in `sub/`, with nothing to undo it.

### Options

| Option | For | Against |
|---|---|---|
| A. Every daemon repository stages at the project root and records its commits in the project's store; a repository rooted in a subdirectory writes its manifest paths relative to the project root | The one recovery call at start covers every commit; residue sits under the reserved, ignored root `.koteli/store/`; no per-subdirectory runtime directories; undo is fixed by the same parameter | Staging and the turn's files can be on different filesystems when a mount point sits inside the project; the repository gains a staging-root parameter |
| B. A synced list of staging roots in the project's runtime directory; each commit under another root adds its root first; start recovers each listed root with its own store | Keeps today's layout | A new persisted file and its upkeep; residue still sits in the subdirectory, visible to tasks and git until the next start |
| C. Walk the project at start for `**/.koteli/store/transactions` | No new state | Costs a full tree walk on every start, including ignored trees, where residue may sit; same visibility as B |
| D. One repository per project: a turn's root becomes a write scope and working directory inside it | One store, one staging directory, one recovery, by construction | Every chat tool resolves paths against the turn root, so all of them, the pins, and the scope checks change; far larger than the defect |

### Recommended shape (option A)

1. **A staging root.** `FilesystemRepository` takes a staging root that
   holds its root (the project root for every repository the daemon
   opens; the root itself otherwise, as today). A commit stages under
   `<staging root>/.koteli/store/transactions/<id>`. Its manifest names
   each path relative to the staging root: the turn root's prefix joined
   to the change's path, the prefix the daemon already computes for pins
   (`ChatPins::prefix`, `chat_tools/mod.rs:64`). Paths of existing
   manifests are relative to their staging root already, so manifest
   version 1 and its fields stay as they are.
2. **The project's store.** The daemon opens a subdirectory turn and a
   chat undo with `open_store_dir(project_root)`, so a commit they record
   is in the log recovery reads.
3. **Recovery unchanged.** The start-up call at the project root now sees
   every daemon commit's transaction. Per-turn opens keep today's check,
   now of the project root's transaction directory, which root turns and
   the task repository already share.
4. **Older residue fails closed.** A transaction directory an older build
   left under a subdirectory is not recovered. A turn rooted there still
   refuses with the path, as today.
5. **Another filesystem refuses.** If the turn root is not on the project
   root's filesystem, the turn's repository fails to open with an error
   naming both paths, so nothing stages where a rename cannot install it.

First build slice, observable acceptance: unit tests open a repository at
`<project>/sub` with staging root `<project>` and the project's store,
stop a commit after its first install (the existing `crash_at` hook), and
`recover_interrupted_with_store(<project>, store)` restores `sub/` byte for
byte. A stop after the `commits.jsonl` line keeps the change, and nothing
appears under `sub/.koteli`. A daemon test shows that a chat turn rooted
in `sub/` commits and leaves no `sub/.koteli` and no runtime directory for
`sub/`. Live, on a scratch daemon against the stub model: a turn from
`sub/` writes a file and leaves `git status` showing only that file. A
manifest-backed residue whose paths start with `sub/`, under the root's
transaction directory, is recovered and logged at the next start, and a
turn from `sub/` then runs. The chat undo store (I-017 S3) follows from
step 2.

### Constraints

- `rename` installs a staged file atomically only within one filesystem;
  hence step 5.
- The manifest stays version 1. Its paths are documented as relative to
  the staging root, which every existing manifest already satisfies
  ([compatibility](../../.agents/rules/compatibility.md)).
- Recovery touches only manifest paths, resolved under the project root
  without following links, as today ([security model](security-model.md)).
  The turn's own write confinement is still checked when it commits.
- No new dependency.

### Unknowns

- **Detecting another filesystem.** On Unix the device numbers of the two
  directories compare (`std::os::unix::fs::MetadataExt::dev`). On Windows
  the standard library exposes no volume serial number; the build may
  compare path prefixes after canonicalizing, or stage and refuse at the
  first cross-volume rename.
- **Orphaned runtime directories.** Stores already written under
  `runtime/<hash of a subdirectory>/` are no longer read. They hold copies
  of project files and are left in place unless a decision says
  otherwise.

### Decisions to accept

1. Build option A.
2. A turn root on another filesystem than the project root refuses to
   open (step 5), rather than falling back to staging in the subdirectory.
3. Residue older builds left under a subdirectory stays a named refusal,
   with no automatic migration.
4. Where daemon staging and stores live changes. This needs no migration
   guide: the manifest format is unchanged, and the orphaned stores hold
   nothing a later run reads.

## Related documents

- [Workflow](workflow.md)
- [Security model](security-model.md)
- [Conversational agent](../agents/conversational-agent.md)
- [0.1.0 compatibility migration guide](../migrations/phase-12-compatibility-release.md)
