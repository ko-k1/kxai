use std::io::{self, BufWriter, IsTerminal};
use std::time::{Duration, Instant};

use crossterm::event::Event;
use ratatui::{
    Terminal,
    backend::{Backend, CrosstermBackend},
};

use crate::app::{App, SynchronizedOutputMode};
use crate::event::{handle_key, handle_mouse, handle_paste};

mod backdrop;
mod schedule;
#[cfg(test)]
pub(crate) mod terminal_model;
mod terminal_session;
pub(crate) mod width_guard;

use self::schedule::{FrameSchedule, RenderMetrics, read_event_batch};
use self::terminal_session::{
    SessionEvent, SystemTerminalControl, TerminalControl, TerminalSession, session_event,
    with_terminal_session,
};
use self::width_guard::WidthGuardBackend;

const DIAGNOSTIC_LOG_INTERVAL: Duration = Duration::from_secs(5);
const TERMINAL_BUFFER_CAPACITY: usize = 64 * 1024;

/// What a run in a terminal without the kitty keyboard protocol is told.
const LEGACY_KEYS_NOTICE: &str = "This terminal sends Shift+Enter as Enter: Alt+Enter adds a line. \
Turn on its kitty keyboard protocol for Shift+Enter (WezTerm: enable_kitty_keyboard = true).";

/// Tell the user once per run that Shift+Enter will send, not add a line.
///
/// WHY: such a terminal sends Shift+Enter, Ctrl+Enter, and Enter as one
/// byte, so the draft goes out where a new line was meant, with no sign of
/// why; the notice names the key that works and the setting that fixes it.
fn announce_legacy_keys(app: &mut App, legacy: bool) {
    if legacy && let Some(chat) = app.chat_model_mut() {
        chat.notify_info(LEGACY_KEYS_NOTICE);
    }
}

type BufferedTerminal = Terminal<WidthGuardBackend<CrosstermBackend<BufWriter<io::Stdout>>>>;

/// Wipe the screen and force the next draw to repaint every cell.
///
/// WHY: `Terminal::clear` saves and restores the cursor with a
/// cursor-position query (`ESC [6n`) and blocks on the reply. It runs inside
/// the synchronized-output frame, where terminals such as WezTerm hold every
/// byte until the frame ends, so the reply never arrives and startup fails
/// with "The cursor position could not be read". For the fullscreen viewport
/// `resize` clears the same screen and back buffer without that round trip,
/// and each frame positions the cursor itself, so nothing needs restoring.
fn reset_screen<B: Backend>(terminal: &mut Terminal<B>) -> Result<(), B::Error> {
    let area = terminal.size()?.into();
    terminal.resize(area)
}

pub fn run(app: &mut App) -> anyhow::Result<()> {
    crate::markdown::prewarm_highlighting();
    with_terminal_session(SystemTerminalControl, |session| {
        let writer = BufWriter::with_capacity(TERMINAL_BUFFER_CAPACITY, io::stdout());
        let backend = WidthGuardBackend::new(CrosstermBackend::new(writer));
        let mut terminal = Terminal::new(backend)?;
        run_loop(&mut terminal, app, session)
    })
}

