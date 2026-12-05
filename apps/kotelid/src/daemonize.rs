//! `kotelid --daemonize`: start the daemon in the background and report
//! where it listens.
//!
//! WHY a relaunch rather than a fork: forking a multi-threaded process is
//! unsound, and Windows has no fork. The parent starts a detached copy of
//! itself, waits until that copy is serving, and exits.

use std::ffi::OsString;
use std::fs::{File, OpenOptions};
use std::io::{Read, Seek, SeekFrom};
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail};
use koteli_protocol::DaemonEndpoint;
use koteli_shared::config_dir;
use tokio::io::{AsyncReadExt, AsyncWriteExt};

/// The flag that asks for a background start.
pub const DAEMONIZE_FLAG: &str = "--daemonize";

/// Longest the parent waits for the background daemon to serve.
///
/// WHY: startup parses configuration and binds two ports, well within this;
/// a daemon that is not serving by then has failed, and the parent says so
/// instead of waiting forever.
const READY_WAIT: Duration = Duration::from_secs(15);

const POLL_INTERVAL: Duration = Duration::from_millis(100);

/// Lines of the log shown when the background daemon fails to start.
const LOG_TAIL_LINES: usize = 20;

/// The most of the log's end read for those lines.
const LOG_TAIL_BYTES: u64 = 64 * 1024;

/// Start a background daemon with this process's arguments, less
/// [`DAEMONIZE_FLAG`], and print where it listens.
pub async fn launch() -> Result<()> {
    let home = config_dir::home().context("no home directory for the daemon's log")?;
    std::fs::create_dir_all(&home)
        .with_context(|| format!("failed to create {}", home.display()))?;
    let log_path = home.join("kotelid.log");
    let log = OpenOptions::new()
        .create(true)
        .append(true)
        .open(&log_path)
        .with_context(|| format!("failed to open {}", log_path.display()))?;
    let executable = std::env::current_exe().context("cannot locate the kotelid executable")?;

    let mut command = Command::new(executable);
    command
        .args(child_args(std::env::args_os().skip(1)))
        .stdin(Stdio::null())
        .stdout(log.try_clone().context("failed to share the log file")?)
        .stderr(log);
    detach(&mut command);
    keep_std_handles_private();
    let mut child = command
        .spawn()
        .context("failed to start the background daemon")?;
    let pid = child.id();

    let serving = until_serving(&mut child, READY_WAIT, |pid| {
        config_dir::user_endpoint()
            .and_then(|path| read_endpoint(&path))
            .filter(|endpoint| endpoint.pid == pid)
    })
    .await;
    let endpoint = match serving {
        Ok(endpoint) => endpoint,
        Err(error) => {
            bail!(
                "{error}\n--- last lines of {} ---\n{}",
                log_path.display(),
                log_tail(&log_path)
            );
        }
    };

    println!("kotelid is running in the background (pid {pid})");
    println!("  TCP   {}", endpoint.authority());
    if let Some(http_port) = endpoint.http_port {
        println!("  HTTP  127.0.0.1:{http_port}  (open it with `koteli-cli dashboard`)");
    }
    println!("  log   {}", log_path.display());
    println!("  stop  {}", stop_hint(pid));
    Ok(())
}

/// The child's arguments: this process's own, without [`DAEMONIZE_FLAG`].
pub(crate) fn child_args(args: impl IntoIterator<Item = OsString>) -> Vec<OsString> {
    args.into_iter()
        .filter(|arg| arg.as_os_str() != DAEMONIZE_FLAG)
        .collect()
}

/// The background daemon, as the launch sees it.
pub(crate) trait Background {
    fn pid(&self) -> u32;
    /// How it exited, once it has.
    fn exited(&mut self) -> Option<String>;
    /// End it and wait until it has exited.
    fn stop(&mut self);
}

impl Background for Child {
    fn pid(&self) -> u32 {
        self.id()
    }

    fn exited(&mut self) -> Option<String> {
        self.try_wait()
            .ok()
            .flatten()
            .map(|status| status.to_string())
    }

    // WHY a kill, not a stop request: the standard library sends no other
    // signal, and an endpoint record the daemon leaves behind is one
    // clients already skip when nothing answers on it.
    fn stop(&mut self) {
        let _ = self.kill();
        let _ = self.wait();
    }
}

