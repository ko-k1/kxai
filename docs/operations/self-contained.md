---
title: Self-contained operation
tags: [isolation, dependencies, build, cross-platform]
related: [../architecture/architecture.md, ../core/repository-model.md, ../core/security-model.md, ../architecture/configuration.md]
glossary: [Configuration, Capability, Sandbox]
priority: required
reading_order: 2
---

# Self-contained operation

Status: **Current — scoped behavior with platform evidence stated explicitly** as
of 2026-11-24.

Core, CLI, daemon, and TUI paths can build, test, and run in offline/mock mode
without a database, message broker, daemon service, API credential, or remote
LLM. Authorized tools and configured validation may still launch host
processes. GPUI has target-specific windowing dependencies and is checked
separately ([GUI on Linux](#gui-on-linux)).

## Build scope

The portable command used by Linux CI and the release jobs is:

```bash
cargo build --workspace --exclude koteli-gui
```

No project-owned C/C++ library, database client, OpenSSL binding, or external
service is required by that command. Transitive compiler and platform
requirements remain target-dependent: the `tree-sitter` crates build their
bundled C sources with the `cc` crate, so a C compiler must be installed. The Windows refactor gate additionally
checks the complete workspace, including `koteli-gui`.

### GUI on Linux

On Linux and FreeBSD `koteli-gui` enables GPUI's `wayland` and `x11`
backends; without them GPUI falls back to a headless client and opens no
window. The backend follows the session: Wayland when `WAYLAND_DISPLAY` is
set, otherwise X11 via `DISPLAY`. Building links `libxcb` and
`libxkbcommon`; running loads `libwayland-client` and the Vulkan loader, and
needs a Vulkan driver. The repository's `flake.nix` dev shell (`nix develop`,
or direnv through `.envrc`) provides these libraries and sets
`LD_LIBRARY_PATH`. On other distributions, install the matching development
packages.

## Runtime dependencies

| Dependency | Current behavior |
|---|---|
| Database | None; runtime task state is in memory, and what `kotelid` keeps between runs is local files ([local state](#local-state)) |
| Message broker | None; commands, outcomes, and notifications are in-process bounded channels |
| Remote LLM | Optional; the `mock` selector uses deterministic `OfflineBackend` |
| Daemon | Needed by the TUI, the GUI, and the `koteli-cli` commands that watch or steer work; `chat` builds a runtime in its own process, and `config` and `task cost` without a task id read local files |
| Host processes | Optional; authorized shell tools and configured validation may run Cargo/Git/rustc |
| API keys | Required only by the selected real provider |

The CLI and daemon share application-owned configuration and runtime bootstrap.
`koteli-cli chat` uses the same application services through a `LocalGateway`
and explicitly shuts down its runtime on success or error.

## Configuration

`~/.koteli/koteli.toml` is optional. Resolution is owned by
`koteli_application::daemon::load_daemon_config`; which file applies to which
process, and the option/file/default precedence, are documented in
[Configuration](../architecture/configuration.md). Commands that talk to a
running daemon take no daemon settings; they find it by discovery, or connect
to the stored remote that `--daemon <name>` names
([remote daemons](../agents/interaction-model.md#remote-daemons)).

## Local state

- `.koteli/store/transactions/<id>` exists only while a commit installs its
  files, and is removed with the `.koteli` directories it leaves empty; after
  a crash it stays for recovery
  ([transactions](../core/repository-model.md#multi-file-transaction-behavior)).
  Nothing else koteli stores goes into the project: `/init` is what gives a
  project a `.koteli` with configuration
  ([configuration levels](../architecture/configuration.md#configuration-levels)).
  A `.koteli/store/` an older koteli left is no longer written and can be
  deleted ([migration](../migrations/2026-11-state-outside-repository.md)).
- `~/.koteli/session/` contains versioned TUI session state, which follows the
  user rather than the checkout.
- `~/.koteli/runtime/<project-hash>/` is what `kotelid` keeps for one project
  between runs; the hash is of the canonical project root. Each entry is
  owned by the page it links: `events/`
  ([durable journal](../core/event-system.md#durable-journal)), `daemon.json`
  (the daemon's endpoint record, removed when it stops;
  [endpoint discovery](../agents/interaction-model.md#endpoint-discovery)),
  `tasks/`
  ([task records](../core/execution-runtime.md#task-records-and-restart)),
  `checkpoints/` (with each task's kept steering asks)
  ([resuming a worker](../core/execution-runtime.md#resuming-an-interrupted-worker)),
  `memory.jsonl` ([project memory](../semantic/semantic-memory.md#what-exists-today)),
  `world.jsonl`, `entities.json`, `evidence.jsonl`, and `causal.jsonl`
  ([Semantic World](../semantic/semantic-world.md#what-exists-today)),
  `store/` (blobs, trees, snapshots, and the commit log;
  [repository model](../core/repository-model.md#filesystemrepository)),
  `web-cache/` ([web tools](../core/web-tools.md#cache)),
  `sessions/` (the daemon's sessions; `conversations/` before 2026-12, and
  `conversations.v1-backup/` once it moved;
  [conversational agent](../agents/conversational-agent.md#current-implementation)),
  `agent-<uuid>.json` execution snapshots
  ([snapshot store](../core/execution-runtime.md#snapshot-store)), `undo/`
  ([undo](../agents/conversational-agent.md#undo)), `validation/slot-0/`
  ([`[validation]`](../architecture/configuration.md#kotelitoml)),
  `code-graph.json`
  ([stored index](semantic-indexing.md#stored-index)), `agent-graph.json`
  ([the daemon's graph](node-graph.md#the-daemons-graph)), and `usage.jsonl`
  ([configuration](../architecture/configuration.md#kotelitoml)). `tasks/`,
  `checkpoints/`, `memory.jsonl`, the world's files, the execution snapshots,
  `validation/`, and `usage.jsonl` are written only by a daemon with
  `[subagents] run_coding_task = true`, and read by no other (I-098 S5,
  [configuration](../architecture/configuration.md#kotelitoml)). These files
  hold conversation text and earlier contents of project files; do not share
  them.
- `~/.koteli/auth/<tcp-port>.token` is the running daemon's per-start token,
  `~/.koteli/auth/clients.json` the client tokens it accepts besides (hashes
  only; [client tokens](../agents/interaction-model.md#client-tokens)), and
  `~/.koteli/auth/remote-key.pem` the remote listener's TLS key and
  certificate, made the first time `[remote] listen` is set
  ([configuration](../architecture/configuration.md#kotelitoml)); all are
  readable by the user only. `~/.koteli/kotelid.log` is the log of a daemon
  started with `--daemonize`.
- `~/.koteli/node.json`, `~/.koteli/node.key`, and `~/.koteli/node.ed25519`
  are the daemon's node identity and its MAC and signing keys (0600), made
  when first needed: at start with `[subagents] run_coding_task = true`,
  else when `koteli-cli pair --peer` issues a peer's token or the daemon
  first signs a peer request (I-098 S5); `~/.koteli/peers.json` (0600) holds paired peers, and
  `runtime/<project>/idempotency.jsonl` (0600) the kept answers to keyed
  requests
  ([node identity](../mcp/architecture.md#what-exists-today)).
- `~/.koteli/remotes.json` holds the remote daemons a client connects to with
  `--daemon`, with their client tokens, readable by the user only.
- a daemon may publish one user-wide endpoint record for discovery outside the
  project.

The user endpoint is `~/.koteli/daemon.json` on every platform
(`%USERPROFILE%\.koteli\daemon.json` on Windows).

Discovery checks the runtime records whose project root holds the start
directory, nearest first, then project records an older daemon left from the
start directory through its parents — stopping at the home directory, which is
the user level and not a project — then the user record, then
`127.0.0.1:42137`. Malformed candidates are reported while lower-precedence
candidates remain eligible. The last two can reach a daemon that serves another
project: it refuses a turn from this one and says to start `kotelid` here too.

Endpoint records include host/port, process/version metadata, endpoint and
protocol versions, instance identity, startup time, and project root. Writes
use a flushed same-directory temporary file and atomic replacement. Legacy
loopback records remain readable; unsupported future schemas fail clearly.
Shutdown removes a record only when its instance identity still matches.

## Platform evidence

| Platform | Evidence |
|---|---|
| Windows | Local complete-workspace check/test gate including GUI; explicit ConPTY TUI acceptance |
| Linux | GitHub workflow builds/tests the workspace excluding GUI; the release workflow builds and starts the CLI, daemon, and TUI for x86-64; local GUI check, test, and launch on Wayland and X11 (NixOS, 2026-10-17) |
| macOS | Release workflow builds and starts the CLI, daemon, and TUI for Intel and Apple Silicon |

Windows and Unix implementations have narrow link/reparse and replacement
branches. Linux CI does not build the GUI, and no macOS GUI target has been
run, so macOS GUI support is unverified.

## Test isolation

Automated tests use temporary projects, in-memory repositories, fake gateways,
offline providers, controlled loopback servers, and isolated endpoint/session
state. They require no credential or external network service. Some validation
tests intentionally invoke locally installed Cargo/rustc in temporary
workspaces.

```bash
cargo test --workspace
```

See [Security Model](../core/security-model.md) for the distinction between
application authorization and an OS sandbox, and
[0.1.0 Compatibility Migration](../migrations/phase-12-compatibility-release.md) for
endpoint compatibility.

## Related documents

- [Architecture](../architecture/architecture.md)
- [Repository Model](../core/repository-model.md)
- [Security Model](../core/security-model.md)
- [Configuration](../architecture/configuration.md)
