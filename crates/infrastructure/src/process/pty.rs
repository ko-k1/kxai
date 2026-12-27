//! A blocking PTY runner for host-mode interactive `bash`.
//!
//! WHY: `sudo`, `passwd`, `ssh`, and `read -p` need a real terminal and a
//! stdin they can read from. The existing pipe runner gives the command
//! `Stdio::null()` stdin and no controlling terminal, so those prompts hang
//! or fail. This runner opens a pseudo-terminal, spawns the shell in it as the
//! leader of a fresh session, streams output to a [`ToolOutputSink`], and
//! accepts bounded line input typed into the command's terminal.
//!
//! The blocking PTY work runs on `tokio::task::spawn_blocking` so the async
//! process loop stays responsive. Input arrives through a `std::sync::mpsc`
//! receiver the caller feeds; the sender end lives in the daemon's
//! [`crate::tools::InteractiveInputs`] registry. Each received line is written
//! to the PTY followed by a newline, as if the user pressed Enter.
//!
//! The typed line never enters the conversation history, session replay, or
//! logs: only the command's own terminal echo and output are its result.

use std::io::Read;
use std::os::fd::BorrowedFd;
use std::os::unix::net::UnixStream;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;
use std::time::{Duration, Instant};

use portable_pty::{CommandBuilder, MasterPty, PtySize, native_pty_system};

use koteli_core::tool::{ToolOutputSink, ToolOutputStream};

use crate::process::{Killed, MAX_PROCESS_STREAM_BYTES, ProcessError, ProcessOutput, how_it_ended};

/// Run `command` as `bash -c {command}` in a PTY, streaming output to `sink`
/// while accepting lines from `input_rx`. The command runs in `workdir` with
/// `TERM=xterm-256color`.
///
/// `input_rx` is drained line by line; each line is written to the PTY
/// followed by a newline. When the channel closes (the caller dropped its
/// sender) no more input is sent.
///
/// Returns the command's merged terminal output as stdout, all it printed
/// until it ended, and its exit code or what killed it.
/// Because a PTY merges stdout and stderr into a single stream, `stderr` is
/// always empty; all output (including error-stream writes) appears in
/// `stdout`. A timeout kills the process, and the output says so. Dropping the returned future kills it too.
#[cfg(unix)]
pub(crate) async fn run_shell_interactive_streaming(
    command: String,
    workdir: Option<PathBuf>,
    timeout: Duration,
    sink: Arc<dyn ToolOutputSink>,
    input_rx: std::sync::mpsc::Receiver<String>,
) -> Result<ProcessOutput, ProcessError> {
    let running = Arc::new(AtomicBool::new(true));
    // WHY a guard: a stopped turn drops its call's future (I-092, D33), but
    // not the blocking thread, which ran the command on to its timeout,
    // held the call's output sink, and kept the runtime from shutting down
    // (I-101 S6).
    let cancel = CancelOnDrop(Arc::new(AtomicBool::new(false)));
    let cancelled = cancel.0.clone();

    tokio::task::spawn_blocking(move || {
        run_pty_blocking(
            command, workdir, timeout, sink, input_rx, running, cancelled,
        )
    })
    .await
    .map_err(|error| ProcessError::Io(error.to_string()))?
}

/// Raises its flag when dropped: when the future that runs a command ends,
/// finished or dropped. The command's wait loop kills a command still
/// running once the flag is up.
#[cfg(unix)]
struct CancelOnDrop(Arc<AtomicBool>);

#[cfg(unix)]
impl Drop for CancelOnDrop {
    fn drop(&mut self) {
        self.0.store(true, Ordering::Release);
    }
}

/// Make reads of `terminal` return at once when it holds nothing to read.
#[cfg(unix)]
fn read_without_waiting(terminal: &dyn MasterPty) -> std::io::Result<()> {
    let fd = terminal
        .as_raw_fd()
        .ok_or(std::io::ErrorKind::Unsupported)?;
    // SAFETY: `terminal` owns the descriptor and outlives this borrow.
    let own = unsafe { BorrowedFd::borrow_raw(fd) }.try_clone_to_owned()?;
    // WHY a socket's type: std sets this mode on any descriptor, but offers
    // it only there. The mode is the open terminal's, whichever descriptor
    // of it sets it, so the reader has it too.
    UnixStream::from(own).set_nonblocking(true)
}

