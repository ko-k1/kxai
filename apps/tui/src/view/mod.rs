pub mod chat;
mod connection;
pub mod status_bar;
pub mod submit;
pub mod tasks;
pub mod theme;

use ratatui::{
    Frame,
    layout::{Constraint, Direction, Layout, Rect},
};

use crate::app::App;
use crate::model::Mode;

pub fn draw(f: &mut Frame, app: &mut App) {
    let area = f.area();

    let chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints([Constraint::Min(1), Constraint::Length(2)])
        .split(area);

    draw_body(f, chunks[0], app);
    self::status_bar::draw(f, chunks[1], app);
}

fn draw_body(f: &mut Frame, area: Rect, app: &mut App) {
    if !app.connected && app.mode != Mode::Chat {
        if app.mode == Mode::ManualConnect {
            self::connection::draw_manual_connect(f, area, app);
        } else {
            self::connection::draw_disconnected(f, area);
        }
        return;
    }

    match &app.mode {
        Mode::TaskList => self::tasks::draw_task_list(f, area, app),
        Mode::TaskDetail(_) => self::tasks::draw_task_detail(f, area, app),
        Mode::Graph(_) => self::tasks::draw_graph(f, area, app),
        Mode::Submit => self::submit::draw(f, area, app),
        Mode::Chat => self::chat::draw(f, area, app),
        Mode::ManualConnect => self::connection::draw_manual_connect(f, area, app),
    }
}

fn centered_rect(r: Rect, percent_x: u16, percent_y: u16) -> Rect {
    let popup = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Length((100 - percent_y) / 2 * r.height / 100),
            Constraint::Min(1),
            Constraint::Length((100 - percent_y) / 2 * r.height / 100),
        ])
        .split(r);

    Layout::default()
        .direction(Direction::Horizontal)
        .constraints([
            Constraint::Length((100 - percent_x) / 2 * r.width / 100),
            Constraint::Min(1),
            Constraint::Length((100 - percent_x) / 2 * r.width / 100),
        ])
        .split(popup[1])[1]
}