/// Wait until `daemon` serves: `published(pid)` finds its endpoint record
/// and, when the record has an HTTP port, its health check answers; at most
/// `timeout`. A daemon still running when the wait fails is stopped.
///
/// WHY stop it: told the launch failed, the user starts another daemon,
/// while the first one could still start serving, or keep a port.
pub(crate) async fn until_serving(
    daemon: &mut impl Background,
    timeout: Duration,
    mut published: impl FnMut(u32) -> Option<DaemonEndpoint>,
) -> Result<DaemonEndpoint> {
    let started = Instant::now();
    let pid = daemon.pid();
    let serving = async {
        let endpoint = wait_until_ready(pid, timeout, || match daemon.exited() {
            Some(status) => Probe::Exited(status),
            None => published(pid).map_or(Probe::Pending, Probe::Published),
        })
        .await?;
        if let Some(http_port) = endpoint.http_port {
            wait_for_health(http_port, timeout.saturating_sub(started.elapsed())).await?;
        }
        Ok(endpoint)
    }
    .await;
    if let Err(error) = &serving
        && daemon.exited().is_none()
    {
        daemon.stop();
        bail!("{error}; it was stopped");
    }
    serving
}

/// What one look at the background daemon found.
#[derive(Debug)]
pub(crate) enum Probe {
    /// Not serving yet.
    Pending,
    /// Its endpoint record is published.
    Published(DaemonEndpoint),
    /// It exited, with this status.
    Exited(String),
}

/// Probe until the daemon with `pid` publishes its endpoint, it exits, or
/// `timeout` passes.
pub(crate) async fn wait_until_ready(
    pid: u32,
    timeout: Duration,
    mut probe: impl FnMut() -> Probe,
) -> Result<DaemonEndpoint> {
    let deadline = Instant::now() + timeout;
    loop {
        match probe() {
            Probe::Published(endpoint) => return Ok(endpoint),
            Probe::Exited(status) => bail!("the background daemon (pid {pid}) exited: {status}"),
            Probe::Pending if Instant::now() >= deadline => bail!(
                "the background daemon (pid {pid}) did not publish its endpoint within {} s",
                timeout.as_secs()
            ),
            Probe::Pending => tokio::time::sleep(POLL_INTERVAL).await,
        }
    }
}