/// Read what the terminal holds, at most [`MOST_READ_AT_ONCE`], into
/// `printed` and to `sink`. Returns whether it held anything.
#[cfg(unix)]
fn read_printed(reader: &mut dyn Read, printed: &mut Vec<u8>, sink: &dyn ToolOutputSink) -> bool {
    let mut read = Vec::new();
    // Its error only says that there is no more for now, or that no process
    // has the terminal open; what was read before it is in `read`.
    let _ = reader.take(MOST_READ_AT_ONCE).read_to_end(&mut read);
    if read.is_empty() {
        return false;
    }
    let room = MAX_PROCESS_STREAM_BYTES.saturating_sub(printed.len());
    printed.extend_from_slice(&read[..read.len().min(room)]);
    sink.output(ToolOutputStream::Stdout, &read);
    true
}

/// Blocking PTY work: open the terminal, spawn the shell, stream output and
/// input concurrently, then wait for the command with a timeout.
#[cfg(unix)]
fn run_pty_blocking(
    command: String,
    workdir: Option<PathBuf>,
    timeout: Duration,
    sink: Arc<dyn ToolOutputSink>,
    input_rx: std::sync::mpsc::Receiver<String>,
    running: Arc<AtomicBool>,
    cancelled: Arc<AtomicBool>,
) -> Result<ProcessOutput, ProcessError> {
    let pty_system = native_pty_system();
    let pair = pty_system
        .openpty(PtySize {
            rows: 40,
            cols: 120,
            pixel_width: 0,
            pixel_height: 0,
        })
        .map_err(|error| ProcessError::Io(format!("failed to open pseudo-terminal: {error}")))?;
    read_without_waiting(pair.master.as_ref())
        .map_err(|error| ProcessError::Io(format!("failed to set up pseudo-terminal: {error}")))?;

    let mut command_builder = CommandBuilder::new("bash");
    command_builder.arg("-c");
    command_builder.arg(command);
    if let Some(workdir) = &workdir {
        command_builder.cwd(workdir);
    }
    command_builder.env("TERM", "xterm-256color");

    let mut child = pair.slave.spawn_command(command_builder).map_err(|error| {
        ProcessError::Io(format!(
            "failed to spawn command in pseudo-terminal: {error}"
        ))
    })?;
    // The slave side moves into the child; close our copy so the master sees
    // EOF once the last process holding the slave exits.
    drop(pair.slave);

    let mut reader = pair.master.try_clone_reader().map_err(|error| {
        ProcessError::Io(format!("failed to clone pseudo-terminal reader: {error}"))
    })?;
    let mut writer = pair.master.take_writer().map_err(|error| {
        ProcessError::Io(format!("failed to take pseudo-terminal writer: {error}"))
    })?;

    let running_in = running.clone();
    let input_thread = thread::spawn(move || {
        while running_in.load(Ordering::Acquire) {
            match input_rx.recv_timeout(Duration::from_millis(50)) {
                Ok(line) => {
                    let _ = writer.write_all(line.as_bytes());
                    let _ = writer.write_all(b"\n");
                    let _ = writer.flush();
                }
                Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => break,
                Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {}
            }
        }
    });

    // Read what the command prints until it has ended, enforcing the timeout
    // and the caller's drop. Killing the shell, the session leader, hangs up
    // its terminal, so the kernel ends what it started in the foreground
    // (`sleep 300 &` in a shell without job control) as well.
    //
    // WHY one loop, and no thread that reads: all a command prints is in its
    // terminal by the time it ends, so the read after its end was seen finds
    // the rest, however late this thread runs. A reading thread had to be
    // told when to stop: it stopped with output still unread, or it stayed,
    // and held the sink and with it the turn, for as long as a process the
    // command had left behind kept the terminal open (T-466).
    //
    // WHY tick: the sink coalesces chunks that arrive within its emit
    // interval and only flushes them on the next chunk or tick. A prompt
    // written right after other output (`Sorry, try again.` then
    // `[sudo] password for …:`) is followed by silence while the command
    // waits for input, so without a tick it never reached the screen.
    let start = Instant::now();
    let mut last_tick = start;
    let mut printed = Vec::new();
    let mut nap = SHORTEST_NAP;
    let (exit_code, killed) = loop {
        if last_tick.elapsed() >= SINK_TICK_INTERVAL {
            sink.tick();
            last_tick = Instant::now();
        }
        // INVARIANT: asked before the read, never after it.
        let ended = match child.try_wait() {
            Ok(Some(status)) => Some(how_it_ended(&status)),
            Ok(None) if start.elapsed() >= timeout || cancelled.load(Ordering::Acquire) => {
                let _ = child.kill();
                Some((-1, Some(Killed::TimeLimit(timeout))))
            }
            Ok(None) => None,
            Err(_) => Some((-1, None)),
        };
        let any = read_printed(reader.as_mut(), &mut printed, sink.as_ref());
        if let Some(ended) = ended {
            break ended;
        }
        nap = if any {
            SHORTEST_NAP
        } else {
            (nap * 2).min(LONGEST_NAP)
        };
        thread::sleep(nap);
    };

    // WHY after the last read: closing the input, as its thread's end does,
    // types a newline, whose echo is no output of the command.
    running.store(false, Ordering::Release);
    let _ = input_thread.join();

    Ok(ProcessOutput {
        exit_code,
        killed,
        stdout: printed,
        stderr: Vec::new(),
    })
}

