---
title: Security Model
tags: [security, capabilities, sandbox, isolation, prompt-injection]
related: [../agents/agent-model.md, ../core/repository-model.md, ../architecture/configuration.md, ../quality/failure-mode.md]
glossary: [Capability Security, Sandbox, Prompt Injection, Threat Model, Capability Violation, Deny by Default]
priority: required
reading_order: 5
---

# Security Model

## Design Principle

AI agents should **never have unrestricted access** to the system or codebase. Every agent operates within a strict capability boundary. The system trusts no agent — every action is validated, logged, and bounded.

## Threat Model

| Threat | Description | Severity |
|--------|-------------|----------|
| Runaway modification | Agent modifies files outside its scope | Critical |
| Accidental deletion | Agent deletes files it shouldn't | Critical |
| Prompt injection | Malicious input hijacks agent behavior | High |
| Bad refactor | Agent introduces logical errors or security vulnerabilities | High |
| Resource exhaustion | Agent consumes excessive tokens/time | Medium |
| Data exfiltration | Agent sends code or data to external LLM | Medium |
| Hallucination chain | Agent's incorrect output cascades to other agents | Medium |

## Capability Security

Every agent has an explicit capability set that is **enforced at the system level**, not dependent on the agent's compliance.

### Capability Definition

```rust
struct Capability {
    // Resource pattern this applies to
    resource: ResourcePattern,  // "api/**", "db/migrations/*"
    // Allowed actions
    actions: Vec<Action>,       // Read, Write, Delete, Execute
    // Optional constraints
    max_size: Option<u64>,      // Max file size to modify
    max_files: Option<u64>,     // Max files to touch
    requires_approval: bool,    // Human approval needed
}
```

### Default Capability Assignments

```
Root Coordinator:
  can: **                         (anything, but delegates to leads)
  requires_approval: architecture decisions

Domain Lead:
  can: domain/**                  (full access to its domain)
  can: dependencies/**            (read-only for deps)
  requires_approval: cross-domain changes

Worker:
  can: task-assigned-files/**     (exactly the files in task scope)
  can: direct-dependencies/**     (read-only for dependencies)
  cannot: out-of-scope/**         (denied by default)

Reviewer:
  can: assigned-changes/**        (read-only for review scope)
  cannot: modify                  (explicitly denied write)

Tester:
  can: tests/**                   (full access to test dir)
  can: relevant-src/**            (read-only: only sources touched by tests)
```

### Enforcement Points

Capabilities are enforced at:

1. **Repository layer** — `Repository::read_file` and `Repository::write_file` check agent capabilities before any I/O
2. **Runtime layer** — `AgentRuntime::spawn` validates capability assignment against task scope
3. **Network layer** — Any external API call from an agent is subject to capability check
4. **Execution layer** — Shell commands spawned by agents are checked against allowed command patterns

### Capability Violation Response

```rust
enum ViolationResponse {
    Deny(String),                // Block + log
    LogAndAllow(String),         // Allow but record for audit
    EscalateToHuman(String),     // Ask human to decide
    TerminateAgent,              // Kill the violating agent
}
```

## Sandbox Isolation

Workers execute in progressively stronger isolation:

| Level | Method | Isolation | Use |
|-------|--------|-----------|-----|
| 0 | In-memory | None | Unit tests |
| 1 | Temp directory | File-level | Local dev, trusted code |
| 2 | Git worktree | Branch-level | Normal operation |
| 3 | Container | OS-level | Production, untrusted code |
| 4 | Firecracker microVM | Hardware-level | External/untrusted agents |

### Sandbox Rules

- Workers cannot access files outside their assigned snapshot
- Workers cannot make network calls (unless explicitly permitted)
- Workers cannot persist state between invocations
- Workers cannot read other workers' snapshots or workspaces
- Worker temp directories are cleaned after completion or timeout

### Container Sandbox (Level 3)

```dockerfile
# Example: Rust worker container
FROM rust:latest
RUN apt-get update && apt-get install -y git
COPY --read-only /repo /repo:ro
WORKDIR /workspace
# No network access
# No access to host filesystem
# Limited CPU and memory
```

## Content-Addressable Sandbox (Implemented)

Rather than VM/container isolation (future), kxai's current sandbox follows NixOS's
atomic filesystem state philosophy: every change is a content-addressed, immutable,
and fully reversible transition between known-good snapshots.

### Three-Layer Store Architecture

