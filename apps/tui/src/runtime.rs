use std::io::{self, BufWriter, IsTerminal, Write};
use std::time::{Duration, Instant};

use crossterm::{
    cursor::Show,
    event::{
        DisableBracketedPaste, DisableFocusChange, DisableMouseCapture, EnableBracketedPaste,
        EnableFocusChange, EnableMouseCapture, Event, KeyboardEnhancementFlags,
        PopKeyboardEnhancementFlags, PushKeyboardEnhancementFlags,
    },
    execute,
    terminal::{EnterAlternateScreen, LeaveAlternateScreen, disable_raw_mode, enable_raw_mode},
};
use ratatui::{
    Terminal,
    backend::{Backend, CrosstermBackend},
};

use crate::app::{App, SynchronizedOutputMode};
use crate::event::{handle_key, handle_mouse, handle_paste};
use crate::render::TerminalWidthProfile;

mod schedule;
#[cfg(test)]
pub(crate) mod terminal_model;
pub(crate) mod width_guard;

use self::schedule::{FrameSchedule, RenderMetrics, read_event_batch};
use self::width_guard::WidthGuardBackend;

const DIAGNOSTIC_LOG_INTERVAL: Duration = Duration::from_secs(5);
/// How long quitting waits for the daemon to cancel this TUI's running turns.
///
/// WHY: bounded so an unreachable daemon cannot hang the exit. The cost is the
/// one case where quitting leaves a turn running: a daemon too slow to answer
/// within the grace finishes the turn on its own.
const QUIT_CANCEL_GRACE: Duration = Duration::from_secs(2);
const TERMINAL_BUFFER_CAPACITY: usize = 64 * 1024;
const SYNCHRONIZED_OUTPUT_BEGIN: &[u8] = b"\x1b[?2026h";
const SYNCHRONIZED_OUTPUT_END: &[u8] = b"\x1b[?2026l";
#[cfg(windows)]
const CONSOLE_HEALTH_CHECK_INTERVAL: Duration = Duration::from_secs(1);

#[cfg(any(windows, test))]
const ENABLE_PROCESSED_INPUT: u32 = 0x0001;
#[cfg(any(windows, test))]
const ENABLE_LINE_INPUT: u32 = 0x0002;
#[cfg(any(windows, test))]
const ENABLE_ECHO_INPUT: u32 = 0x0004;
#[cfg(any(windows, test))]
const ENABLE_WINDOW_INPUT: u32 = 0x0008;
#[cfg(any(windows, test))]
const ENABLE_MOUSE_INPUT: u32 = 0x0010;
#[cfg(any(windows, test))]
const ENABLE_QUICK_EDIT_MODE: u32 = 0x0040;
#[cfg(any(windows, test))]
const ENABLE_EXTENDED_FLAGS: u32 = 0x0080;

#[cfg(any(windows, test))]
const REQUIRED_CAPTURE_MODE: u32 = ENABLE_MOUSE_INPUT | ENABLE_WINDOW_INPUT | ENABLE_EXTENDED_FLAGS;
#[cfg(any(windows, test))]
const COOKED_INPUT_MODE: u32 = ENABLE_PROCESSED_INPUT | ENABLE_LINE_INPUT | ENABLE_ECHO_INPUT;

#[cfg(any(windows, test))]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct ConsoleModeDrift {
    missing_capture_flags: u32,
    quick_edit_enabled: bool,
    cooked_input_flags: u32,
}

#[cfg(any(windows, test))]
fn classify_console_mode(mode: u32) -> Option<ConsoleModeDrift> {
    let drift = ConsoleModeDrift {
        missing_capture_flags: REQUIRED_CAPTURE_MODE & !mode,
        quick_edit_enabled: mode & ENABLE_QUICK_EDIT_MODE != 0,
        cooked_input_flags: mode & COOKED_INPUT_MODE,
    };

    (drift.missing_capture_flags != 0 || drift.quick_edit_enabled || drift.cooked_input_flags != 0)
        .then_some(drift)
}

#[cfg(any(windows, test))]
fn repaired_console_mode(mode: u32) -> u32 {
    (mode | REQUIRED_CAPTURE_MODE) & !(ENABLE_QUICK_EDIT_MODE | COOKED_INPUT_MODE)
}

trait TerminalControl {
    fn enable_raw_mode(&mut self) -> io::Result<()>;
    fn disable_raw_mode(&mut self) -> io::Result<()>;
    fn enter_alternate_screen(&mut self) -> io::Result<()>;
    fn leave_alternate_screen(&mut self) -> io::Result<()>;
    fn enable_focus_reporting(&mut self) -> io::Result<()>;
    fn disable_focus_reporting(&mut self) -> io::Result<()>;
    fn enable_mouse_capture(&mut self) -> io::Result<()>;
    fn disable_mouse_capture(&mut self) -> io::Result<()>;
    fn enable_bracketed_paste(&mut self) -> io::Result<()>;
    fn disable_bracketed_paste(&mut self) -> io::Result<()>;
    fn push_keyboard_enhancement(&mut self) -> io::Result<()>;
    fn pop_keyboard_enhancement(&mut self) -> io::Result<()>;
    fn show_cursor(&mut self) -> io::Result<()>;
    fn begin_synchronized_output(&mut self) -> io::Result<()>;
    fn end_synchronized_output(&mut self) -> io::Result<()>;
    /// Send bytes the app queued for the terminal itself, such as OSC 52.
    fn write_raw(&mut self, bytes: &[u8]) -> io::Result<()>;
    /// Print `render::PROBE_GRAPHEME` at the top left and return how many
    /// columns the cursor moved; `None` when the terminal cannot be asked.
    fn measure_advance(&mut self) -> io::Result<Option<u16>>;

