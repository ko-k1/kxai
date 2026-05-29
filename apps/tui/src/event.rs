use crossterm::event::{KeyEvent, KeyEventKind, MouseEvent};

use crate::app::App;
use crate::model::Mode;
use crate::update;

/// Handle a key event. Returns `true` if the app should quit.
pub fn handle_key(key: KeyEvent, app: &mut App) -> bool {
    if key.kind == KeyEventKind::Release {
        return false;
    }
    match app.mode {
        Mode::Submit => update::submit::on_key(app, &key),
        Mode::Chat => update::chat::on_key(app, &key),
        _ => update::tasks::on_key(app, &key),
    }
}

/// Handle a mouse event.
pub fn handle_mouse(ev: MouseEvent, app: &mut App) {
    match app.mode {
        Mode::Chat => update::chat::on_mouse(app, &ev),
        _ => update::tasks::on_mouse(app, &ev),
    }
}
