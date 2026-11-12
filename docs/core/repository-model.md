---
title: Repository Model
tags: [repository, snapshot, proposal, transaction, rollback]
related: [workflow.md, security-model.md, ../architecture/architecture.md]
glossary: [Repository, Snapshot, Change Proposal, Commit, Rollback]
priority: required
reading_order: 6
---

# Repository Model

Status: **Current** as of 2026-11-11. `kotelid` recovers a commit a crash
interrupted at its next start ([design](#recovering-an-interrupted-commit-design),
I-013 S2); an interrupted rollback is still refused.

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
feeds them into the existing proposal/commit transaction. Provider failure,
turn-limit failure, or interruption discards staged state. Optimistic conflicts
are reported by logical path and leave the project unchanged.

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
and tests that own the directory they work in. Transaction staging is always
under the root, in `.koteli/store/transactions/<id>`, because staged files
are installed by `rename`; it exists only while a commit, rollback, or
snapshot apply runs, and the `.koteli` directories it leaves empty are
removed with it.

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
manifest (a rollback, `SnapshotStore::apply`, or an older daemon); then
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
- restores the pre-rollback state if an ordinary installation step fails.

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

**Accepted by the user 2026-11-11 (I-013 S1), with the three recommended decisions; built for commits by I-013 S2. An interrupted rollback is still refused.** Where this section's Evidence describes the code, it describes it before S2. A commit or rollback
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
- **Rollback's half.** The first slice may cover commit only, if rollback
  needs a different undo (its "old" side is the current tree, not a
  backup of the snapshot).

### Decisions (accepted 2026-11-11)

1. Build option A.
2. The manifest's shape as in [Recommended shape](#recommended-shape-option-a),
   with a schema version and pinned field names.
3. Recovery is announced in the log only in the first build slice; a
   client event or audit record waits for a need.

## Related documents

- [Workflow](workflow.md)
- [Security model](security-model.md)
- [Conversational agent](../agents/conversational-agent.md)
- [0.1.0 compatibility migration guide](../migrations/phase-12-compatibility-release.md)