    #[cfg(windows)]
    fn console_input_mode(&mut self) -> io::Result<u32> {
        Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "console input mode is unavailable",
        ))
    }

    #[cfg(windows)]
    fn set_console_input_mode(&mut self, _mode: u32) -> io::Result<()> {
        Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "console input mode is unavailable",
        ))
    }
}

struct SystemTerminalControl;

impl TerminalControl for SystemTerminalControl {
    fn enable_raw_mode(&mut self) -> io::Result<()> {
        enable_raw_mode()
    }

    fn disable_raw_mode(&mut self) -> io::Result<()> {
        disable_raw_mode()
    }

    fn enter_alternate_screen(&mut self) -> io::Result<()> {
        execute!(io::stdout(), EnterAlternateScreen)
    }

    fn leave_alternate_screen(&mut self) -> io::Result<()> {
        execute!(io::stdout(), LeaveAlternateScreen)
    }

    fn enable_focus_reporting(&mut self) -> io::Result<()> {
        execute!(io::stdout(), EnableFocusChange)
    }

    fn disable_focus_reporting(&mut self) -> io::Result<()> {
        execute!(io::stdout(), DisableFocusChange)
    }

    fn enable_mouse_capture(&mut self) -> io::Result<()> {
        execute!(io::stdout(), EnableMouseCapture)
    }

    fn disable_mouse_capture(&mut self) -> io::Result<()> {
        execute!(io::stdout(), DisableMouseCapture)
    }

    fn enable_bracketed_paste(&mut self) -> io::Result<()> {
        execute!(io::stdout(), EnableBracketedPaste)
    }

    fn disable_bracketed_paste(&mut self) -> io::Result<()> {
        execute!(io::stdout(), DisableBracketedPaste)
    }

    fn push_keyboard_enhancement(&mut self) -> io::Result<()> {
        execute!(
            io::stdout(),
            PushKeyboardEnhancementFlags(KeyboardEnhancementFlags::DISAMBIGUATE_ESCAPE_CODES)
        )
    }

    fn pop_keyboard_enhancement(&mut self) -> io::Result<()> {
        execute!(io::stdout(), PopKeyboardEnhancementFlags)
    }

    fn show_cursor(&mut self) -> io::Result<()> {
        execute!(io::stdout(), Show)
    }

    fn begin_synchronized_output(&mut self) -> io::Result<()> {
        let mut stdout = io::stdout().lock();
        stdout.write_all(SYNCHRONIZED_OUTPUT_BEGIN)?;
        stdout.flush()
    }

    fn end_synchronized_output(&mut self) -> io::Result<()> {
        let mut stdout = io::stdout().lock();
        stdout.write_all(SYNCHRONIZED_OUTPUT_END)?;
        stdout.flush()
    }

    fn write_raw(&mut self, bytes: &[u8]) -> io::Result<()> {
        let mut stdout = io::stdout().lock();
        stdout.write_all(bytes)?;
        stdout.flush()
    }

    fn measure_advance(&mut self) -> io::Result<Option<u16>> {
        if !io::stdout().is_terminal()
            || std::env::var_os("TERM").is_some_and(|term| term == "dumb")
        {
            return Ok(None);
        }
        self.write_raw(format!("\x1b[H{}", crate::render::PROBE_GRAPHEME).as_bytes())?;
        // WHY: crossterm reads the reply with its own event reader and keeps
        // any other input that arrives meanwhile, so keys typed during startup
        // are not lost. The first frame overwrites the glyph.
        let (column, _) = crossterm::cursor::position()?;
        Ok(Some(column))
    }

    #[cfg(windows)]
    fn console_input_mode(&mut self) -> io::Result<u32> {
        windows_console::input_mode()
    }

    #[cfg(windows)]
    fn set_console_input_mode(&mut self, mode: u32) -> io::Result<()> {
        windows_console::set_input_mode(mode)
    }
}

#[derive(Default)]
struct CompletedTerminalSteps {
    raw_mode: bool,
    alternate_screen: bool,
    focus_reporting: bool,
    mouse_capture: bool,
    bracketed_paste: bool,
    keyboard_enhancement: bool,
    cursor_restored: bool,
}

#[derive(Default)]
struct DiagnosticLogLimiter {
    recapture: Option<Instant>,
    #[cfg(windows)]
    mode_drift: Option<Instant>,
    cleanup: Option<Instant>,
}

impl DiagnosticLogLimiter {
    fn recapture(&mut self) -> bool {
        Self::allow(&mut self.recapture)
    }

    #[cfg(windows)]
    fn mode_drift(&mut self) -> bool {
        Self::allow(&mut self.mode_drift)
    }

    fn cleanup(&mut self) -> bool {
        Self::allow(&mut self.cleanup)
    }

    fn allow(last: &mut Option<Instant>) -> bool {
        let now = Instant::now();
        if last.is_some_and(|last| now.duration_since(last) < DIAGNOSTIC_LOG_INTERVAL) {
            return false;
        }
        *last = Some(now);
        true
    }
}

struct TerminalSession<C: TerminalControl> {
    control: C,
    completed: CompletedTerminalSteps,
    diagnostics: DiagnosticLogLimiter,
    synchronized_frame_open: bool,
    /// The mouse belongs to the app (`false` under `[mouse] mode = "off"`),
    /// so recovery after focus or resize captures it again only then.
    mouse_wanted: bool,
    #[cfg(windows)]
    next_console_health_check: Instant,
}

