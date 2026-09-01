# Fix: TUI disconnect should restore terminal's opening directory, not current shell CWD

## Problem

`handle_daemon_disconnect()` in `apps/tui/src/app/connection.rs:130` resets `session.current_dir` to `std::env::current_dir()` at disconnect time. But if the user's shell CWD changed since the TUI opened (e.g., they `cd`'d into a subdirectory), the TUI reverts to that changed directory instead of where the terminal was originally opened. This means:

- Status bar shows the wrong directory after disconnect
- New chats/shells open in the wrong directory after disconnect
- `refresh_chat_runtime()` reloads tools/config from the wrong directory after reconnect

## Root Cause

`App::new_disconnected()` captures `session.current_dir` from `std::env::current_dir()` at startup — this is the terminal's opening directory and is correct. But `handle_daemon_disconnect()` re-reads `std::env::current_dir()` at disconnect time, which may have drifted.

## Fix Plan

### Step 1: Add `terminal_dir` to `SessionState`

**`apps/tui/src/app/state.rs`** — Add a `terminal_dir: String` field to `SessionState`:

```rust
pub struct SessionState {
    pub current_dir: String,
    pub terminal_dir: String,
    pub store: SessionStore,
}
```

`terminal_dir` captures the terminal's CWD at TUI startup and never changes. It is the canonical "home" directory for the TUI session.

### Step 2: Initialize `terminal_dir` in `App::new_disconnected()`

**`apps/tui/src/app/mod.rs:43-63`** — Set `terminal_dir` to the same value as `current_dir` (the terminal's opening CWD):

```rust
pub fn new_disconnected() -> Self {
    let current_dir = std::env::current_dir()
        .unwrap_or_default()
        .to_string_lossy()
        .to_string();
    let terminal_dir = current_dir.clone();
    let session_kxai_dir = resolve_session_kxai_dir(None);

    Self {
        // ...
        session: SessionState {
            current_dir,
            terminal_dir,
            store: SessionStore::from_kxai_dir(&session_kxai_dir),
        },
        // ...
    }
}
```

### Step 3: Use `terminal_dir` as disconnect fallback

**`apps/tui/src/app/connection.rs:126-135`** — In `handle_daemon_disconnect()`, restore `current_dir` to `terminal_dir` instead of re-reading `std::env::current_dir()`:

```rust
pub fn handle_daemon_disconnect(&mut self) {
    self.connection.connected = false;
    self.connection.chat_daemon_endpoint.clear();
    self.connection.daemon = DaemonHandle::disconnected();
    self.session.current_dir = self.session.terminal_dir.clone();
    self.rebind_session_store_to_daemon();
    self.start_connection(DaemonHandle::connect());
}
```

This ensures:
- On disconnect, `current_dir` → `terminal_dir` (original terminal directory)
- On reconnect, `current_dir` → daemon's project root (from `apply_daemon_connection`)
- The terminal's original directory is preserved across connect/disconnect cycles

### Step 4: Verify no other code relies on `SessionState` construction

Search for `SessionState {` or `SessionState::` to ensure no other construction sites need updating. The only construction site is `App::new_disconnected()`.

## Validation

- `cargo check -p kxai-tui` — compiles cleanly
- `cargo test -p kxai-tui` — all 308 tests pass (plus any new tests)
- Manual: start daemon in `/tmp/project`, start TUI in `/tmp/project`, `cd` to `/tmp/project/sub` in the shell, verify disconnect restores to `/tmp/project` (not `/tmp/project/sub`)

## Risk

- Low: only adds a new field to `SessionState` and changes one line in disconnect handler. No protocol changes, no file format changes.
