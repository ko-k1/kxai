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

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;
use std::time::{Duration, Instant};

use portable_pty::{CommandBuilder, PtySize, native_pty_system};

use koteli_core::tool::{ToolOutputSink, ToolOutputStream};

use crate::process::{MAX_PROCESS_STREAM_BYTES, ProcessError, ProcessOutput};

/// Run `command` as `bash -c {command}` in a PTY, streaming output to `sink`
/// while accepting lines from `input_rx`. The command runs in `workdir` with
/// `TERM=xterm-256color`.
///
/// `input_rx` is drained line by line; each line is written to the PTY
/// followed by a newline. When the channel closes (the caller dropped its
/// sender) no more input is sent.
///
/// Returns the command's merged terminal output as stdout and its exit code.
/// Because a PTY merges stdout and stderr into a single stream, `stderr` is
/// always empty; all output (including error-stream writes) appears in
/// `stdout`. A timeout kills the process; `-1` is reported when the timeout
/// fired. Dropping the returned future kills it too.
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

    // The wait loop below ticks the sink; the output thread owns the other
    // handle.
    let tick_sink = sink.clone();
    let stdout_bytes: Arc<std::sync::Mutex<Vec<u8>>> = Arc::new(std::sync::Mutex::new(Vec::new()));
    let stdout_bytes_out = stdout_bytes.clone();
    let running_out = running.clone();
    let output_thread = thread::spawn(move || {
        let mut buf = [0u8; 8192];
        loop {
            if !running_out.load(Ordering::Acquire) {
                break;
            }
            match reader.read(&mut buf) {
                Ok(0) => break,
                Ok(n) => {
                    let slice = &buf[..n];
                    if let Ok(mut bytes) = stdout_bytes_out.lock()
                        && bytes.len().saturating_add(n) <= MAX_PROCESS_STREAM_BYTES
                    {
                        bytes.extend_from_slice(slice);
                    }
                    sink.output(ToolOutputStream::Stdout, slice);
                }
                Err(_) => break,
            }
        }
    });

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

    // Wait for the child to exit, enforcing the timeout and the caller's
    // drop. Killing the shell, the session leader, hangs up its terminal, so
    // the kernel ends what it started in the foreground (`sleep 300 &` in a
    // shell without job control) as well.
    //
    // WHY tick: the sink coalesces chunks that arrive within its emit
    // interval and only flushes them on the next chunk or tick. A prompt
    // written right after other output (`Sorry, try again.` then
    // `[sudo] password for …:`) is followed by silence while the command
    // waits for input, so without a tick it never reached the screen.
    let start = Instant::now();
    let mut last_tick = start;
    let exit_code = loop {
        if last_tick.elapsed() >= SINK_TICK_INTERVAL {
            tick_sink.tick();
            last_tick = Instant::now();
        }
        match child.try_wait() {
            Ok(Some(status)) => break status.exit_code() as i32,
            Ok(None) => {
                if start.elapsed() >= timeout || cancelled.load(Ordering::Acquire) {
                    let _ = child.kill();
                    break -1;
                }
                thread::sleep(Duration::from_millis(20));
            }
            Err(_) => break -1,
        }
    };

    // Stop accepting input, then drain the PTY for a bounded grace period so
    // nothing is lost. A background grandchild that inherited the PTY slave
    // keeps it open after the child exits, so `read()` may never return EOF;
    // joining without a bound would hang the tool call forever.
    running.store(false, Ordering::Release);
    let _ = input_thread.join();
    let drain_deadline = Instant::now() + OUTPUT_DRAIN_GRACE;
    while !output_thread.is_finished() {
        if Instant::now() >= drain_deadline {
            break;
        }
        thread::sleep(Duration::from_millis(10));
    }

    let stdout = stdout_bytes
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .clone();

    Ok(ProcessOutput {
        exit_code,
        stdout,
        stderr: Vec::new(),
    })
}

/// How often the sink is ticked while the command runs, matching the pipe
/// runner, so coalesced output is flushed even when the command goes quiet.
#[cfg(unix)]
const SINK_TICK_INTERVAL: Duration = Duration::from_millis(50);

/// How long output is still drained after the child exits.
///
/// WHY bounded: pipes held open by a background grandchild never reach EOF;
/// output written before the exit is normally already buffered in the PTY.
const OUTPUT_DRAIN_GRACE: Duration = Duration::from_millis(500);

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