impl<C: TerminalControl> TerminalSession<C> {
    fn start(control: C) -> io::Result<Self> {
        let mut session = Self {
            control,
            completed: CompletedTerminalSteps::default(),
            diagnostics: DiagnosticLogLimiter::default(),
            synchronized_frame_open: false,
            mouse_wanted: true,
            #[cfg(windows)]
            next_console_health_check: Instant::now() + CONSOLE_HEALTH_CHECK_INTERVAL,
        };
        session.capture()?;
        session.detect_width_profile();
        Ok(session)
    }

    /// Lay the transcript out with the widths this terminal draws (ADR-0011
    /// decision 9). Measured once: the terminal does not change under the
    /// process, so `suspend` and recapture keep the answer.
    fn detect_width_profile(&mut self) {
        let measured = self.control.measure_advance().unwrap_or_else(|error| {
            tracing::debug!(%error, "terminal width probe failed; assuming per-code-point widths");
            None
        });
        let profile = measured
            .and_then(TerminalWidthProfile::from_advance)
            .unwrap_or(TerminalWidthProfile::PerCodePoint);
        tracing::debug!(?measured, ?profile, "terminal width profile");
        crate::render::set_active_profile(profile);
    }

    /// Take the terminal for the app: the setup steps `cleanup` undoes.
    fn capture(&mut self) -> io::Result<()> {
        self.control.enable_raw_mode()?;
        self.completed.raw_mode = true;

        self.control.enter_alternate_screen()?;
        self.completed.alternate_screen = true;

        self.control.enable_focus_reporting()?;
        self.completed.focus_reporting = true;

        if self.mouse_wanted {
            self.control.enable_mouse_capture()?;
            self.completed.mouse_capture = true;
        }

        self.control.enable_bracketed_paste()?;
        self.completed.bracketed_paste = true;

        match self.control.push_keyboard_enhancement() {
            Ok(()) => self.completed.keyboard_enhancement = true,
            Err(error) if error.kind() == io::ErrorKind::Unsupported => {
                tracing::debug!(
                    %error,
                    "terminal keyboard enhancement is unavailable; continuing without it"
                );
            }
            Err(error) => return Err(error),
        }
        self.completed.cursor_restored = false;
        Ok(())
    }

    /// Hand the terminal back to the user for `body` (a pager), then take it
    /// again. `body` does not run when the terminal could not be released.
    fn suspend<T>(&mut self, body: impl FnOnce() -> T) -> io::Result<T> {
        if let Err(error) = self.cleanup() {
            // Steps that did undo are taken again, so the app keeps working.
            self.capture()?;
            return Err(error);
        }
        let value = body();
        self.capture()?;
        Ok(value)
    }

    /// Capture the mouse for the app, or hand it back to the terminal so
    /// its own selection works.
    fn set_mouse_capture(&mut self, capture: bool) -> io::Result<()> {
        if capture == self.mouse_wanted {
            return Ok(());
        }
        self.mouse_wanted = capture;
        if capture {
            self.control.enable_mouse_capture()?;
        } else {
            self.control.disable_mouse_capture()?;
        }
        self.completed.mouse_capture = capture;
        Ok(())
    }

    fn reassert_capture(&mut self, reason: RecaptureReason) {
        let mut failures = Vec::new();
        Self::record_failure(
            &mut failures,
            "enable raw mode",
            self.control.enable_raw_mode(),
        );
        // WHY: a focus report proves reporting is on, and ghostty (among
        // others) answers every `?1004h` with a fresh focus report. Sending
        // it again here started a loop of reports and full repaints.
        if reason != RecaptureReason::FocusGained {
            Self::record_failure(
                &mut failures,
                "enable focus reporting",
                self.control.enable_focus_reporting(),
            );
        }
        if self.mouse_wanted {
            Self::record_failure(
                &mut failures,
                "enable mouse capture",
                self.control.enable_mouse_capture(),
            );
        }
        Self::record_failure(
            &mut failures,
            "enable bracketed paste",
            self.control.enable_bracketed_paste(),
        );

        if reason == RecaptureReason::FocusGained && self.diagnostics.recapture() {
            if failures.is_empty() {
                tracing::debug!("reasserted terminal capture after focus gained");
            } else {
                tracing::warn!(
                    failures = %failures.join("; "),
                    "terminal recapture after focus gained was incomplete"
                );
            }
        } else if !failures.is_empty() && self.diagnostics.recapture() {
            tracing::warn!(
                ?reason,
                failures = %failures.join("; "),
                "terminal recapture was incomplete"
            );
        }
    }

    fn maintain_console_mode(&mut self) {
        #[cfg(windows)]
        {
            let now = Instant::now();
            if now < self.next_console_health_check {
                return;
            }
            self.next_console_health_check = now + CONSOLE_HEALTH_CHECK_INTERVAL;

            let current_mode = match self.control.console_input_mode() {
                Ok(mode) => mode,
                Err(error) => {
                    if self.diagnostics.mode_drift() {
                        tracing::warn!(%error, "failed to inspect Windows console input mode");
                    }
                    return;
                }
            };

            let Some(drift) = classify_console_mode(current_mode) else {
                return;
            };
            let repaired_mode = repaired_console_mode(current_mode);
            let repair_result = self.control.set_console_input_mode(repaired_mode);

            if self.diagnostics.mode_drift() {
                match repair_result {
                    Ok(()) => tracing::warn!(
                        current_mode = format_args!("{current_mode:#010x}"),
                        repaired_mode = format_args!("{repaired_mode:#010x}"),
                        ?drift,
                        "repaired Windows console input mode drift"
                    ),
                    Err(error) => tracing::warn!(
                        current_mode = format_args!("{current_mode:#010x}"),
                        repaired_mode = format_args!("{repaired_mode:#010x}"),
                        ?drift,
                        %error,
                        "failed to repair Windows console input mode drift"
                    ),
                }
            }
        }
    }

