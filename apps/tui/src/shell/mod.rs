mod command;
mod keys;
mod terminal;

pub use self::keys::{ShellKeyAction, key_event_to_shell_action};
pub use self::terminal::{ShellRenderSnapshot, ShellSession};

pub fn prepare_render_snapshot(
    sessions: &mut std::collections::HashMap<uuid::Uuid, ShellSession>,
    session_id: uuid::Uuid,
    cols: u16,
    rows: u16,
) -> Option<ShellRenderSnapshot> {
    sessions
        .get_mut(&session_id)
        .map(|session| session.render_snapshot(cols, rows))
}