```
┌─────────────────────────────────────────────────┐
│                 SnapshotStore                    │
│  snapshot(scope) → Id   apply(id)   rollback(id)│
│  commit(tree_id) → CommitId   log() → []        │
├─────────────────────────────────────────────────┤
│                   TreeStore                     │
│  store_tree(path→BlobId) → TreeId               │
│  load_tree(id) → entries   diff(a,b) → changes  │
├─────────────────────────────────────────────────┤
│                 ContentStore                    │
│  store_blob(data) → BlobId   load_blob(id)      │
│  (blake3-hash-addressed, dedup, flat .blob dir) │
└─────────────────────────────────────────────────┘
```

#### ContentStore (Blob Layer)

Content-addressable blob storage. Every file is stored once, keyed by its blake3 hash.

```rust
#[async_trait]
pub trait ContentStore: Send + Sync {
    async fn store_blob(&self, data: &[u8]) -> Result<BlobId, RepoError>;
    async fn load_blob(&self, id: &BlobId) -> Result<Vec<u8>, RepoError>;
    async fn blob_exists(&self, id: &BlobId) -> Result<bool, RepoError>;
}
```

- `store_blob` computes blake3 hash, writes to `{data_dir}/blobs/{hash}.blob`
- Dedup: same content → same `BlobId` → one file on disk
- Blobs are immutable — written once, never modified

#### TreeStore (Directory Layer)

Maps sorted path→BlobId into an immutable content-addressed tree.

```rust
#[async_trait]
pub trait TreeStore: Send + Sync {
    async fn store_tree(&self, entries: BTreeMap<PathBuf, BlobId>) -> Result<TreeId, RepoError>;
    async fn load_tree(&self, id: &TreeId) -> Result<BTreeMap<PathBuf, BlobId>, RepoError>;
    async fn diff(&self, from: &TreeId, to: &TreeId) -> Result<Vec<TreeDiffEntry>, RepoError>;
}
```

- Tree is serialized as canonical sorted JSON → hashed with blake3 → `TreeId`
- Same path→blob mapping always produces the same `TreeId`
- `diff()` returns additions, modifications, and removals between any two trees

#### SnapshotStore (State Layer)

Wraps ContentStore + TreeStore to provide NixOS-style atomic state transitions.

```rust
#[async_trait]
pub trait SnapshotStore: Send + Sync {
    async fn snapshot(&self, base_path: &Path, scope: &[PathBuf]) -> Result<(SnapshotId, TreeId), RepoError>;
    async fn apply(&self, tree_id: &TreeId, base_path: &Path) -> Result<(), RepoError>;
    async fn commit(&self, tree_id: TreeId, label: String) -> Result<CommitId, RepoError>;
    async fn rollback(&self, snapshot_id: &SnapshotId) -> Result<(), RepoError>;
    async fn log(&self) -> Result<Vec<CommitEntry>, RepoError>;
}
```

- `snapshot(scope)` — walks files, stores blobs via ContentStore, stores tree via TreeStore
- `apply(tree_id)` — atomically restores all files from a tree (all-write-to-temp-then-rename)
- `commit(tree_id)` — persists a permanent commit reference point
- `rollback(snapshot_id)` — convenience: looks up the tree, calls `apply()`
- `log()` — ordered commit chain for navigation

### Atomic Write Protocol

Every filesystem write follows the NixOS/etckeeper pattern:

```
1. Write new content to {target}.kxai-tmp (same filesystem/volume)
2. fs::rename("{target}.kxai-tmp", target)  ← atomic on NTFS
3. On crash mid-write: temp file is orphaned (harmless), target unchanged
4. On snapshot apply: ALL files written to temp first, then renamed in sequence
```

On Windows/NTFS, `fs::rename()` is a metadata-only operation on the same volume.
It is crash-atomic — the rename either completes or it doesn't. No partial writes.

### Rollback Chain

Every state transition is recorded, forming a git-like reflog:

```
session start → snapshot A → apply changes → snapshot B → commit C
                        ↑                                        │
                        └───────── rollback(A) ──────────────────┘
```

- `rollback(SnapshotId)` restores the filesystem to exactly that snapshot's file state
- The operation is all-or-nothing: either all files are restored or none
- After rollback, the previous state is still in the commit log (can roll forward again)

### Updated Isolation Table

