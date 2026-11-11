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
of 2026-10-17.

Core, CLI, daemon, and TUI paths can build, test, and run in offline/mock mode
without a database, message broker, daemon service, API credential, or remote
LLM. Authorized tools and configured validation may still launch host
processes. GPUI has target-specific windowing dependencies and is checked
separately ([GUI on Linux](#gui-on-linux)).

## Build scope

The portable command used by Linux CI and macOS release jobs is:

```bash
cargo build --workspace --exclude koteli-gui
```

No project-owned C/C++ library, database client, OpenSSL binding, or external
service is required by that command. Transitive compiler and platform
requirements remain target-dependent. The Windows refactor gate additionally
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
| Database | None; runtime task state is in memory and repository storage is local |
| Message broker | None; commands, outcomes, and notifications are in-process bounded channels |
| Remote LLM | Optional; the `mock` selector uses deterministic `OfflineBackend` |
| Daemon | Optional; CLI self-contained task/chat paths own a local runtime |
| Host processes | Optional; authorized shell tools and configured validation may run Cargo/Git/rustc |
| API keys | Required only by the selected real provider |

The CLI and daemon share application-owned configuration and runtime bootstrap.
Self-contained CLI paths use the same application services through a
`LocalGateway` and explicitly shut down owned runtime work on success or error.

## Configuration

`.koteli/koteli.toml` is optional. Resolution is owned by
`koteli_application::daemon::load_daemon_config`; CLI/file/environment
precedence is documented in [Configuration](../architecture/configuration.md).
Connected commands do not silently apply local provider/runtime overrides to
an already-running daemon.

## Local state

- `.koteli/daemon.json` is the project endpoint record, written only when the
  project already has a `.koteli`.
- `.koteli/store/` is the optional content-addressed filesystem repository; its
  directories appear with the first blob, tree, or commit.
- `~/.koteli/session/` contains versioned TUI session state, which follows the
  user rather than the checkout.
- a daemon may publish one user-wide endpoint record for discovery outside the
  project.

The user endpoint is `~/.koteli/daemon.json` on every platform
(`%USERPROFILE%\.koteli\daemon.json` on Windows).

Discovery checks project records from the start directory through its parents
— stopping at the home directory, which is the user level and not a project —
then the user record, then `127.0.0.1:42137`. Malformed candidates are reported
while lower-precedence candidates remain eligible.

Endpoint records include host/port, process/version metadata, endpoint and
protocol versions, instance identity, startup time, and project root. Writes
use a flushed same-directory temporary file and atomic replacement. Legacy
loopback records remain readable; unsupported future schemas fail clearly.
Shutdown removes a record only when its instance identity still matches.

## Platform evidence

| Platform | Evidence |
|---|---|
| Windows | Local complete-workspace check/test gate including GUI; explicit ConPTY TUI acceptance |
| Linux | GitHub workflow builds/tests the workspace excluding GUI; local GUI check, test, and launch on Wayland and X11 (NixOS, 2026-10-17) |
| macOS | Release workflow builds core/CLI/daemon/TUI for Intel and Apple Silicon |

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
