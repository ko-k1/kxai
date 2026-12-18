pub mod chat;
mod connection;
pub(crate) mod fade;
pub(crate) mod row_fade;
pub mod status_bar;
pub mod tasks;

use ratatui::{
    Frame,
    layout::{Constraint, Direction, Layout, Rect},
    style::Style,
    widgets::Block,
};

use crate::app::App;
use crate::model::Mode;
use crate::theme;

pub fn draw(f: &mut Frame, app: &mut App) {
    // Only panes drawn this frame may keep frames coming for pending
    // highlights; a hidden tab or another view must not.
    for pane in app.render.chat_panes.values_mut() {
        pane.highlight_pending = false;
    }
    if app.is_starting() {
        return;
    }
    let frame = app.render.fades.begin_frame();

    let area = f.area();
    let theme = theme::theme();
    f.render_widget(
        Block::default().style(Style::default().fg(theme.text).bg(theme.background)),
        area,
    );

    let chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Min(1),
            Constraint::Length(self::status_bar::height(app)),
        ])
        .split(area);

    draw_body(f, chunks[0], app);
    self::status_bar::draw(f, chunks[1], app);
    let mut preferences = std::mem::take(&mut app.render.fades.preferences);
    let bound = app.overlay.preferences_open.then_some(chunks[0]);
    self::fade::fade_layer(f, &mut preferences, frame, bound, true, |f| {
        self::status_bar::draw_preferences(f, chunks[0], app);
    });
    app.render.fades.preferences = preferences;

    if frame == 0 {
        // WHY: a frame kept from before the clock stopped would cross-fade
        // into whatever changed meanwhile once it runs again.
        app.render.fades.screen = Default::default();
    } else {
        let scene = scene_key(app);
        self::fade::screen_fade(f.buffer_mut(), &mut app.render.fades.screen, scene);
    }
}

/// What the screen shows, so a change of it cross-fades the frame.
fn scene_key(app: &App) -> crate::app::fade::SceneKey {
    let chat = app.chat_model();
    let on_chat = app.mode == Mode::Chat;
    let areas = &app.render.chat_workspace.ide_areas;
    crate::app::fade::SceneKey {
        mode: app.mode,
        disconnected: !app.connection.connected && app.mode != Mode::Chat,
        tab: app
            .chat_workspace()
            .map(|workspace| workspace.focused_tab_id()),
        session: app
            .chat_workspace()
            .and_then(|workspace| workspace.focused_tab())
            .and_then(|tab| tab.session_id),
        agent: chat.and_then(|chat| chat.viewed_agent.as_ref().map(|agent| agent.id.clone())),
        welcome: chat.is_some_and(self::chat::should_show_new_session_page),
        // As drawn: a window too narrow for the sidebar hides it.
        sidebar: on_chat && areas.sidebar.is_some(),
        shell: on_chat && areas.terminal.is_some(),
    }
}