fn run_loop<C: TerminalControl>(
    terminal: &mut BufferedTerminal,
    app: &mut App,
    session: &mut TerminalSession<C>,
) -> anyhow::Result<()> {
    let started = Instant::now();
    let mut schedule = FrameSchedule::new(started, app.render.preferences.fps);
    let mut metrics = RenderMetrics::new(started);
    let mut preferences_generation = app.render.preferences_generation;
    let mut focused = true;
    let mut clear_pending = true;
    let mut last_animation_update = started;
    announce_legacy_keys(app, session.legacy_keys());

    loop {
        session.maintain_console_mode();
        let now = Instant::now();
        if preferences_generation != app.render.preferences_generation {
            preferences_generation = app.render.preferences_generation;
            schedule.reconfigure(app.render.preferences.fps, now);
        }
        if let Err(error) =
            session.set_mouse_capture(app.render.mouse.mode != crate::app::MouseMode::Off)
        {
            tracing::warn!(%error, "could not change mouse capture");
        }

        schedule.set_high_frequency(focused && crate::update::has_high_frequency_work(app), now);
        if schedule.maintenance_due(now) {
            if crate::update::maintenance_tick(app) {
                let coalesced = schedule.request_render();
                metrics.request(coalesced);
            }
            schedule.maintenance_processed(now);
        }
        if schedule.probe_due(now) {
            let elapsed = now.saturating_duration_since(last_animation_update);
            last_animation_update = now;
            if crate::update::poll_visible(app, elapsed, focused) {
                let coalesced = schedule.request_render();
                metrics.request(coalesced);
            }
            schedule.probe_processed(now);
        } else if !focused {
            last_animation_update = now;
            if crate::update::finish_motions(app) {
                let coalesced = schedule.request_render();
                metrics.request(coalesced);
            }
        }

        if crossterm::event::poll(schedule.wait_timeout(Instant::now()))? {
            let batch = read_event_batch(crossterm::event::read()?)?;
            metrics.input_batch(batch.total_events, batch.coalesced_events);
            for event in batch.events {
                match session_event(&event, focused) {
                    SessionEvent::Recapture(reason) => {
                        session.reassert_capture(reason);
                        focused = true;
                        clear_pending = true;
                        let coalesced = schedule.request_immediate_render(Instant::now());
                        metrics.request(coalesced);
                        continue;
                    }
                    SessionEvent::Ignore => continue,
                    SessionEvent::App => {}
                }
                match event {
                    Event::Key(key) => {
                        let quit = handle_key(key, app);
                        if quit {
                            // Flush staged session state (messages, turn
                            // footers, retry sidecar) so a quit right after
                            // send/interrupt/error still reopens intact.
                            // Turns this TUI runs in the daemon keep running
                            // (ADR-0015); the rest are interrupted first so
                            // their prompts are persisted, not dropped.
                            app.sync_chat_session_for_quit();
                            return Ok(());
                        }
                    }
                    Event::Mouse(mouse) => {
                        if !handle_mouse(mouse, app) {
                            continue;
                        }
                    }
                    Event::Paste(text) => {
                        handle_paste(&text, app);
                    }
                    Event::FocusLost => {
                        focused = false;
                        schedule.set_high_frequency(false, Instant::now());
                    }
                    Event::FocusGained | Event::Resize(_, _) => {}
                }
                let coalesced = schedule.request_render();
                metrics.request(coalesced);
            }
        }

        let now = Instant::now();
        if preferences_generation != app.render.preferences_generation {
            preferences_generation = app.render.preferences_generation;
            schedule.reconfigure(app.render.preferences.fps, now);
        }
        if schedule.frame_due(now) {
            // Terminal::draw diffs the new buffer against the previous frame, so only changed
            // cells are written to the backend. The schedule prevents needless view rebuilds.
            let synchronized =
                synchronized_output_enabled(app.render.preferences.synchronized_output);
            let draw_started = Instant::now();
            // WHY focused only: this loop advances fades only while the
            // terminal has focus, so an unfocused one shows each surface
            // settled instead of starting a fade that would end at once.
            app.render.fades.live = focused;
            session.synchronized_output(synchronized, || {
                if clear_pending {
                    reset_screen(terminal)?;
                }
                terminal.draw(|f| crate::view::draw(f, app))?;
                Ok(())
            })?;
            clear_pending = false;
            // WHY: after the frame, so a sequence never splits its output.
            for sequence in std::mem::take(&mut app.render.terminal_writes) {
                if let Err(error) = session.control.write_raw(sequence.as_bytes()) {
                    tracing::warn!(%error, "terminal write failed");
                }
            }
            let completed = Instant::now();
            let missed = schedule.frame_rendered(completed);
            metrics.frame(completed.saturating_duration_since(draw_started), missed);
        }
        if let Some(request) = app.render.pager.take() {
            run_pager(session, app, request);
            clear_pending = true;
            let coalesced = schedule.request_immediate_render(Instant::now());
            metrics.request(coalesced);
        }
        metrics.log_if_due(Instant::now());
    }
}

