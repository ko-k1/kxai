use std::io;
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
use ratatui::{Terminal, backend::CrosstermBackend};

use crate::app::App;
use crate::event::{handle_key, handle_mouse, handle_paste};

const DIAGNOSTIC_LOG_INTERVAL: Duration = Duration::from_secs(5);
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
    #[cfg(windows)]
    next_console_health_check: Instant,
}

impl<C: TerminalControl> TerminalSession<C> {
    fn start(control: C) -> io::Result<Self> {
        let mut session = Self {
            control,
            completed: CompletedTerminalSteps::default(),
            diagnostics: DiagnosticLogLimiter::default(),
            #[cfg(windows)]
            next_console_health_check: Instant::now() + CONSOLE_HEALTH_CHECK_INTERVAL,
        };

        session.control.enable_raw_mode()?;
        session.completed.raw_mode = true;

        session.control.enter_alternate_screen()?;
        session.completed.alternate_screen = true;

        session.control.enable_focus_reporting()?;
        session.completed.focus_reporting = true;

        session.control.enable_mouse_capture()?;
        session.completed.mouse_capture = true;

        session.control.enable_bracketed_paste()?;
        session.completed.bracketed_paste = true;

        match session.control.push_keyboard_enhancement() {
            Ok(()) => session.completed.keyboard_enhancement = true,
            Err(error) if error.kind() == io::ErrorKind::Unsupported => {
                tracing::debug!(
                    %error,
                    "terminal keyboard enhancement is unavailable; continuing without it"
                );
            }
            Err(error) => return Err(error),
        }

        Ok(session)
    }

    fn reassert_capture(&mut self, reason: RecaptureReason) {
        let mut failures = Vec::new();
        Self::record_failure(
            &mut failures,
            "enable raw mode",
            self.control.enable_raw_mode(),
        );
        Self::record_failure(
            &mut failures,
            "enable focus reporting",
            self.control.enable_focus_reporting(),
        );
        Self::record_failure(
            &mut failures,
            "enable mouse capture",
            self.control.enable_mouse_capture(),
        );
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

fn recover_for_event<C: TerminalControl>(session: &mut TerminalSession<C>, event: &Event) -> bool {
    let reason = match event {
        Event::FocusGained => RecaptureReason::FocusGained,
        Event::Resize(_, _) => RecaptureReason::Resize,
        _ => return false,
    };
    session.reassert_capture(reason);
    true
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

pub fn run(app: &mut App) -> anyhow::Result<()> {
    with_terminal_session(SystemTerminalControl, |session| {
        let backend = CrosstermBackend::new(io::stdout());
        let mut terminal = Terminal::new(backend)?;
        terminal.clear()?;
        run_loop(&mut terminal, app, Duration::from_millis(100), session)
    })
}

fn run_loop<C: TerminalControl>(
    terminal: &mut Terminal<CrosstermBackend<io::Stdout>>,
    app: &mut App,
    tick_rate: Duration,
    session: &mut TerminalSession<C>,
) -> anyhow::Result<()> {
    loop {
        session.maintain_console_mode();
        crate::update::tick(app);

        terminal.draw(|f| crate::view::draw(f, app))?;

        if crossterm::event::poll(tick_rate)? {
            let event = crossterm::event::read()?;
            if recover_for_event(session, &event) {
                terminal.clear()?;
                terminal.draw(|f| crate::view::draw(f, app))?;
                continue;
            }

            match event {
                Event::Key(key) => {
                    let quit = handle_key(key, app);
                    if quit {
                        return Ok(());
                    }
                }
                Event::Mouse(mouse) => {
                    handle_mouse(mouse, app);
                }
                Event::Paste(text) => {
                    handle_paste(&text, app);
                }
                Event::FocusGained | Event::FocusLost | Event::Resize(_, _) => {}
            }
        }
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
    }

    #[derive(Default)]
    struct RecordingState {
        operations: Vec<Operation>,
        failures: HashMap<Operation, usize>,
        failure_kinds: HashMap<Operation, io::ErrorKind>,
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

        assert!(recover_for_event(&mut session, &Event::FocusGained));
        assert_eq!(
            state.borrow().operations,
            vec![
                Operation::EnableRaw,
                Operation::EnableFocus,
                Operation::EnableMouse,
                Operation::EnableBracketedPaste,
            ]
        );

        state.borrow_mut().operations.clear();
        assert!(recover_for_event(&mut session, &Event::Resize(120, 40)));
        assert_eq!(
            state.borrow().operations,
            vec![
                Operation::EnableRaw,
                Operation::EnableFocus,
                Operation::EnableMouse,
                Operation::EnableBracketedPaste,
            ]
        );

        state.borrow_mut().operations.clear();
        assert!(!recover_for_event(&mut session, &Event::FocusLost));
        assert!(state.borrow().operations.is_empty());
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