/// The most one look at the terminal reads: more than a terminal holds, so a
/// command that has ended is read to its end, and little enough that one
/// printing without end is still stopped in time.
#[cfg(unix)]
const MOST_READ_AT_ONCE: u64 = 1024 * 1024;

/// How long to wait between two looks at the command and its terminal: the
/// shortest after a look that found output, since a command stops when its
/// terminal is full, then twice as long each time up to the longest.
#[cfg(unix)]
const SHORTEST_NAP: Duration = Duration::from_millis(1);
#[cfg(unix)]
const LONGEST_NAP: Duration = Duration::from_millis(20);

/// How often the sink is ticked while the command runs, matching the pipe
/// runner, so coalesced output is flushed even when the command goes quiet.
#[cfg(unix)]
const SINK_TICK_INTERVAL: Duration = Duration::from_millis(50);

/// Non-unix platforms: PTY-based interactive input is not yet implemented.
#[cfg(not(unix))]
pub(crate) async fn run_shell_interactive_streaming(
    _command: String,
    _workdir: Option<PathBuf>,
    _timeout: Duration,
    _sink: Arc<dyn ToolOutputSink>,
    _input_rx: std::sync::mpsc::Receiver<String>,
) -> Result<ProcessOutput, ProcessError> {
    Err(ProcessError::Io(
        "interactive bash is not available on this platform yet".into(),
    ))
}

#[cfg(unix)]
#[cfg(test)]
mod tests {
    use super::*;
    use koteli_core::tool::ToolOutputStream;

    #[derive(Default)]
    struct RecordingSink {
        chunks: std::sync::Mutex<Vec<u8>>,
    }

    impl ToolOutputSink for RecordingSink {
        fn output(&self, _stream: ToolOutputStream, bytes: &[u8]) {
            self.chunks.lock().unwrap().extend_from_slice(bytes);
        }
    }

    #[tokio::test]
    async fn pty_shows_prompt_instead_of_hanging_on_read() {
        let sink = Arc::new(RecordingSink::default());
        let (tx, rx) = std::sync::mpsc::channel();
        let workdir = std::env::temp_dir();
        let result = run_shell_interactive_streaming(
            "read -p 'Name? ' x; echo \"got:$x\"".to_owned(),
            Some(workdir),
            Duration::from_secs(5),
            sink.clone(),
            rx,
        );
        let send = async move {
            tokio::time::sleep(Duration::from_millis(300)).await;
            tx.send("Alice".into()).unwrap();
        };
        let (output, ()) = tokio::join!(result, send);
        let output = output.unwrap();
        let text = String::from_utf8_lossy(&sink.chunks.lock().unwrap()).to_string();
        assert_eq!(output.exit_code, 0);
        assert!(text.contains("got:Alice"), "{text:?}");
    }

    /// Counts ticks that arrive after some output was seen.
    #[derive(Default)]
    struct TickingSink {
        seen_output: std::sync::atomic::AtomicBool,
        ticks_after_output: std::sync::atomic::AtomicUsize,
    }