/// Give the terminal to the pager for `/export`, and tell the pane how it
/// went.
fn run_pager<C: TerminalControl>(
    session: &mut TerminalSession<C>,
    app: &mut App,
    request: crate::app::PagerRequest,
) {
    let command = crate::export::pager_command(std::env::var("PAGER").ok().as_deref());
    let outcome = session
        .suspend(|| crate::export::page(command, &request.text))
        .unwrap_or_else(|error| Err(format!("Could not hand the terminal to the pager: {error}")));
    app.finish_pager(request.tab, outcome);
}

fn synchronized_output_enabled(mode: SynchronizedOutputMode) -> bool {
    synchronized_output_enabled_for(
        mode,
        io::stdout().is_terminal(),
        std::env::var("TERM").ok().as_deref(),
    )
}

fn synchronized_output_enabled_for(
    mode: SynchronizedOutputMode,
    is_terminal: bool,
    term: Option<&str>,
) -> bool {
    match mode {
        SynchronizedOutputMode::On => true,
        SynchronizedOutputMode::Off => false,
        SynchronizedOutputMode::Auto => is_terminal && term != Some("dumb"),
    }
}

#[cfg(test)]
mod tests {

    use super::schedule::{
        EventBatch, MAINTENANCE_INTERVAL, clamp_terminal_poll_wait, frame_interval,
    };
    use super::*;

    /// A terminal that never answers a cursor-position query, as WezTerm does
    /// while a synchronized-output frame is open.
    struct SilentCursorBackend(ratatui::backend::TestBackend);

    fn never(error: std::convert::Infallible) -> io::Error {
        match error {}
    }

    impl ratatui::backend::Backend for SilentCursorBackend {
        type Error = io::Error;

        fn draw<'a, I>(&mut self, content: I) -> io::Result<()>
        where
            I: Iterator<Item = (u16, u16, &'a ratatui::buffer::Cell)>,
        {
            self.0.draw(content).map_err(never)
        }

        fn hide_cursor(&mut self) -> io::Result<()> {
            self.0.hide_cursor().map_err(never)
        }

        fn show_cursor(&mut self) -> io::Result<()> {
            self.0.show_cursor().map_err(never)
        }

        fn get_cursor_position(&mut self) -> io::Result<ratatui::layout::Position> {
            Err(io::Error::other(
                "The cursor position could not be read within a normal duration",
            ))
        }

        fn set_cursor_position<P: Into<ratatui::layout::Position>>(
            &mut self,
            position: P,
        ) -> io::Result<()> {
            self.0.set_cursor_position(position).map_err(never)
        }

        fn clear(&mut self) -> io::Result<()> {
            self.0.clear().map_err(never)
        }

        fn clear_region(&mut self, clear_type: ratatui::backend::ClearType) -> io::Result<()> {
            self.0.clear_region(clear_type).map_err(never)
        }

        fn size(&self) -> io::Result<ratatui::layout::Size> {
            self.0.size().map_err(never)
        }

        fn window_size(&mut self) -> io::Result<ratatui::backend::WindowSize> {
            self.0.window_size().map_err(never)
        }

        fn flush(&mut self) -> io::Result<()> {
            self.0.flush().map_err(never)
        }
    }

    #[test]
    fn a_terminal_without_the_keyboard_protocol_is_told_once_how_to_add_a_line() {
        let mut app = App::new_disconnected();
        let texts = |app: &App| -> Vec<String> {
            let chat = app.chat_model().unwrap();
            chat.notifications
                .iter()
                .map(|notice| notice.text.clone())
                .collect()
        };
        let before = texts(&app);
        announce_legacy_keys(&mut app, false);
        assert_eq!(texts(&app), before);

        announce_legacy_keys(&mut app, true);
        let after = texts(&app);
        assert_eq!(after.len(), before.len() + 1);
        let text = after.last().unwrap();
        assert!(text.contains("Shift+Enter as Enter"), "{text}");
        assert!(text.contains("Alt+Enter adds a line"), "{text}");
        assert!(text.contains("enable_kitty_keyboard"), "{text}");
    }

