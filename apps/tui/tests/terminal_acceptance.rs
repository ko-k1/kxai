#![cfg(windows)]

#[path = "support/terminal_harness.rs"]
mod terminal_harness;

#[test]
#[ignore = "interactive Phase 10 terminal acceptance harness"]
fn disconnected_chat_theme_resize_and_terminal_restoration() {
    terminal_harness::disconnected_chat_theme_resize_and_terminal_restoration();
}

#[test]
#[ignore = "interactive Phase 10 terminal acceptance harness"]
fn daemon_tasks_chat_sessions_compaction_shell_and_reconnect() {
    terminal_harness::daemon_tasks_chat_sessions_compaction_shell_and_reconnect();
}

#[test]
#[ignore = "interactive Phase 10 terminal acceptance harness"]
fn controlled_provider_cancellation_confirmation_and_interrupt() {
    terminal_harness::controlled_provider_cancellation_confirmation_and_interrupt();
}