    impl ToolOutputSink for TickingSink {
        fn output(&self, _stream: ToolOutputStream, _bytes: &[u8]) {
            self.seen_output.store(true, Ordering::Release);
        }

        fn tick(&self) {
            if self.seen_output.load(Ordering::Acquire) {
                self.ticks_after_output.fetch_add(1, Ordering::AcqRel);
            }
        }
    }

    /// Regression: the chat sink coalesces chunks and flushes them only on
    /// the next chunk or tick. A prompt written right after other output
    /// (`Sorry, try again.` then `[sudo] password …:`) and followed by
    /// silence never reached the screen because the PTY runner never ticked.
    #[tokio::test]
    async fn pty_ticks_the_sink_while_a_prompt_waits_silently() {
        let sink = Arc::new(TickingSink::default());
        let (_tx, rx) = std::sync::mpsc::channel();
        let output = run_shell_interactive_streaming(
            "printf 'Sorry, try again.\\n'; printf '[sudo] password: '; sleep 1".to_owned(),
            Some(std::env::temp_dir()),
            Duration::from_secs(5),
            sink.clone(),
            rx,
        )
        .await
        .unwrap();
        assert_eq!(output.exit_code, 0);
        let ticks = sink.ticks_after_output.load(Ordering::Acquire);
        // One second of silence at 50 ms per tick; allow for scheduling.
        assert!(ticks >= 5, "only {ticks} ticks while the prompt waited");
    }

    #[tokio::test]
    async fn pty_timeout_kills_command_and_no_orphan() {
        let sink = Arc::new(RecordingSink::default());
        let (_tx, rx) = std::sync::mpsc::channel();
        let workdir = std::env::temp_dir();
        let result = run_shell_interactive_streaming(
            "sleep 300 & echo child:$!; wait".to_owned(),
            Some(workdir),
            Duration::from_millis(700),
            sink.clone(),
            rx,
        );
        let output = result.await.unwrap();
        let text = String::from_utf8_lossy(&sink.chunks.lock().unwrap()).to_string();
        assert_eq!(output.exit_code, -1, "{text:?}");
        assert_eq!(
            output.killed,
            Some(Killed::TimeLimit(Duration::from_millis(700)))
        );
        let child = text
            .lines()
            .find_map(|line| line.trim().strip_prefix("child:"))
            .expect("child pid in output");
        std::thread::sleep(Duration::from_millis(300));
        assert!(
            !std::path::Path::new(&format!("/proc/{child}")).exists(),
            "child {child} survived the timeout"
        );
    }

    /// Whether `pid` still runs: neither gone nor a zombie left to reap.
    fn running(pid: &str) -> bool {
        std::fs::read_to_string(format!("/proc/{pid}/stat")).is_ok_and(|stat| {
            stat.rsplit_once(')')
                .is_some_and(|(_, rest)| !rest.trim_start().starts_with('Z'))
        })
    }

    /// Busy with the first bytes until the command has ended, so that the
    /// rest is still unread then, as it may be on a busy computer.
    #[derive(Default)]
    struct BusySink {
        shown: RecordingSink,
    }

    impl ToolOutputSink for BusySink {
        fn output(&self, stream: ToolOutputStream, bytes: &[u8]) {
            let first = self.shown.chunks.lock().unwrap().is_empty();
            self.shown.output(stream, bytes);
            let text = String::from_utf8_lossy(bytes);
            if first && let Some(shell) = text.lines().next().and_then(|l| l.strip_prefix("shell:"))
            {
                let deadline = Instant::now() + Duration::from_secs(5);
                while running(shell) && Instant::now() < deadline {
                    thread::sleep(Duration::from_millis(10));
                }
                // Longer than a loop beside the reading takes to see its end.
                thread::sleep(Duration::from_millis(150));
            }
        }
    }