    fn cleanup(&mut self) -> io::Result<()> {
        let mut failures = Vec::new();

        if self.synchronized_frame_open {
            let result = self.control.end_synchronized_output();
            Self::finish_cleanup_step(
                &mut self.synchronized_frame_open,
                "end synchronized output",
                result,
                &mut failures,
            );
        }

        if self.completed.keyboard_enhancement {
            let result = self.control.pop_keyboard_enhancement();
            Self::finish_cleanup_step(
                &mut self.completed.keyboard_enhancement,
                "pop keyboard enhancement",
                result,
                &mut failures,
            );
        }

        if self.completed.bracketed_paste {
            let result = self.control.disable_bracketed_paste();
            Self::finish_cleanup_step(
                &mut self.completed.bracketed_paste,
                "disable bracketed paste",
                result,
                &mut failures,
            );
        }

        if self.completed.mouse_capture {
            let result = self.control.disable_mouse_capture();
            Self::finish_cleanup_step(
                &mut self.completed.mouse_capture,
                "disable mouse capture",
                result,
                &mut failures,
            );
        }

        if self.completed.focus_reporting {
            let result = self.control.disable_focus_reporting();
            Self::finish_cleanup_step(
                &mut self.completed.focus_reporting,
                "disable focus reporting",
                result,
                &mut failures,
            );
        }

        if self.completed.alternate_screen {
            let result = self.control.leave_alternate_screen();
            Self::finish_cleanup_step(
                &mut self.completed.alternate_screen,
                "leave alternate screen",
                result,
                &mut failures,
            );
        }

        if self.completed.raw_mode {
            let result = self.control.disable_raw_mode();
            match result {
                Ok(()) if !self.completed.mouse_capture => {
                    self.completed.raw_mode = false;
                }
                Ok(()) => {
                    // A later successful mouse cleanup can restore the raw mode
                    // Crossterm saved during setup, so retry raw cleanup afterward.
                }
                Err(error) => failures.push(format!("disable raw mode: {error}")),
            }
        }

        if !self.completed.cursor_restored {
            match self.control.show_cursor() {
                Ok(()) => self.completed.cursor_restored = true,
                Err(error) => failures.push(format!("show cursor: {error}")),
            }
        }

        if failures.is_empty() {
            return Ok(());
        }

        let message = failures.join("; ");
        if self.diagnostics.cleanup() {
            tracing::warn!(failures = %message, "terminal cleanup was incomplete");
        }
        Err(io::Error::other(message))
    }

    fn finish_cleanup_step(
        completed: &mut bool,
        name: &'static str,
        result: io::Result<()>,
        failures: &mut Vec<String>,
    ) {
        match result {
            Ok(()) => *completed = false,
            Err(error) => failures.push(format!("{name}: {error}")),
        }
    }

    fn record_failure(failures: &mut Vec<String>, name: &'static str, result: io::Result<()>) {
        if let Err(error) = result {
            failures.push(format!("{name}: {error}"));
        }
    }

    fn synchronized_output<T>(
        &mut self,
        enabled: bool,
        body: impl FnOnce() -> anyhow::Result<T>,
    ) -> anyhow::Result<T> {
        if !enabled {
            return body();
        }

        self.control.begin_synchronized_output()?;
        self.synchronized_frame_open = true;
        let result = body();
        let end_result = self.control.end_synchronized_output();
        if end_result.is_ok() {
            self.synchronized_frame_open = false;
        }

        match (result, end_result) {
            (Err(error), _) => Err(error),
            (Ok(_), Err(error)) => Err(error.into()),
            (Ok(value), Ok(())) => Ok(value),
        }
    }
}

