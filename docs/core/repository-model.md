---
title: Repository Model
tags: [repository, git, snapshot, source-control, abstraction]
related: [../core/consistency-model.md, ../core/security-model.md, ../architecture/project-structure.md]
glossary: [Repository, Snapshot, Change Proposal, Repository Trait, Merge Strategy]
priority: required
reading_order: 6
---

# Repository Model

## Design Principle

The repository layer abstracts source control behind a deterministic interface. No agent (or component) touches git directly. This decouples the system from any specific version control implementation.

## Repository Trait

```rust
trait Repository {
    /// Read a file at the current snapshot
    async fn read_file(&self, path: &Path) -> Result<FileContent>;

    /// Write a file in the working context
    async fn write_file(&self, path: &Path, content: &[u8]) -> Result<()>;

    /// Create an isolated snapshot for a worker
    async fn snapshot(&self, scope: &Scope) -> Result<RepoSnapshot>;

    /// Propose a set of changes for review
    async fn propose_change(&self, proposal: ChangeProposal) -> Result<ProposalId>;

    /// Commit an approved proposal
    async fn commit(&self, proposal_id: ProposalId) -> Result<CommitId>;

    /// Rollback to a previous snapshot
    async fn rollback(&self, snapshot: RepoSnapshot) -> Result<()>;

    /// Check if a path is within the repository
    async fn exists(&self, path: &Path) -> Result<bool>;

    /// List files matching a pattern
    async fn glob(&self, pattern: &str) -> Result<Vec<PathBuf>>;

    /// Get diff between two snapshots
    async fn diff(&self, from: &SnapshotId, to: &SnapshotId) -> Result<Vec<FileDiff>>;
}
```

This abstraction allows the underlying storage to be swapped:

```rust
// Phase 1: In-memory for testing
impl Repository for MockRepository { ... }

// Phase 2: Git-based
impl Repository for GitRepository { ... }

// Phase 3: Virtual/distributed
impl Repository for VirtualRepository { ... }
```

## Snapshot Model

A snapshot is an isolated, immutable view of the repository at a point in time.

```rust
struct RepoSnapshot {
    id: SnapshotId,
    parent: Option<SnapshotId>,
    files: HashMap<PathBuf, FileEntry>,
    metadata: SnapshotMetadata,
}
```

### Snapshot Isolation Strategies

| Strategy | Isolation | Performance | Complexity |
|----------|-----------|-------------|------------|
| Temp directory | Medium | High | Low |
| Git worktree | High | Medium | Medium |
| Container sandbox | Very high | Low | High |
| Virtual FS (FUSE) | High | High | Very high |

**Phase 1 recommendation:** Temp directory with file copies for relevant scope.

### Snapshot Lifecycle

```
1. Snapshot created (copy-on-write from main)
2. Worker operates on snapshot exclusively
3. Worker proposes changes against snapshot
4. System validates changes
5. On approval:
   a. Snapshot diff applied to main
   b. Snapshot discarded
6. On rejection:
   a. Snapshot discarded (changes lost)
   b. Worker may retry with new snapshot
7. On rollback:
   a. Main reverted to snapshot state
```

## Change Proposal

All changes go through a proposal pipeline before being applied.

```rust
struct ChangeProposal {
    id: ProposalId,
    task_id: TaskId,
    agent_id: AgentId,
    based_on_snapshot: SnapshotId,
    changes: Vec<FileChange>,
    reasoning: String,

    // Auto-populated by validation pipeline
    validation: Option<ValidationReport>,
    semantic_impact: Option<SemanticImpact>,
}

struct FileChange {
    path: PathBuf,
    old_hash: Option<Hash>,   // None for new files
    new_content: Vec<u8>,
    change_type: ChangeType,  // Create, Modify, Delete, Rename
}
```

## Merge Strategy

```
On receiving a ChangeProposal:

1. Check snapshot freshness
   ── Is the base snapshot still current?
   ── If stale → rebase proposal on latest

2. Semantic conflict detection
   ── Compare symbol graphs (before vs after)
   ── Check trait/interface modifications
   ── Detect cross-domain ownership violations

3. Syntactic conflict detection
   ── Line-level overlapping changes
   ── Auto-merge if no overlapping hunks

4. Apply or reject
   ── If clean → fast-forward merge
   ── If conflicts → attempt auto-resolve
   ── If unresolvable → reject with conflict report
```

## Git Integration (Phase 2)

When backed by git, the repository layer maps to:

```rust
impl Repository for GitRepository {
    // Uses gitoxide or libgit2
    fn snapshot(scope)  → git worktree or sparse checkout
    fn propose_change() → git diff → patch file
    fn commit()        → git commit on feature branch
    fn rollback()      → git reset --hard
}
```

The git backend is **never exposed to agents** directly. All git operations happen through the Repository trait.

## File System Abstraction

For semantic analysis, the system also maintains:
- **Symbol index** — Maps symbols to file locations
- **Dependency graph** — Module import relationships
- **Ownership map** — Which domain owns which files

These are maintained by the semantic layer and updated on every commit. They enable:
- Fast context assembly (which files are relevant?)
- Impact analysis (what breaks if this file changes?)
- Ownership enforcement (is this agent allowed to touch this?)

## Virtual Repository (Future)

A fully virtual repository backed by the semantic layer would allow:
- Symbol-level diffs instead of line-level
- Interface-contract verification before merge
- Automatic dependency update propagation
- Intelligent merge that understands code semantics

---

## Related Documents

| Document | Relationship |
|----------|-------------|
| [Consistency Model](../core/consistency-model.md) | Transaction semantics for snapshots and merge |
| [Security Model](../core/security-model.md) | Capability enforcement on repository operations |
| [Project Structure](../architecture/project-structure.md) | Implementation via gitoxide/libgit2 |
| [Glossary](glossary.md) | Repository-related terminology |