    /// T-466: reading stopped once the command had ended, and what was still
    /// unread was lost, with exit code 0.
    #[tokio::test]
    async fn output_still_unread_when_the_command_ends_is_kept() {
        let sink = Arc::new(BusySink::default());
        let (_tx, rx) = std::sync::mpsc::channel();
        let output = run_shell_interactive_streaming(
            // More than one read of the terminal returns.
            "echo shell:$$; sleep 0.1; seq 1 1000".to_owned(),
            Some(std::env::temp_dir()),
            Duration::from_secs(10),
            sink.clone(),
            rx,
        )
        .await
        .unwrap();

        assert_eq!(output.exit_code, 0);
        let text = String::from_utf8(output.stdout).unwrap();
        let (first, rest) = text.split_once("\r\n").expect("the first line");
        assert!(first.starts_with("shell:"), "{first:?}");
        let printed: String = (1..=1000).map(|n| format!("{n}\r\n")).collect();
        assert!(
            rest == printed,
            "{} of the {} bytes the command printed last, ending {:?}",
            rest.len(),
            printed.len(),
            &rest[rest.len().saturating_sub(12)..]
        );
        let shown = String::from_utf8(sink.shown.chunks.lock().unwrap().clone()).unwrap();
        assert!(shown == text, "shown as it came: {} bytes", shown.len());
    }

    /// The loop sees a timeout only between two looks.
    #[test]
    fn a_look_at_a_terminal_that_never_runs_dry_ends() {
        let sink = RecordingSink::default();
        let mut never_dry = std::io::repeat(b'y').take(32 * MOST_READ_AT_ONCE);

        assert!(read_printed(&mut never_dry, &mut Vec::new(), &sink));

        let shown = sink.chunks.lock().unwrap().len();
        assert_eq!(shown as u64, MOST_READ_AT_ONCE);
    }

    /// T-498, live: `pkill -f` in a turn also ended its own shell, whose
    /// result said "exit code: 1", so the model looked for a fault in what it
    /// had run. Only the shell's own code is an exit code.
    #[tokio::test]
    async fn a_command_killed_by_a_signal_names_it() {
        for (command, exit_code, killed) in [
            ("echo hi; kill -TERM $$", -1, Some("Terminated")),
            ("kill -KILL $$", -1, Some("Killed")),
            ("exit 1", 1, None),
            ("(kill -TERM $BASHPID); exit 0", 0, None),
        ] {
            let (_tx, rx) = std::sync::mpsc::channel();
            let output = run_shell_interactive_streaming(
                command.to_owned(),
                Some(std::env::temp_dir()),
                Duration::from_secs(5),
                Arc::new(RecordingSink::default()),
                rx,
            )
            .await
            .unwrap();

            assert_eq!(output.exit_code, exit_code, "{command}");
            let killed = killed.map(|name| Killed::Signal(name.into()));
            assert_eq!(output.killed, killed, "{command}");
        }
    }

    /// The end of its terminal, which the call's end brings, is enough for
    /// most commands, but not for one that ignores it.
    #[tokio::test]
    async fn a_command_that_ignores_the_hangup_is_killed_at_its_timeout() {
        let (_tx, rx) = std::sync::mpsc::channel();
        let output = run_shell_interactive_streaming(
            "trap '' HUP; echo shell:$$; for n in $(seq 100); do sleep 0.1; done".to_owned(),
            Some(std::env::temp_dir()),
            Duration::from_millis(300),
            Arc::new(RecordingSink::default()),
            rx,
        )
        .await
        .unwrap();

        assert_eq!(output.exit_code, -1);
        let text = String::from_utf8(output.stdout).unwrap();
        let shell = text.trim().strip_prefix("shell:").expect("the pid");
        assert!(
            soon(|| !running(shell)).await,
            "{shell} outlived its timeout"
        );
    }

    #[test]
    fn output_past_the_limit_is_shown_but_not_kept() {
        let sink = RecordingSink::default();
        let mut printed = vec![b'.'; MAX_PROCESS_STREAM_BYTES - 3];

        assert!(read_printed(&mut &b"abcde"[..], &mut printed, &sink));
        assert!(read_printed(&mut &b"fg"[..], &mut printed, &sink));

        assert_eq!(printed.len(), MAX_PROCESS_STREAM_BYTES);
        assert!(printed.ends_with(b".abc"), "the first bytes are kept");
        assert_eq!(*sink.chunks.lock().unwrap(), b"abcdefg");
        assert!(!read_printed(&mut &b""[..], &mut printed, &sink));
    }

