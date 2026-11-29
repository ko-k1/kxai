//! One linked-test scenario: a fixture Cargo project, an isolated home, a
//! fixture model, and the real `kotelid`, driven through the real
//! `koteli-cli`. Everything is owned by the [`Scenario`] and stopped on drop.

use std::path::{Path, PathBuf};
use std::process::{Child, Command, Output, Stdio};
use std::sync::OnceLock;
use std::time::{Duration, Instant};

use tempfile::TempDir;

use crate::fixture_model::{FixtureModel, WorkerEdit};

/// `src/lib.rs` of the fixture project: its test holds only while
/// `helper(1) == 2`.
pub const LIB_RS: &str = "pub mod util;\n\
pub fn add(a: u32, b: u32) -> u32 { util::helper(a) + b }\n\
#[cfg(test)]\n\
mod tests { #[test] fn adds() { assert_eq!(super::add(1, 2), 4); } }\n";

/// `src/util.rs` of the fixture project.
pub const UTIL_RS: &str = "pub fn helper(x: u32) -> u32 { x + 1 }\n";

const CARGO_TOML: &str =
    "[package]\nname = \"fixture\"\nversion = \"0.1.0\"\nedition = \"2021\"\n\n[workspace]\n";

/// How long a daemon may take to write its endpoint.
const START_DEADLINE: Duration = Duration::from_secs(60);

/// What one CLI run printed and how it ended.
pub struct Run {
    pub code: Option<i32>,
    pub stdout: String,
    pub stderr: String,
}

impl Run {
    fn from(output: Output) -> Self {
        Self {
            code: output.status.code(),
            stdout: String::from_utf8_lossy(&output.stdout).replace("\r\n", "\n"),
            stderr: String::from_utf8_lossy(&output.stderr).replace("\r\n", "\n"),
        }
    }

    /// Stdout parsed as one JSON document, failing the test with both
    /// streams when it is not.
    pub fn json(&self) -> serde_json::Value {
        serde_json::from_str(&self.stdout).unwrap_or_else(|error| {
            panic!(
                "stdout is not JSON ({error})\nstdout:\n{}\nstderr:\n{}",
                self.stdout, self.stderr
            )
        })
    }
}

impl std::fmt::Display for Run {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "exit {:?}\nstdout:\n{}\nstderr:\n{}",
            self.code, self.stdout, self.stderr
        )
    }
}

/// A fixture project served by a real daemon on a fixture model.
pub struct Scenario {
    // Field order is drop order: the daemon stops before its model and
    // before the directory it runs in is removed.
    daemon: Child,
    pub model: FixtureModel,
    root: TempDir,
    /// Whether the daemon was started on the fixture model.
    wired: bool,
}

impl Scenario {
    /// Start a daemon whose workers rewrite each target with `edit`.
    pub fn start(edit: WorkerEdit) -> Self {
        Self::launch(edit, true)
    }

    /// Start a daemon as a user's first run does: an empty home, no
    /// `agents.toml`, and no model flags, only the ports a test needs. The
    /// fixture model runs but nothing is pointed at it, so its log shows
    /// whether anything reached for a model.
    pub fn first_run() -> Self {
        fn unchanged(_path: &str, content: &str) -> String {
            content.to_owned()
        }
        Self::launch(unchanged, false)
    }

