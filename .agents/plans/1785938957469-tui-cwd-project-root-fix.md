# Fix: TUI uses CWD instead of daemon project root for `.koteli`

## Problem

The TUI client (`koteli`) uses `std::env::current_dir()` (CWD) as its project root
in multiple code paths, but when connected to a daemon, the daemon's actual project
root is available from `DaemonStatusResult.project_root`. The TUI never propagates
the daemon's project root into `session.current_dir`, so all project-relative
operations (shell working directory, mention candidates, `.koteli/` creation, config
file reading) use CWD instead of the daemon's project root.

This means the TUI reads `.koteli/koteli.toml`, creates `.koteli/`, spawns shells, and
builds mention candidate lists from CWD — not from the directory where the daemon
was started and where `.koteli/` actually lives.

## Root-Cause Analysis

### How the daemon establishes its project root

`apps/kotelid/src/server.rs:20` — the daemon hardcodes its project root to CWD:

```rust
let project_root = std::env::current_dir().context("failed to determine current directory")?;
```

All daemon `.koteli` files (`daemon.json`, `koteli.toml`, `agents.toml`, `store/`,
`session/`) are written relative to this directory. The endpoint record
(`daemon.json`) stores `project_root` via `DaemonEndpoint.project_root` (set at
`server.rs:47`), and the daemon status response includes `project_root` via
`DaemonStatusResult.project_root` (see `crates/protocol/src/status.rs`; the plan cited the pre-split path `crates/shared/src/protocol/status.rs:28`).

### How the TUI *should* use the daemon's project root

`apps/tui/src/daemon/connect.rs:47` — the daemon's project root is correctly fetched
and stored in `DaemonHandle.project_root`:

```rust
project_root: status.project_root,
```

`apps/tui/src/app/chat.rs:547` — `rebind_session_store_to_daemon()` correctly
resolves the session store to the daemon's `.koteli`:

```rust
let koteli_dir = resolve_session_koteli_dir(self.connection.daemon.get_project_root());
```

This works: the session store IS rebound to `<daemon_root>/.koteli`.

### The bug: `session.current_dir` is never synced to the daemon's project root

1. **`apps/tui/src/app/mod.rs:44`** — `App::new_disconnected()` sets
   `session.current_dir` from `std::env::current_dir()`. This value is never
   updated when a daemon connection is established.

2. **`apps/tui/src/app/connection.rs:15-39`** — `apply_daemon_connection()` calls
   `rebind_session_store_to_daemon()` and `refresh_chat_runtime()` but does NOT
   update `session.current_dir` to the daemon's project root. The session store
   is rebound, but `current_dir` remains CWD.

3. **`apps/tui/src/app/config.rs:179-181`** — `resolve_project_root()` is an
   **identity function** (no-op):
   ```rust
   pub(super) fn resolve_project_root(current_dir: &Path) -> PathBuf {
       current_dir.to_path_buf()
   }
   ```
   It should use `discovery::find_project_root()` to walk up looking for
   `.koteli/koteli.toml`, but it just returns the input unchanged.

### Direct `std::env::current_dir()` calls that bypass the stored project root

4. **`apps/tui/src/app/chat.rs:99,248,320`** — `switch_active_agent()`,
   `open_chat_session()`, and `open_chat_with_agent()` all call
   `std::env::current_dir()` instead of `self.session.current_dir`.

5. **`apps/tui/src/app/chat.rs:689-691`** — `refresh_chat_runtime()` uses
   `self.session.current_dir` (which is still CWD) through the identity
   `resolve_project_root()`, so tools and mentions are anchored to CWD.

6. **`apps/tui/src/app/chat.rs:1151-1152`** — `mention_project_root()` uses
   `self.session.current_dir` → `resolve_project_root()` → CWD.

7. **`apps/tui/src/model/chat/events.rs:452-460`** — The confirmation dialog
   uses `std::env::current_dir()` for `koteli_path`, not the project root.

8. **`apps/tui/src/update/chat/slash.rs:258`** — `/init` creates `.koteli/`
   in `session.current_dir` (CWD), not the daemon's project root.

9. **`apps/tui/src/app/shell.rs:69`** — Shell sessions spawn in
   `session.current_dir` (CWD), not the daemon's project root.

10. **`apps/tui/src/view/status_bar.rs:175`** — Displays `session.current_dir`
    (CWD) to the user.

### Directory design (intended vs. actual)

Per `docs/operations/self-contained.md:57-63` and `docs/core/security-model.md:114`:

| Path | Purpose | Owner |
|---|---|---|
| `.koteli/daemon.json` | daemon endpoint record | daemon |
| `.koteli/store/` | content-addressed repo storage | daemon |
| `.koteli/session/` | TUI session state | TUI (shared) |
| `.koteli/koteli.toml` | daemon config | daemon |
| `.koteli/agents.toml` | agent profiles | daemon |
| `.koteli/` | TUI project config (`.agentignore`, `koteli.toml`) | TUI |
| `~/.config/koteli/tui.toml` | TUI render preferences | TUI (user-level) |
| `~/.local/state/koteli/tui/.koteli` | TUI session state (disconnected fallback) | TUI (user-level) |

