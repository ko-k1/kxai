---
title: Security Model
tags: [security, capabilities, filesystem, process, prompt-injection]
related: [../agents/agent-model.md, repository-model.md, workflow.md, ../architecture/configuration.md]
glossary: [Capability Security, Prompt Injection, Threat Model, Capability Violation, Deny by Default]
priority: required
reading_order: 5
---

# Security Model

Status: **Current — confirmation of writes and commands, which a chat turn makes
in the project itself, the project's ignore rules in every folder of it,
optional OCI shell isolation, a durable audit trail of security decisions
([audit trail](#audit-trail)), and a bound on TCP and HTTP connections
waiting to authenticate ([daemon throttling](#daemon-throttling))** as of
2026-12-25. Turns and tasks under `[subagents] run_coding_task = true` stage
their writes and commit them as one transaction. OCI isolation was seen under
rootless Podman as well as Docker on 2026-11-25. A file tool's path the repository refuses through a link is
recorded too ([design](#recording-a-file-tools-link-refusal-design), I-014 S2).
With `[validation] sandbox = "oci"` validation's cargo checks and a worker's
`check_change` run in the container (I-019 S2, S3;
[container validation](#workspace-validation-and-commit-binding)).
Remote clients connect with named, revocable client tokens, through a local
forward or the opt-in TLS listener (I-047, [remote sessions](#remote-sessions-design)).
An auto-mode chat turn has a shell and asks before each of its commands
(I-087 S1, [process execution](#process-execution)).

## Scope and trust assumptions

koteli provides application-level authorization, repository transactions, a
Git-compatible project access boundary, risk-based host-command confirmation,
and optional OCI isolation. Provider execution and koteli itself remain trusted
host processes.

The following are trusted at the host-process level:

- the koteli binaries and their configuration;
- the current user account and other same-user processes;
- the configured Docker or Podman client and project-selected local image.

LLM output, task descriptions, mentioned file content, tool arguments, and
repository paths are untrusted application inputs. They must pass the controls
below before koteli performs an operation.

The OCI boundary is intended for agent shell commands, and for validation's
cargo checks when `[validation] sandbox = "oci"` chooses it.
It is not a tenant isolation boundary around the daemon or model provider.

Daemon clients authenticate with a per-start token that only the daemon's
user can read (`~/.koteli/auth/<tcp-port>.token`): TCP connections send it
first, and the HTTP API takes it as a bearer token or a session cookie set by
a `koteli-cli dashboard` login link. Other local users and processes without that
file are refused. See
[ADR-0009](../adr/0009-authenticated-daemon-clients.md). The daemon listens
on loopback only unless the user's `koteli.toml` sets `[remote] listen`,
which adds a TLS 1.3 listener with a self-signed, pinned certificate that
takes client tokens only, at most `max_clients` distinct tokens at once
([configuration](../architecture/configuration.md#kotelitoml)). A TCP connection
may instead send a client token that `koteli-cli pair` issued: named,
expiring, revocable, stored only as a hash in `~/.koteli/auth/clients.json`,
and unable to manage tokens itself
([client tokens](../agents/interaction-model.md#client-tokens), built from
the [remote sessions design](#remote-sessions-design)). At most 64 TCP
connections, and 64 HTTP connections, may wait to authenticate at once
([daemon throttling](#daemon-throttling)).

## Implemented authorization layers

### Tool catalog permissions

`ToolPermissions` (`crates/shared/src/task.rs`) has four independent booleans:

```rust
pub struct ToolPermissions {
    pub write: bool,
    pub read: bool,
    pub bash: bool, // serde aliases: "execute", "shell"
    pub web: bool,  // serde alias: "network"
}
```

Turn and worker tool composition omits tools that are not authorized:

- no `read`: no search, grep, data_analyze, code-graph, or file-read tool;
- no `write`: no file-write or edit tool;
- no `bash`: no `bash` shell tool and no `[[command_tool]]`;
- `write` and `bash` together are required for `run_coding_task`;
- `write` and `web` together, and a daemon `[image]` section, are required
  for `create_image`;
- no `web`: no `web_search` or `web_fetch`.

Confirmation is not authorization. A user can confirm only a destructive tool
that the catalog already contains. Skipping confirmation in the TUI
(`allow_destructive = true`) counts only from `~/.koteli/koteli.toml` or the
project's personal `.koteli/koteli.local.toml`, never from the shared
`.koteli/koteli.toml` a cloned repository can bring
([configuration levels](../architecture/configuration.md#configuration-levels)). Older serialized permission objects that use
`execute` or `shell` map to `bash`; a missing `bash` deserializes as `false`
and a missing `web` as `true`.

### Repository capabilities

`Capability` currently contains only a `ResourcePattern` and a list of
`Action::{Read, Write, Delete, Execute}` values. `CapabilityEnforcer` applies
read/write checks to file access, filters glob results, validates proposal
paths, and records which proposal IDs the wrapped agent is allowed to commit.

Worker capabilities are the file grants of the agent's
[authority](adaptive-orchestration.md#authority-protocol)
(`koteli_core::authority`), which the behavior factory compiles from the task
and its execution plan:

- read permission grants `read:**`, so a reading agent explores the whole
  workspace;
- write permission grants `write:<target>` only for `ReadWrite` file context
  (a directory target `dir/` becomes `dir/*`);
- an empty capability set denies agent-facing repository reads and writes.

The same authority bounds child tasks: the runtime admits a child only when
its parent's authority holds `spawn:implementer`, has not passed the task's
deadline, and holds every grant the child's scope needs, and the child
would not make a chain of parents deeper than `[orchestration] max_depth`
(default 3) tasks, nor take an implementer past `max_children_per_task`
(default 4) sub-agents in one attempt
(`RuntimeError::ChildOutsideAuthority` otherwise). A child's deadline never
falls after its parent's. A worker that hands
files to a child through `spawn_subtask` loses write access to them: its
repository is wrapped in `HandoffRepository`, which denies writes to every
handed-off file while reads still pass.

Workers have no shell. A writing worker's `check_change` runs only the
validation's own `cargo check`, with no arguments, after the in-memory
`SourcePolicy` and `Semantic` checks pass; validation would build the same
code once the worker finishes. Cargo commands run with credential-like
environment variables removed ([workflow](workflow.md#worker-change-check)).

The current `ResourcePattern` matcher is a small wildcard matcher, not a
full glob engine. Snapshot, rollback, and diff are system workflow operations;
they are not independently path-authorized by `CapabilityEnforcer`. Process
authorization does not use `Action::Execute`; it uses the separate
`ToolPermissions` and `CommandPolicy` boundary.

### Project path resolution

Logical repository paths are validated in `koteli-core` and resolved in
`koteli-infrastructure`:

- paths must be non-empty and project-relative;
- absolute, prefixed, and parent-traversal paths are rejected;
- logical components must be Unicode and portable across supported platforms;
- Windows device names, alternate-data-stream syntax, trailing dot/space, and
  platform-forbidden component characters are rejected;
- `.koteli/store` is reserved with ASCII case-insensitive matching;
- existing paths are canonicalized and must remain under the canonical project
  root;
- canonical aliases into `.koteli/store` are rejected;
- repository mutation/traversal rejects symbolic links and Windows reparse
  points, including links that stay inside the project.

Chat file tools, search/grep traversal, TUI file/folder mentions, agent-ignore
loading, agent prompt files, repository adapters, snapshot traversal, and
process working directories use this policy.

These checks do not eliminate time-of-check/time-of-use races against another
same-user process that changes filesystem entries concurrently.

### Agent ignore boundary

Every workspace loads `.koteli/.agentignore` first and root `.agentignore`
second. Rules use Git semantics, including comments, negation, anchored
patterns, directory rules, and `**`; later root rules take precedence. Invalid,
oversized, or unreadable existing policy files fail workspace activation
closed.

The documented default policy applies even when neither file exists, so a
project that has not run `/init` still hides local secrets, keys, build output,
and agent tool state (`.claude/`, `.direnv/`). A project can negate a default
rule with its own `.agentignore`.

The project's rules hold for a turn in any folder of it (I-104 S2): the
policy of a folder below the project's root is the defaults, the folder's own
two files, then the project's rules as they read from there. The last match
decides, so a folder's own file can hide more and never shows what the
project hides. A folder the project's rules hide themselves, as a git
worktree under `.claude/`, has only the defaults and its own files. The
project is the directory `kotelid`, or a `koteli-cli chat` without `--resume`,
was started in.

What the two files at the top of the git repository around the folder hide is
hidden too, last of all, when that top is neither the folder nor the project's
root (I-104 S5). The top is the nearest directory with a `.git`, so a git
worktree, a submodule, and a nested repository follow their own. These files
only hide: a `!` line of theirs is followed only for a plain file name that the
rules before them show anyway, as the `!.env.example` that `/init` writes. A
file they hide by one rule and show by another therefore stays hidden from a
folder below that top. Policy files anywhere else are not read.

The snapshots kept for `/undo` are made under the same lines, a rule with
braces spelled out in them, since Git knows none; and since Git heeds a
project's `.gitignore` files over them, each new file is asked of the policy's
own matcher too, so a `!` line there records nothing hidden (I-104 S5). Git goes on
recording a file it holds, so one that an earlier build recorded, or that a
rule added while the daemon runs hides, is dropped from their index when a
daemon first opens them.

The policy is enforced by the repository decorator for explicit
read/write/exists, discovery, snapshots, proposals, diffs, commits, and shell
materialization. Snapshot filtering happens before the store reads a file, so
an ignored file is not hashed or persisted. `.git/` and `.koteli/` are
excluded even from a direct snapshot that does not pass through the decorator.
`.git/`, `.koteli/`, and the policy files are always hidden from agent tools,
and `.git` at any depth (a nested repository's metadata and hooks), so no
agent tool reads or writes it and `run_coding_task` refuses it as a target.
Explicit denial uses one generic unavailable-path error and does not confirm
whether the requested path exists.

### Size and traversal bounds

The current adapters bound high-risk inputs:

- chat reads, writes, and grep inputs are limited to 1 MiB per file;
- repository-backed worker read/grep/data_analyze tools reject files over 1 MiB;
- each `.koteli/.agentignore` and root `.agentignore` is limited to 256 KiB;
- agent config and prompt files are limited to 1 MiB;
- materialized validation rejects individual files over 16 MiB;
- search and grep results are count-limited by their tool arguments.

These limits are adapter-specific. They are not fields on `Capability`.

## Process execution

The `RunCommand` adapter (`run_command`, taking `{ program, args, workdir,
timeout_secs }` with no shell string) is implemented but no turn or worker
catalog offers it today; agents run processes through `bash` below. Its
`CommandPolicy::development_tools` policy:

- allows only `cargo`, `git`, and `rustc`;
- caps requested execution time at 120 seconds;
- rejects absolute and parent-relative path-bearing arguments;
- rejects response-file arguments and compact escape forms;
- resolves the working directory through `ProjectPathResolver`.

Operator-declared `[[command_tool]]` entries run on the same runner as
`bash` and need the same grant. The program is fixed by the operator and gets
its arguments as argv, never through a shell, so a model's value cannot add a
command or an argument. A value is also refused when it could become a flag
(a leading `-`), a response file (a leading `@`), or a path outside the
workspace (absolute or `..`), or when it holds NUL. On the host the program
runs with the daemon's privileges, as host `bash` does. Each call is confirmed
unless the operator sets `destructive = false` for that tool.

`bash` takes `{ command, workdir, timeout_secs, interactive }`. A profile has
it only when its permissions grant it. `[agent_shell].mode = "oci"` requires `[agent_sandbox].image`, a
usable Docker or Podman executable, and that image already present locally.
Koteli never pulls an image implicitly.

Under it each call receives only a filtered copy at `/workspace`. The container
uses no network, a read-only root, writable `/workspace`, tmpfs `/tmp`, dropped
capabilities, `no-new-privileges`, and a PID limit, and runs as the owner of
the copy (`--user <uid>:<gid>`, with `--userns=keep-id` for Podman): under
rootful Docker the container's root, with no capabilities left, could not
write into it. No host home, environment,
caches, credentials, Git metadata, or container socket are mounted. Timeout or
cancellation force-removes the named container. Normal exits, including
nonzero exits, are diffed back: into the project when the command ends, for
a chat turn without `[subagents] run_coding_task` (I-098 S4b, ADR-0025
Decision 1), each file only if it still holds what the copy was made from,
and recorded for `/undo`; into the turn's overlay otherwise.

The default `[agent_shell].mode = "host"` (read for its old name
`"transactional_host"`, with a warning) runs a chat turn's
commands in the project itself (I-098 S4, ADR-0025 Decision 1): they see and
change its files as they are, the files the agent policy hides included,
and what they change lands at once, kept for `/undo` from snapshots that
leave the hidden files out ([undo](../agents/conversational-agent.md#undo)).
Under `[subagents] run_coding_task = true` they run in a materialized copy
of the workspace, which leaves the hidden files out, and its relative
changes are staged. Known
project inspection/build/test commands run without confirmation. Unknown,
escaping, absolute-path, and
high-risk commands open the confirmation pane with a warning after the
command (a command longer than the TUI's pane leaves no room for it; T-499): the host process
may access paths, credentials, processes, or network resources outside that
workspace, and those external effects cannot be detected or rolled back.
So does a command one of whose words names a path the agent policy hides,
or `.git/`, such as `cat .env` or `ls target` (I-098 S4b, ADR-0025
Decision 6): a word is split at the shell's separators, `=`, `,`, and
braces, read from the turn root and from the call's `workdir`, and its
globs matched against the directory they are in; a `[[command_tool]]`
asks the same of its values, even one declared `destructive = false`.
On the host, `bash` also refuses a few commands outright, `--yes` or not
(T-478): a recursive `rm` of `/`, of a directory directly under it (`/usr`,
`/usr/*`), or of one that is or holds the user's home or the project, by its
full path; `dd if=/dev/zero` onto a device or without `count=`; and `mkfs`
where it is run. It reads the command's words, so it catches a slip, not
intent: a script, a variable, `~`, and a relative path pass it, and so does any
other folder by its full path, inside the project or not.
The known-command classifier is a usability policy, not an OS security
boundary: build and test commands can execute repository-supplied scripts with
the user's permissions, and a command can read a hidden file without naming
it (`grep -r KEY .`). `[agent_shell].mode = "oci"` isolates the `bash`
tool only: validation runs cargo, and with it the change's build scripts and
tests, on the host unless `[validation] sandbox = "oci"` is set too
([below](#workspace-validation-and-commit-binding)). A chat turn's
`run_checks` runs where its `bash` runs (I-098 S4b, ADR-0025 Decision 5):
in that container under `oci`, else on the host in the project, without
the variables validation keeps out of a host check (a name with `SECRET`,
`PASSWORD`, `TOKEN`, `API_KEY`, or `CREDENTIAL`); under `[subagents]
run_coding_task = true` it runs as validation does.

A chat turn in auto mode (no agent named) gets `bash` since I-087 S1, and
asks before every command in either mode, even one the risk check above
would run unasked, unless the user allowed the session's destructive tools
or ran `ask --yes` (I-087 D1); an agent profile's turn follows the risk
check. With `[agent_shell].mode = "disabled"` an auto turn has no `bash`,
while a profile that grants it fails to open its workspace.

## Workspace validation and commit binding

Workers write to an in-memory `WorkspaceRepository` overlay. Before a
filesystem commit:

1. `WorkspaceView` rejects duplicate, reserved, escaping, rename, and malformed
   create/modify/delete operations.
2. Modify/delete operations must include the original Blake3 content hash.
3. The base repository is copied to an isolated temporary directory while
   links, reparse points, `.git`, `target`, and `.koteli/store` are excluded.
4. Original hashes are compared with the materialized base before validation.
5. Validation runs in that materialized directory, never in the unchanged base
   checkout.
6. The report contains hashes of the proposed files as validated.
7. Workflow commit proceeds only when those hashes equal the proposal bytes.
8. Repository preflight rechecks original hashes immediately before mutation.

A failed validation or stale hash leaves the base tree unchanged.
`ValidationStatus` distinguishes `Passed`, `Failed`, and `Skipped`. A required
check whose executable is unavailable fails closed; a disabled check or
unavailable optional check is reported as skipped.

By default (`[validation] sandbox = "host"`) validation commands are host
processes. Temporary-directory materialization prevents their ordinary writes
from touching the base checkout, but it is not syscall or network isolation.

With `[validation] sandbox = "oci"` (I-019 S2,
[design](#validation-in-a-container-design)) the cargo checks run in the
`[agent_sandbox]` container instead. Before them, the host runs `cargo fetch
--manifest-path <checkout>/Cargo.toml` from the warm slot's own directory
into the slot's `cargo-home`: it compiles nothing, and started outside the
checkout it reads no `.cargo/config.toml` the change wrote. A failed fetch
fails `TypeCheck` hard and skips `Lint` and `Tests`. Each check then runs as
`<runtime> run` with the sandbox's restrictions and `--pull never`, as the
slot's owner (`--user <uid>:<gid>`, with `--userns=keep-id` for Podman), the
slot's checkout at `/workspace`, its target directory at `/target`, its
`cargo-home` read-only at `/cargo-home`, and only `CARGO_HOME`,
`CARGO_TARGET_DIR`, `CARGO_NET_OFFLINE=true`, `CARGO_TERM_COLOR=never`, and
`TMPDIR=/target/tmp` set.
A runtime failure fails the check hard, whatever its usual hardness, and no
host cargo starts. The daemon refuses to start without `[agent_sandbox]`,
with `[validation] cache = false`, with an unusable runtime or image, or
with an image that cannot run `cargo --version` and `cargo clippy
--version`. A worker's `check_change` takes the same path (I-019 S3): it
fetches, then builds in the container. A dependency it cannot fetch is its
answer (a failure the agent can fix); a runtime failure gives no verdict, and
validation still checks the change.

## Repository transactions and recovery

Filesystem commit and rollback stage new bytes, preserve every affected
original under `.koteli/store/transactions/<id>`, and restore originals if an
ordinary multi-file installation step fails. Internal blob and tree identifiers
are validated and stored content is hash-verified when loaded.

A process or machine interruption can leave transaction residue. A commit
or rollback writes a manifest first, and `kotelid` undoes an unfinished one
at its next
start, touching only the manifest's paths resolved without links, and only
when each still holds the bytes the transaction left
([recovery](repository-model.md#multi-file-transaction-behavior)). Residue it
cannot prove safe, including a rollback that replaced a directory, is kept,
and repository
startup returns `RepoError::InterruptedTransaction` as before; an operator
must inspect it.

## Prompt and data trust

TUI file and directory attachments are represented as untrusted data, while
the user's direct request remains a user instruction. So is a project's
`AGENTS.md`, which every daemon turn receives as guidance: it arrives with
the repository, so it is labelled untrusted, bounded to 32 KiB, refused
through a link, and changes no permission
([project instructions](../agents/conversational-agent.md#project-instructions)). Provider tool calls must
deserialize into the declared tool schema, and every resulting operation is
still checked by the applicable tool/path/repository policy.

koteli does not currently detect or sanitize all prompt-injection patterns.
System prompts are not a security boundary. Authorization must remain in code
even when an LLM is instructed to behave safely.

## Network and secret boundary

Configured LLM requests may send prompts, repository excerpts, and tool results
to the selected provider. There is no per-agent network capability firewall.
Provider credentials are resolved by configuration/application code and are
not intentionally inserted into prompts or public provider-status DTOs, but
authorized child processes can inherit environment variables.

Agent-initiated egress is limited to the `web_search` and `web_fetch` tools,
which are composed only under the `web` permission. Both reject non-http(s)
schemes, URL credentials, and hosts that resolve to non-public addresses, pin
the checked addresses against DNS rebinding, bound redirects, and cap response
size and time. Their output is third-party data and is labelled untrusted; it
carries the same prompt-injection exposure described above. See
[Web tools](web-tools.md).

`create_image` sends its prompt to the `[image]` endpoint only, never to a
host the model names. Its key comes only from an environment reference, and
the daemon refuses a literal key in `koteli.toml`. An endpoint that answers
with a URL is fetched without the key, and the answer is bounded (20 MiB) and
must be a PNG. The tool is destructive, so every call, which costs money,
goes through the same confirmation as other destructive calls.

Review provider, endpoint, retention, and environment policy before using
remote models with sensitive code.

## Daemon throttling

**Current** since 2026-11-10 for TCP (I-005 S2) and since 2026-11-11 for
HTTP (I-010 S2), built from the [design](#daemon-throttling-design) below.

- **The TCP bound.** The TCP listener keeps the connections that have not
  authenticated yet in a set of at most 64 (`kotelid::waiting`). A new
  connection that would exceed it closes the oldest waiting one. A
  connection leaves the set when it authenticates, is refused, passes its
  10 s deadline, or disconnects. An authenticated connection is never closed
  by the bound.
- **The HTTP bound.** The HTTP listener keeps a set of its own, also of at
  most 64, so a flood on one listener never closes the other's clients. A
  connection leaves it on its first request with a valid bearer token,
  session cookie, or dashboard login link, or when it disconnects; there is
  no deadline, because hyper never closes a connection that sends nothing.
  A connection whose requests carried no credential (only `/healthz`, or
  refused ones) stays in the set and can be closed. An authenticated
  connection, an open event stream included, is never closed by the bound.
- **What a closed peer sees.** Its socket closes, as an unauthenticated
  peer's does; no new error code, so every client reports the daemon as
  not reachable (`daemon not reachable: …`), and a browser retries on a new
  connection.
- **Metrics.** `GET /metrics` reports `koteli_connections_waiting` and
  `koteli_connections_evicted_total`, one sample per listener
  (`listener="tcp"`, `listener="http"`, and `listener="remote"` for the
  remote TLS listener, which keeps a set of its own; a TLS handshake counts
  against the same 10 s deadline). Evictions are not audit-trail
  decisions; the daemon logs at most one warning a minute per listener
  while it evicts.
- **Measured, TCP,** with the flood from the design's evidence (a debug
  build, `ulimit -n 256`, 300 idle connections held for 20 s, 9,035
  opened): `koteli-cli status` answered in about 0.19 s throughout, the
  daemon held 76 descriptors, and nothing logged `Too many open files`.
  Before the bound the same flood made the daemon unreachable.
- **Measured, HTTP,** 2026-11-11, the same flood against the HTTP port
  (62,846 connections opened in 20 s): an authenticated `GET /api/status`
  answered in under 0.01 s and `koteli-cli status` in about 0.19 s at every
  sample, a dashboard login and page load answered (303, 200) in about 2 ms,
  an event stream opened before the flood stayed open, the daemon held 77 to
  79 descriptors, `/metrics` showed `koteli_connections_waiting{listener="http"} 64`,
  and nothing logged `Too many open files`. Before the bound the same flood
  took both listeners down ([unknowns](#unknowns)).

Limits: a flood that connects faster than a real client authenticates can
still crowd that client out; the bounds and the TCP deadline are fixed (no
config key); authenticated connections are uncapped.

## Daemon throttling design

**Accepted by the user 2026-11-10 (I-005 S1); built for TCP by I-005 S2
and for HTTP by I-010 S2; the Current behavior is
[daemon throttling](#daemon-throttling).** Bounds on what local peers can hold open at the daemon's TCP and
HTTP listeners, so a flood of connections cannot take the daemon, and the
agents it runs, down. It does not change authentication or what an
authenticated client may do.

### Evidence

- **TCP accept.** `serve_tcp` (`apps/kotelid/src/server.rs`) spawns a task
  into an unbounded `JoinSet` for every accepted connection. A failed accept
  is logged and retried, never fatal.
- **Before authentication.** A peer must authenticate with its first request
  within `AUTHENTICATION_DEADLINE` (10 s, `apps/kotelid/src/handler.rs`); a
  wrong token or any other first request gets one answer and is closed; the
  token comparison is constant-time and the token comes from the operating
  system's random source. So guessing is not the risk; holding sockets is.
- **Frames** are capped at 16 MiB (`MAX_FRAME_BYTES`), so one peer cannot
  make the daemon buffer more than that per connection.
- **HTTP** is `axum::serve` on the loopback listener with an origin guard
  and per-request token checks; nothing caps its connections either.
- **Normal use** opens few connections: a CLI command one to three, the TUI
  and GUI a control connection plus one per event subscription and chat
  attachment, the dashboard one SSE stream per tab.
- **Measured locally, 2026-11-10**, a debug `kotelid` with the offline
  provider and a script holding idle, never-authenticating TCP connections
  open (reopening each one the deadline closed):
  - with the machine's limit of 524288 open files, 20,000 held connections
    (31,582 opened in 25 s) grew the daemon from 21.5 MB to about 275 MB
    resident, about 13 KB each, with up to 18,309 descriptors open, while
    `koteli-cli status` still answered in about 0.2 s;
  - under `ulimit -n 256` (many systems default to 1024), 300 held
    connections exhausted the daemon's descriptors: `status` failed with
    "daemon unavailable" (exit 3) for the whole flood, and the daemon logged
    `TCP accept failed … Too many open files` 16 times. With no descriptors
    left, its agents cannot open files or start processes either.
- **Error codes** are a closed enum (`ProtocolErrorCode`, no catch-all
  variant), so a client older than a new code cannot decode a response that
  carries it.

### Options

| Option | For | Against |
|---|---|---|
| A. Cap connections waiting to authenticate; at the cap, close the oldest waiting one | Bounds descriptors and memory an unauthenticated flood can hold; a real client, which authenticates within milliseconds of connecting, still gets in; no wire change (unauthenticated peers are already closed) | A flood that connects faster than a real client authenticates can still crowd it out; authenticated connections stay unbounded |
| B. Cap connections waiting to authenticate; at the cap, refuse new ones | Simplest bound | Every client starts unauthenticated, so a full set locks real clients out for up to the deadline: the flood still denies service, only more politely |
| C. Cap all open connections per listener | Bounds authenticated connections too | Authenticated clients are trusted same-user processes; a cap high enough for many TUIs does not stop a flood any sooner than A |
| D. Per-connection request rate (token bucket) with a "slow down" error | Stops a buggy authenticated client from looping on a costly method | Needs a new error code that older clients cannot decode; the measured failure is held sockets, not request rate |
| E. Shorten the authentication deadline | One-line change | Alone, a flood just reconnects faster; it helps A only as a second bound |

### Recommended shape (option A, TCP first)

1. **A bounded waiting set.** `serve_tcp` keeps the connections that have
   not yet authenticated in a set of at most 64. A new connection that would
   exceed it closes the oldest waiting connection first. A connection leaves
   the set when it authenticates, is refused, or passes its deadline.
   WHY oldest: a real client authenticates within milliseconds, so it is
   never the oldest for long; an idle flood socket is.
2. **Authenticated connections** are not capped: they belong to trusted
   same-user clients (the scope above), and A already bounds the waiting
   ones a flood can hold.
3. **What a closed peer sees.** Its socket closes, as an unauthenticated
   peer's does today; no new error code, so every client version behaves as
   it would against a stopped daemon (`daemon unavailable`).
4. **Metrics, not audit records.** `GET /metrics` gains
   `koteli_connections_waiting` (a gauge) and
   `koteli_connections_evicted_total` (a counter). Evictions are not audit
   trail decisions: a flood would flood the journal. The daemon logs at most
   one warning per minute while it evicts.
5. **Fixed defaults first.** 64 waiting connections and the existing 10 s
   deadline, with no config key until someone needs another value. 64 stays
   far below the common 1024-descriptor limit.
6. **HTTP next.** The HTTP listener gets the same bound on idle
   connections in a later slice, once the TCP one is measured.

### Constraints

- No wire change and no new dependency: closing an unauthenticated socket is
  existing behavior, and the bound is a plain set in `serve_tcp`.
- A new metric name is additive; renaming one later is a compatibility
  change ([compatibility](../../.agents/rules/compatibility.md)).
- The bound must never close an authenticated connection.
- `kotelid` runs on Linux and Windows; the design must not depend on
  descriptor limits, which Windows does not have in this form (there the
  memory growth measured above is the cost).

### Unknowns

- Whether hyper closes an idle HTTP connection that never sends a request:
  **measured 2026-11-11 (I-010 S1), it does not.** `axum::serve` (axum
  0.8.9, hyper 1.11) sets no header-read timeout, so five connections that
  sent nothing were all still open after 120 s (the TCP listener closed its
  five at the 10 s deadline). Under `ulimit -n 256`, a debug `kotelid` and
  300 held idle connections to the HTTP port: the daemon reached 256
  descriptors within 4 s; an authenticated `GET /api/status` timed out (5 s)
  and `koteli-cli status` failed with exit 3 at every sample for the 20 s
  held; the TCP listener logged `TCP accept failed … Too many open files`
  17 times. Both answered again (200, exit 0, 12 descriptors) a second after
  the flood closed. So the HTTP listener is the open route to the exhaustion
  the TCP bound closed, and it takes the TCP clients down with it.
- How fast a local flood must connect to crowd out a real client under A;
  the slice should measure it against the 256-descriptor case above.
- Whether 64 suits a machine running several TUIs and GUIs at once; each
  holds a waiting slot only for the milliseconds before it authenticates.

### Decisions (accepted 2026-11-10)

1. Option A for TCP in S2, with HTTP in a later slice.
2. Fixed defaults (64 waiting, 10 s deadline), no config key yet.
3. Metrics only: no audit-trail records for evictions.
4. Authenticated connections stay uncapped.

## Audit and known gaps

Capability denials and important repository failures are traced, runtime
events provide operational history, and security decisions are journaled as
the [audit trail](#audit-trail). The trail is not tamper-evident.

Not currently implemented:

- a microVM or syscall sandbox around the daemon/provider process;
- syscall-level prevention of filesystem races;
- automatic interrupted-transaction replay;
- full capability checks on system snapshot/rollback/diff methods;
- prompt-injection detection guarantees;
- human approval records with authenticated approver identity.

These are limits of the current implementation, not properties supplied by
confirmation prompts or the content-addressed store.

## Audit trail

**Current** since 2026-11-10 (I-004 S2), built from the
[design](#audit-trail-design) below. Each decision is an
`Event::SecurityDecision` on the event bus, so the
[durable journal](event-system.md#durable-journal) keeps it, masked like
every record, for the journal's retention (`[events]`, 7 days and 256 MiB by
default), and live clients see it as it happens.

- **Recorded.** Denials by policy: a worker's write or edit outside its
  task's writable scope (the `write_file`/`edit_file` tools, which check
  before the repository does) and a read, write, delete, or commit the
  `CapabilityEnforcer` refuses behind them (`capability`); a write to a file
  handed to a child (`handoff`); a child task outside its parent's authority
  (`child_authority`); a merge with no one to approve it (`merge_gate`); and,
  since I-008 S1, a daemon chat turn's `bash` or operator command tool that
  the shell or command policy refuses before its process starts
  (`shell_policy`: in host mode a blocked pattern, or a command tool's
  program or argument the command policy refuses; in OCI mode a workdir
  outside the workspace), with subject `bash` or the program name,
  action `run`, and the policy's fixed reason, never the command line or an
  argument; and, since I-008 S2, a value the model gave an operator command
  tool's parameter that the tool refuses before the program runs (a NUL, a
  leading `-` or `@`, an absolute or parent path, or more than 4096
  characters: `command_value`), with subject `<tool>.<parameter>`, action
  `run`, and the check that failed as the reason, never the value; and, since
  I-008 S3, a path an agent gave a tool that is not a project path
  (`project_path`): `read_file`, `data_analyze`, `write_file`, or `edit_file`
  given an absolute, traversing, repository-internal, or non-portable path
  (checked before the write scope, so such a write records `project_path`,
  not `capability`), and, since I-014 S2, the same tools given a path the
  repository's path policy refuses while resolving it (a symbolic-link or
  reparse-point component, inside or outside the project:
  `RepoError::PathRefused`), or a daemon turn's `bash` given a `workdir` that is
  invalid or leaves the workspace, also through a link, with the path as
  given as the subject, action `read`, `write`, or `run`, and the path
  policy's reason; and, since I-020 S1, the same file-tool refusals
  (`capability`, `project_path`) in a workspace a daemon client opens with
  `workspace.open` and drives with `workspace.call`, with the task and the
  agent the workspace was opened for. Human decisions: a destructive chat tool's confirmation, answered or left
  unanswered until it expired or the turn stopped (`confirmation`, `by:
  unanswered`); a turn started with destructive tools allowed (`ask --yes`,
  `chat --yes`), recorded once as `pre_allow`; a controlled
  worker's approve, deny with its reason, or release (`worker_approval`); and
  the merge gate's answer.
- **Not recorded.** Allowed routine reads and writes (worker tool calls are
  already journaled), `glob` filtering, a command tool call that is
  malformed (a parameter missing or not a string), a valid path that does
  not exist or is too large, the repository's own internal path
  resolutions, and the paths of tools that take patterns
  rather than a path (`search_files`, `grep_code`). A command
  that runs and fails is output, not a refusal; in OCI mode the container,
  not a shell policy, bounds the command, so only a workdir is refused there.
- **A record** names the outcome, point, who decided (`policy`, `human`,
  `unanswered`), the task, agent, or chat session it knows, the subject (a
  path, tool name, or task), the action, and a reason of at most 512
  characters. It never holds file content, tool arguments, or what a human
  told the agent instead of answering.
- **Reading.** `koteli-cli audit [--task <id>] [--denied]` lists the retained
  decisions, oldest first, and exits; `--output json` prints the records as
  NDJSON. It replays the journal from its oldest event up to the newest one
  at the moment it asked. `trace` shows a task's decisions among its events.
- **Failures.** Recording happens before the decision takes effect and never
  changes it: a failed publish is logged, and the check returns what it
  always did.

Limits: retention is the journal's, so a busy week can prune decisions by
size before their age; `audit` scans the whole journal; with a newer daemon
whose last event this client does not know, `audit` waits for the next
event; `by: human` means an authenticated daemon client answered, not a
named person; and a client older than the daemon skips a decision whose
point it does not know (`shell_policy`, `command_value`, and `project_path` before I-008), since the typed client
drops an event frame it cannot decode.

## Audit trail design

**Accepted by the user 2026-11-10 (I-004 S1); built by S2 except the
tool-level points (`command_value`, `shell_policy`, `project_path`), of which
I-008 S1 built `shell_policy`, S2 `command_value`, and S3 `project_path`
(agent-supplied paths only, user decision 2026-11-10); the
Current behavior is [audit trail](#audit-trail).** A durable record of the security decisions koteli makes, so an
operator can answer "what was refused, what a human allowed, and why" for a
task or a chat session, after a daemon restart too. It builds on the
[durable journal](event-system.md#durable-journal) and does not change what
is allowed or denied.

### Evidence

Where decisions are made today, and what each leaves behind:

| Decision point | Where | What it knows | What survives today |
|---|---|---|---|
| Worker write scope (found while building S2) | `write_file`/`edit_file` in `crates/agents/src/repository_tools.rs`, before the repository | path, the task's writable scope | the tool result only; a worker's out-of-scope write is refused here and never reaches the enforcer below |
| Repository capability (read, write, delete, proposal commit binding) | `CapabilityEnforcer` (`crates/infrastructure/src/repository/capability.rs`) | agent, path, action; not the task, though the task is at hand where the enforcer is built (`crates/application/src/agent/repository_scope.rs`) | a `warn!` line; the worker's `AgentNodeToolCall` result holds the error text. A refused read is reported as `RepoError::WriteDenied`; `glob` silently drops paths outside the grant |
| Handed-off file write | `HandoffRepository` (`crates/core/src/handoff.rs`) | agent, path | a `warn!` line and the tool result |
| Child task outside authority (no spawn grant, grant or deadline exceeded, too deep, too many children) | `crates/core/src/runtime/submit.rs` | parent agent, child task, `AuthorityError` | `TaskFailed` with the reason as `Internal` error text |
| Destructive chat tool confirmation | `before_tool_call` in `crates/core/src/chat.rs`; answer delivered by `confirm` in `crates/application/src/daemon/chat/agent.rs` | session, turn, tool, arguments, the answer (`AllowOnce`, `AllowSession`, `AllowDir`, `AskAgent`, `Deny`) | `ChatTurnAwaiting` names the tool while the turn waits; the answer is not published. A dropped answer channel is treated as `Deny`, and `AllowDir`, which no prompt offers since T-510 and an older client may still send, behaves as `AllowOnce`. `AllowSession` is kept on the session's record (`destructive_allowed`) until `conversation.permissions` revokes it, so the session's later turns start pre-allowed. With `allow_destructive` set, destructive tools run with no record that they were pre-allowed |
| Worker tool approval (controlled mode) | `approval` in `crates/agents/src/worker/steering.rs` | agent, task, tool, arguments, approve or deny, the human's reason | `AgentNodeApproval` with `Pending`, `Approved`, or `Denied` is journaled. A release ("go on alone") is recorded as `Approved`, and the denial reason is not in the event |
| Merge of an unverified high-risk change | `CompletionGate` (`crates/core/src/completion_gate.rs`), asked by `crates/application/src/daemon/chat/coding_task/approval.rs`, applied in `crates/infrastructure/src/workflow.rs` | task, verification state, the approver's name or the refusal reason ("the human declined", "no client answered") | a hard validation check in the task's results and a `tracing` line; not an event |
| Operator command tool value | `crates/infrastructure/src/tools/command_tool.rs` | tool, argument name, refused value | the tool result only |
| Shell policy and project paths | `CommandPolicy` (`crates/infrastructure/src/process.rs`), `ProjectPathResolver` (`crates/infrastructure/src/project_path.rs`) | command or path, reason | the tool result only |

Other facts:

- Allowed worker tool calls are already journaled as `AgentNodeToolCall`
  (tool, arguments, result), so routine allowed reads and writes are
  recoverable for the journal's retention without a second record. Chat-turn
  tool calls are not on the bus; only turn started, awaiting, and ended are.
- The journal masks known secret shapes before storing
  ([content and hardening](event-system.md#durable-journal)) and keeps 7
  days or 256 MiB per project by default; size pruning deletes the oldest
  segments, whatever they hold.
- Clients that meet an unknown event variant replay it as `Tick` (the
  journal) or skip it (the typed client), so a new variant is additive.
- No journal from a real day's run exists on this machine, so how often
  each decision fires is not measured.

### Options

| Option | For | Against |
|---|---|---|
| A. A typed `SecurityDecision` event in the existing journal | One write path, one schema change, the same masking and failure semantics; `trace` shows decisions beside the task's story; no new store | Shares the journal's retention: a chatty week can prune decisions by size before their age |
| B. A. plus a separate `audit/` segment set under the runtime directory with its own retention (for example 90 days), written by the journal in the same append | Decisions outlive chatty events; small records make long retention cheap | A second persisted file layout and retention config; the journal learns about one event kind |
| C. Structured `tracing` output to a log file | No schema | Logs are not a contract, are not masked by `SecretMasker`, and have no reader |

### Recommended shape (option A now, B when retention needs it)

1. **One event.** `Event::SecurityDecision { outcome, point, by, task_id,
   agent, session, subject, action, reason }`:
   - `outcome`: `allowed` or `denied`;
   - `point`: `capability`, `handoff`, `child_authority`, `confirmation`,
     `worker_approval`, `merge_gate`, `command_value`, `shell_policy`,
     `project_path`;
   - `by`: `policy`, `human`, or `unanswered` (a dropped confirmation or a
     stopped turn);
   - `task_id`, `agent`, `session`: whichever the decision point knows, so
     the existing task and agent filters find it;
   - `subject`: the path, tool name, or child task, never file content or
     tool argument values;
   - `action`: `read`, `write`, `delete`, `commit`, `spawn`, `run`, or the
     confirmation answer (`allow_once`, `allow_session`, `allow_dir`,
     `ask_agent`, `deny`);
   - `reason`: the policy's error text, or the human's denial reason,
     bounded to 512 characters.
2. **What is recorded.** Every denial at the points above, by policy or by a
   human. Every human-mediated allow: a confirmation answered with an allow,
   a worker approval, an approved merge gate, and a worker released to go on alone (recorded as its
   own `action`, so it is no longer read as an approval). One record per
   turn that starts with `allow_destructive`, or in a session that keeps an
   earlier "allow for this session", since its destructive calls then run
   unasked. Not recorded: routine allowed reads and writes (already
   in `AgentNodeToolCall`) and `glob` filtering (every read grant is
   `read:**` today, so it would only add noise).
3. **Publishing.** The decision point publishes through the `EventBus` it
   is given: `CapabilityEnforcer` and `HandoffRepository` get the bus and
   the task when the worker's repository is built, the runtime publishes
   child refusals next to its `TaskFailed`, the chat session publishes the
   answer where `confirm` delivers it, steering publishes beside its
   `AgentNodeApproval`, and the workflow publishes the merge gate's decision
   where it records the gate check. A failed publish is logged and never changes the
   decision, as for other observational events (ADR-0001).
4. **Reading.** `koteli-cli audit` replays from the start of the journal,
   keeps `SecurityDecision` records, and prints one line per decision (time,
   outcome, point, task or session, subject, action, reason), with
   `--task`, `--denied`, and `--output json`. It uses today's `all`
   subscription and filters on the client; a server-side kind filter is a
   later wire addition if the scan is slow.
5. **Retention.** Option A keeps the journal's 7 days and 256 MiB. Option B,
   if accepted now or later, adds `[audit] max_age_days` (proposed 90) and
   an `audit/` segment set written in the same append as the journal line.

### Constraints

- The event is a persisted and wire schema: additive, with a stable
  lower-case `point`, `by`, and `action` vocabulary
  ([compatibility](../../.agents/rules/compatibility.md)).
- A record never holds file content, tool argument values, or a refused
  command tool value: those can be secrets the model read. The subject and
  reason pass through `SecretMasker` like every journaled record.
- Recording must not slow or change a decision: a denial still returns the
  same error to the agent, and a full disk fails the publish, not the check.
- `by: human` means "answered through an authenticated daemon client"; it
  does not name a person (approver identity is a non-goal).

### Unknowns

- How often each point fires with real models; a denial loop (a model
  retrying a refused path) could write many records. A per-task cap with a
  "suppressed N similar" record is the fallback if it does.
- Whether 7 days is long enough for the people who would read the trail, or
  option B is wanted from the start.
- Whether chat-session decisions need a `session` filter on the
  subscription, or the client-side filter is enough.

### Decisions (accepted 2026-11-10)

1. Option A for S2, with B left for when longer retention is asked for.
2. The recorded set in step 2: all denials and human-mediated allows, not
   routine allowed operations.
3. Subjects and reasons only, never content or argument values.
4. A new `koteli-cli audit` command as the reader (a public CLI surface).

## Recording a file tool's link refusal (design)

**Accepted by the user 2026-11-11 (I-014 S1), with the three recommended decisions; built by I-014 S2. The Current behavior is [audit trail](#audit-trail); where Evidence describes the code, it describes it before S2.** When the repository refuses
an agent's file-tool path because a component is a symbolic link or
reparse point, the tool records a `project_path` denial, as it already does
for an invalid path and as `bash` does for its `workdir`. What is allowed
or denied does not change. Today the refusal is in the tool result only
([Audit trail](#audit-trail), "Not recorded").

### Evidence

- **The tool records only what core validation refuses.**
  `refuse_invalid_path` (`crates/agents/src/repository_tools.rs:87-113`)
  runs `validate_workspace_path` on the agent's path and records
  `project_path` when it fails. `read_file` calls it first (`:157-166`),
  then reports any repository error as text and nothing else (`:172-181`).
  `write_file`, `edit_file`, and `data_analyze` follow the same pattern.
- **The link refusal happens two crates away.** A daemon chat turn's file
  tools run over `WorkspaceRepository` on `AgentIgnoreRepository`, on the
  pinning wrapper, on `FilesystemRepository`
  (`crates/application/src/chat_tools/mod.rs:305-331`). The filesystem
  adapter resolves every path with `resolve_without_links`
  (`crates/infrastructure/src/repository/filesystem/mod.rs:123`,
  `implementation.rs:43-45`). That refuses any link or reparse-point
  component, including one that stays inside the project, as
  `ProjectPathError::InvalidPath` with the reason "symbolic links and
  reparse points are not allowed (…)"
  (`crates/infrastructure/src/project_path.rs:133-150`).
- **The type that says "policy refused" is lost at the crate boundary.**
  `ProjectPathError::policy_refusal` (`project_path.rs:222-235`) separates
  policy decisions (`InvalidPath`, `EscapesRoot`) from filesystem state
  (`Unavailable`, `Oversized`, `InvalidRoot`). However,
  `From<ProjectPathError> for RepoError` (`:238-250`) turns all five into
  `RepoError::InvalidPath` with the error text as the reason, so the tool
  could only tell them apart by parsing text, which the
  [Rust rules](../../.agents/rules/rust.md) forbid.
- **`bash` keeps the type.** Its workdir error is
  `ProcessError::InvalidWorkdir(ProjectPathError)`, so `record_refusal`
  calls `policy_refusal` and records the escape
  (`crates/infrastructure/src/tools/workspace_bash.rs:155-173`).
- **`RepoError` is public and serialized.** It derives `Serialize` and
  `Deserialize` (`crates/shared/src/error.rs:127-128`) and travels in
  `Event::CommitRejected { error }` (`crates/shared/src/event.rs:169-172`),
  so it reaches the event journal and clients. A client that cannot decode
  an event frame skips it ([event system](event-system.md#versioning)).
- **Only daemon chat turns record.** Chat file tools are built with the
  turn's recorder (`chat_tools/mod.rs:338-345`). Task workers' file tools
  are built without one (`crates/application/src/workspace.rs:118`), so
  their refusals are journaled only as tool results.
- **A separate defect found on the way.** `WorkingTreeRepository` joins the
  path to its root and reads or writes it with no link check
  (`crates/infrastructure/src/repository/working_tree.rs:125-137`). Seen
  2026-11-11 with a throwaway unit test: with `link` pointing outside the
  root, `read_file("link/secret")` returned the outside file's bytes, and
  `write_file("link/planted")` created the file outside. In production,
  that store only builds tool definitions that never run
  (`chat_tools/mod.rs:466-475`, used by the TUI). Daemon turns use the
  filesystem store, which refuses links. So the escape is latent, but it
  contradicts [Project path resolution](#project-path-resolution) ("chat
  file tools … repository adapters … use this policy").

### Options

| Option | For | Against |
|---|---|---|
| A. A typed `RepoError::PathRefused { path, reason }` for the resolver's policy refusals; filesystem-state failures stay `InvalidPath` | The record comes from the same decision that refused, so the two cannot drift; every wrapper passes errors through unchanged, so nothing has to forward it; one match arm in the tool | A public enum gains a variant (exhaustive matches outside the workspace break); an old client cannot decode a `CommitRejected` that carries it and skips that event; callers that matched `InvalidPath` for a link must match the new variant |
| B. A `Repository::check_agent_path(path, action)` port method (default: allowed) that the filesystem adapter answers with the resolver; the tool calls it before reading or writing | Additive: the default keeps every other adapter compiling; no error type changes | Every wrapper (ignore, pinning, workspace overlay, capability) must forward it, and one that relies on the default silently allows, so the record goes missing; the path is resolved twice; the check and the refusal can disagree |
| C. A core-level path-policy port that application injects (backed by `ProjectPathResolver`); the tool checks through it before using the repository | Agents stay free of infrastructure; additive | A second resolution that may differ from the repository's (the working-tree store follows links, the filesystem store refuses them), so it can record a denial the repository would not make, or miss one it does |
| D. Parse the reason text | No API change | Forbidden by the Rust rules; breaks on any rewording |

### Recommended shape (option A)

1. **The variant.** `RepoError::PathRefused { path: PathBuf, reason:
   String }`, documented as "the project path policy refused this path".
   `From<ProjectPathError>` maps `policy_refusal()` cases to it, and keeps
   the others as `InvalidPath`, as today.
2. **Core validation too.** `validate_workspace_path` keeps returning
   `InvalidPath`, so the tool's early check and its record stay as I-008 S3
   built them; only the resolver's refusals move.
3. **The tool records it.** After the repository call, `read_file`,
   `write_file`, `edit_file`, and `data_analyze` record `project_path` for
   `PathRefused`, with the path as the agent gave it, the action, and the
   resolver's reason (at most 512 characters, as every record). The
   tool-result text keeps its wording.
4. **Existing matches.** Workspace code that matches `InvalidPath` for a
   resolver refusal moves to the new variant; the build slice lists each
   site, and the error's display text stays the same.
5. **Docs.** [Audit trail](#audit-trail) moves link refusals from "Not
   recorded" to recorded. `CHANGELOG.md` notes the variant under
   `[Unreleased]`.

First build slice, observable acceptance: in a scratch daemon project with
`docs/link` pointing outside the project, a chat turn's `read_file` of
`docs/link/secret` and `write_file` of `docs/link/new.txt` are refused, and
`koteli-cli audit` lists a `project_path` denial for each, with the path as
given, action `read` or `write`, and the link reason. A link that stays
inside the project is also refused and recorded, because the project store
refuses every link. A missing file and an oversized one are refused or
reported but not recorded. Unit tests cover each `ProjectPathError` variant's
mapping and each tool's record, and each was seen failing first.

### Constraints

- `koteli-agents` may not depend on `koteli-infrastructure`
  ([architecture](../../.agents/rules/architecture.md)), so the tool sees
  only `RepoError`.
- No error-text parsing; retriable versus terminal stays explicit data.
- The added variant is additive on the wire under the event system's
  unknown-frame rule; it still needs your approval as a public API change
  ([compatibility](../../.agents/rules/compatibility.md)).
- A record never holds file content; the reason is the resolver's, which
  names the link component, not its target.

### Unknowns

- **Workers.** Whether task workers' file tools should get a recorder too.
  Their refusals are already in the task's tool results; recording them
  would need the runtime to hand each worker a recorder. Left out of the
  first slice.
- **The working-tree store.** Whether to fix its link escape here (it
  would refuse with the same variant) or as its own task. It is unreachable
  in production today, but a later caller would inherit it.

### Decisions (accepted 2026-11-11)

1. Build option A.
2. `RepoError::PathRefused { path, reason }`, as in
   [Recommended shape](#recommended-shape-option-a).
3. Fix the working-tree link escape in the build slice: it refuses a link
   component with the same variant.

## Validation in a container (design)

**Accepted by the user 2026-11-13 (I-019 S1, "confirm recommendation": the four decisions below); validation's checks built by I-019 S2, `check_change` by S3. The Current behavior is [workspace validation](#workspace-validation-and-commit-binding); where Evidence describes the code, it describes it before S2.** When the user
chooses it, a delegated task's cargo checks (`TypeCheck`, `Lint`, `Tests`)
and a worker's `check_change` run inside the OCI sandbox instead of as host
processes, so build scripts and tests a model wrote never run with the
user's permissions. Without that choice nothing changes. Today `oci` isolates
the agent's `bash` tool only ([process execution](#process-execution)).

### Evidence

- **Every cargo check is a host process.** `run_command` starts
  `Command::new(program)` in the build site's root with
  `CARGO_TARGET_DIR` and `CARGO_TERM_COLOR=never` set and secret-named
  variables removed
  (`crates/infrastructure/src/validation.rs:227`, `scrub_secrets` at
  `:564`). `TypeCheck`, `Lint`, and `Tests` go through it (`:408-443`),
  and so does `check_change` (`impl ChangeCheck`, `:475`, its
  `cargo check` at `:531`). `cargo` compiles and runs the change's build
  scripts and proc macros, and `cargo test` runs its tests: code the model
  wrote, with the daemon user's files, network, and processes.
- **The sandbox runner exists, for `bash` only.** `OciSandboxRunner::detect`
  finds Docker or Podman and refuses an image that is not already local
  (`crates/infrastructure/src/process/oci.rs:61`). Its container has no
  network, a read-only root, a `noexec` 64 MiB `/tmp`, all capabilities
  dropped, `no-new-privileges`, a PID limit, and one writable bind mount at
  `/workspace` (`arguments`, `:191`). Exit status 125 is reported as a
  runtime failure, not as the command's (`:176`). Bootstrap builds it only
  for a profile with `bash` (`crates/application/src/daemon/bootstrap.rs:416`).
- **Validation has one persistent build place.** With `[validation].cache`
  (the default) the daemon validates in `slot-0`, a checkout and target
  directory under `~/.koteli/runtime/<project-hash>/validation/`
  (`bootstrap.rs:328-357`), and `check_change` is offered only with that
  slot ([worker change check](workflow.md#worker-change-check)).
- **The choice cannot come from the repository.** The daemon reads only the
  user's `~/.koteli/koteli.toml` (`load_user_daemon_file`,
  `crates/application/src/daemon/config.rs:347`), so a cloned project
  cannot switch its own validation back to the host.
- **A container build needs its dependencies first.** The sandbox has no
  network, so `cargo` inside it can only build crates already on disk.
  Measured 2026-11-13 with cargo 1.99.1 on a scratch crate depending on
  `cfg-if`: `cargo fetch` run inside the project followed a planted
  `.cargo/config.toml` source replacement (`local registry path is not a
  directory: /nonexistent-planted`); the same fetch run from another
  directory with `--manifest-path` ignored that file and downloaded
  `cfg-if v1.0.5` into the `CARGO_HOME` it was given. `cargo build
  --offline` against that `CARGO_HOME` then succeeded, and succeeded again
  with the `CARGO_HOME` made read-only.
- **Seen in a real container** (I-023 S1, 2026-11-13, rootful Docker 29.9.3
  on Linux): with `[agent_shell] mode = "oci"` and `[validation] sandbox =
  "oci"`, a delegated task on a scratch daemon ran the chat's `bash`, the
  worker's `check_change`, and validation's `cargo check`, `cargo clippy`,
  and `cargo test` each in its own container and merged, also for a crate
  with a registry dependency fetched on the host. The shell saw a read-only
  root, only the `lo` interface, and no outbound connection. Two defects
  showed only there and are fixed: Docker refuses a bare `rw` in `--mount`
  (Podman accepts it), and the shell ran as a root without capabilities that
  could not write into the overlay. The official `rust` image carries no
  clippy, so the daemon refuses it at start; an image built from it with
  `rustup component add clippy` passes.
- **Seen under Podman** (I-051 S5, 2026-11-25, rootless Podman 6.2.0 on
  Arch Linux ARM, overlay storage, `runtime = "podman"`, an image built from
  `rust:1-slim` with clippy): the same scratch-daemon check passed with no
  code change. The chat's `bash` ran as uid 1000 (the overlay's owner,
  through `--userns=keep-id`), saw only `lo`, a read-only root (`touch
  /probe` refused), and no DNS; a delegated task's `TypeCheck`, `Lint`
  (clippy), and `Tests` each ran in a `koteli-…` container from that image,
  passed, and merged as `VERIFIED`, and Podman's event log shows the
  containers started and none left behind. Rootless Podman keeps images per
  user (`$XDG_DATA_HOME/containers`, by default under `$HOME`), so `kotelid`
  finds only images of the user and environment it runs as; a daemon started
  with another `HOME` refuses the image at start as unavailable.

### Options

How the user chooses it:

| Option | For | Against |
|---|---|---|
| A. A new `[validation] sandbox = "host"` (default) or `"oci"`, using `[agent_sandbox]`'s runtime and image | Additive; independent of whether `bash` is offered; one image setting | The image must carry a Rust toolchain as well as what `bash` needs |
| B. Reuse `[agent_shell].mode = "oci"` | No new key | Changes what an existing setting does: a user whose `bash` image has no cargo would see every validation fail; a user with `bash` disabled cannot isolate validation |
| C. A separate `[validation_sandbox]` table with its own image | A lean shell image and a toolchain image apart | Two images to keep local; more configuration for the common case. Can be added to A later as an optional `[validation].image` |

How dependencies reach the container:

| Option | For | Against |
|---|---|---|
| 1. The host runs `cargo fetch --manifest-path` from a directory of the slot's own into a `CARGO_HOME` of the slot's own; the container mounts it read-only and builds offline | Measured to work, read-only too; fetching compiles nothing; started outside the checkout, it ignores the project's `.cargo/config.toml` | A project's own source replacement or private registry configured there does not apply to the fetch |
| 2. Mount the user's `~/.cargo` read-only | No second download | Exposes the user's registry credentials to the model's code; shares the user's cache with it |
| 3. Give the container network | Simplest | Model code could send anything it reads anywhere: the non-goal this design exists for |
| 4. `cargo vendor` into the checkout | Self-contained | Copies every dependency's sources into the slot for each change and rewrites the source configuration |

### Recommended shape (options A and 1)

1. **Configuration.** `[validation] sandbox = "oci"` in the user's
   `koteli.toml`, with `[agent_sandbox]` naming the runtime and image. At
   start the daemon refuses, naming the key, when `[agent_sandbox]` is
   missing, the runtime or image is unusable (`OciSandboxRunner::detect`),
   `cache = false`, or `cargo --version` and `cargo clippy --version` fail
   inside the image. The default stays `"host"`, which behaves as today.
2. **Fetch on the host, compile nothing there.** After mirroring the change
   into the slot, the daemon runs `cargo fetch --manifest-path
   <checkout>/Cargo.toml` with its working directory in the slot but outside
   the checkout, `CARGO_HOME=<slot>/cargo-home`, and the environment
   validation already uses (secrets removed, registry tokens kept). A
   failed fetch fails `TypeCheck` hard with the fetch's output, and the
   other cargo checks are skipped as not run.
3. **Build in the container.** Each cargo check runs through the runner with
   the sandbox's restrictions plus: the checkout at `/workspace` (writable),
   the slot's target directory at `/target` (writable), `<slot>/cargo-home`
   at `/cargo-home` (read-only), `CARGO_HOME=/cargo-home`,
   `CARGO_TARGET_DIR=/target`, `CARGO_NET_OFFLINE=true`,
   `CARGO_TERM_COLOR=never`, since validation reads cargo's output, and
   `TMPDIR=/target/tmp`, since doctests compile into the temporary directory
   and run from it, which a `noexec` `/tmp` forbids. The container runs as
   the daemon's user so the slot stays the user's to mirror and evict. No
   host environment variable is passed in.
4. **Never fall back.** A runtime failure while checking (exit 125, a
   missing image) fails the check hard as "container runtime failed"; no
   host `cargo` is started. A timeout force-removes the container, and the
   warm resume works as today because the target directory persists.
5. **Binding unchanged.** The validated hashes are still read from the slot's
   checkout after the checks ([exact-byte binding](workflow.md#exact-byte-binding)).
6. **`check_change`** uses the same fetch and container path (S3).

First build slice (S2), observable acceptance: unit tests against a fake
runtime executable that records its arguments show, with `sandbox = "oci"`,
the fetch started on the host outside the checkout and each of `TypeCheck`,
`Lint`, and `Tests` started through the runtime with no network, the three
mounts, and no host variables; a runtime failure failing the check hard
with no host `cargo` started; `"host"` unchanged; and each start-up refusal.
Live, where a runtime exists, a delegated task whose build script writes a
marker into the user's home merges without that marker appearing on the
host.

### Constraints

- No network in the container, no image pull, no fallback to the host.
- The setting is the user's alone; nothing in the repository can relax it.
- The default stays `"host"`; existing configuration keeps its meaning.
- Repository commits, rollback, and the in-memory checks (`UTF-8`,
  `SourcePolicy`, `Semantic`) stay host-side: they run no project code.

### Unknowns

- **User mapping.** Docker's `--user <uid>:<gid>` keeps the slot owned by the
  user (seen, I-023); rootless Podman is given `--userns=keep-id` for the
  same result, not yet seen live.
- **PID limit.** The default 256 counts threads, and `cargo test` starts one
  per test it runs in parallel; whether that is enough needs a measurement.
- **Pinned toolchains.** A project's `rust-toolchain.toml` makes `rustup` in
  the image try to download that toolchain, which fails offline; the image
  has to carry it, and the failure should say so.
- **Start-up cost.** Each check starts a container (three per validation,
  up to five change checks per attempt); the overhead per start is not
  measured.

### Decisions (accepted 2026-11-13)

1. Build options A and 1: a new `[validation] sandbox` key (default
   `"host"`) that reuses `[agent_sandbox]`, and dependencies fetched on the
   host into the slot's own `CARGO_HOME`, mounted read-only.
2. The fetch does not honor the project's `.cargo/config.toml`, so a source
   replacement or private registry configured only there does not resolve
   under `"oci"`.
3. `sandbox = "oci"` requires the warm slot: with `cache = false` the daemon
   refuses to start.
4. A runtime that fails while checking fails the check hard; validation
   never falls back to the host.

## Remote sessions (design)

**Accepted by the user 2026-11-24 (I-047 S1: option C, `rcgen`, the surface as designed, loopback unchanged), recorded in [ADR-0016](../adr/0016-remote-daemon-clients.md). Built by I-047 S2 to S5 and seen live in S6 ([remote daemons](../agents/interaction-model.md#remote-daemons)). `max_clients` counts distinct client tokens, not connections (amended by the user 2026-11-24, I-047 S4: one client opens several connections). Where Evidence describes the code, it describes it before S2.** A user
on another machine attaches a koteli client to their own daemon over a
connection they opted into, which is encrypted and authenticated, works in
its sessions as a local client does, and can list and revoke each
remote client's access. A daemon with no remote opt-in behaves exactly as
today. [ADR-0015](../adr/0015-daemon-owned-conversations.md) §9 ("Remote-ready,
not remote") names the parts: a TLS listener opt-in, per-client tokens with
expiry and revocation from a pairing command, a client label taken from the
token, and a cap on attached clients.

### Evidence

- **Both listeners are loopback only.** `kotelid` binds TCP and HTTP to
  `127.0.0.1` (`apps/kotelid/src/server.rs:30-31`); no setting changes it.
- **One secret per daemon start, shared by every client.** `AuthToken::generate`
  draws 32 random bytes (`apps/kotelid/src/auth.rs:25`) and `publish` writes
  them to `~/.koteli/auth/<tcp-port>.token`, 0600 on Unix (`:80`), removed
  when the daemon stops ([ADR-0009](../adr/0009-authenticated-daemon-clients.md)).
  Copying that file to another machine would hand it a secret that never
  expires, cannot be revoked alone, and changes at every restart.
- **The handshake already carries any token.** The first TCP request must be
  `authenticate { token }` within 10 s (`apps/kotelid/src/handler.rs:55`),
  compared in constant time; a refusal closes the connection. Unauthenticated
  connections are bounded at 64 per listener ([daemon throttling](#daemon-throttling)).
  A second kind of token needs no new request, only another check behind it.
- **Client labels are per connection, not per client.** Each TCP connection
  is labelled `client-<n>` from a counter (`apps/kotelid/src/handler.rs:43`),
  whose comment already says a remote session would take the label from its
  token. `UserMessage.by_client` and `PromptResolved.by_client` carry it as a
  plain string (`crates/protocol/src/agent_loop.rs:138`, `:172`), so a token's
  name fits without a wire change.
- **Clients cannot name a daemon on another host.** Discovery reads runtime
  records under the start directory's project, older project endpoint files,
  the user-wide endpoint, then the loopback default
  (`crates/client/src/discovery.rs:140-147`). `DaemonEndpoint.host` exists
  (`crates/protocol/src/status.rs:31`), but the token is looked up by port
  alone (`read_auth_token`, `crates/client/src/discovery.rs:333`;
  `config_dir::auth_token`, `crates/shared/src/config_dir.rs:89`), so two
  daemons on different hosts with one port would share a token file.
- **The HTTP API refuses any non-loopback `Host`** to defeat DNS rebinding
  (`apps/kotelid/src/http.rs:316-329`); the dashboard is out of this design's
  scope and keeps that guard.
- **Some client features read the client's own disk.** The TUI completes and
  attaches `@` mentions from the checkout it runs in
  (`apps/tui/src/app/project_context.rs`, through
  `koteli_application::project_context`) and shows the branch from its own
  `.git` (`apps/tui/src/app/git_head.rs`). Conversation content and tool
  calls already run in the daemon (ADR-0015 §9: attachments travel as
  content, and `root` stays project-relative).
- **Dependencies at hand.** `rustls` 0.23 and `tokio-rustls` 0.26 are already
  in `Cargo.lock`, pulled in by `reqwest`'s `rustls-tls`; `blake3` and
  `getrandom` are direct workspace dependencies. Generating a certificate
  would need a new crate (such as `rcgen`).

### Threat model

| Threat | Today | Design answer |
|---|---|---|
| A network peer reads or changes traffic | No network listener | Encryption with a server key the client pinned at pairing; or SSH (option B). |
| A stolen client secret | The per-start token lives only in the owner's home | Per-client tokens with an expiry, revocable one by one; the daemon stores only their hashes. |
| Guessing a token | 256-bit secret, 10 s deadline, 64 waiting connections | Unchanged for client tokens; remote connections share the same bound. |
| A remote client exhausting the daemon | Not reachable | A cap on authenticated remote connections. |
| A repository opening the daemon to the network | Not possible | The opt-in is read from the user's `~/.koteli/koteli.toml` only, never from a project's `.koteli/`. |
| A remote client widening its own access | Not reachable | Client tokens cannot issue, list, or revoke tokens; only a loopback connection with the per-start token can. |

A client token is as powerful as its owner on the daemon: it starts turns
whose agents write files and run commands, as any local client does.
Per-client permissions and separate human identities are non-goals.

### Options

- **A. A TLS listener in the daemon.** An opt-in third listener serving the
  same TCP JSON frames over TLS (`tokio-rustls`). The daemon creates a
  self-signed key once (a new crate such as `rcgen`, or a key and
  certificate the user supplies), and pairing gives the client its SHA-256
  fingerprint to pin, so no certificate authority is involved. Works from
  any client machine; adds a network-facing surface in the daemon and a TLS
  stack the project maintains.
- **B. Loopback only, reached through SSH.** No new listener: the user runs
  `ssh -L 42137:127.0.0.1:42137 host`, and the client talks to its own
  loopback port. SSH supplies encryption and host authentication; the daemon
  needs only per-client tokens and a way for the client to name the
  endpoint. No new dependency and no new listener, but it needs SSH access
  to the daemon's host, and the daemon cannot tell a tunnelled client from a
  local one except by its token.
- **C. Both, in order.** Build what every option needs first (per-client
  tokens, then clients naming a remote endpoint), which makes B usable at
  once, then add A's listener.

### Recommended shape (option C)

1. **Per-client tokens (first build slice).** `koteli-cli pair --name <label>
   [--expires <duration>]` (default 30 days, at most 365) asks the daemon over a
   loopback connection authenticated with the per-start token, and prints the
   token once: `kt1_<id>_<secret>`, 32 random bytes of secret. The daemon
   stores `~/.koteli/auth/clients.json` (0600, `schema_version: 1`): per
   token its `id`, `label`, a `blake3` hash of the secret, `created_at`,
   `expires_at`, and `last_used_at`. `authenticate` accepts the per-start
   token as today, or a client token whose `id` is stored, whose hash matches
   in constant time, and which has not expired. `koteli-cli clients` lists
   tokens (never secrets) and `koteli-cli clients revoke <label>` removes one
   and closes its live connections at once; a connection whose token expires
   is closed too. New RPCs `client_token.issue`, `client_token.list`, and
   `client_token.revoke` answer only a per-start-token connection. A client
   token's connections take its label as `by_client`, so S5's label work
   reduces to the clients showing it.
2. **Clients name a remote daemon.** `koteli-cli remote add <name> <host:port>
   --token <token> [--fingerprint <sha256>]` stores
   `~/.koteli/remotes.json` (0600, `schema_version: 1`); `--daemon <name>`
   on `koteli-cli`, `koteli`, and `koteli-gui` (and `KOTELI_DAEMON`) connects
   to it instead of discovery. Tokens are looked up by the remote's name, not
   by port. With a local `ssh -L` this is option B, usable at once.
3. **The TLS listener.** `[remote] listen = "<addr:port>"` and
   `max_clients` (default 8) in the user's `koteli.toml` only; absent, the
   daemon binds nothing new. The listener serves TCP frames only over TLS
   1.3 and accepts only client tokens, never the per-start token. Each
   connection counts against `max_clients` once authenticated; one past the
   cap is refused with `permission_denied` naming the cap. The key and
   certificate are created on first start with the setting, kept in
   `~/.koteli/auth/remote-key.pem` (0600), and `pair` prints the
   fingerprint. A remote stored with a fingerprint connects over TLS and
   refuses a different certificate.
4. **Labels in every client.** `UserMessage` and `PromptResolved` already
   carry the label; the TUI, GUI, and `koteli-cli` show the token's label
   where they show `client-<n>` today.
5. **Live check.** A client in a second network namespace (or host)
   attaches over each built path, answers a waiting prompt, and is refused
   after its token is revoked.

Observable acceptance per build slice:

| Slice | Acceptance |
|---|---|
| Tokens | Against a real daemon: `pair` prints a token; `koteli-cli status` with it succeeds and `clients` lists it with `last_used_at`; after `revoke`, or past a short `--expires`, the same command fails with `permission_denied`, and an open `ask` with it is closed; a client token cannot call `client_token.*`. |
| Remote endpoint | `koteli-cli --daemon <name> status` reaches a daemon through `ssh -L` (or a port forward) with its client token and from a directory with no project; a wrong token is refused. |
| TLS listener | With `[remote] listen` set, a client in another network namespace attaches over TLS with the pinned fingerprint and runs `ask`; a changed certificate, the per-start token, and a connection past `max_clients` are refused; without the setting, `ss` shows only the two loopback listeners. |
| Labels | A remote client's message and answer show its label in a second, local TUI attached to the same session. |

### Constraints

- Without `[remote]` nothing listens beyond loopback, and loopback clients
  keep the per-start token exactly as [ADR-0009](../adr/0009-authenticated-daemon-clients.md) decides.
- The opt-in is the user's alone; a project's `.koteli/` cannot set
  `[remote]` (as with [validation in a container](#validation-in-a-container-design)).
- Secrets are never logged, never stored in clear on the daemon side, and
  printed once at pairing; `Debug` output is redacted as for the per-start
  token.
- The wire stays additive: `authenticate` keeps its shape; new RPCs and
  config keys only ([compatibility](../../.agents/rules/compatibility.md)).
- The dashboard keeps its loopback `Host` guard; HTTP is not served
  remotely.

### Unknowns

- **Client features that read the client's disk.** `@` mentions and the
  branch label read the client's own checkout; on a machine without one they
  find nothing. Whether a remote client needs daemon-side mention completion
  (a new RPC) is left to feedback; the first build lists what a remote TUI
  cannot do instead.
- **Windows file permissions** for `clients.json`, `remotes.json`, and the key
  follow the per-start token's (the user profile's access list); not seen
  for the new files.
- **Expiry while a turn runs.** Closing an expired client's connection leaves
  its turn running in the daemon (ADR-0015), as quitting does; whether users
  expect the turn stopped is unknown.
- **Network-namespace test rig** on the NixOS host (`ip netns` needs root);
  a second machine is the fallback for the live check.

### Decisions (accepted 2026-11-24)

1. Option C's order (tokens, remote endpoint, TLS listener, labels, live),
   which splits the Initiative's queue into one more slice than proposed.
   Accepted.
2. New production dependencies for the TLS listener: `tokio-rustls` and
   `rustls` as direct dependencies of `kotelid` and `koteli-client`
   (already in the lockfile), and `rcgen` to create the key, or no `rcgen`
   and a user-supplied key and certificate. Accepted: `rcgen`.
3. The persisted formats: `~/.koteli/auth/clients.json` (daemon side) and
   `~/.koteli/remotes.json` (client side), both `schema_version: 1`.
   Accepted.
4. The public surface: RPCs `client_token.issue|list|revoke`; commands
   `koteli-cli pair`, `koteli-cli clients [revoke]`, `koteli-cli remote
   add|list|remove`; option `--daemon` and `KOTELI_DAEMON` on every client;
   config `[remote] listen` and `max_clients`. Accepted as designed.
5. Loopback clients keep the per-start token (recommended), so ADR-0009
   stands; the accepted decisions are then recorded in a new ADR,
   "Remote daemon clients", that extends ADR-0009 without superseding it.
   Accepted: [ADR-0016](../adr/0016-remote-daemon-clients.md).

## Signed grants

Each worker's capability grants (I-019's `read:`, `write:`, `execute`,
`network`, `spawn:`) are issued as a `SignedGrant` when its repository is
prepared: node, agent, task, the grants by name, issue and expiry times (the
task's deadline, else 24 hours), and a keyed BLAKE3 MAC under the node's key
([node identity](../mcp/architecture.md#what-exists-today), I-058 S2). The
worker's `CapabilityEnforcer` verifies it before each write, delete, and run
it allows: an edited, foreign, expired, or misplaced grant is a write denial
whose reason (`signed grant refused: mac does not match`) is recorded for the
audit trail. The task's validation and `check_change` commands run on the
host get it as `KOTELI_GRANT` (hex of its JSON), and the token is replaced
with `[REDACTED]` in their output; commands in the OCI sandbox do not get it
yet. `koteli-cli grant check <token>` (`grant.verify`) says whether a token is
valid, what it grants, and why not (`mac does not match`, `issued by node-…`,
`expired at …`, `not a grant token: …`), exiting 5 when it is not;
`koteli-cli status` shows the node id and rank.

## Checks in a Firecracker microVM

`[validation] sandbox = "firecracker"` runs each of a delegated change's cargo
checks in a fresh Firecracker microVM (I-058 S3), from `[firecracker]`:
`binary` (default `firecracker` on `PATH`), `kernel` (an uncompressed
`vmlinux`), `rootfs`, `vcpus` (2), `memory_mib` (2048). At start the daemon
refuses to run, naming every missing piece (the binary, a readable and
writable `/dev/kvm`, the kernel, the rootfs); it never falls back to the
host. For each check it packs the change's files (without `target/` and
`.git/`) into a tar image, boots the kernel with the rootfs read-only as the
root device and the image read-only as the second drive, and reads the
serial console.

The rootfs is the user's and its init must:

1. unpack the tar on `/dev/vdb` into a working directory;
2. read `koteli.cmd=<hex of a JSON array>` (the command) and
   `koteli.env=<hex of a JSON array of [name, value]>` (its environment:
   `CARGO_TERM_COLOR=never`, and `KOTELI_GRANT` when the task holds a grant)
   from `/proc/cmdline`;
3. run the command there, printing its output between lines
   `KOTELI_OUTPUT_BEGIN` and `KOTELI_OUTPUT_END` on the console;
4. print `KOTELI_EXIT=<code>` and power off.

A boot that ends without `KOTELI_EXIT=` is a hard failure quoting the last
console lines. A real microVM run is unverified here: the host this was
built on has no KVM, so the runner is tested against a scripted stand-in.

## Node identity, signed grants, and Firecracker (design, I-058)

**Accepted by the user 2026-11-27 (I-058 S1), with every decision below; node identity and signed grants built (S2, [below](#signed-grants)); the Firecracker runner built (S3, [below](#checks-in-a-firecracker-microvm)), a real microVM run unverified on a host without KVM.**

### Evidence

- **Grants are compiled, not carried.** `Authority::compile` gives each
  agent typed grants (`read:`, `write:`, `execute`, `network`,
  `spawn:implementer`, I-019) and `CapabilityEnforcer` checks them inside the
  daemon; nothing a worker's sub-processes (its shell commands, the
  validation pipeline) hold says what they may do or who allowed it.
- **One daemon, one trust domain.** Today the daemon that compiles a grant is
  the only one that checks it; a peer daemon (I-059) will need to check
  another's.
- **A keyed hash is already here.** `blake3` (a workspace dependency) has a
  keyed mode, a MAC; public-key signatures (ed25519) would be a new
  dependency.
- **OCI is the sandbox.** `[validation] sandbox = "oci"` runs checks in a
  container (I-049); there is no microVM path. This host has no `/dev/kvm`
  and no `firecracker`.

### Recommended shape

1. **Node identity.** At first start the daemon writes
   `~/.koteli/node.json` (`{format: 1, node_id, rank, created_at}`; `rank`
   from `[node] rank`, default 0, the root of a future hierarchy) and
   `~/.koteli/node.key` (32 random bytes, mode 0600, never logged or sent).
   Deleting both rotates the identity; grants issued before are then
   refused. `koteli-cli status` shows the node id and rank.
2. **Signed grants.** A `SignedGrant { format: 1, node, agent, task, grants,
   issued_at, expires_at, mac }` is issued with each worker's authority,
   expiring with the task's deadline or after 24 hours; `mac` is the keyed
   BLAKE3 of the canonical JSON of the rest, under the node key.
3. **Where checked.** The worker's `CapabilityEnforcer` holds the signed
   grant and verifies it (node, MAC, expiry, agent, task) before each
   write it allows; a worker's shell commands and validation runs get it as
   `KOTELI_GRANT` (base64 JSON), and `grant.verify` / `koteli-cli grant check
   [token]` answers whether a token is valid and what it grants, naming why
   one is not (`mac does not match`, `issued for task-…`, `expired at …`,
   `issued by node-…`).
4. **Firecracker.** `[validation] sandbox = "firecracker"` with
   `[firecracker] kernel` and `rootfs` (an image that holds the toolchain):
   the daemon checks for the `firecracker` binary and `/dev/kvm` at start
   and refuses the setting with the missing one named; when present, each
   check boots a microVM with the kernel, the rootfs, and a second drive
   holding the change's files, runs the check from the guest's init, and
   reads its exit status and output from the serial log.

### Changes for the user to decide

- Persisted: `node.json`, `node.key` (secret, 0600).
- Dependency: none (keyed BLAKE3); ed25519 when peers must verify another
  node's grants (I-059).
- Config: `[node] rank`, `[validation] sandbox = "firecracker"`,
  `[firecracker] kernel`, `rootfs`.
- Wire: `grant.verify`, `koteli-cli grant check`; node id and rank in
  `daemon.status`.
- Environment: `KOTELI_GRANT` in workers' sub-processes (a credential: it is
  scrubbed from logs and from check output like other secrets).

### Unknowns

- A microVM run cannot be seen on this host (no KVM); S3's live check is the
  refusal, with a scripted `firecracker` stand-in for the runner.

### Decisions (accepted 2026-11-27)

1. Node identity in `node.json` and `node.key`, `[node] rank`.
2. Signed grants with keyed BLAKE3, checked by the enforcer and carried to
   sub-processes as `KOTELI_GRANT`, with `koteli-cli grant check`.
3. The Firecracker runner as above, its live check the refusal here.

## Related documents

- [ADR-0016: Remote Daemon Clients](../adr/0016-remote-daemon-clients.md)
- [Repository model](repository-model.md)
- [Workflow](workflow.md)
- [Conversational agent](../agents/conversational-agent.md)
- [0.1.0 compatibility migration guide](../migrations/phase-12-compatibility-release.md)
