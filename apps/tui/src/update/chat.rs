use crate::app::App;
use crate::model::Mode;

pub fn on_key(app: &mut App, key: &crossterm::event::KeyEvent) -> bool {
    use crossterm::event::KeyCode;
    let chat = match app.chat_model.as_mut() {
        Some(c) => c,
        None => {
            app.mode = Mode::TaskList;
            return false;
        }
    };

    match key.code {
        KeyCode::Esc => {
            app.mode = Mode::TaskList;
            false
        }
        KeyCode::Enter => {
            use crossterm::event::KeyModifiers;
            if key.modifiers.intersects(KeyModifiers::SHIFT | KeyModifiers::ALT | KeyModifiers::CONTROL) {
                chat.input.push('\n');
                false
            } else {
                chat.send();
                chat.should_exit
            }
        }
        KeyCode::Backspace => {
            chat.input.pop();
            false
        }
        KeyCode::Up => {
            chat.history_up();
            false
        }
        KeyCode::Down => {
            chat.history_down();
            false
        }
        KeyCode::PageUp => {
            chat.scroll_up();
            false
        }
        KeyCode::PageDown => {
            chat.scroll_down();
            false
        }
        KeyCode::Char(c) => {
            chat.input.push(c);
            false
        }
        _ => false,
    }
}

pub fn on_mouse(app: &mut App, kind: crossterm::event::MouseEventKind) {
    use crossterm::event::MouseEventKind;
    let chat = match app.chat_model.as_mut() {
        Some(c) => c,
        None => return,
    };
    match kind {
        MouseEventKind::ScrollUp => chat.scroll_up(),
        MouseEventKind::ScrollDown => chat.scroll_down(),
        _ => {}
    }
}
