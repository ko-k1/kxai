//! Keys while the sidebar has focus.

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

use crate::app::App;
use crate::model::sidebar::{SidebarKey, SidebarTab};

/// Decode a terminal key for the sidebar; `None` for keys it ignores.
fn sidebar_key(key: &KeyEvent) -> Option<SidebarKey> {
    if key
        .modifiers
        .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT | KeyModifiers::SUPER)
    {
        return None;
    }
    Some(match key.code {
        KeyCode::Up | KeyCode::Char('k') => SidebarKey::Up,
        KeyCode::Down | KeyCode::Char('j') => SidebarKey::Down,
        KeyCode::PageUp => SidebarKey::PageUp,
        KeyCode::PageDown => SidebarKey::PageDown,
        KeyCode::Home | KeyCode::Char('g') => SidebarKey::Home,
        KeyCode::End | KeyCode::Char('G') => SidebarKey::End,
        KeyCode::Left | KeyCode::Char('h') => SidebarKey::Left,
        KeyCode::Right | KeyCode::Char('l') => SidebarKey::Right,
        KeyCode::Enter => SidebarKey::Enter,
        KeyCode::Tab => SidebarKey::NextTab,
        KeyCode::BackTab => SidebarKey::PreviousTab,
        KeyCode::Char(digit @ '1'..='9') => {
            let index = digit as usize - '1' as usize;
            SidebarKey::Tab(*SidebarTab::ALL.get(index)?)
        }
        KeyCode::Char('r') => SidebarKey::Refresh,
        KeyCode::Esc => SidebarKey::Back,
        _ => return None,
    })
}

/// Handle `key` for the focused sidebar. Every key is consumed so typing
/// never leaks into the hidden composer; returns the "quit" flag `false`.
pub(super) fn on_key(app: &mut App, key: &KeyEvent) -> bool {
    if let Some(key) = sidebar_key(key) {
        let action = app.sidebar.model.on_key(key);
        app.run_sidebar_action(action);
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_decode_to_sidebar_moves() {
        let plain = |code| KeyEvent::new(code, KeyModifiers::NONE);
        assert_eq!(
            sidebar_key(&plain(KeyCode::Char('j'))),
            Some(SidebarKey::Down)
        );
        assert_eq!(sidebar_key(&plain(KeyCode::Tab)), Some(SidebarKey::NextTab));
        assert_eq!(
            sidebar_key(&plain(KeyCode::Char('2'))),
            Some(SidebarKey::Tab(SidebarTab::Changes))
        );
        assert_eq!(sidebar_key(&plain(KeyCode::Char('9'))), None);
        assert_eq!(
            sidebar_key(&KeyEvent::new(KeyCode::Char('j'), KeyModifiers::CONTROL)),
            None
        );
    }
}