    fn launch(edit: WorkerEdit, wired: bool) -> Self {
        let root = TempDir::new().expect("scenario directory");
        let home = root.path().join("home");
        let project = home.join("project");
        std::fs::create_dir_all(project.join("src")).expect("fixture project");
        std::fs::create_dir_all(home.join(".koteli")).expect("koteli home");
        for (path, contents) in [
            ("Cargo.toml", CARGO_TOML),
            ("src/lib.rs", LIB_RS),
            ("src/util.rs", UTIL_RS),
        ] {
            std::fs::write(project.join(path), contents).expect("fixture file");
        }

        let model = FixtureModel::start(edit);
        // WHY written before the daemon starts: it seeds `agents.toml` only
        // when the file is missing. A wired scenario declares the one role
        // it drives, with a short prompt and no web tool; a first run keeps
        // the seeded file.
        if wired {
            std::fs::write(
            home.join(".koteli/agents.toml"),
            format!(
                "[default]\nprovider = \"stub\"\napi-key = \"stub-key\"\nbase_url = \"{url}\"\nmodel = \"stub\"\n\n\
                 [agent.build]\nmodel = \"stub\"\ndescription = \"Build\"\n\
                 prompt = {{ inline = \"You are a coding agent.\" }}\n\
                 tools = {{ write = true, read = true, bash = true, web = false }}\n",
                url = model.base_url()
            ),
        )
        .expect("agents.toml");
        }

        let model_url = wired.then(|| model.base_url());
        let daemon = spawn_daemon(root.path(), model_url.as_deref());
        let mut scenario = Self {
            daemon,
            model,
            root,
            wired,
        };
        if !scenario.wait_until_serving() {
            // WHY once more: the ports were free when chosen, but another
            // process may have taken one before the daemon bound it.
            let model_url = scenario.wired.then(|| scenario.model.base_url());
            scenario.daemon = spawn_daemon(scenario.root.path(), model_url.as_deref());
            assert!(
                scenario.wait_until_serving(),
                "kotelid could not bind its ports twice\n{}",
                scenario.daemon_log()
            );
        }
        scenario
    }

    /// The isolated home both processes run under.
    pub fn home(&self) -> PathBuf {
        self.root.path().join("home")
    }

    /// The fixture project the daemon serves.
    pub fn project(&self) -> PathBuf {
        self.home().join("project")
    }

    /// The daemon's log so far, for failure messages.
    pub fn daemon_log(&self) -> String {
        std::fs::read_to_string(self.root.path().join("daemon.log")).unwrap_or_default()
    }

    /// Wait for the daemon's endpoint file; `false` when it exited because a
    /// port was taken, a panic for any other exit.
    fn wait_until_serving(&mut self) -> bool {
        let endpoint = self.home().join(".koteli").join("daemon.json");
        let started = Instant::now();
        while !endpoint.exists() {
            if let Some(status) = self.daemon.try_wait().expect("poll kotelid") {
                let log = self.daemon_log();
                if log.contains("Address already in use") || log.contains("AddrInUse") {
                    return false;
                }
                panic!("kotelid exited with {status}\n{log}");
            }
            assert!(
                started.elapsed() < START_DEADLINE,
                "kotelid wrote no endpoint in {START_DEADLINE:?}\n{}",
                self.daemon_log()
            );
            std::thread::sleep(Duration::from_millis(50));
        }
        true
    }

