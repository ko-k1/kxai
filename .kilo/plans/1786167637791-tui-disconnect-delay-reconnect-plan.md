# Fix: TUI disconnect should delay reconnect so terminal_dir is visible

## Problem

After daemon disconnect, `session.current_dir` is correctly set to `terminal_dir` (the terminal's original opening directory). However, the user still sees the daemon's project root in the status bar and other `current_dir` consumers. The disconnect state with `terminal_dir` is never perceptible.

## Root Cause Analysis

### The `terminal_dir` fix from the previous plan is correct but incomplete

The previous plan (1785983392077) added `terminal_dir` to `SessionState` and made `handle_daemon_disconnect()` restore `current_dir` to `terminal_dir`. This part works correctly at the code level. However, `handle_daemon_disconnect()` also calls `self.start_connection(DaemonHandle::connect())`, which **immediately** begins an async reconnection.

### Execution flow trace

Here is the exact sequence of events when a daemon disconnect is detected:

**Tick N — `maintenance_tick()` in `update/mod.rs:10-46`:**

```rust
// 1. Poll existing connection (line 16)
app.poll_connection();

// 2. Poll daemon events (lines 17-24)
let daemon_poll = app.connection.daemon.poll_events(...);

// 3. Detect disconnect (lines 25-27)
if app.connection.connected && daemon_poll.disconnected {
    app.handle_daemon_disconnect();  // ← current_dir set to terminal_dir here
}

// 4. Auto-reconnect (line 28)
app.auto_reconnect();  // ← SKIPPED because is_connecting() is true
```

**Inside `handle_daemon_disconnect()` (`app/connection.rs:126-133`):**

```rust
self.connection.connected = false;
self.connection.chat_daemon_endpoint.clear();
self.connection.daemon = DaemonHandle::disconnected();
self.session.current_dir = self.session.terminal_dir.clone();  // ← CORRECT
self.rebind_session_store_to_daemon();
self.start_connection(DaemonHandle::connect());  // ← PROBLEM: immediate reconnect
```

`start_connection()` spawns an async task that calls `DaemonHandle::connect()`. For a local daemon, this can complete in 1-2 frames (~16-32ms).

**Back in `maintenance_tick()`:**

```rust
app.auto_reconnect();
```

`auto_reconnect()` checks three conditions:
```rust
if !self.connection.connected   // true
    && !self.is_connecting()    // FALSE — start_connection() just set result_rx = Some(...)
    && self.connection.daemon.reconnect_due()  // not reached
```

Because `is_connecting()` is true, `auto_reconnect()` does nothing. The 1-second `RECONNECT_INTERVAL` backoff is completely bypassed.

**Tick N+1 (~100ms later) — `poll_connection()` processes the result:**

If the daemon is local, the async `DaemonHandle::connect()` has likely already completed. `poll_connection()` receives the result and calls:

```rust
self.apply_daemon_connection(daemon, tasks)
```

**Inside `apply_daemon_connection()` (`app/connection.rs:15-42`):**

```rust
self.connection.daemon = daemon;
if let Some(project_root) = self.connection.daemon.get_project_root() {
    self.session.current_dir = project_root.to_string();  // ← OVERWRITES terminal_dir!
}
self.connection.connected = true;
```

### Why the disconnect state is invisible

1. `current_dir` is set to `terminal_dir` at disconnect time
2. An immediate reconnect is started
3. The reconnect completes in ~16-32ms for a local daemon
4. `apply_daemon_connection()` sets `current_dir` back to the daemon's project root
5. The TUI render loop runs at ~60fps (~16ms per frame), but the state change happens between frames
6. The user never sees the `terminal_dir` state — the status bar and all `current_dir` consumers always show the daemon's directory

### The `auto_reconnect()` backoff exists but is bypassed

The `auto_reconnect()` function has a 1-second backoff designed to prevent rapid reconnection:

```rust
// daemon/events.rs:119-125
pub fn reconnect_due(&mut self) -> bool {
    if self.client.is_some() || self.last_refresh.elapsed() < RECONNECT_INTERVAL {
        return false;
    }
    self.last_refresh = Instant::now();
    true
}
```

`RECONNECT_INTERVAL` is 1 second (`daemon/events.rs:11`). But this backoff is never reached because `handle_daemon_disconnect()` starts the connection directly, making `is_connecting()` true and preventing `auto_reconnect()` from running.

## Fix Plan

### Step 1: Remove immediate reconnect from `handle_daemon_disconnect()`

**File:** `apps/tui/src/app/connection.rs:126-133`

Remove `self.start_connection(DaemonHandle::connect())` from `handle_daemon_disconnect()`. The function should only reset state:

```rust
pub fn handle_daemon_disconnect(&mut self) {
    self.connection.connected = false;
    self.connection.chat_daemon_endpoint.clear();
    self.connection.daemon = DaemonHandle::disconnected();
    self.session.current_dir = self.session.terminal_dir.clone();
    self.rebind_session_store_to_daemon();
}
```

This allows the disconnect state (`current_dir = terminal_dir`) to be visible to the user.

### Step 2: Verify `auto_reconnect()` handles reconnection with backoff

`auto_reconnect()` is already called in `maintenance_tick()` right after `handle_daemon_disconnect()`:

```rust
if app.connection.connected && daemon_poll.disconnected {
    app.handle_daemon_disconnect();
}
app.auto_reconnect();
```

After the fix:
1. `handle_daemon_disconnect()` sets `daemon = DaemonHandle::disconnected()` with `last_refresh = Instant::now()`
2. `auto_reconnect()` checks `reconnect_due()`:
   - `client.is_some()` → false
   - `last_refresh.elapsed() < RECONNECT_INTERVAL` → true (just set)
   - Returns false
3. For the next ~1 second, `auto_reconnect()` continues to return false
4. After ~1 second, `reconnect_due()` returns true, and `auto_reconnect()` calls `start_connection(DaemonHandle::connect())`
5. Reconnect proceeds normally

This ensures `current_dir` stays at `terminal_dir` for at least 1 second after disconnect.

### Step 3: Update existing test

**File:** `apps/tui/src/app/connection.rs:199-212`

The test `daemon_disconnect_starts_reconnect` asserts `app.is_connecting()` which will no longer be true after `handle_daemon_disconnect()` (since we removed `start_connection()`). Update the test to reflect the new behavior:

```rust
#[tokio::test]
async fn daemon_disconnect_restores_terminal_dir() {
    let mut app = App::new_disconnected();
    app.connection.connected = true;
    app.connection.initial = false;

    app.handle_daemon_disconnect();

    assert!(!app.connection.connected);
    assert!(!app.is_connecting());
    assert!(!app.is_user_connecting());
    assert!(!app.is_starting());
    assert!(app.connection.chat_daemon_endpoint.current().is_none());
    assert_eq!(app.session.current_dir, app.session.terminal_dir);
}
```

### Step 4: Add test for `auto_reconnect()` backoff behavior

**File:** `apps/tui/src/app/connection.rs` (new test)

Add a test that verifies `auto_reconnect()` does not start a connection immediately after disconnect, but does start one after the backoff period:

```rust
#[tokio::test]
async fn auto_reconnect_respects_backoff_after_disconnect() {
    let mut app = App::new_disconnected();
    app.connection.connected = true;
    app.connection.initial = false;

    app.handle_daemon_disconnect();

    // Immediately after disconnect, auto_reconnect should not start a connection
    assert!(!app.is_connecting());
    assert_eq!(app.session.current_dir, app.session.terminal_dir);

    // Simulate the backoff period elapsing
    app.connection.daemon.last_refresh = Instant::now() - Duration::from_secs(2);

    // Now auto_reconnect should start a connection
    app.auto_reconnect();
    assert!(app.is_connecting());
}
```

Note: This test requires importing `std::time::Duration` and `Instant` if not already available.

### Step 5: Verify no other code relies on immediate reconnect

Search for any code that depends on `handle_daemon_disconnect()` starting a connection. The only callers are:
- `maintenance_tick()` in `update/mod.rs:26` — already followed by `auto_reconnect()`
- The test `daemon_disconnect_starts_reconnect` — will be updated

No other callers exist.

## Validation

- `cargo check -p kxai-tui` — compiles cleanly
- `cargo test -p kxai-tui` — all tests pass (including updated and new tests)
- `cargo clippy -p kxai-tui` — no new warnings

## Risk

- Low: only removes one line from `handle_daemon_disconnect()` and updates tests
- The `auto_reconnect()` backoff already existed and was designed for exactly this purpose
- No protocol changes, no file format changes
- User-visible behavior change: disconnect state is now visible for ~1 second before reconnect

## Files Changed

1. `apps/tui/src/app/connection.rs` — remove `start_connection()` from `handle_daemon_disconnect()`, update existing test, add new test
2. No other files need changes