    #[test]
    fn screen_reset_never_queries_the_cursor_and_forces_a_full_repaint() {
        let backend = SilentCursorBackend(ratatui::backend::TestBackend::new(12, 3));
        let mut terminal = Terminal::new(backend).unwrap();
        let paint = |terminal: &mut Terminal<SilentCursorBackend>| {
            terminal
                .draw(|f| f.render_widget(ratatui::widgets::Paragraph::new("hello"), f.area()))
                .map(|_| ())
        };
        paint(&mut terminal).unwrap();

        // ratatui's own clear needs the cursor reply the terminal withholds.
        assert!(terminal.clear().is_err());

        reset_screen(&mut terminal).unwrap();
        assert_eq!(
            terminal.backend().0.buffer()[(0, 0)].symbol(),
            " ",
            "reset must wipe the screen"
        );
        paint(&mut terminal).unwrap();
        assert_eq!(
            terminal.backend().0.buffer()[(0, 0)].symbol(),
            "h",
            "the next draw must repaint every cell, not diff against stale content"
        );
    }

    #[test]
    fn frame_schedule_coalesces_event_bursts_without_advancing_maintenance() {
        let start = Instant::now();
        let mut schedule = FrameSchedule::new(start, 60);

        assert!(schedule.maintenance_due(start));
        schedule.maintenance_processed(start);
        assert!(schedule.frame_due(start));
        schedule.frame_rendered(start);

        assert!(!schedule.request_render());
        assert!(schedule.request_render());

        assert!(!schedule.frame_due(start + Duration::from_millis(16)));
        assert!(schedule.frame_due(start + frame_interval(60)));
        assert!(!schedule.maintenance_due(start + Duration::from_millis(99)));
        assert!(schedule.maintenance_due(start + MAINTENANCE_INTERVAL));
    }

    #[test]
    fn idle_schedule_waits_only_for_maintenance() {
        let start = Instant::now();
        let mut schedule = FrameSchedule::new(start, 60);
        schedule.maintenance_processed(start);
        schedule.frame_rendered(start);

        assert_eq!(
            schedule.wait_timeout(start + Duration::from_millis(10)),
            Duration::from_millis(90)
        );
        assert!(!schedule.render_pending);
    }

    #[test]
    fn schedule_uses_custom_fps_and_nearest_probe_deadline() {
        let start = Instant::now();
        let mut schedule = FrameSchedule::new(start, 73);
        schedule.maintenance_processed(start);
        schedule.frame_rendered(start);
        schedule.set_high_frequency(true, start);
        schedule.probe_processed(start);
        schedule.request_render();
        assert_eq!(
            schedule.wait_timeout(start + Duration::from_millis(1)),
            frame_interval(73).saturating_sub(Duration::from_millis(1))
        );
    }

    #[test]
    fn terminal_recovery_can_force_an_immediate_frame() {
        let start = Instant::now();
        let mut schedule = FrameSchedule::new(start, 60);
        schedule.maintenance_processed(start);
        schedule.frame_rendered(start);
        assert!(!schedule.frame_due(start + Duration::from_millis(1)));

        let recovery_time = start + Duration::from_millis(1);
        schedule.request_immediate_render(recovery_time);
        assert!(schedule.frame_due(recovery_time));
    }

    #[test]
    fn missed_frames_are_skipped_without_deadline_drift() {
        let start = Instant::now();
        let mut schedule = FrameSchedule::new(start, 60);
        schedule.frame_rendered(start);
        schedule.request_render();
        let late = start + Duration::from_millis(100);
        assert!(schedule.frame_due(late));
        assert!(schedule.frame_rendered(late) > 0);
        let rebased = schedule.next_frame;
        assert!(rebased > late);
        assert_eq!(
            rebased.saturating_duration_since(start).as_nanos() % frame_interval(60).as_nanos(),
            0
        );
    }