fn draw_body(f: &mut Frame, area: Rect, app: &mut App) {
    if !app.connection.connected && app.mode != Mode::Chat {
        if app.mode == Mode::ManualConnect {
            self::connection::draw_manual_connect(f, area, app);
        } else {
            self::connection::draw_disconnected(f, area, app);
        }
        return;
    }

    match &app.mode {
        Mode::TaskList => self::tasks::draw_task_list(f, area, app),
        Mode::TaskDetail(_) => self::tasks::draw_task_detail(f, area, app),
        Mode::Graph(_) => self::tasks::draw_graph(f, area, app),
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

#[cfg(test)]
mod tests {
    use ratatui::{Terminal, backend::TestBackend};

    use super::*;

    /// A remote daemon is not started here: the screen names it and says what
    /// to check, never to start `kotelid` (I-048 S3).
    #[tokio::test]
    async fn disconnected_screen_for_a_remote_names_it_and_its_advice() {
        let mut app = App::new_disconnected();
        app.use_remote(Some("home".into()));
        app.mode = Mode::TaskList;
        let mut terminal = Terminal::new(TestBackend::new(120, 24)).unwrap();
        terminal.draw(|frame| draw(frame, &mut app)).unwrap();
        let buffer = terminal.backend().buffer();
        let mut text = String::new();
        for y in 0..24 {
            for x in 0..120 {
                text.push_str(buffer[(x, y)].symbol());
            }
        }

        assert!(text.contains("Not connected to the daemon"), "{text}");
        assert!(text.contains("can't reach remote daemon `home`"), "{text}");
        assert!(
            text.contains("Check that remote daemon `home` runs"),
            "{text}"
        );
        assert!(!text.contains("$ kotelid"), "{text}");
    }

    /// I-101 M3: a daemon that answered and refused this TUI is named as
    /// refusing it, with how to get a token, never as one to start; at
    /// 80x24 and wide, the keys stay on screen.
    #[tokio::test]
    async fn disconnected_screen_names_a_daemon_that_refused_this_client() {
        for (width, height) in [(80, 24), (160, 40)] {
            let mut app = App::new_disconnected();
            app.mode = Mode::TaskList;
            app.connection.refused = Some(koteli_protocol::wording::daemon_refused(
                None,
                "127.0.0.1:42137",
                "authentication required: send `authenticate` first with the token in \
                 ~/.koteli/auth/<port>.token (clients older than this daemon cannot; upgrade \
                 them)",
            ));
            let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
            let frame = terminal.draw(|frame| draw(frame, &mut app)).unwrap();
            let mut rows = Vec::new();
            for y in 0..height {
                let mut row = String::new();
                for x in 0..width {
                    row.push_str(frame.buffer[(x, y)].symbol());
                }
                rows.push(row);
            }
            // WHY joined: the sentence wraps across the box's rows.
            let text = rows
                .iter()
                .map(|row| row.trim_matches(|c: char| c == ' ' || c == '│'))
                .collect::<Vec<_>>()
                .join(" ")
                .split_whitespace()
                .collect::<Vec<_>>()
                .join(" ");

            assert!(
                text.contains("A daemon answered at 127.0.0.1:42137 but refused this client:"),
                "{width}x{height}: {text}"
            );
            assert!(
                text.contains("`koteli-cli pair` there, then `koteli-cli remote add` here)"),
                "{width}x{height}: {text}"
            );
            assert!(
                !text.contains("can't reach kotelid"),
                "{width}x{height}: {text}"
            );
            assert!(!text.contains("$ kotelid"), "{width}x{height}: {text}");
            assert!(text.contains("retry now"), "{width}x{height}: {text}");
            assert!(text.contains("open chat"), "{width}x{height}: {text}");
        }
    }

    #[tokio::test]
    async fn disconnected_screen_explains_reconnect_and_only_shows_valid_actions() {
        let mut app = App::new_disconnected();
        // WHY: disconnected screen only applies outside chat (chat is offline-capable).
        app.mode = Mode::TaskList;
        let mut terminal = Terminal::new(TestBackend::new(80, 24)).unwrap();
        terminal.draw(|frame| draw(frame, &mut app)).unwrap();

        let rendered = |terminal: &Terminal<TestBackend>| {
            let buffer = terminal.backend().buffer();
            let mut text = String::new();
            for y in 0..24 {
                for x in 0..80 {
                    text.push_str(buffer[(x, y)].symbol());
                }
            }
            text
        };

        let text = rendered(&terminal);
        assert!(text.contains("Not connected to the daemon"));
        assert!(text.contains("reconnect is automatic"));
        assert!(text.contains("connection options"));
        assert!(!text.contains("Reconnecting"));
        assert!(!text.contains("Waiting"));
        assert!(!text.contains("Tasks:"));
        assert!(!text.contains("[j/k] nav"));

        app.retry_connect_with_port(1);
        terminal
            .draw(|frame| {
                let area = frame.area();
                super::connection::draw_disconnected(frame, area, &app);
            })
            .unwrap();
        let text = rendered(&terminal);
        assert!(text.contains("Connecting…"));
        assert!(!text.contains("Not connected to the daemon"));
    }
}
