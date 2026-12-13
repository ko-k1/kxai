use std::io::{Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Child as ProcessChild, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use portable_pty::{Child, CommandBuilder, MasterPty, PtySize, native_pty_system};

/// Most turns the automatic-compaction step sends before giving up.
///
/// WHY 10: history crossed 51% of the fixture's window before turn 7 when
/// measured (2026-09-24), and the daemon's own limit is many turns further
/// out.
const MAX_AUTO_COMPACTION_TURNS: usize = 10;

const START_SIZE: PtySize = PtySize {
    rows: 30,
    cols: 100,
    pixel_width: 0,
    pixel_height: 0,
};

struct TestProject {
    root: PathBuf,
}

impl TestProject {
    fn new(label: &str) -> Self {
        let root = std::env::temp_dir().join(format!(
            "koteli-terminal-{label}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .expect("system clock after Unix epoch")
                .as_nanos()
        ));
        std::fs::create_dir_all(&root).expect("create isolated TUI project");
        Self { root }
    }

    /// Make the project a minimal Rust crate.
    ///
    /// WHY: project-mode validation refuses anything but a Rust workspace, so
    /// a task can only merge in a crate.
    fn make_rust_crate(&self) {
        std::fs::write(
            self.root.join("Cargo.toml"),
            "[package]\nname = \"phase10_fixture\"\nversion = \"0.1.0\"\nedition = \"2021\"\n\n\
             [workspace]\n",
        )
        .expect("write fixture manifest");
        std::fs::create_dir_all(self.root.join("src")).expect("create fixture src");
        std::fs::write(self.root.join("src/lib.rs"), "").expect("write fixture library root");
    }

    fn configure_mock_profiles(&self) {
        let config_dir = self.root.join(".koteli");
        std::fs::create_dir_all(&config_dir).expect("create isolated daemon config");
        std::fs::write(
            config_dir.join("koteli.toml"),
            "auto_compact = false\nauto_compact_threshold = 80\n[subagents]\nrun_coding_task = true\n",
        )
        .expect("write deterministic compaction defaults");
        // WHY 8000: automatic compaction must be able to help. A daemon turn's
        // fixed part (system prompt and tool definitions) is about 1720 tokens
        // (measured 2026-09-23), and a compaction at 51% keeps the latest turn
        // plus a summary of up to a tenth of the window; below about 6200
        // tokens that still sits over the trigger, and the TUI rightly skips
        // it. The manual step sends enough turns for `/compact` to have
        // history above its half-window target to cut.
        std::fs::write(
            config_dir.join("agents.toml"),
            "[default]\n\
             provider = \"mock\"\n\
             model = \"offline\"\n\
             context-window = 8000\n\
             \n\
             [agent.build]\n\
             [agent.planner]\n\
             [agent.architect]\n\
             [agent.code-reviewer]\n\
             [agent.compactor]\n\
             tools = { write = false, read = false, bash = false }\n",
        )
        .expect("write deterministic mock agent profile");
    }

    fn configure_openai_profiles(&self, base_url: &str) {
        let config_dir = self.root.join(".koteli");
        std::fs::create_dir_all(&config_dir).expect("create isolated daemon config");
        let contents = format!(
            "[default]\n\
             provider = \"openai\"\n\
             model = \"phase10-fake\"\n\
             api-key = \"phase10-key\"\n\
             base_url = \"{base_url}\"\n\
             \n\
             [agent.build]\n\
             [agent.planner]\n\
             [agent.architect]\n\
             tools = {{ write = true, read = true, bash = true }}\n\
             [agent.code-reviewer]\n\
             [agent.compactor]\n\
             tools = {{ write = false, read = false, bash = false }}\n"
        );
        std::fs::write(config_dir.join("agents.toml"), contents)
            .expect("write controlled OpenAI-compatible agent profiles");
    }
}

impl Drop for TestProject {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

struct DaemonHarness {
    child: Option<ProcessChild>,
    port: u16,
    http_port: u16,
}

impl DaemonHarness {
    fn spawn(project_root: &Path, port: u16, http_port: u16) -> Self {
        Self::spawn_with_provider(project_root, port, http_port, &["--llm-provider", "mock"])
    }

    fn spawn_openai(project_root: &Path, port: u16, http_port: u16, base_url: &str) -> Self {
        Self::spawn_with_provider(
            project_root,
            port,
            http_port,
            &[
                "--llm-provider",
                "openai",
                "--llm-api-key",
                "phase10-key",
                "--llm-model",
                "phase10-fake",
                "--llm-base-url",
                base_url,
            ],
        )
    }

    fn spawn_with_provider(
        project_root: &Path,
        port: u16,
        http_port: u16,
        provider_args: &[&str],
    ) -> Self {
        let daemon_path = std::env::var_os("KOTELI_TEST_DAEMON_EXE")
            .map(PathBuf::from)
            .unwrap_or_else(|| {
                Path::new(env!("CARGO_BIN_EXE_koteli")).with_file_name("kotelid.exe")
            });
        assert!(
            daemon_path.is_file(),
            "{} is missing; run `cargo build -p kotelid` before this ignored acceptance test",
            daemon_path.display()
        );
        let mut command = std::process::Command::new(&daemon_path);
        command
            .args([
                "--port",
                &port.to_string(),
                "--http-port",
                &http_port.to_string(),
            ])
            .args(provider_args)
            .current_dir(project_root)
            // The daemon configures itself from `~/.koteli` alone, so the
            // isolated project doubles as the child's home: its `.koteli` is
            // the user level the daemon reads, and the developer's own home is
            // neither read nor scaffolded by a test run.
            .env("HOME", project_root)
            .env("USERPROFILE", project_root)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        let child = command.spawn().expect("spawn isolated kotelid");
        let mut daemon = Self {
            child: Some(child),
            port,
            http_port,
        };
        daemon.wait_until_ready();
        daemon
    }

    fn wait_until_ready(&mut self) {
        let deadline = Instant::now() + Duration::from_secs(8);
        loop {
            if TcpStream::connect(("127.0.0.1", self.port)).is_ok() {
                return;
            }
            if let Some(status) = self
                .child
                .as_mut()
                .expect("daemon child available")
                .try_wait()
                .expect("poll daemon child")
            {
                panic!(
                    "kotelid exited before listening on {} / {}: {status}",
                    self.port, self.http_port
                );
            }
            assert!(
                Instant::now() < deadline,
                "timed out waiting for kotelid on {}",
                self.port
            );
            std::thread::sleep(Duration::from_millis(25));
        }
    }

    fn stop(&mut self) {
        if let Some(mut child) = self.child.take() {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

impl Drop for DaemonHarness {
    fn drop(&mut self) {
        self.stop();
    }
}

struct FakeProviderServer {
    address: SocketAddr,
    stop: Arc<AtomicBool>,
    accept_thread: Option<JoinHandle<()>>,
    workers: Arc<Mutex<Vec<JoinHandle<()>>>>,
}

impl FakeProviderServer {
    fn spawn() -> Self {
        let listener = TcpListener::bind(("127.0.0.1", 0)).expect("bind fake provider");
        listener
            .set_nonblocking(true)
            .expect("make fake provider nonblocking");
        let address = listener.local_addr().expect("read fake provider address");
        let stop = Arc::new(AtomicBool::new(false));
        let workers = Arc::new(Mutex::new(Vec::new()));
        let accept_stop = Arc::clone(&stop);
        let accept_workers = Arc::clone(&workers);
        let accept_thread = std::thread::spawn(move || {
            while !accept_stop.load(Ordering::Relaxed) {
                match listener.accept() {
                    Ok((stream, _)) => {
                        let worker_stop = Arc::clone(&accept_stop);
                        let worker =
                            std::thread::spawn(move || serve_provider_request(stream, worker_stop));
                        accept_workers
                            .lock()
                            .expect("lock fake provider workers")
                            .push(worker);
                    }
                    Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                        std::thread::sleep(Duration::from_millis(10));
                    }
                    Err(_) => break,
                }
            }
        });
        Self {
            address,
            stop,
            accept_thread: Some(accept_thread),
            workers,
        }
    }

    fn base_url(&self) -> String {
        format!("http://{}/v1", self.address)
    }
}

impl Drop for FakeProviderServer {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        let _ = TcpStream::connect(self.address);
        if let Some(thread) = self.accept_thread.take() {
            let _ = thread.join();
        }
        for worker in self
            .workers
            .lock()
            .expect("lock fake provider workers")
            .drain(..)
        {
            let _ = worker.join();
        }
    }
}

fn serve_provider_request(mut stream: TcpStream, stop: Arc<AtomicBool>) {
    let Some(request) = read_http_request(&mut stream) else {
        return;
    };
    let is_stream = request
        .get("stream")
        .and_then(serde_json::Value::as_bool)
        .unwrap_or(false);
    let request_text = request.to_string();
    // WHY the newest message: a conversation keeps earlier tool results, so
    // only the last one says this request answers a tool call.
    let has_tool_result = request
        .get("messages")
        .and_then(serde_json::Value::as_array)
        .and_then(|messages| messages.last())
        .is_some_and(|message| {
            message.get("role").and_then(serde_json::Value::as_str) == Some("tool")
        });
    // WHY: only a chat turn is offered `run_coding_task`; the worker of the
    // task it delegated gets the same description without it.
    let offers_delegation = request
        .get("tools")
        .and_then(serde_json::Value::as_array)
        .is_some_and(|tools| {
            tools.iter().any(|tool| {
                tool.pointer("/function/name")
                    .and_then(serde_json::Value::as_str)
                    == Some("run_coding_task")
            })
        });

    if is_stream {
        if request_text.contains("PHASE10_AFTER_INTERRUPT") {
            write_sse(
                &mut stream,
                &[serde_json::json!({
                    "choices": [{
                        "delta": {"content": "NORMAL_DONE"},
                        "finish_reason": "stop"
                    }],
                    "usage": {"total_tokens": 10}
                })],
            );
        } else if request_text.contains("PHASE10_INTERRUPT_STREAM") {
            write_interrupt_stream(&mut stream, &stop);
        } else if has_tool_result && request_text.contains("PHASE10_CONFIRM_TOOL") {
            write_sse(
                &mut stream,
                &[serde_json::json!({
                    "choices": [{
                        "delta": {"content": "CONFIRM_DENIED_DONE"},
                        "finish_reason": "stop"
                    }],
                    "usage": {"total_tokens": 10}
                })],
            );
        } else if has_tool_result && request_text.contains("PHASE11_LIVE_BASH") {
            write_sse(
                &mut stream,
                &[serde_json::json!({
                    "choices": [{
                        "delta": {"content": "LIVE_BASH_DONE"},
                        "finish_reason": "stop"
                    }],
                    "usage": {"total_tokens": 10}
                })],
            );
        } else if request_text.contains("PHASE11_LIVE_BASH") {
            let arguments = serde_json::json!({
                "command": "powershell -NoProfile -Command \"Write-Output ('PHASE11_' + 'STREAM_LIVE'); Start-Sleep -Seconds 4; Write-Output ('PHASE11_' + 'STREAM_DONE')\""
            })
            .to_string();
            write_sse(
                &mut stream,
                &[serde_json::json!({
                    "choices": [{
                        "delta": {
                            "tool_calls": [{
                                "index": 0,
                                "id": "phase11-live-bash",
                                "type": "function",
                                "function": {
                                    "name": "bash",
                                    "arguments": arguments
                                }
                            }]
                        },
                        "finish_reason": "tool_calls"
                    }],
                    "usage": {"total_tokens": 10}
                })],
            );
        } else if offers_delegation
            && has_tool_result
            && request_text.contains("PHASE10_CANCEL_TASK")
        {
            write_sse(
                &mut stream,
                &[serde_json::json!({
                    "choices": [{
                        "delta": {"content": "DELEGATION_DONE"},
                        "finish_reason": "stop"
                    }],
                    "usage": {"total_tokens": 10}
                })],
            );
        } else if offers_delegation && request_text.contains("PHASE10_CANCEL_TASK") {
            // Only agents create tasks (ADR-0012): the chat delegates one,
            // whose worker then waits in the fallback below until cancelled.
            let arguments = serde_json::json!({
                "description": "PHASE10_CANCEL_TASK",
                "targets": ["phase10.txt"],
                "kind": "auto"
            })
            .to_string();
            write_sse(
                &mut stream,
                &[serde_json::json!({
                    "choices": [{
                        "delta": {
                            "tool_calls": [{
                                "index": 0,
                                "id": "phase10-delegate-call",
                                "type": "function",
                                "function": {
                                    "name": "run_coding_task",
                                    "arguments": arguments
                                }
                            }]
                        },
                        "finish_reason": "tool_calls"
                    }],
                    "usage": {"total_tokens": 10}
                })],
            );
        } else if request_text.contains("PHASE10_CONFIRM_TOOL") {
            // Any destructive tool will do: the scenario only needs the
            // confirmation prompt, then a denial.
            let arguments = serde_json::json!({
                "path": "phase10.txt",
                "content": "written only if the prompt is accepted"
            })
            .to_string();
            write_sse(
                &mut stream,
                &[serde_json::json!({
                    "choices": [{
                        "delta": {
                            "tool_calls": [{
                                "index": 0,
                                "id": "phase10-confirm-call",
                                "type": "function",
                                "function": {
                                    "name": "write_file",
                                    "arguments": arguments
                                }
                            }]
                        },
                        "finish_reason": "tool_calls"
                    }],
                    "usage": {"total_tokens": 10}
                })],
            );
        } else {
            wait_or_stop(&stop, Duration::from_secs(30));
            write_sse(
                &mut stream,
                &[serde_json::json!({
                    "choices": [{
                        "delta": {"content": "FAKE_TASK_DONE"},
                        "finish_reason": "stop"
                    }],
                    "usage": {"total_tokens": 10}
                })],
            );
        }
        return;
    }

    wait_or_stop(&stop, Duration::from_secs(30));
    let body = serde_json::json!({
        "choices": [{
            "message": {
                "content": "FAKE_TASK_DONE",
                "tool_calls": []
            },
            "finish_reason": "stop"
        }],
        "usage": {"total_tokens": 10}
    })
    .to_string();
    write_http_response(&mut stream, "application/json", &body);
}

fn read_http_request(stream: &mut TcpStream) -> Option<serde_json::Value> {
    stream.set_read_timeout(Some(Duration::from_secs(2))).ok()?;
    let mut request = Vec::new();
    let mut buffer = [0_u8; 8192];
    let (header_end, content_length) = loop {
        let read = stream.read(&mut buffer).ok()?;
        if read == 0 {
            return None;
        }
        request.extend_from_slice(&buffer[..read]);
        if request.len() > 1024 * 1024 {
            return None;
        }
        let Some(header_end) = request.windows(4).position(|bytes| bytes == b"\r\n\r\n") else {
            continue;
        };
        let content_length = String::from_utf8_lossy(&request[..header_end])
            .lines()
            .filter_map(|line| line.split_once(':'))
            .find_map(|(name, value)| {
                name.eq_ignore_ascii_case("content-length")
                    .then(|| value.trim().parse::<usize>().ok())
                    .flatten()
            })
            .unwrap_or_default();
        break (header_end + 4, content_length);
    };
    while request.len() < header_end + content_length {
        let read = stream.read(&mut buffer).ok()?;
        if read == 0 {
            return None;
        }
        request.extend_from_slice(&buffer[..read]);
    }
    serde_json::from_slice(&request[header_end..header_end + content_length]).ok()
}

fn write_sse(stream: &mut TcpStream, events: &[serde_json::Value]) {
    let body = events
        .iter()
        .map(|event| format!("data: {event}\n\n"))
        .collect::<String>()
        + "data: [DONE]\n\n";
    write_http_response(stream, "text/event-stream", &body);
}

fn write_interrupt_stream(stream: &mut TcpStream, stop: &AtomicBool) {
    let headers = "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nConnection: close\r\n\r\n";
    let first = format!(
        "data: {}\n\n",
        serde_json::json!({"choices":[{"delta":{"content":"INTERRUPT_VISIBLE"}}]})
    );
    let _ = stream.write_all(headers.as_bytes());
    let _ = stream.write_all(first.as_bytes());
    let _ = stream.flush();
    wait_or_stop(stop, Duration::from_secs(5));
    let final_event = format!(
        "data: {}\n\ndata: [DONE]\n\n",
        serde_json::json!({
            "choices": [{"delta": {"content": "LATE_CONTENT"}, "finish_reason": "stop"}],
            "usage": {"total_tokens": 10}
        })
    );
    let _ = stream.write_all(final_event.as_bytes());
}

fn write_http_response(stream: &mut TcpStream, content_type: &str, body: &str) {
    let response = format!(
        "HTTP/1.1 200 OK\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\n\
         Connection: close\r\n\r\n{body}",
        body.len()
    );
    let _ = stream.write_all(response.as_bytes());
}

fn wait_or_stop(stop: &AtomicBool, duration: Duration) {
    let deadline = Instant::now() + duration;
    while Instant::now() < deadline && !stop.load(Ordering::Relaxed) {
        std::thread::sleep(Duration::from_millis(25));
    }
}

struct TerminalHarness {
    master: Option<Box<dyn MasterPty + Send>>,
    child: Box<dyn Child + Send + Sync>,
    writer: Box<dyn Write + Send>,
    output_rx: Receiver<Vec<u8>>,
    parser: vt100::Parser,
    raw_output: Vec<u8>,
    cursor_reports_sent: usize,
    leak_master_on_drop: bool,
}

impl TerminalHarness {
    fn spawn(project_root: &Path) -> Self {
        let _ = std::fs::remove_file(terminal_failure_path());
        let pair = native_pty_system()
            .openpty(START_SIZE)
            .expect("open Windows ConPTY");
        let mut command = CommandBuilder::new(env!("CARGO_BIN_EXE_koteli"));
        command.cwd(project_root);
        command.env("TERM", "xterm-256color");
        // WHY: configuration and sessions live under `~/.koteli`; making the
        // isolated project the child's home keeps the developer's own
        // settings and sessions out of the run, as the daemon harness does.
        command.env("HOME", project_root);
        command.env("USERPROFILE", project_root);
        command.env(
            "KOTELI_TUI_SHELL",
            r"C:\Windows\System32\WindowsPowerShell\v1.0\powershell.exe",
        );

        let mut reader = pair.master.try_clone_reader().expect("clone PTY reader");
        let writer = pair.master.take_writer().expect("take PTY writer");
        let child = pair
            .slave
            .spawn_command(command)
            .expect("spawn koteli in ConPTY");
        drop(pair.slave);

        let (output_tx, output_rx) = mpsc::channel();
        std::thread::spawn(move || {
            let mut buffer = [0_u8; 8192];
            loop {
                match reader.read(&mut buffer) {
                    Ok(0) | Err(_) => break,
                    Ok(read) => {
                        if output_tx.send(buffer[..read].to_vec()).is_err() {
                            break;
                        }
                    }
                }
            }
        });

        Self {
            master: Some(pair.master),
            child,
            writer,
            output_rx,
            parser: vt100::Parser::new(START_SIZE.rows, START_SIZE.cols, 0),
            raw_output: Vec::new(),
            cursor_reports_sent: 0,
            leak_master_on_drop: false,
        }
    }

    fn send(&mut self, input: &[u8]) {
        self.writer.write_all(input).expect("write TUI input");
        self.writer.flush().expect("flush TUI input");
    }

    fn send_line(&mut self, input: &str) {
        self.send(input.as_bytes());
        let marker = input.split_whitespace().last().unwrap_or(input);
        self.wait_for(marker);
        self.pump(if input.starts_with('/') {
            Duration::from_millis(500)
        } else {
            Duration::from_millis(100)
        });
        self.send(b"\r");
    }

    fn resize(&mut self, rows: u16, cols: u16) {
        self.master
            .as_ref()
            .expect("PTY master available")
            .resize(PtySize {
                rows,
                cols,
                pixel_width: 0,
                pixel_height: 0,
            })
            .expect("resize ConPTY");
        self.parser.screen_mut().set_size(rows, cols);
    }

    /// Whether `needle` was ever drawn, even if it has since scrolled away.
    fn has_rendered(&self, needle: &str) -> bool {
        String::from_utf8_lossy(&self.raw_output).contains(needle)
    }

    /// The used tokens the context gauge shows: `2930` in `ctx ▬▬ 2930/8000`,
    /// `12300` in `ctx ▬▬ 12.3K/256K`.
    fn context_gauge(&self) -> Option<u64> {
        let screen = self.screen();
        let after = &screen[screen.find("ctx ")? + "ctx ".len()..];
        let number: String = after
            .chars()
            .skip_while(|character| !character.is_ascii_digit())
            .take_while(|character| character.is_ascii_digit() || *character == '.')
            .collect();
        let value: f64 = number.parse().ok()?;
        let unit = after[after.find(&number)? + number.len()..].chars().next();
        let scale = if unit == Some('K') { 1_000.0 } else { 1.0 };
        Some((value * scale) as u64)
    }

    fn screen(&self) -> String {
        self.parser.screen().contents()
    }

    fn wait_for(&mut self, needle: &str) -> String {
        self.wait_for_within(needle, Duration::from_secs(8))
    }

    fn wait_for_within(&mut self, needle: &str, timeout: Duration) -> String {
        let deadline = Instant::now() + timeout;
        loop {
            self.pump(Duration::from_millis(100));
            let screen = self.screen();
            if screen.contains(needle) {
                return screen;
            }
            if let Some(status) = self.child.try_wait().expect("poll TUI child") {
                self.record_failure(&format!(
                    "koteli exited before rendering {needle:?}: {status:?}\n{screen}"
                ));
            }
            if Instant::now() >= deadline {
                self.record_failure(&format!("timed out waiting for {needle:?}\n{screen}"));
            }
        }
    }

    fn wait_for_count(&mut self, needle: &str, expected: usize) -> String {
        let deadline = Instant::now() + Duration::from_secs(8);
        loop {
            self.pump(Duration::from_millis(100));
            let screen = self.screen();
            if screen.matches(needle).count() >= expected {
                return screen;
            }
            if let Some(status) = self.child.try_wait().expect("poll TUI child") {
                self.record_failure(&format!(
                    "koteli exited before rendering {expected} copies of {needle:?}: \
                     {status:?}\n{screen}"
                ));
            }
            if Instant::now() >= deadline {
                self.record_failure(&format!(
                    "timed out waiting for {expected} copies of {needle:?}\n{screen}"
                ));
            }
        }
    }

    fn wait_until_absent(&mut self, needle: &str) -> String {
        let deadline = Instant::now() + Duration::from_secs(8);
        loop {
            self.pump(Duration::from_millis(100));
            let screen = self.screen();
            if !screen.contains(needle) {
                return screen;
            }
            if let Some(status) = self.child.try_wait().expect("poll TUI child") {
                self.record_failure(&format!(
                    "koteli exited before hiding {needle:?}: {status:?}\n{screen}"
                ));
            }
            if Instant::now() >= deadline {
                self.record_failure(&format!(
                    "timed out waiting for {needle:?} to hide\n{screen}"
                ));
            }
        }
    }

    fn pump(&mut self, duration: Duration) {
        let deadline = Instant::now() + duration;
        while Instant::now() < deadline {
            let timeout = deadline
                .saturating_duration_since(Instant::now())
                .min(Duration::from_millis(25));
            match self.output_rx.recv_timeout(timeout) {
                Ok(bytes) => {
                    self.raw_output.extend_from_slice(&bytes);
                    self.parser.process(&bytes);
                    self.answer_terminal_queries();
                }
                Err(mpsc::RecvTimeoutError::Timeout) => {}
                Err(mpsc::RecvTimeoutError::Disconnected) => break,
            }
        }
    }

    fn answer_terminal_queries(&mut self) {
        let query_count = self
            .raw_output
            .windows(b"\x1b[6n".len())
            .filter(|window| *window == b"\x1b[6n")
            .count();
        while self.cursor_reports_sent < query_count {
            self.send(b"\x1b[1;1R");
            self.cursor_reports_sent += 1;
        }
    }

    /// Quit from a task menu, where a bare `q` quits.
    fn quit_from_tasks(mut self) {
        self.send(b"q");
        self.wait_for_clean_exit();
    }

    /// Quit from chat, the start page, where `q` is text and `/quit` quits.
    fn quit_from_chat(mut self) {
        self.send_line("/quit");
        self.wait_for_clean_exit();
    }

    /// Open the task list from chat.
    fn open_tasks(&mut self) {
        self.send_line("/tasks");
    }

    /// Leave a task menu for chat; Esc no longer steps back to the list.
    fn back_to_chat(&mut self) {
        self.send(b"\x1b");
        self.wait_for("Ask (");
    }

    fn wait_for_clean_exit(&mut self) {
        let deadline = Instant::now() + Duration::from_secs(8);
        let status = loop {
            self.pump(Duration::from_millis(50));
            if let Some(status) = self.child.try_wait().expect("poll TUI child") {
                break status;
            }
            if Instant::now() >= deadline {
                self.record_failure("koteli did not exit after its quit command");
            }
        };
        assert!(status.success(), "koteli exit status: {status:?}");
        self.pump(Duration::from_millis(100));
        assert!(
            self.raw_output
                .windows(b"\x1b[?1049h".len())
                .any(|window| window == b"\x1b[?1049h"),
            "TUI never entered the alternate screen"
        );
        assert!(
            self.raw_output
                .windows(b"\x1b[?1049l".len())
                .any(|window| window == b"\x1b[?1049l"),
            "TUI never restored the primary screen"
        );
    }

    fn record_failure(&mut self, message: &str) -> ! {
        let diagnostic = format!(
            "{message}\n\nraw output (lossy):\n{}",
            String::from_utf8_lossy(&self.raw_output)
        );
        std::fs::write(terminal_failure_path(), &diagnostic)
            .expect("write terminal acceptance diagnostic");

        self.leak_master_on_drop = true;
        let pid = self.child.process_id();
        let _ = self.child.kill();
        let deadline = Instant::now() + Duration::from_secs(2);
        while Instant::now() < deadline {
            if self.child.try_wait().ok().flatten().is_some() {
                panic!("{message}");
            }
            std::thread::sleep(Duration::from_millis(25));
        }

        if let Some(pid) = pid {
            let _ = std::process::Command::new("taskkill")
                .args(["/PID", &pid.to_string(), "/T", "/F"])
                .status();
        }
        panic!("{message}");
    }
}

fn terminal_failure_path() -> PathBuf {
    let test_name = std::thread::current()
        .name()
        .unwrap_or("unknown")
        .chars()
        .map(|character| {
            if character.is_ascii_alphanumeric() || matches!(character, '-' | '_') {
                character
            } else {
                '_'
            }
        })
        .collect::<String>();
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .join("target")
        .join(format!("terminal-acceptance-{test_name}.failure"))
}

impl Drop for TerminalHarness {
    fn drop(&mut self) {
        if self.leak_master_on_drop
            && let Some(master) = self.master.take()
        {
            std::mem::forget(master);
        }
    }
}

fn unused_loopback_port() -> u16 {
    TcpListener::bind(("127.0.0.1", 0))
        .expect("reserve loopback port")
        .local_addr()
        .expect("read loopback port")
        .port()
}

pub(super) fn disconnected_chat_theme_resize_and_terminal_restoration() {
    let project = TestProject::new("disconnected");
    let mut terminal = TerminalHarness::spawn(&project.root);

    // WHY: chat is the start page, and works without a daemon.
    let start = terminal.wait_for("Ask (daemon)");
    assert!(start.contains("Looking for daemon"));
    terminal.open_tasks();
    let disconnected = terminal.wait_for("m connection options");
    assert!(disconnected.contains("Esc open chat"));

    terminal.send(b"m");
    let manual = terminal.wait_for("Manual Connect");
    assert!(manual.contains("enter port"));
    terminal.send(b"42137");
    assert!(terminal.wait_for("42137").contains("Switch field"));
    terminal.send(b"\x1b");
    terminal.wait_for("Looking for daemon");

    terminal.resize(20, 64);
    terminal.wait_for("koteli can't reach kotelid");
    terminal.resize(30, 100);
    terminal.wait_for("connection options");

    terminal.send(b"\x1b");
    terminal.wait_for("Ask (daemon)");
    terminal.send_line("/theme");
    let theme_picker = terminal.wait_for("Apply theme colors to shell");
    assert!(theme_picker.contains("Enter apply"));
    terminal.send(b"\x1b");
    terminal.wait_until_absent("Apply theme colors to shell");
    // WHY: with nothing left to dismiss, a bare Esc stays in chat.
    terminal.send(b"\x1b");
    terminal.pump(Duration::from_millis(300));
    let still_chat = terminal.wait_for("Ask (daemon)");
    assert!(!still_chat.contains("m connection options"));

    terminal.quit_from_chat();
}

/// Send automatic-compaction turn `turn` and return the context gauge before
/// and after it.
fn send_automatic_turn(terminal: &mut TerminalHarness, turn: usize) -> (u64, u64) {
    let before = terminal.context_gauge().unwrap_or(0);
    let end_marker = format!("AUTO_{turn}_END");
    let prompt = format!(
        "Phase 10 automatic compaction {turn} {} {end_marker}",
        "bounded context ".repeat(40)
    );
    terminal.send_line(&prompt);
    terminal.wait_for(&format!("{end_marker}]"));
    terminal.pump(Duration::from_millis(300));
    let Some(after) = terminal.context_gauge() else {
        terminal.record_failure("the context gauge is not showing")
    };
    (before, after)
}

pub(super) fn daemon_tasks_chat_sessions_compaction_shell_and_reconnect() {
    let project = TestProject::new("daemon");
    project.make_rust_crate();
    project.configure_mock_profiles();
    let port = unused_loopback_port();
    let mut http_port = unused_loopback_port();
    while http_port == port {
        http_port = unused_loopback_port();
    }
    let mut daemon = DaemonHarness::spawn(&project.root, port, http_port);
    let mut terminal = TerminalHarness::spawn(&project.root);

    // WHY no task here: only agents create tasks (ADR-0012), and the offline
    // mock provider never delegates. The controlled-provider scenario
    // delegates one and cancels and retries it.
    terminal.wait_for("Ask (");
    terminal.open_tasks();
    terminal.wait_for("┌ Tasks ");
    terminal.back_to_chat();
    // WHY six turns: `/compact` cuts to half the window, so the history must
    // outgrow that first; prompts stay short enough to show whole in the
    // input box, which `send_line` checks before pressing Enter.
    for (label, end_marker) in [
        ("one", "ONE_END"),
        ("two", "TWO_END"),
        ("three", "THREE_END"),
        ("four", "FOUR_END"),
        ("five", "FIVE_END"),
        ("six", "SIX_END"),
    ] {
        let prompt = format!(
            "Phase 10 chat {label} {} {end_marker}",
            "acceptance context ".repeat(40)
        );
        terminal.send_line(&prompt);
        terminal.wait_for(&format!("{end_marker}]"));
    }

    terminal.send_line("/compact");
    terminal.wait_for("Conversation compacted.");

    terminal.send_line("/session");
    terminal.wait_for("Select Session");
    terminal.send(b"Phase 10 chat one");
    terminal.wait_for("Phase 10 chat one");
    terminal.send(b"\x1b");
    terminal.wait_for("Ask (");

    terminal.send_line("/new");
    terminal.wait_for("Started new session.");
    terminal.send_line("/session");
    terminal.wait_for("Select Session");
    terminal.send(b"\r");
    terminal.wait_for("SIX_END]");

    terminal.send_line("/session");
    terminal.wait_for("Select Session");
    terminal.send(b"\x04");
    terminal.wait_for("Delete this session?");
    terminal.send(b"n");
    terminal.wait_for("Select Session");
    terminal.send(b"\x04");
    terminal.wait_for("Delete this session?");
    terminal.send(b"y");
    terminal.wait_for("Deleted session:");
    terminal.send(b"\x1b");
    terminal.wait_for("Ask (");

    terminal.send_line("/compact auto 51");
    terminal.wait_for("Auto-compaction enabled at 51%.");
    // WHY a bounded search, not a fixed turn: which turn crosses 51% depends
    // on the size of the chat tool catalog and system prompt, which change
    // with the product. The contract is that compaction runs before a queued
    // turn once history has grown, shrinks the context, is not due again on
    // the very next turn, and the conversation carries on.
    //
    // WHY the gauge, not the notice: a turn only ever raises the context
    // gauge, so a drop across a turn is a compaction. The notices are
    // transient and redrawn cell by cell, so their text is an unreliable
    // signal in the terminal output.
    let mut compacted_before = None;
    for turn in 1..=MAX_AUTO_COMPACTION_TURNS {
        let (before, after) = send_automatic_turn(&mut terminal, turn);
        if after < before {
            compacted_before = Some(turn);
            break;
        }
    }
    let Some(compacted_before) = compacted_before else {
        terminal.record_failure(&format!(
            "no automatic compaction within {MAX_AUTO_COMPACTION_TURNS} turns at 51%"
        ))
    };
    // WHY print it: the turn moves as the chat catalog grows, and the
    // fixture's window is chosen from it (see `configure_mock_profiles`).
    eprintln!("automatic compaction ran before turn {compacted_before}");
    if compacted_before == 1 {
        terminal.record_failure(
            "compaction ran before the first automatic turn: the window leaves no room",
        );
    }
    let (before, after) = send_automatic_turn(&mut terminal, compacted_before + 1);
    if after <= before {
        terminal.record_failure(&format!(
            "automatic compaction ran again on the next turn: {before} -> {after}"
        ));
    }
    if terminal.has_rendered("Compaction failed")
        || terminal.has_rendered("compacting history cannot")
    {
        terminal.record_failure("automatic compaction failed or was reported as unhelpful");
    }

    terminal.wait_for("Ask · offline");
    terminal.send(b"!");
    terminal.wait_for("Shell | Ctrl+X close");
    terminal.send(b"echo PHASE10_SHELL\r");
    terminal.wait_for("PHASE10_SHELL");
    terminal.resize(24, 80);
    terminal.wait_for("Shell | Ctrl+X close");
    terminal.resize(35, 120);
    terminal.wait_for("Shell | Ctrl+X close");
    terminal.send(b"exit\r");
    terminal.wait_for("Shell exited");
    terminal.send(b"\x18");
    terminal.wait_for("Ask (");
    terminal.open_tasks();
    terminal.wait_for("┌ Tasks ");

    daemon.stop();
    terminal.wait_for("Looking for daemon");
    let _restarted_daemon = DaemonHarness::spawn(&project.root, port, http_port);
    terminal.send(b"r");
    terminal.wait_for("┌ Tasks ");

    terminal.quit_from_tasks();
}

pub(super) fn controlled_provider_cancellation_confirmation_and_interrupt() {
    let provider = FakeProviderServer::spawn();
    let base_url = provider.base_url();
    let project = TestProject::new("controlled-provider");
    project.make_rust_crate();
    project.configure_openai_profiles(&base_url);
    let port = unused_loopback_port();
    let mut http_port = unused_loopback_port();
    while http_port == port {
        http_port = unused_loopback_port();
    }
    let _daemon = DaemonHarness::spawn_openai(&project.root, port, http_port, &base_url);
    let mut terminal = TerminalHarness::spawn(&project.root);

    terminal.wait_for("Ask (");
    // Only agents create tasks (ADR-0012): the chat delegates this one.
    terminal.send_line("PHASE10_CANCEL_TASK");
    terminal.wait_for("Allow destructive tool?");
    terminal.send(b"\r");
    terminal.open_tasks();
    terminal.wait_for("PHASE10_CANCEL_TASK");
    terminal.wait_for("Running");
    terminal.send(b"c");
    terminal.wait_for("Cancelled");
    terminal.back_to_chat();
    terminal.wait_for("DELEGATION_DONE");
    terminal.open_tasks();

    terminal.send(b"\r");
    terminal.wait_for("Task Detail");
    terminal.send(b"t");
    terminal.back_to_chat();
    terminal.open_tasks();
    terminal.wait_for_count("PHASE10_CANCEL_TASK", 2);
    terminal.send(b"j");
    terminal.send(b"c");
    terminal.wait_for_count("Cancelled", 2);

    terminal.back_to_chat();
    terminal.send_line("PHASE10_CONFIRM_TOOL");
    terminal.wait_for("Allow destructive tool?");
    terminal.send(b"\x1b");
    terminal.wait_for("CONFIRM_DENIED_DONE");

    // Live bash output: the first line must reach the transcript while the
    // command is still sleeping. The output markers are not substrings of the
    // typed trigger, and the command builds them from parts, so neither the
    // prompt nor its echoed heading can satisfy the check.
    terminal.send_line("PHASE11_LIVE_BASH");
    terminal.wait_for("Allow destructive tool?");
    terminal.send(b"\r");
    terminal.wait_for("PHASE11_STREAM_LIVE");
    assert!(
        !terminal.has_rendered("PHASE11_STREAM_DONE"),
        "the block showed output before the command exited"
    );
    terminal.wait_for("PHASE11_STREAM_DONE");
    terminal.wait_for("LIVE_BASH_DONE");

    terminal.send_line("PHASE10_INTERRUPT_STREAM");
    terminal.wait_for("INTERRUPT_VISIBLE");
    terminal.send(b"\x1b");
    terminal.pump(Duration::from_millis(100));
    terminal.send(b"\x1b");
    terminal.wait_for("interrupted");

    terminal.send_line("PHASE10_AFTER_INTERRUPT");
    terminal.wait_for("NORMAL_DONE");
    terminal.open_tasks();
    terminal.wait_for("┌ Tasks ");
    terminal.wait_for_count("Cancelled", 2);

    terminal.quit_from_tasks();
}