    /// Run `koteli-cli <args>` in the project, killed after `deadline`.
    pub fn cli(&self, args: &[&str], deadline: Duration) -> Run {
        let mut command = Command::new(env!("CARGO_BIN_EXE_koteli-cli"));
        command
            .args(args)
            .current_dir(self.project())
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        isolate(&mut command, &self.home());
        let mut child = command.spawn().expect("start koteli-cli");
        let started = Instant::now();
        while child.try_wait().expect("poll koteli-cli").is_none() {
            if started.elapsed() > deadline {
                child.kill().expect("stop koteli-cli");
                let run = Run::from(child.wait_with_output().expect("koteli-cli output"));
                panic!(
                    "koteli-cli {args:?} ran past {deadline:?}\n{run}\ndaemon log:\n{}",
                    self.daemon_log()
                );
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        Run::from(child.wait_with_output().expect("koteli-cli output"))
    }
}

impl Drop for Scenario {
    fn drop(&mut self) {
        // WHY report and not panic: a panic while a failed test unwinds
        // aborts the run and hides that test's own message.
        if let Err(error) = self.daemon.kill() {
            // InvalidInput: it had already exited, which `wait` still reaps.
            if error.kind() != std::io::ErrorKind::InvalidInput {
                eprintln!("could not stop kotelid: {error}");
            }
        }
        if let Err(error) = self.daemon.wait() {
            eprintln!("could not reap kotelid: {error}");
        }
    }
}

/// Start `kotelid` for the scenario under `root` on two free loopback ports,
/// on the fixture model at `model_url` when one is given, else on the
/// model the home configures.
///
/// WHY chosen here: `kotelid` refuses port 0, so the test asks the OS for
/// free ports and passes them.
fn spawn_daemon(root: &Path, model_url: Option<&str>) -> Child {
    let home = root.join("home");
    let log = std::fs::File::create(root.join("daemon.log")).expect("daemon log");
    let (port, http_port) = (free_port(), free_port());
    let mut command = Command::new(kotelid());
    command
        .args([
            "--port",
            &port.to_string(),
            "--http-port",
            &http_port.to_string(),
        ])
        .current_dir(home.join("project"))
        .stdin(Stdio::null())
        .stdout(log.try_clone().expect("daemon log"))
        .stderr(log);
    if let Some(model_url) = model_url {
        command
            .args(["--llm-provider", "stub", "--llm-base-url", model_url])
            .args(["--llm-model", "stub", "--llm-api-key", "stub-key"]);
    }
    isolate(&mut command, &home);
    command.spawn().expect("start kotelid")
}

fn free_port() -> u16 {
    std::net::TcpListener::bind("127.0.0.1:0")
        .and_then(|listener| listener.local_addr())
        .expect("a free loopback port")
        .port()
}

/// Give a process its own home, keeping the toolchain it validates with.
///
/// WHY keep `RUSTUP_HOME` and `CARGO_HOME`: they default to the home, and the
/// scratch home has no toolchain, so every validation would fail with cargo
/// missing instead of testing the change.
fn isolate(command: &mut Command, home: &Path) {
    let real_home = std::env::var_os("HOME")
        .or_else(|| std::env::var_os("USERPROFILE"))
        .map(PathBuf::from);
    for (name, default) in [("RUSTUP_HOME", ".rustup"), ("CARGO_HOME", ".cargo")] {
        let value = std::env::var_os(name)
            .map(PathBuf::from)
            .or_else(|| real_home.as_ref().map(|home| home.join(default)));
        if let Some(value) = value {
            command.env(name, value);
        }
    }
    command
        .env("HOME", home)
        .env("USERPROFILE", home)
        .env_remove("KOTELI_DAEMON")
        .env_remove("KOTELI_LLM_API_KEY")
        .env("RUST_LOG", "info");
}

/// The `kotelid` binary of this build, built once per test run.
///
/// WHY build it here: Cargo gives an integration test only its own
/// package's binaries, and a `kotelid` left from an older build would test
/// old code. A build of an up-to-date binary takes a second.
fn kotelid() -> &'static Path {
    static BINARY: OnceLock<PathBuf> = OnceLock::new();
    BINARY.get_or_init(|| {
        let cli = PathBuf::from(env!("CARGO_BIN_EXE_koteli-cli"));
        let profile_dir = cli.parent().expect("koteli-cli directory");
        let target_dir = profile_dir.parent().expect("target directory");
        let profile = profile_dir
            .file_name()
            .and_then(|name| name.to_str())
            .expect("profile directory name");
        let profile = if profile == "debug" { "dev" } else { profile };
        let cargo = std::env::var_os("CARGO").unwrap_or_else(|| "cargo".into());
        let status = Command::new(cargo)
            .args(["build", "--quiet", "-p", "kotelid", "--profile", profile])
            .arg("--target-dir")
            .arg(target_dir)
            .status()
            .expect("run cargo build -p kotelid");
        assert!(status.success(), "cargo build -p kotelid failed: {status}");
        let binary = profile_dir.join(format!("kotelid{}", std::env::consts::EXE_SUFFIX));
        assert!(binary.exists(), "no kotelid at {}", binary.display());
        binary
    })
}