    /// Run `command`, which prints `child:<pid>` of a process it leaves on
    /// its terminal: what it printed after that line, the pid, and the sink.
    async fn leaving_a_process(command: &str) -> (String, String, Arc<RecordingSink>) {
        let sink = Arc::new(RecordingSink::default());
        let (_tx, rx) = std::sync::mpsc::channel();
        let started = Instant::now();
        let output = run_shell_interactive_streaming(
            command.to_owned(),
            Some(std::env::temp_dir()),
            Duration::from_secs(20),
            sink.clone(),
            rx,
        )
        .await
        .unwrap();
        assert_eq!(output.exit_code, 0);
        assert!(
            started.elapsed() < Duration::from_secs(4),
            "`{command}` was held for {:?}",
            started.elapsed()
        );
        let text = String::from_utf8(output.stdout).unwrap();
        let (child, rest) = text
            .strip_prefix("child:")
            .and_then(|text| text.split_once("\r\n"))
            .unwrap_or_else(|| panic!("`{command}` printed {text:?}"));
        let child = child.to_owned();
        assert!(running(&child), "`{command}` left no process behind");
        (rest.to_owned(), child, sink)
    }

    async fn soon(what: impl Fn() -> bool) -> bool {
        let deadline = Instant::now() + Duration::from_secs(2);
        while !what() && Instant::now() < deadline {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        what()
    }

    /// T-466: a turn ends once nothing holds its sinks, and a process that
    /// kept the terminal open kept the call's with it.
    #[tokio::test]
    async fn a_silent_process_left_on_the_terminal_keeps_nothing_of_the_call() {
        for before in ["", "stty -echo; "] {
            let (rest, child, sink) =
                leaving_a_process(&format!("{before}trap '' HUP; sleep 10 & echo child:$!")).await;
            let holders = Arc::strong_count(&sink);
            let _ = std::process::Command::new("kill").arg(&child).status();

            assert_eq!(rest, "", "after `{before}`: a line no process printed");
            assert_eq!(holders, 1, "after `{before}`: the sink outlived the call");
        }
    }

    /// What a process left behind prints after the call is no output of it.
    #[tokio::test]
    async fn a_talking_process_left_on_the_terminal_is_not_read_after_the_call() {
        let (rest, child, sink) = leaving_a_process(
            "trap '' HUP; (for n in $(seq 50); do sleep 0.2; echo late || exit; done) & echo child:$!",
        )
        .await;
        let shown = sink.chunks.lock().unwrap().len();

        assert_eq!(rest.replace("late\r\n", ""), "");
        assert!(
            soon(|| !running(&child)).await,
            "its terminal stayed open and was read on"
        );
        assert_eq!(sink.chunks.lock().unwrap().len(), shown);
        assert_eq!(Arc::strong_count(&sink), 1);
    }

    /// I-101 S6: a stopped turn drops its call's future, and the command
    /// ends with it, a child it started too; before, it ran on until its
    /// timeout, and the runtime could not shut down until it did.
    #[tokio::test]
    async fn dropping_the_call_ends_the_command_and_its_children() {
        let sink = Arc::new(RecordingSink::default());
        let (_tx, rx) = std::sync::mpsc::channel();
        let run = run_shell_interactive_streaming(
            "echo shell:$$; sleep 300 & echo child:$!; wait".to_owned(),
            Some(std::env::temp_dir()),
            Duration::from_secs(300),
            sink.clone(),
            rx,
        );
        let pid = |name: &str| {
            let text = String::from_utf8_lossy(&sink.chunks.lock().unwrap()).to_string();
            text.lines()
                .find_map(|line| line.trim().strip_prefix(name).map(str::to_owned))
        };
        let started = async {
            while pid("shell:").is_none() || pid("child:").is_none() {
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        };
        tokio::select! {
            _ = run => panic!("the command ended before it was stopped"),
            () = started => {}
        }
        let (shell, child) = (pid("shell:").unwrap(), pid("child:").unwrap());

        let deadline = std::time::Instant::now() + Duration::from_secs(1);
        while (running(&shell) || running(&child)) && std::time::Instant::now() < deadline {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }

        assert!(
            !running(&shell),
            "the shell {shell} outlived its dropped call"
        );
        assert!(
            !running(&child),
            "its child {child} outlived its dropped call"
        );
    }
}