impl<C: TerminalControl> Drop for TerminalSession<C> {
    fn drop(&mut self) {
        let _ = self.cleanup();
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum RecaptureReason {
    FocusGained,
    Resize,
}

/// What the loop does with an event before the app sees it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum SessionEvent {
    /// Take the terminal again and repaint every cell.
    Recapture(RecaptureReason),
    /// A focus report while already focused: nothing changed.
    Ignore,
    /// The app handles it.
    App,
}

/// WHY: terminals report focus on request as well as on change: ghostty
/// sends one after each `?1004h`, including the one the startup capture and
/// every resize recapture send. Only a gain after a loss is a change worth a
/// recapture and a full repaint; treating every report as one fed a loop of
/// full-screen frames that the terminal could not keep up with.
fn session_event(event: &Event, focused: bool) -> SessionEvent {
    match event {
        Event::FocusGained if focused => SessionEvent::Ignore,
        Event::FocusGained => SessionEvent::Recapture(RecaptureReason::FocusGained),
        Event::Resize(_, _) => SessionEvent::Recapture(RecaptureReason::Resize),
        _ => SessionEvent::App,
    }
}

fn with_terminal_session<C, F>(control: C, body: F) -> anyhow::Result<()>
where
    C: TerminalControl,
    F: FnOnce(&mut TerminalSession<C>) -> anyhow::Result<()>,
{
    let mut session = TerminalSession::start(control)?;
    let result = body(&mut session);
    let cleanup_result = session.cleanup();

    match (result, cleanup_result) {
        (Err(error), _) => Err(error),
        (Ok(()), Err(error)) => Err(error.into()),
        (Ok(()), Ok(())) => Ok(()),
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
                            // Busy turns are interrupted first: aborting them
                            // on drop would strand their prompts outside any
                            // persisted state.
                            app.sync_chat_session_for_quit().wait(QUIT_CANCEL_GRACE);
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

#[cfg(windows)]
mod windows_console {
    use std::io;

    use windows_sys::Win32::{
        Foundation::INVALID_HANDLE_VALUE,
        System::Console::{GetConsoleMode, GetStdHandle, STD_INPUT_HANDLE, SetConsoleMode},
    };

    fn input_handle() -> io::Result<windows_sys::Win32::Foundation::HANDLE> {
        let handle = unsafe { GetStdHandle(STD_INPUT_HANDLE) };
        if handle.is_null() || handle == INVALID_HANDLE_VALUE {
            Err(io::Error::last_os_error())
        } else {
            Ok(handle)
        }
    }

    pub(super) fn input_mode() -> io::Result<u32> {
        let handle = input_handle()?;
        let mut mode = 0;
        if unsafe { GetConsoleMode(handle, &mut mode) } == 0 {
            Err(io::Error::last_os_error())
        } else {
            Ok(mode)
        }
    }

    pub(super) fn set_input_mode(mode: u32) -> io::Result<()> {
        let handle = input_handle()?;
        if unsafe { SetConsoleMode(handle, mode) } == 0 {
            Err(io::Error::last_os_error())
        } else {
            Ok(())
        }
    }
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;
    use std::collections::HashMap;
    use std::panic::{AssertUnwindSafe, catch_unwind};
    use std::rc::Rc;

    use anyhow::anyhow;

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

    #[derive(Clone, Copy, Debug, Hash, PartialEq, Eq)]
    enum Operation {
        EnableRaw,
        DisableRaw,
        EnterAlternate,
        LeaveAlternate,
        EnableFocus,
        DisableFocus,
        EnableMouse,
        DisableMouse,
        EnableBracketedPaste,
        DisableBracketedPaste,
        PushKeyboardEnhancement,
        PopKeyboardEnhancement,
        ShowCursor,
        BeginSynchronizedOutput,
        EndSynchronizedOutput,
    }

    #[derive(Default)]
    struct RecordingState {
        operations: Vec<Operation>,
        failures: HashMap<Operation, usize>,
        failure_kinds: HashMap<Operation, io::ErrorKind>,
        /// What `measure_advance` answers, or `Err` to fail; unset, a
        /// per-cluster terminal's 2, which leaves the thread's layout as an
        /// unmeasured one.
        advance: Option<Result<Option<u16>, io::ErrorKind>>,
        measurements: usize,
    }

    struct RecordingControl {
        state: Rc<RefCell<RecordingState>>,
    }

    impl RecordingControl {
        fn new() -> (Self, Rc<RefCell<RecordingState>>) {
            let state = Rc::new(RefCell::new(RecordingState::default()));
            (
                Self {
                    state: Rc::clone(&state),
                },
                state,
            )
        }

        fn perform(&mut self, operation: Operation) -> io::Result<()> {
            let mut state = self.state.borrow_mut();
            state.operations.push(operation);
            if let Some(remaining) = state.failures.get_mut(&operation)
                && *remaining > 0
            {
                *remaining -= 1;
                let kind = state
                    .failure_kinds
                    .get(&operation)
                    .copied()
                    .unwrap_or(io::ErrorKind::Other);
                return Err(io::Error::new(kind, format!("{operation:?} failed")));
            }
            Ok(())
        }
    }

    impl TerminalControl for RecordingControl {
        fn enable_raw_mode(&mut self) -> io::Result<()> {
            self.perform(Operation::EnableRaw)
        }

        fn disable_raw_mode(&mut self) -> io::Result<()> {
            self.perform(Operation::DisableRaw)
        }

        fn enter_alternate_screen(&mut self) -> io::Result<()> {
            self.perform(Operation::EnterAlternate)
        }

        fn leave_alternate_screen(&mut self) -> io::Result<()> {
            self.perform(Operation::LeaveAlternate)
        }

        fn enable_focus_reporting(&mut self) -> io::Result<()> {
            self.perform(Operation::EnableFocus)
        }

        fn disable_focus_reporting(&mut self) -> io::Result<()> {
            self.perform(Operation::DisableFocus)
        }

        fn enable_mouse_capture(&mut self) -> io::Result<()> {
            self.perform(Operation::EnableMouse)
        }

        fn disable_mouse_capture(&mut self) -> io::Result<()> {
            self.perform(Operation::DisableMouse)
        }

        fn enable_bracketed_paste(&mut self) -> io::Result<()> {
            self.perform(Operation::EnableBracketedPaste)
        }

        fn disable_bracketed_paste(&mut self) -> io::Result<()> {
            self.perform(Operation::DisableBracketedPaste)
        }

        fn push_keyboard_enhancement(&mut self) -> io::Result<()> {
            self.perform(Operation::PushKeyboardEnhancement)
        }

        fn pop_keyboard_enhancement(&mut self) -> io::Result<()> {
            self.perform(Operation::PopKeyboardEnhancement)
        }

        fn show_cursor(&mut self) -> io::Result<()> {
            self.perform(Operation::ShowCursor)
        }

        fn begin_synchronized_output(&mut self) -> io::Result<()> {
            self.perform(Operation::BeginSynchronizedOutput)
        }

        fn end_synchronized_output(&mut self) -> io::Result<()> {
            self.perform(Operation::EndSynchronizedOutput)
        }

        fn write_raw(&mut self, _bytes: &[u8]) -> io::Result<()> {
            Ok(())
        }

        fn measure_advance(&mut self) -> io::Result<Option<u16>> {
            let mut state = self.state.borrow_mut();
            state.measurements += 1;
            match state.advance {
                Some(Ok(advance)) => Ok(advance),
                Some(Err(kind)) => Err(io::Error::new(kind, "no cursor report")),
                None => Ok(Some(2)),
            }
        }
    }

    fn setup_operations() -> Vec<Operation> {
        vec![
            Operation::EnableRaw,
            Operation::EnterAlternate,
            Operation::EnableFocus,
            Operation::EnableMouse,
            Operation::EnableBracketedPaste,
            Operation::PushKeyboardEnhancement,
        ]
    }

    fn cleanup_operations() -> Vec<Operation> {
        vec![
            Operation::PopKeyboardEnhancement,
            Operation::DisableBracketedPaste,
            Operation::DisableMouse,
            Operation::DisableFocus,
            Operation::LeaveAlternate,
            Operation::DisableRaw,
            Operation::ShowCursor,
        ]
    }

    #[test]
    fn terminal_setup_and_cleanup_are_reverse_ordered() {
        let (control, state) = RecordingControl::new();
        let mut session = TerminalSession::start(control).unwrap();
        session.cleanup().unwrap();

        let mut expected = setup_operations();
        expected.extend(cleanup_operations());
        assert_eq!(state.borrow().operations, expected);
    }

    fn profile_after_start(
        advance: Option<Result<Option<u16>, io::ErrorKind>>,
    ) -> TerminalWidthProfile {
        let (control, state) = RecordingControl::new();
        state.borrow_mut().advance = advance;
        let mut session = TerminalSession::start(control).unwrap();
        session.cleanup().unwrap();
        assert_eq!(state.borrow().measurements, 1);
        crate::render::active_profile()
    }

    #[test]
    fn start_lays_out_with_the_measured_width_profile() {
        assert_eq!(
            profile_after_start(Some(Ok(Some(2)))),
            TerminalWidthProfile::PerCluster
        );
        assert_eq!(
            profile_after_start(Some(Ok(Some(1)))),
            TerminalWidthProfile::PerCodePoint
        );
        crate::render::set_active_profile(TerminalWidthProfile::PerCluster);
    }

    #[test]
    fn start_assumes_per_code_point_widths_when_the_terminal_cannot_be_measured() {
        for advance in [
            Some(Ok(None)),
            Some(Ok(Some(0))),
            Some(Ok(Some(5))),
            Some(Err(io::ErrorKind::TimedOut)),
        ] {
            crate::render::set_active_profile(TerminalWidthProfile::PerCluster);
            assert_eq!(
                profile_after_start(advance),
                TerminalWidthProfile::PerCodePoint,
                "{advance:?}"
            );
        }
        crate::render::set_active_profile(TerminalWidthProfile::PerCluster);
    }

    #[test]
    fn suspend_keeps_the_measured_width_profile() {
        let (control, state) = RecordingControl::new();
        state.borrow_mut().advance = Some(Ok(Some(2)));
        let mut session = TerminalSession::start(control).unwrap();
        state.borrow_mut().advance = Some(Ok(Some(1)));
        session.suspend(|| ()).unwrap();
        session.cleanup().unwrap();
        assert_eq!(state.borrow().measurements, 1);
        assert_eq!(
            crate::render::active_profile(),
            TerminalWidthProfile::PerCluster
        );
    }

    #[test]
    fn suspend_releases_the_terminal_around_the_pager_and_takes_it_back() {
        let (control, state) = RecordingControl::new();
        let mut session = TerminalSession::start(control).unwrap();
        state.borrow_mut().operations.clear();

        let seen = Rc::clone(&state);
        let during = session
            .suspend(|| seen.borrow().operations.clone())
            .unwrap();
        assert_eq!(during, cleanup_operations());
        assert_eq!(
            state.borrow().operations[during.len()..],
            setup_operations()
        );

        // The cursor shown for the pager is shown again on the final cleanup.
        state.borrow_mut().operations.clear();
        session.cleanup().unwrap();
        assert_eq!(state.borrow().operations, cleanup_operations());
    }

    #[test]
    fn suspend_keeps_the_mouse_with_the_terminal_when_mode_is_off() {
        let (control, state) = RecordingControl::new();
        let mut session = TerminalSession::start(control).unwrap();
        session.set_mouse_capture(false).unwrap();
        state.borrow_mut().operations.clear();

        session.suspend(|| ()).unwrap();

        let operations = state.borrow().operations.clone();
        assert!(
            !operations.contains(&Operation::EnableMouse),
            "{operations:?}"
        );
        assert!(
            !operations.contains(&Operation::DisableMouse),
            "{operations:?}"
        );
    }

    #[test]
    fn suspend_skips_the_pager_when_the_terminal_cannot_be_released() {
        let (control, state) = RecordingControl::new();
        let mut session = TerminalSession::start(control).unwrap();
        state
            .borrow_mut()
            .failures
            .insert(Operation::LeaveAlternate, 1);
        state.borrow_mut().operations.clear();

        let mut ran = false;
        let result = session.suspend(|| ran = true);

        assert!(result.is_err());
        assert!(!ran);
        assert!(
            state.borrow().operations.ends_with(&setup_operations()),
            "{:?}",
            state.borrow().operations
        );
    }

    #[test]
    fn synchronized_output_balances_markers_after_draw_error() {
        let (control, state) = RecordingControl::new();
        let mut session = TerminalSession::start(control).unwrap();
        state.borrow_mut().operations.clear();

        let result = session.synchronized_output(true, || -> anyhow::Result<()> {
            Err(anyhow!("draw failed"))
        });

        assert_eq!(result.unwrap_err().to_string(), "draw failed");
        assert_eq!(
            state.borrow().operations,
            vec![
                Operation::BeginSynchronizedOutput,
                Operation::EndSynchronizedOutput
            ]
        );
        assert!(!session.synchronized_frame_open);
    }

    #[test]
    fn synchronized_output_is_closed_during_unwind_cleanup() {
        let (control, state) = RecordingControl::new();
        let mut session = TerminalSession::start(control).unwrap();
        state.borrow_mut().operations.clear();

        let unwind = catch_unwind(AssertUnwindSafe(|| {
            let _ = session.synchronized_output(true, || -> anyhow::Result<()> {
                panic!("draw panic");
            });
        }));
        assert!(unwind.is_err());
        assert_eq!(
            state.borrow().operations,
            vec![Operation::BeginSynchronizedOutput]
        );

        state.borrow_mut().operations.clear();
        drop(session);
        assert_eq!(
            state.borrow().operations.first(),
            Some(&Operation::EndSynchronizedOutput)
        );
    }

    #[test]
    fn synchronized_output_end_is_retried_during_cleanup() {
        let (control, state) = RecordingControl::new();
        let mut session = TerminalSession::start(control).unwrap();
        state.borrow_mut().operations.clear();
        state
            .borrow_mut()
            .failures
            .insert(Operation::EndSynchronizedOutput, 1);

        assert!(
            session
                .synchronized_output(true, || Ok::<_, anyhow::Error>(()))
                .is_err()
        );
        assert!(session.synchronized_frame_open);
        state.borrow_mut().operations.clear();
        session.cleanup().unwrap();
        assert_eq!(
            state.borrow().operations.first(),
            Some(&Operation::EndSynchronizedOutput)
        );
    }

    #[test]
    fn unsupported_keyboard_enhancement_is_optional_and_not_popped() {
        let (control, state) = RecordingControl::new();
        {
            let mut state = state.borrow_mut();
            state.failures.insert(Operation::PushKeyboardEnhancement, 1);
            state.failure_kinds.insert(
                Operation::PushKeyboardEnhancement,
                io::ErrorKind::Unsupported,
            );
        }

        let mut session = TerminalSession::start(control).unwrap();
        assert!(!session.completed.keyboard_enhancement);
        session.cleanup().unwrap();

        let mut expected = setup_operations();
        expected.extend(
            cleanup_operations()
                .into_iter()
                .filter(|operation| *operation != Operation::PopKeyboardEnhancement),
        );
        assert_eq!(state.borrow().operations, expected);
    }

    #[test]
    fn partial_setup_failure_rolls_back_completed_steps() {
        let (control, state) = RecordingControl::new();
        state
            .borrow_mut()
            .failures
            .insert(Operation::EnableMouse, 1);

        assert!(TerminalSession::start(control).is_err());
        assert_eq!(
            state.borrow().operations,
            vec![
                Operation::EnableRaw,
                Operation::EnterAlternate,
                Operation::EnableFocus,
                Operation::EnableMouse,
                Operation::DisableFocus,
                Operation::LeaveAlternate,
                Operation::DisableRaw,
                Operation::ShowCursor,
            ]
        );
    }

    #[test]
    fn cleanup_continues_after_a_step_fails() {
        let (control, state) = RecordingControl::new();
        let mut session = TerminalSession::start(control).unwrap();
        state.borrow_mut().operations.clear();
        state
            .borrow_mut()
            .failures
            .insert(Operation::DisableBracketedPaste, 1);

        assert!(session.cleanup().is_err());
        assert_eq!(state.borrow().operations, cleanup_operations());

        state.borrow_mut().operations.clear();
        drop(session);
        assert_eq!(
            state.borrow().operations,
            vec![Operation::DisableBracketedPaste]
        );
    }

    #[test]
    fn raw_mode_is_retried_after_a_transient_mouse_cleanup_failure() {
        let (control, state) = RecordingControl::new();
        let mut session = TerminalSession::start(control).unwrap();
        state.borrow_mut().operations.clear();
        state
            .borrow_mut()
            .failures
            .insert(Operation::DisableMouse, 1);

        assert!(session.cleanup().is_err());
        assert_eq!(state.borrow().operations, cleanup_operations());

        state.borrow_mut().operations.clear();
        drop(session);
        assert_eq!(
            state.borrow().operations,
            vec![Operation::DisableMouse, Operation::DisableRaw]
        );
    }

    #[test]
    fn event_loop_error_still_cleans_up_terminal() {
        let (control, state) = RecordingControl::new();
        let result = with_terminal_session(control, |_session| Err(anyhow!("event loop failed")));

        assert_eq!(result.unwrap_err().to_string(), "event loop failed");
        let mut expected = setup_operations();
        expected.extend(cleanup_operations());
        assert_eq!(state.borrow().operations, expected);
    }

    #[test]
    fn unwinding_still_cleans_up_terminal() {
        let (control, state) = RecordingControl::new();
        let unwind = catch_unwind(AssertUnwindSafe(|| {
            let _ = with_terminal_session(control, |_session| -> anyhow::Result<()> {
                panic!("event loop panic");
            });
        }));

        assert!(unwind.is_err());
        let mut expected = setup_operations();
        expected.extend(cleanup_operations());
        assert_eq!(state.borrow().operations, expected);
    }

    #[test]
    fn focus_and_resize_reassert_capture_without_pushing_keyboard_state() {
        let (control, state) = RecordingControl::new();
        let mut session = TerminalSession::start(control).unwrap();
        state.borrow_mut().operations.clear();

        session.reassert_capture(RecaptureReason::FocusGained);
        assert_eq!(
            state.borrow().operations,
            vec![
                Operation::EnableRaw,
                Operation::EnableMouse,
                Operation::EnableBracketedPaste,
            ],
            "a focus report proves focus reporting is on; asking again makes ghostty report again"
        );

        state.borrow_mut().operations.clear();
        session.reassert_capture(RecaptureReason::Resize);
        assert_eq!(
            state.borrow().operations,
            vec![
                Operation::EnableRaw,
                Operation::EnableFocus,
                Operation::EnableMouse,
                Operation::EnableBracketedPaste,
            ]
        );
    }

    #[test]
    fn only_a_focus_change_or_resize_recaptures_the_terminal() {
        let gained = SessionEvent::Recapture(RecaptureReason::FocusGained);
        let resized = SessionEvent::Recapture(RecaptureReason::Resize);
        assert_eq!(session_event(&Event::FocusGained, false), gained);
        assert_eq!(
            session_event(&Event::FocusGained, true),
            SessionEvent::Ignore,
            "a focus report while focused, such as ghostty's answer to ?1004h, changes nothing"
        );
        assert_eq!(session_event(&Event::Resize(120, 40), true), resized);
        assert_eq!(session_event(&Event::Resize(120, 40), false), resized);
        assert_eq!(session_event(&Event::FocusLost, true), SessionEvent::App);
        assert_eq!(
            session_event(&Event::Paste("x".into()), true),
            SessionEvent::App
        );
    }

    /// A terminal that answers every `?1004h` with a focus report, as ghostty
    /// does, settles after one recapture instead of looping.
    #[test]
    fn a_terminal_answering_focus_requests_does_not_loop() {
        let (control, state) = RecordingControl::new();
        let mut session = TerminalSession::start(control).unwrap();
        let mut focused = true;
        let mut recaptures = 0;
        // The startup capture sent ?1004h, and the window lost focus once.
        let mut pending = vec![Event::FocusGained, Event::FocusLost, Event::FocusGained];
        while let Some(event) = (!pending.is_empty()).then(|| pending.remove(0)) {
            assert!(recaptures < 10, "focus reports kept recapturing");
            state.borrow_mut().operations.clear();
            match session_event(&event, focused) {
                SessionEvent::Recapture(reason) => {
                    recaptures += 1;
                    session.reassert_capture(reason);
                    focused = true;
                }
                SessionEvent::Ignore => {}
                SessionEvent::App => focused = !matches!(event, Event::FocusLost),
            }
            let answers = state
                .borrow()
                .operations
                .iter()
                .filter(|operation| **operation == Operation::EnableFocus)
                .count();
            pending.extend(std::iter::repeat_n(Event::FocusGained, answers));
        }
        assert_eq!(recaptures, 1, "only the gain after the loss recaptures");
    }

    #[test]
    fn mouse_mode_off_releases_the_mouse_and_recovery_leaves_it_released() {
        let (control, state) = RecordingControl::new();
        let mut session = TerminalSession::start(control).unwrap();
        state.borrow_mut().operations.clear();

        session.set_mouse_capture(false).unwrap();
        session.set_mouse_capture(false).unwrap();
        assert_eq!(state.borrow().operations, vec![Operation::DisableMouse]);

        state.borrow_mut().operations.clear();
        session.reassert_capture(RecaptureReason::FocusGained);
        assert!(
            !state.borrow().operations.contains(&Operation::EnableMouse),
            "focus recovery keeps the terminal's selection"
        );

        state.borrow_mut().operations.clear();
        session.cleanup().unwrap();
        assert!(
            !state.borrow().operations.contains(&Operation::DisableMouse),
            "nothing to release at exit"
        );

        let (control, state) = RecordingControl::new();
        let mut session = TerminalSession::start(control).unwrap();
        session.set_mouse_capture(false).unwrap();
        state.borrow_mut().operations.clear();
        session.set_mouse_capture(true).unwrap();
        assert_eq!(state.borrow().operations, vec![Operation::EnableMouse]);
        session.cleanup().unwrap();
        assert!(state.borrow().operations.contains(&Operation::DisableMouse));
    }

    #[test]
    fn healthy_console_mode_has_no_drift() {
        assert_eq!(classify_console_mode(REQUIRED_CAPTURE_MODE), None);
    }

    #[test]
    fn quick_edit_console_mode_is_detected_and_repaired() {
        let mode = REQUIRED_CAPTURE_MODE | ENABLE_QUICK_EDIT_MODE;
        let drift = classify_console_mode(mode).unwrap();
        assert!(drift.quick_edit_enabled);
        assert_eq!(repaired_console_mode(mode), REQUIRED_CAPTURE_MODE);
    }

    #[test]
    fn missing_mouse_console_flags_are_detected_and_repaired() {
        let mode = ENABLE_EXTENDED_FLAGS;
        let drift = classify_console_mode(mode).unwrap();
        assert_eq!(
            drift.missing_capture_flags,
            ENABLE_MOUSE_INPUT | ENABLE_WINDOW_INPUT
        );
        assert_eq!(repaired_console_mode(mode), REQUIRED_CAPTURE_MODE);
    }

    #[test]
    fn cooked_input_drift_is_detected_and_repaired() {
        let mode = REQUIRED_CAPTURE_MODE | COOKED_INPUT_MODE;
        let drift = classify_console_mode(mode).unwrap();
        assert_eq!(drift.cooked_input_flags, COOKED_INPUT_MODE);
        assert_eq!(repaired_console_mode(mode), REQUIRED_CAPTURE_MODE);
    }
}
