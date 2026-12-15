//! The terminal the TUI holds while it runs: raw mode, the alternate screen,
//! focus, mouse, paste, and keyboard reporting taken in order and given back
//! in reverse (also on error and unwind), recaptured after a focus gain or
//! resize, and, on Windows, the console input mode repaired when it drifts.

use std::io::{self, IsTerminal, Write};
#[cfg(windows)]
use std::time::Duration;
use std::time::Instant;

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

use crate::render::TerminalWidthProfile;

use super::DIAGNOSTIC_LOG_INTERVAL;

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

pub(super) trait TerminalControl {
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
    /// Whether the terminal speaks the kitty keyboard protocol, the only way
    /// Shift+Enter, Ctrl+Enter, and Ctrl+Backspace arrive apart from Enter
    /// and Ctrl+H; `None` when the terminal cannot be asked.
    fn keyboard_protocol(&mut self) -> io::Result<Option<bool>>;
    /// The colour behind a cell with no background of its own, as 8-bit
    /// channels; `None` when the terminal cannot be asked or does not say.
    fn backdrop(&mut self) -> io::Result<Option<(u8, u8, u8)>> {
        Ok(None)
    }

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

pub(super) struct SystemTerminalControl;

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

    fn keyboard_protocol(&mut self) -> io::Result<Option<bool>> {
        // WHY: crossterm answers `false` on Windows unasked, while the console
        // API there reports every modifier anyway.
        if cfg!(windows) {
            return Ok(None);
        }
        if !io::stdout().is_terminal()
            || std::env::var_os("TERM").is_some_and(|term| term == "dumb")
        {
            return Ok(None);
        }
        // WHY: crossterm sends `CSI ? u` then a primary device attributes
        // query and reads the replies with its own event reader, keeping keys
        // typed meanwhile; a terminal answering only the second lacks the
        // protocol (the kitty protocol's documented detection).
        crossterm::terminal::supports_keyboard_enhancement().map(Some)
    }

    #[cfg(unix)]
    fn backdrop(&mut self) -> io::Result<Option<(u8, u8, u8)>> {
        if !io::stdout().is_terminal()
            || std::env::var_os("TERM").is_some_and(|term| term == "dumb")
        {
            return Ok(None);
        }
        super::backdrop::query(super::backdrop::REPLY_TIMEOUT)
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

pub(super) struct TerminalSession<C: TerminalControl> {
    pub(super) control: C,
    completed: CompletedTerminalSteps,
    diagnostics: DiagnosticLogLimiter,
    synchronized_frame_open: bool,
    /// The mouse belongs to the app (`false` under `[mouse] mode = "off"`),
    /// so recovery after focus or resize captures it again only then.
    mouse_wanted: bool,
    /// See `legacy_keys`; asked once at start, like the width profile.
    legacy_keys: bool,
    /// The terminal answered the width probe, so it answers queries.
    answers_queries: bool,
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
            legacy_keys: false,
            answers_queries: false,
            #[cfg(windows)]
            next_console_health_check: Instant::now() + CONSOLE_HEALTH_CHECK_INTERVAL,
        };
        session.capture()?;
        session.detect_width_profile();
        session.detect_keyboard_protocol();
        session.detect_backdrop();
        Ok(session)
    }

    /// Ask whether the terminal took the kitty keyboard protocol koteli
    /// pushed. WHY only after a push it accepted: where the push is refused
    /// (the Windows console) keys arrive with their modifiers through the
    /// console API, so there is nothing to warn about and no reply to wait for.
    fn detect_keyboard_protocol(&mut self) {
        if !self.completed.keyboard_enhancement {
            return;
        }
        let answer = self.control.keyboard_protocol().unwrap_or_else(|error| {
            tracing::debug!(%error, "keyboard protocol query failed; assuming it is spoken");
            None
        });
        tracing::debug!(?answer, "terminal keyboard protocol");
        self.legacy_keys = answer == Some(false);
    }

    /// Learn the colour behind a transparent cell, so fades on a theme that
    /// leaves the background to the terminal blend with it. Asked once: a
    /// terminal that does not say keeps fades from painting such a cell.
    ///
    /// WHY only a terminal that answered the width probe: one that answers
    /// no query would hold startup for the whole wait, and keys typed during
    /// it are read by the query and lost.
    fn detect_backdrop(&mut self) {
        if !self.answers_queries {
            crate::theme::set_backdrop(None);
            return;
        }
        let backdrop = self.control.backdrop().unwrap_or_else(|error| {
            tracing::debug!(%error, "terminal background query failed");
            None
        });
        tracing::debug!(?backdrop, "terminal background");
        crate::theme::set_backdrop(backdrop.map(|(r, g, b)| ratatui::style::Color::Rgb(r, g, b)));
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
        self.answers_queries = measured.is_some();
        crate::render::set_active_profile(profile);
    }