| Level | Method | Isolation | Persistence | Status |
|-------|--------|-----------|-------------|--------|
| 0 | In-memory HashMap | None | Volatile | ✅ MockRepository |
| 1 | ContentStore + atomic write | File-level | Persistent, rollback-capable | 🚧 Implemented below |
| 2 | Git worktree | Branch-level | Persistent | 📋 Future |
| 3 | Container | OS-level | Persistent | 📋 Future |
| 4 | Firecracker microVM | Hardware-level | Persistent | 📋 Future |

### Capability Enforcement Layer

Every repository operation passes through a `CapabilityEnforcer` at the boundary:

```
Agent action → CapabilityEnforcer → Repository (SnapshotStore-backed)
                    │
                    ├── Does path match a ResourcePattern?
                    ├── Is the Action (Read/Write) in allowed actions?
                    ├── Is path within the task's Scope?*
                    └── Are file count/size limits respected?
```

The enforcer is parameterized per-agent-call:

```rust
pub struct CapabilityEnforcer {
    inner: Arc<dyn Repository>,
    agent_id: AgentId,
    capabilities: Vec<Capability>,
}

// On write_file(path):
//   for each cap in capabilities:
//     if cap.resource.matches(path) && cap.actions.contains(Write) → allow
//   deny → RepoError::WriteDenied { path, agent, capability }
```

`read_file`, `write_file`, `exists`, and `glob` are enforced.
System operations (`snapshot`, `propose_change`, `commit`, `rollback`, `diff`) pass through.

## Prompt Injection Prevention

Prompt injection is the #1 security risk for AI agent systems. Defense layers:

### 1. Input Sanitization

- User-provided content (task descriptions, code) is wrapped in delimiters
- Instructions are separated from data in the prompt
- System prompt cannot be overridden by user content
- Suspicious patterns (base64, escaped instructions) flagged

### 2. Output Validation

- AI output is validated against expected schema before any action is taken
- File paths in output are checked against agent's capability scope
- Shell commands are compared to allowed command list
- Suspicious output triggers escalation

### 3. Architecture-Level Defense

- Agent never gets raw shell access — all actions go through capability enforcement
- Agent cannot modify its own capability boundary
- Agent cannot read other agents' memory or state
- Agent cannot spawn other agents (only coordinator can)
- Agent cannot escalate privileges

## Secure Defaults

1. **Deny by default** — Agents have zero capabilities at spawn. Capabilities are explicitly granted.
2. **Least privilege** — Workers get only the capabilities needed for their specific task.
3. **Isolation** — No agent touches another agent's state.
4. **Audit** — Every capability check is logged.
5. **Ephemeral** — Workers are destroyed after task completion.
6. **Human approval gates** — Architecture changes, API breaks, and security-sensitive operations require human sign-off.

## Secrets Management

- No agent receives API keys, database credentials, or secrets directly
- The LLM adapter injects API keys at the transport layer, not in the prompt
- Repository abstraction strips secrets from AI-visible code if needed
- Environment variables with secrets are not passed to worker processes

## Audit Trail

Every security-relevant event is recorded:

```
Event Type                    | Recorded
Capability check (pass)       | Agent ID, resource, action
Capability check (deny)       | Agent ID, resource, action, reason
Prompt injection attempt      | Agent ID, input excerpt, pattern matched
Sandbox escape attempt        | Agent ID, command, blocked
Human approval requested      | Agent ID, action, approver
Human approval granted/denied | Agent ID, action, approver, decision
Agent termination             | Agent ID, reason, resource cleanup
```

## Security Boundaries Diagram

```
                    ┌──────────────────────┐
                    │   External Network    │
                    └──────────┬───────────┘
                               │ (API calls)
                    ┌──────────▼───────────┐
                    │   LLM API Gateway    │   API key injection
                    │   Rate limiting      │   Request/response audit
                    └──────────┬───────────┘
                               │
                    ┌──────────▼───────────┐
                    │   Coordinator         │   Capability enforcement
                    │   Agent Runtime       │   Isolation management
                    └──────────┬───────────┘
                               │
              ┌────────────────┼────────────────┐
              ▼                ▼                ▼
     ┌──────────────┐  ┌──────────────┐  ┌──────────────┐
     │   Sandbox    │  │   Sandbox    │  │   Sandbox    │
     │  Worker #1   │  │  Worker #2   │  │  Reviewer    │
     │ (ephemeral)  │  │ (ephemeral)  │  │ (read-only)  │
     │ can: api/**  │  │ can: db/**  │  │ can: any (R) │
     └──────────────┘  └──────────────┘  └──────────────┘
```
