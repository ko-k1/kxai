# I-067 S1 — the journal lock held for a moment by a fork (plan)

Status: done — agreed 2026-11-28; built (T-293).

## Root cause

`take_lock` (`crates/infrastructure/src/event_journal.rs`) holds `journal.lock` with `File::try_lock` (an `flock` on Linux). A child process forked from the same process (a test spawning `git` or `cargo`, the daemon spawning a check) inherits the descriptor until its `exec` closes it (`O_CLOEXEC`), so for that moment the lock is still held after the journal's `close` dropped its own `File`. A daemon reopened in the same process at that moment fails with `Locked { holder: "pid <this process>" }` — the gate's one failure of `a_conversation_survives_a_daemon_restart` (2026-11-27), whose holder was the test process itself.

## Behavior

`take_lock` retries `try_lock` every 50 ms for up to 2 s when the lock file names this process as its holder; a lock held by another process (another pid, or none written) fails at once as now, so a second daemon on the same project is still refused immediately.

## Files

`crates/infrastructure/src/event_journal.rs` (and its tests); `dev/` trackers; `CHANGELOG.md` (Fixed).

## Tests (each seen failing first)

A lock taken and recorded by this process, duplicated (`try_clone`, standing in for a fork's inherited descriptor) and released 300 ms later on another thread, is taken by `take_lock` (it fails without the retry); a lock file naming another pid fails at once (well under the retry window).