/// Wait until `GET /healthz` on `http_port` answers `200`, at most `timeout`.
async fn wait_for_health(http_port: u16, timeout: Duration) -> Result<()> {
    let deadline = Instant::now() + timeout;
    loop {
        // WHY bounded: a daemon that accepts the connection and never
        // answers would otherwise hold the launch forever.
        let remaining = deadline.saturating_duration_since(Instant::now());
        if tokio::time::timeout(remaining, health_ok(http_port)).await == Ok(true) {
            return Ok(());
        }
        if Instant::now() >= deadline {
            bail!("the background daemon's HTTP health check on port {http_port} did not answer");
        }
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

async fn health_ok(http_port: u16) -> bool {
    let Ok(mut stream) = tokio::net::TcpStream::connect(("127.0.0.1", http_port)).await else {
        return false;
    };
    let request = format!(
        "GET {} HTTP/1.1\r\nHost: 127.0.0.1:{http_port}\r\nConnection: close\r\n\r\n",
        crate::http::HEALTH_PATH
    );
    if stream.write_all(request.as_bytes()).await.is_err() {
        return false;
    }
    let mut head = [0_u8; 12];
    stream.read_exact(&mut head).await.is_ok() && head.ends_with(b" 200")
}

fn read_endpoint(path: &Path) -> Option<DaemonEndpoint> {
    serde_json::from_str(&std::fs::read_to_string(path).ok()?).ok()
}

/// The log's last [`LOG_TAIL_LINES`] lines, from its last [`LOG_TAIL_BYTES`];
/// empty when it cannot be read.
///
/// WHY only the end, decoded lossily: every background start appends to the
/// log and nothing rotates it, and one undecodable byte used to hide all of
/// it.
fn log_tail(path: &Path) -> String {
    let Ok(mut file) = File::open(path) else {
        return String::new();
    };
    let start = file
        .metadata()
        .map_or(0, |metadata| metadata.len().saturating_sub(LOG_TAIL_BYTES));
    let mut bytes = Vec::new();
    if file.seek(SeekFrom::Start(start)).is_err() || file.read_to_end(&mut bytes).is_err() {
        return String::new();
    }
    let text = String::from_utf8_lossy(&bytes);
    let mut lines: Vec<&str> = text.lines().collect();
    // WHY: reading from the middle of the file starts in the middle of a line.
    if start > 0 && !lines.is_empty() {
        lines.remove(0);
    }
    lines[lines.len().saturating_sub(LOG_TAIL_LINES)..].join("\n")
}

fn stop_hint(pid: u32) -> String {
    if cfg!(windows) {
        format!("taskkill /PID {pid} /F")
    } else {
        format!("kill {pid}")
    }
}

/// Detach `command` from this process's console and signals.
#[cfg(windows)]
fn detach(command: &mut Command) {
    use std::os::windows::process::CommandExt;
    // WHY: DETACHED_PROCESS gives the child no console, so closing this
    // terminal cannot end it; a new process group keeps Ctrl+C here from
    // reaching it.
    const DETACHED_PROCESS: u32 = 0x0000_0008;
    const CREATE_NEW_PROCESS_GROUP: u32 = 0x0000_0200;
    command.creation_flags(DETACHED_PROCESS | CREATE_NEW_PROCESS_GROUP);
}

/// Stop this process's own standard handles from reaching the child.
///
/// WHY: Windows children inherit every inheritable handle of their parent,
/// not only the three `Command` names. A background daemon holding the
/// launching shell's output pipe keeps that pipe open, so
/// `$(kotelid --daemonize)` or `kotelid --daemonize | tee log` never ends.
#[cfg(windows)]
fn keep_std_handles_private() {
    use std::ffi::c_void;
    use std::os::windows::io::AsRawHandle;

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn SetHandleInformation(handle: *mut c_void, mask: u32, flags: u32) -> i32;
    }
    const HANDLE_FLAG_INHERIT: u32 = 0x0000_0001;

    for handle in [
        std::io::stdin().as_raw_handle(),
        std::io::stdout().as_raw_handle(),
        std::io::stderr().as_raw_handle(),
    ] {
        if handle.is_null() {
            continue;
        }
        // SAFETY: each handle is one of this process's standard handles,
        // valid for the process's lifetime; clearing its inherit flag changes
        // no ownership and nothing this process does with it. A failure only
        // leaves the flag as it was, which is not worth failing the launch.
        unsafe {
            SetHandleInformation(handle, HANDLE_FLAG_INHERIT, 0);
        }
    }
}

/// On Unix the child's standard descriptors are the ones `Command` names,
/// and the standard library opens every other descriptor close-on-exec.
#[cfg(unix)]
fn keep_std_handles_private() {}

/// Detach `command` from this process's console and signals.
#[cfg(unix)]
fn detach(command: &mut Command) {
    use std::os::unix::process::CommandExt;
    // WHY: a process group of its own keeps the terminal's Ctrl+C and job
    // control from reaching it.
    command.process_group(0);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_child_runs_with_every_argument_but_the_daemonize_flag() {
        let args = ["--port", "5000", "--daemonize", "--llm-provider", "mock"].map(OsString::from);

        let child = child_args(args);

        assert_eq!(
            child,
            ["--port", "5000", "--llm-provider", "mock"].map(OsString::from)
        );
    }

    #[tokio::test]
    async fn readiness_is_the_published_endpoint_of_that_daemon() {
        let mut looks = 0;
        let endpoint = wait_until_ready(7, Duration::from_secs(5), || {
            looks += 1;
            if looks < 3 {
                Probe::Pending
            } else {
                let mut endpoint = DaemonEndpoint::loopback(42137);
                endpoint.pid = 7;
                Probe::Published(endpoint)
            }
        })
        .await
        .unwrap();

        assert_eq!(endpoint.pid, 7);
        assert_eq!(looks, 3);
    }

    /// A port that accepts connections and answers each with `answer`, or
    /// never answers when it is `None`.
    async fn http_port(answer: Option<&'static [u8]>) -> u16 {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        tokio::spawn(async move {
            let mut held = Vec::new();
            while let Ok((mut stream, _)) = listener.accept().await {
                if let Some(answer) = answer {
                    let mut request = [0_u8; 512];
                    let _ = stream.read(&mut request).await;
                    let _ = stream.write_all(answer).await;
                }
                held.push(stream);
            }
        });
        port
    }

    #[tokio::test]
    async fn a_health_check_passes_on_200() {
        let port = http_port(Some(b"HTTP/1.1 200 OK\r\ncontent-length: 0\r\n\r\n")).await;

        wait_for_health(port, Duration::from_secs(5)).await.unwrap();
    }

    /// A daemon that accepts and never answers must fail the launch by its
    /// deadline, not hold it forever.
    #[tokio::test]
    async fn a_health_check_that_never_answers_fails_by_its_deadline() {
        let port = http_port(None).await;
        let started = Instant::now();

        let checked = tokio::time::timeout(
            Duration::from_secs(5),
            wait_for_health(port, Duration::from_millis(300)),
        )
        .await;

        let Ok(Err(error)) = checked else {
            panic!("the health check hung or passed: {checked:?}");
        };
        assert!(error.to_string().contains("did not answer"), "{error}");
        assert!(started.elapsed() < Duration::from_secs(2));
    }

    /// A background daemon that runs until it is stopped.
    #[derive(Default)]
    struct Running {
        stopped: bool,
    }

    impl Background for Running {
        fn pid(&self) -> u32 {
            7
        }

        fn exited(&mut self) -> Option<String> {
            self.stopped.then(|| "signal: 9 (SIGKILL)".into())
        }

        fn stop(&mut self) {
            self.stopped = true;
        }
    }

    fn published_with(http_port: Option<u16>) -> impl FnMut(u32) -> Option<DaemonEndpoint> {
        move |pid| {
            let mut endpoint = DaemonEndpoint::loopback(42137);
            endpoint.pid = pid;
            endpoint.http_port = http_port;
            Some(endpoint)
        }
    }

    #[tokio::test]
    async fn a_serving_daemon_is_left_running() {
        let mut daemon = Running::default();
        let port = http_port(Some(b"HTTP/1.1 200 OK\r\ncontent-length: 0\r\n\r\n")).await;

        let endpoint = until_serving(
            &mut daemon,
            Duration::from_secs(5),
            published_with(Some(port)),
        )
        .await
        .unwrap();

        assert_eq!(endpoint.pid, 7);
        assert!(!daemon.stopped);
    }

    /// Told the launch failed, the user would start another daemon, and the
    /// first one could still start serving.
    #[tokio::test]
    async fn a_daemon_that_never_serves_is_stopped() {
        let mut silent = Running::default();
        let error = until_serving(&mut silent, Duration::from_millis(250), |_| None)
            .await
            .unwrap_err();
        assert!(
            silent.stopped,
            "a daemon that never published was left running"
        );
        assert!(error.to_string().contains("it was stopped"), "{error}");

        let mut unhealthy = Running::default();
        let port = http_port(None).await;
        let error = until_serving(
            &mut unhealthy,
            Duration::from_millis(300),
            published_with(Some(port)),
        )
        .await
        .unwrap_err();
        assert!(
            unhealthy.stopped,
            "a daemon that never answered was left running"
        );
        assert!(error.to_string().contains("did not answer"), "{error}");
    }

    fn numbered_lines(count: usize) -> String {
        (1..=count).map(|at| format!("line {at}\n")).collect()
    }

    /// One undecodable byte, from a tool's output or a cut write, must not
    /// hide why the daemon failed.
    #[test]
    fn the_log_tail_survives_an_undecodable_byte() {
        let home = tempfile::tempdir().unwrap();
        let path = home.path().join("kotelid.log");
        let mut log = b"\xff\xfe broken\n".to_vec();
        log.extend_from_slice(numbered_lines(30).as_bytes());
        std::fs::write(&path, log).unwrap();

        let tail = log_tail(&path);

        assert_eq!(tail.lines().count(), LOG_TAIL_LINES, "{tail}");
        assert!(
            tail.starts_with("line 11\n") && tail.ends_with("line 30"),
            "{tail}"
        );
    }

    /// The log grows with every background start and is never rotated.
    #[test]
    fn the_log_tail_reads_only_the_end_and_never_shows_a_cut_line() {
        let home = tempfile::tempdir().unwrap();
        let path = home.path().join("kotelid.log");
        let mut log = "x".repeat(200 * 1024);
        log.push('\n');
        log.push_str(&numbered_lines(3));
        std::fs::write(&path, log).unwrap();

        assert_eq!(log_tail(&path), "line 1\nline 2\nline 3");
        assert_eq!(log_tail(&home.path().join("missing.log")), "");
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn a_child_process_that_never_serves_is_killed() {
        let mut child = Command::new("sleep").arg("30").spawn().unwrap();

        let error = until_serving(&mut child, Duration::from_millis(200), |_| None)
            .await
            .unwrap_err();

        assert!(error.to_string().contains("it was stopped"), "{error}");
        assert!(child.try_wait().unwrap().is_some(), "the child still runs");
    }

    #[tokio::test]
    async fn a_daemon_that_exits_or_never_publishes_is_a_failure() {
        let exited = wait_until_ready(7, Duration::from_secs(5), || {
            Probe::Exited("exit code: 1".into())
        })
        .await
        .unwrap_err();
        assert!(
            exited.to_string().contains("exited: exit code: 1"),
            "{exited}"
        );

        let silent = wait_until_ready(7, Duration::from_millis(250), || Probe::Pending)
            .await
            .unwrap_err();
        assert!(silent.to_string().contains("did not publish"), "{silent}");
    }
}
