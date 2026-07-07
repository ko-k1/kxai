use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

#[derive(Debug, Eq, PartialEq)]
pub enum ShellKeyAction {
    Hide,
    Send(Vec<u8>),
    Ignore,
}
pub fn key_event_to_shell_action(key: &KeyEvent) -> ShellKeyAction {
    if matches!(key.code, KeyCode::Char('x' | 'X')) && key.modifiers.contains(KeyModifiers::CONTROL)
    {
        return ShellKeyAction::Hide;
    }

    let bytes = match key.code {
        KeyCode::Char(ch) => char_key_bytes(ch, key.modifiers),
        #[cfg(unix)]
        KeyCode::Enter => vec![b'\n'],
        #[cfg(windows)]
        KeyCode::Enter => vec![b'\r', b'\n'],
        KeyCode::Backspace => vec![8],
        KeyCode::Left => vec![27, 91, 68],
        KeyCode::Right => vec![27, 91, 67],
        KeyCode::Up => vec![27, 91, 65],
        KeyCode::Down => vec![27, 91, 66],
        KeyCode::Tab => vec![9],
        KeyCode::BackTab => vec![27, 91, 90],
        KeyCode::Home => vec![27, 91, 72],
        KeyCode::End => vec![27, 91, 70],
        KeyCode::PageUp => vec![27, 91, 53, 126],
        KeyCode::PageDown => vec![27, 91, 54, 126],
        KeyCode::Delete => vec![27, 91, 51, 126],
        KeyCode::Insert => vec![27, 91, 50, 126],
        KeyCode::Esc => vec![27],
        _ => return ShellKeyAction::Ignore,
    };

    ShellKeyAction::Send(bytes)
}

fn char_key_bytes(ch: char, modifiers: KeyModifiers) -> Vec<u8> {
    if modifiers.contains(KeyModifiers::CONTROL)
        && let Some(byte) = control_byte_for(ch)
    {
        return vec![byte];
    }

    let mut bytes = Vec::new();
    if modifiers.contains(KeyModifiers::ALT) {
        bytes.push(27);
    }
    let mut encoded = [0u8; 4];
    bytes.extend_from_slice(ch.encode_utf8(&mut encoded).as_bytes());
    bytes
}

fn control_byte_for(ch: char) -> Option<u8> {
    let upper = ch.to_ascii_uppercase();
    match upper {
        '2' | '@' | ' ' => Some(0),
        '3' | '[' => Some(27),
        '4' | '\\' => Some(28),
        '5' | ']' => Some(29),
        '6' | '^' => Some(30),
        '7' | '-' | '_' => Some(31),
        'A'..='Z' => Some(upper as u8 - b'@'),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn ctrl_x_hides_shell() {
        let key = KeyEvent::new(KeyCode::Char('x'), KeyModifiers::CONTROL);
        assert_eq!(key_event_to_shell_action(&key), ShellKeyAction::Hide);
    }

    #[test]
    fn encodes_common_shell_keys() {
        assert_eq!(
            key_event_to_shell_action(&KeyEvent::new(KeyCode::Char('c'), KeyModifiers::CONTROL)),
            ShellKeyAction::Send(vec![3])
        );
        assert_eq!(
            key_event_to_shell_action(&KeyEvent::new(KeyCode::Left, KeyModifiers::NONE)),
            ShellKeyAction::Send(vec![27, 91, 68])
        );
        assert_eq!(
            key_event_to_shell_action(&KeyEvent::new(KeyCode::Char('$'), KeyModifiers::SHIFT)),
            ShellKeyAction::Send(b"$".to_vec())
        );
    }
}