The `.koteli/` directory at the project root is meant for daemon + store only.
The `.koteli/` directory and the TUI's user-level config are separate. But
because the TUI uses CWD instead of the daemon's project root, it reads
`.koteli/koteli.toml` from CWD and creates `.koteli/` in CWD — the wrong location.

## Fix Plan

### Step 1: Sync `session.current_dir` to the daemon's project root on connect/disconnect

**`apps/tui/src/app/connection.rs`** — In `apply_daemon_connection()`:
- After `self.connection.daemon` is set, if the daemon has a `project_root`,
  set `self.session.current_dir` to it.
- On `handle_daemon_disconnect()`, revert `session.current_dir` to
  `std::env::current_dir()` (so the TUI returns to CWD when no daemon is available).

### Step 2: Make `resolve_project_root()` use actual discovery

**`apps/tui/src/app/config.rs`** — Replace the identity function:
```rust
pub(super) fn resolve_project_root(current_dir: &Path) -> PathBuf {
    koteli_client::discovery::find_project_root(current_dir)
        .unwrap_or_else(|| current_dir.to_path_buf())
}
```
This walks up from `current_dir` looking for `.koteli/koteli.toml` to find the
nearest project root, falling back to `current_dir` itself.

### Step 3: Replace direct `std::env::current_dir()` calls with `session.current_dir`

**`apps/tui/src/app/chat.rs`** — In `switch_active_agent()` (line 99),
`open_chat_session()` (line 248), and `open_chat_with_agent()` (line 320):
- Replace `std::env::current_dir()` with `self.session.current_dir.clone()`.

**`apps/tui/src/model/chat/events.rs`** — In the `ConfirmRequest` handler
(line 452):
- Replace `std::env::current_dir()` with the app's project root.
  This requires passing the project root into the event handler or reading it
  from the chat model state. (See notes on approach below.)

### Step 4: Ensure `initialize_project_config` and `/init` use the correct root

**`apps/tui/src/update/chat/slash.rs`** — The `/init` command already uses
`app.session.current_dir` (line 258). Once Step 1 fixes `current_dir`, this
will create `.koteli/` in the daemon's project root. No code change needed
here beyond the `current_dir` fix.

### Step 5: Update disconnect handling

**`apps/tui/src/app/connection.rs`** — In `handle_daemon_disconnect()`:
- Reset `self.session.current_dir` to `std::env::current_dir()` so subsequent
  operations use CWD when no daemon is available.

### Step 6: Update tests

**`apps/tui/src/app/chat.rs`** — Tests in `config.rs` and `chat.rs` that
assert on `resolve_project_root` behavior need updating if the function
changes. The existing test at `config.rs:422`
(`connected_sessions_use_the_daemon_config_directory`) already verifies
`resolve_session_koteli_dir(root)` returns `root.join(".koteli")` — this is
fine. Add or update tests to verify:
- `resolve_project_root` walks up to find `.koteli/koteli.toml`.
- `session.current_dir` is updated on daemon connect.
- Shell sessions and mention candidates use the daemon's project root.

## Approach for `model/chat/events.rs`

The confirmation dialog in `events.rs:452` calls `std::env::current_dir()`
directly because it doesn't have access to the `App` or `session.current_dir`.
The `PendingConfirmation` struct (`model/chat/mod.rs:12`) stores
`koteli_path: PathBuf`. Options:

- **Option A (preferred)**: Pass the project root through the confirmation
  event. The `ChatEvent::ConfirmRequest` variant or `ChatCompletionDelta` could
  carry the project root, but that would require changing the protocol.
- **Option B (simpler)**: Have the `ChatModel` store a `project_root: PathBuf`
  field that is set when the chat runtime is initialized (via
  `refresh_chat_runtime()` or `switch_active_agent()`), and use
  `self.project_root` in the confirmation handler.
- **Option C**: Have the TUI set `koteli_path` externally after receiving the
  confirmation event, before showing it. The `ChatModel` would store
  `pending_confirmation` and the view layer would update `koteli_path` from
  `app.session.current_dir`.

Option B is cleanest since `ChatModel` already has a `model_name` and
`current_agent` field that are set from the same context. A `project_root`
field on `ChatModel` would be set alongside those in the chat initialization
functions.

## Validation

- Existing unit tests for `resolve_session_koteli_dir` and
  `rebind_session_store_to_daemon` should continue to pass.
- New test: `resolve_project_root` finds `.koteli/koteli.toml` by walking up.
- New test: `apply_daemon_connection` updates `session.current_dir`.
- `cargo test -p koteli` and `cargo test --workspace`
- Manual: start daemon in `/tmp/project`, start TUI in `/tmp/project/sub`,
  verify shell sessions and `/model` show `/tmp/project`.

## Risk / Impact

- Low risk: The fix only changes which directory is used as the project root.
  No new files are created, no protocol changes are needed.
- The disconnected (no daemon) case is unchanged — CWD is still used.
- The `resolve_project_root()` change adds path-walking behavior that
  `find_project_root()` already implements and is tested in
  `crates/client/src/discovery.rs`.
