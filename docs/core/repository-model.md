---
title: Repository Model
tags: [repository, snapshot, proposal, transaction, rollback]
related: [workflow.md, security-model.md, ../architecture/architecture.md]
glossary: [Repository, Snapshot, Change Proposal, Commit, Rollback]
priority: required
reading_order: 6
---

# Repository Model

Status: **Current** as of 2026-07-26.

## Ownership

The repository port is defined in `crates/core/src/repository.rs`. Concrete
filesystem and in-memory adapters live in `koteli-infrastructure`.

```rust
#[async_trait]
pub trait Repository: Send + Sync {
    async fn read_file(&self, path: &Path) -> Result<Vec<u8>, RepoError>;
    async fn write_file(&self, path: &Path, content: &[u8]) -> Result<(), RepoError>;
    async fn snapshot(&self, scope: &[PathBuf]) -> Result<RepoSnapshot, RepoError>;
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
content-addressed blobs, trees, commit records, and transaction staging below
`.koteli/store`.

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

`WorkingTreeRepository` reads and writes the working tree directly and keeps no
object store, so it never creates a project-local `.koteli`. Interactive chat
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
a content-addressed store under `.koteli/store`, or `WorkingTreeOnly` for this
adapter.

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
2. stage all new file bytes under `.koteli/store/transactions/<id>`;
3. move every modified/deleted original into that transaction directory;
4. install every staged file;
5. snapshot and record the resulting tree;
6. remove the transaction directory.

If an ordinary stage, backup, directory-create, install, or snapshot step
fails, installed files are removed and originals are restored in reverse
order. Fault-injection tests cover failure after one file has already been
installed.

This is failure-atomic during a running process, not crash-atomic across a
process or machine interruption. Any non-empty transaction directory causes
repository construction to return `RepoError::InterruptedTransaction`, and
the residue is retained for inspection. Automatic recovery/replay is not
implemented.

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

## Related documents

- [Workflow](workflow.md)
- [Security model](security-model.md)
- [Conversational agent](../agents/conversational-agent.md)
- [0.1.0 compatibility migration guide](../migrations/phase-12-compatibility-release.md)