    /// The terminal sends Shift+Enter as Enter: it took the keyboard
    /// enhancement push but answered without the kitty keyboard protocol.
    pub(super) fn legacy_keys(&self) -> bool {
        self.legacy_keys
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
    pub(super) fn suspend<T>(&mut self, body: impl FnOnce() -> T) -> io::Result<T> {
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
    pub(super) fn set_mouse_capture(&mut self, capture: bool) -> io::Result<()> {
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

    pub(super) fn reassert_capture(&mut self, reason: RecaptureReason) {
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

    pub(super) fn maintain_console_mode(&mut self) {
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

    pub(super) fn synchronized_output<T>(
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
pub(super) enum RecaptureReason {
    FocusGained,
    Resize,
}

/// What the loop does with an event before the app sees it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum SessionEvent {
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
pub(super) fn session_event(event: &Event, focused: bool) -> SessionEvent {
    match event {
        Event::FocusGained if focused => SessionEvent::Ignore,
        Event::FocusGained => SessionEvent::Recapture(RecaptureReason::FocusGained),
        Event::Resize(_, _) => SessionEvent::Recapture(RecaptureReason::Resize),
        _ => SessionEvent::App,
    }
}

pub(super) fn with_terminal_session<C, F>(control: C, body: F) -> anyhow::Result<()>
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

    use super::*;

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
        /// What `keyboard_protocol` answers, or `Err` to fail; unset, a
        /// terminal that speaks the kitty keyboard protocol.
        protocol: Option<Result<Option<bool>, io::ErrorKind>>,
        protocol_queries: usize,
        /// What `backdrop` answers; unset, a terminal that does not say.
        backdrop: Option<(u8, u8, u8)>,
        backdrop_queries: usize,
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

        fn keyboard_protocol(&mut self) -> io::Result<Option<bool>> {
            let mut state = self.state.borrow_mut();
            state.protocol_queries += 1;
            match state.protocol {
                Some(Ok(answer)) => Ok(answer),
                Some(Err(kind)) => Err(io::Error::new(kind, "no keyboard flags reply")),
                None => Ok(Some(true)),
            }
        }

        fn backdrop(&mut self) -> io::Result<Option<(u8, u8, u8)>> {
            let mut state = self.state.borrow_mut();
            state.backdrop_queries += 1;
            Ok(state.backdrop)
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
    fn start_learns_the_backdrop_only_from_a_terminal_that_answers() {
        use ratatui::style::Color;
        let start = |advance: Option<Result<Option<u16>, io::ErrorKind>>| {
            let (control, state) = RecordingControl::new();
            state.borrow_mut().advance = advance;
            state.borrow_mut().backdrop = Some((10, 12, 16));
            crate::theme::set_backdrop(Some(Color::Rgb(1, 1, 1)));
            let mut session = TerminalSession::start(control).unwrap();
            session.cleanup().unwrap();
            let queries = state.borrow().backdrop_queries;
            (queries, crate::theme::backdrop())
        };
        assert_eq!(start(Some(Ok(Some(2)))), (1, Some(Color::Rgb(10, 12, 16))));
        for silent in [Some(Ok(None)), Some(Err(io::ErrorKind::TimedOut))] {
            assert_eq!(start(silent), (0, None), "never asked: {silent:?}");
        }
        crate::theme::set_backdrop(None);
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

    fn legacy_keys_after_start(
        protocol: Option<Result<Option<bool>, io::ErrorKind>>,
    ) -> (bool, usize) {
        let (control, state) = RecordingControl::new();
        state.borrow_mut().protocol = protocol;
        let mut session = TerminalSession::start(control).unwrap();
        let legacy = session.legacy_keys();
        session.cleanup().unwrap();
        let queries = state.borrow().protocol_queries;
        (legacy, queries)
    }

    #[test]
    fn only_a_terminal_answering_without_the_keyboard_protocol_has_legacy_keys() {
        assert_eq!(legacy_keys_after_start(Some(Ok(Some(false)))), (true, 1));
        for protocol in [
            Some(Ok(Some(true))),
            // Cannot ask (not a terminal, `TERM=dumb`, Windows): no claim.
            Some(Ok(None)),
            Some(Err(io::ErrorKind::Other)),
        ] {
            assert_eq!(
                legacy_keys_after_start(protocol),
                (false, 1),
                "{protocol:?}"
            );
        }
    }

    #[test]
    fn a_refused_keyboard_enhancement_push_is_not_followed_by_a_query() {
        let (control, state) = RecordingControl::new();
        {
            let mut state = state.borrow_mut();
            state.protocol = Some(Ok(Some(false)));
            state.failures.insert(Operation::PushKeyboardEnhancement, 1);
            state.failure_kinds.insert(
                Operation::PushKeyboardEnhancement,
                io::ErrorKind::Unsupported,
            );
        }
        let mut session = TerminalSession::start(control).unwrap();
        assert!(!session.legacy_keys());
        session.cleanup().unwrap();
        assert_eq!(state.borrow().protocol_queries, 0);
    }

    #[test]
    fn suspend_keeps_the_keyboard_protocol_answer() {
        let (control, state) = RecordingControl::new();
        state.borrow_mut().protocol = Some(Ok(Some(false)));
        let mut session = TerminalSession::start(control).unwrap();
        state.borrow_mut().protocol = Some(Ok(Some(true)));
        session.suspend(|| ()).unwrap();
        assert!(session.legacy_keys());
        session.cleanup().unwrap();
        assert_eq!(state.borrow().protocol_queries, 1);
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
