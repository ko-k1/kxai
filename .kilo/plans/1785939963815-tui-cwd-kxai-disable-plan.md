# Fix: Permanently disable TUI creating `.kxai` in CWD and wire to daemon `.kxai`

## Problem

The TUI client creates `.kxai` directories in the current working directory (CWD) in multiple code paths:

1. `user_session_kxai_dir()` creates a nested `.kxai` at `~/.local/state/kxai/tui/.kxai` — a hidden `.kxai` directory separate from the daemon's project-root `.kxai`
2. `handle_daemon_disconnect()` does NOT rebind the session store back to `user_session_kxai_dir()` — after disconnect, the session store still points to the daemon's `.kxai` in CWD
3. `resolve_session_kxai_dir()` returns `daemon_project_root/.kxai` when connected, or `user_session_kxai_dir()` when disconnected — both create `.kxai` directories

The user wants `.kxai` creation permanently disabled in CWD and the session store wired exclusively to the daemon's `.kxai`.

## Root Cause Analysis

### `user_session_kxai_dir()` creates a nested `.kxai`

`apps/tui/src/app/config.rs:203-224` — `user_session_kxai_dir()` creates a path like `~/.local/state/kxai/tui/.kxai`. This is a separate `.kxai` from the daemon's project-root `.kxai`. The disconnected session store uses this path.

### `handle_daemon_disconnect()` does not rebind session store

`apps/tui/src/app/connection.rs:126-135` — After disconnect, `session.current_dir` is reset to CWD, but the session store is NOT rebound back to `user_session_kxai_dir()`. The session store still points to the daemon's `.kxai` directory.

### `resolve_session_kxai_dir()` always creates `.kxai` directories

`apps/tui/src/app/config.rs:184-188` — Whether connected or disconnected, this function always resolves to a path ending in `.kxai`. The TUI never avoids creating `.kxai` directories.

## Fix Plan

### Step 1: Rebind session store on disconnect

**`apps/tui/src/app/connection.rs`** — In `handle_daemon_disconnect()`:
- After resetting `session.current_dir` to CWD, call `self.rebind_session_store_to_daemon()` which will resolve to `user_session_kxai_dir()` since `self.connection.daemon.get_project_root()` returns `None` for a disconnected daemon.

This ensures the session store is properly rebound when disconnecting, so the TUI doesn't keep using the daemon's `.kxai` after disconnect.

### Step 2: Rename `user_session_kxai_dir()` to avoid `.kxai` naming

**`apps/tui/src/app/config.rs`** — Rename `user_session_kxai_dir()` to `user_session_store_dir()` and change the path from `.kxai` to `sessions`:
- Old: `~/.local/state/kxai/tui/.kxai`
- New: `~/.local/state/kxai/tui/sessions`

This permanently disables the creation of a `.kxai` directory in the user's state directory. The directory is no longer hidden (no leading dot) and no longer uses the `.kxai` name.

Update all callers:
- `resolve_session_kxai_dir()` — update the `None` branch to use the new function name
- `apps/tui/src/app/mod.rs:48` — update the call in `App::new_disconnected()`
- Test code that references the old path

### Step 3: Update `resolve_session_kxai_dir()` to use the new function name

**`apps/tui/src/app/config.rs`** — Update the `unwrap_or_else` branch in `resolve_session_kxai_dir()` to call `user_session_store_dir()` instead of `user_session_kxai_dir()`.

### Step 4: Update `SessionStore` test code

**`apps/tui/src/session/index.rs`** — Update test code that uses `.kxai` in paths to use the new `sessions` directory name where appropriate.

### Step 5: Update `resolve_session_kxai_dir` test

**`apps/tui/src/app/config.rs`** — Update the test `connected_sessions_use_the_daemon_config_directory` if needed (this test uses `root.join(".kxai")` which is for the daemon's `.kxai`, not the user session store — should remain unchanged).

## Approach for `handle_daemon_disconnect()` rebinding

The `rebind_session_store_to_daemon()` function already handles the disconnected case correctly:

```rust
pub(super) fn rebind_session_store_to_daemon(&mut self) {
    let kxai_dir = resolve_session_kxai_dir(self.connection.daemon.get_project_root());
    if self.session.store.kxai_dir() == kxai_dir.as_path() {
        return;
    }
    self.session.store = SessionStore::from_kxai_dir(&kxai_dir);
    ...
}
```

When `daemon.get_project_root()` returns `None` (disconnected), `resolve_session_kxai_dir(None)` returns `user_session_store_dir()`. So calling `rebind_session_store_to_daemon()` in `handle_daemon_disconnect()` will properly rebind the session store to the user's session directory.

## Validation

- `cargo test -p kxai-tui` — all 308 tests should pass
- `cargo check -p kxai-tui` — compilation should succeed
- Manual: start daemon in `/tmp/project`, start TUI in `/tmp/project/sub`, verify:
  - Connected: session store is in `/tmp/project/.kxai`
  - Disconnected: session store is in `~/.local/state/kxai/tui/sessions` (not `.kxai`)
  - No `.kxai` directory is created in CWD by the TUI
- Verify `user_session_store_dir()` no longer creates `.kxai` directories

## Risk / Impact

- The `user_session_store_dir()` rename changes the on-disk path for disconnected session storage. Existing sessions stored under `~/.local/state/kxai/tui/.kxai` will not be found at the new path `~/.local/state/kxai/tui/sessions`. This is a migration concern — existing sessions will be lost on upgrade.
- The `rebind_session_store_to_daemon()` call in `handle_daemon_disconnect()` is a new behavior — previously the session store was NOT rebound on disconnect. This means sessions created while connected will be accessible from the new session store path after disconnect.
- Low risk: The fix only changes which directory is used for session storage. No new files are created, no protocol changes are needed.