    #[test]
    fn live_fps_reconfiguration_rebases_immediately() {
        let start = Instant::now();
        let mut schedule = FrameSchedule::new(start, 60);
        schedule.frame_rendered(start);
        let changed = start + Duration::from_millis(2);
        schedule.reconfigure(144, changed);
        assert_eq!(schedule.frame_interval, frame_interval(144));
        assert!(schedule.frame_due(changed));
        schedule.frame_rendered(changed);
        assert_eq!(schedule.next_frame, changed + frame_interval(144));
    }

    #[test]
    fn positive_sub_millisecond_poll_wait_is_clamped() {
        assert_eq!(
            clamp_terminal_poll_wait(Duration::from_micros(250)),
            Duration::from_millis(1)
        );
        assert_eq!(clamp_terminal_poll_wait(Duration::ZERO), Duration::ZERO);
    }

    #[test]
    fn focus_suspension_removes_high_frequency_probe_deadline() {
        let start = Instant::now();
        let mut schedule = FrameSchedule::new(start, 240);
        schedule.maintenance_processed(start);
        schedule.frame_rendered(start);
        schedule.set_high_frequency(true, start);
        assert!(schedule.probe_due(start));
        schedule.set_high_frequency(false, start);
        assert!(!schedule.probe_due(start + Duration::from_millis(50)));
        assert_eq!(
            schedule.wait_timeout(start + Duration::from_millis(50)),
            Duration::from_millis(50)
        );
    }

    #[test]
    fn synchronized_output_modes_follow_terminal_capability() {
        assert!(synchronized_output_enabled_for(
            SynchronizedOutputMode::On,
            false,
            Some("dumb")
        ));
        assert!(!synchronized_output_enabled_for(
            SynchronizedOutputMode::Off,
            true,
            Some("xterm-256color")
        ));
        assert!(synchronized_output_enabled_for(
            SynchronizedOutputMode::Auto,
            true,
            Some("xterm-256color")
        ));
        assert!(synchronized_output_enabled_for(
            SynchronizedOutputMode::Auto,
            true,
            None
        ));
        assert!(!synchronized_output_enabled_for(
            SynchronizedOutputMode::Auto,
            true,
            Some("dumb")
        ));
        assert!(!synchronized_output_enabled_for(
            SynchronizedOutputMode::Auto,
            false,
            Some("xterm-256color")
        ));
    }

    #[test]
    fn event_batch_coalesces_only_consecutive_replaceable_events() {
        use crossterm::event::{
            KeyCode, KeyEvent, KeyModifiers, MouseButton, MouseEvent, MouseEventKind,
        };

        let moved = |column| {
            Event::Mouse(MouseEvent {
                kind: MouseEventKind::Moved,
                column,
                row: 1,
                modifiers: KeyModifiers::NONE,
            })
        };
        let click = Event::Mouse(MouseEvent {
            kind: MouseEventKind::Down(MouseButton::Left),
            column: 3,
            row: 1,
            modifiers: KeyModifiers::NONE,
        });
        let key = Event::Key(KeyEvent::new(KeyCode::Char('x'), KeyModifiers::NONE));
        let mut batch = EventBatch::default();
        batch.push(moved(1));
        batch.push(moved(2));
        batch.push(key.clone());
        batch.push(Event::Resize(80, 24));
        batch.push(Event::Resize(120, 40));
        batch.push(click.clone());

        assert_eq!(batch.coalesced_events, 2);
        assert_eq!(batch.total_events, 6);
        assert_eq!(batch.events.len(), 4);
        assert!(matches!(
            batch.events[0],
            Event::Mouse(mouse) if mouse.column == 2
        ));
        assert_eq!(batch.events[1], key);
        assert_eq!(batch.events[2], Event::Resize(120, 40));
        assert_eq!(batch.events[3], click);
    }
}
