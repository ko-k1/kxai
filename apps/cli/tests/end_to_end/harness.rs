//! One linked-test scenario: a fixture Cargo project, an isolated home, a
//! fixture model, and the real `kotelid`, driven through the real
//! `koteli-cli`. Everything is owned by the [`Scenario`] and stopped on drop.

use std::io::Write;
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

/// The fixture Cargo project's files, by project-relative path.
const FIXTURE_FILES: [(&str, &str); 3] = [
    ("Cargo.toml", CARGO_TOML),
    ("src/lib.rs", LIB_RS),
    ("src/util.rs", UTIL_RS),
];

/// How long a daemon may take to write its endpoint.
const START_DEADLINE: Duration = Duration::from_secs(60);

/// What one CLI run printed and how it ended.
pub struct Run {
    pub code: Option<i32>,
    pub stdout: String,
    pub stderr: String,
}

impl Run {
    pub fn from(output: Output) -> Self {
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
    /// How the daemon reaches the fixture model.
    wiring: Wiring,
}

/// How a scenario's daemon is pointed at the fixture model.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Wiring {
    /// Model, key, and base URL on the daemon's command line.
    Flags,
    /// As [`Wiring::Flags`], with the fixture served as `lm-studio`, a
    /// provider that runs on this machine.
    LocalFlags,
    /// Nothing: a user's first run.
    None,
    /// `koteli-cli login` stored the key and base URL; the daemon is told
    /// only the provider and model.
    Login,
    /// `koteli-cli login` stored the key and base URL; the daemon has no
    /// model of its own, so only a turn that names the fixture's reaches it.
    LoginNoModel,
    /// `koteli-cli login`, and `stub/stub-large` kept as the last model
    /// chosen; the daemon starts with no model flags (I-082 S10).
    Remembered,
    /// `koteli-cli login lm-studio` at [`live_base_url`]; the daemon has no
    /// model of its own, so only a turn that names the live model reaches it.
    Live,
    /// `agents.toml` declares [`PICKED_PROFILE`] on the fixture model; the
    /// daemon has no model of its own (I-083 R1).
    ProfileNoModel,
    /// `koteli-cli login` of [`KEYLESS_PROVIDER`] with no key; the daemon
    /// has no model of its own (I-083 R6).
    KeylessNoModel,
    /// `--llm-provider mock`: the daemon runs on the offline model, named.
    Mock,
}

/// The edit of a scenario whose fixture model no worker reaches.
fn unchanged(_path: &str, content: &str) -> String {
    content.to_owned()
}

/// `koteli.toml` that offers `run_coding_task` in chat turns, which a
/// default turn no longer has since I-091 S3 (ADR-0024 Decision 6).
pub const DELEGATING: &str = "[subagents]\nrun_coding_task = true\n";

/// `koteli.toml` that tells each turn's model the router's route, which a
/// default turn no longer gets since I-098 S2 (A1).
pub const ADVISING: &str = "[router]\nmode = \"advise\"\n";

/// The provider [`Scenario::keyless_login`] logs in to: one with no preset.
pub const KEYLESS_PROVIDER: &str = "kilo";

/// The `agents.toml` profile [`Scenario::profile_with_no_model`] declares.
pub const PICKED_PROFILE: &str = "architect";

/// The OpenAI-compatible server a live scenario calls:
/// `KOTELI_LIVE_BASE_URL`, else the LM Studio the I-082 plan names.
pub fn live_base_url() -> String {
    std::env::var("KOTELI_LIVE_BASE_URL").unwrap_or_else(|_| "http://192.168.0.200:1234/v1".into())
}

/// The model a live scenario picks, `lm-studio/<id>`: `KOTELI_LIVE_MODEL`,
/// else the one the I-082 plan names.
pub fn live_model() -> String {
    let id = std::env::var("KOTELI_LIVE_MODEL")
        .unwrap_or_else(|_| "qwen3.6-35b-a3b-uncensored-hauhaucs-aggressive".into());
    format!("lm-studio/{id}")
}

impl Scenario {
    /// Start a daemon whose workers rewrite each target with `edit`.
    pub fn start(edit: WorkerEdit) -> Self {
        Self::launch(edit, Wiring::Flags, None)
    }

    /// As [`Self::start`], in a project directory with nothing in it, as a
    /// user's new directory is before anything is built there (I-086), with
    /// each turn routed ([`ADVISING`]).
    pub fn empty_project_advising(edit: WorkerEdit) -> Self {
        Self::launch_in(edit, Wiring::Flags, Some(ADVISING), &[])
    }

    /// As [`Self::start`], with each turn routed ([`ADVISING`]).
    pub fn advising(edit: WorkerEdit) -> Self {
        Self::configured(edit, ADVISING)
    }

    /// As [`Self::start`], with `koteli_toml` as the home `koteli.toml`.
    pub fn configured(edit: WorkerEdit, koteli_toml: &str) -> Self {
        Self::launch(edit, Wiring::Flags, Some(koteli_toml))
    }

    /// As [`Self::start`], with chat turns offered `run_coding_task`
    /// ([`DELEGATING`]).
    pub fn delegating(edit: WorkerEdit) -> Self {
        Self::configured(edit, DELEGATING)
    }

    /// As [`Self::logged_in_with_no_model`], with [`DELEGATING`].
    pub fn logged_in_with_no_model_delegating(edit: WorkerEdit) -> Self {
        Self::launch(edit, Wiring::LoginNoModel, Some(DELEGATING))
    }

    /// As [`Self::configured`], with the fixture served as `lm-studio`, so
    /// the daemon takes its model for one running on this machine.
    pub fn local(edit: WorkerEdit, koteli_toml: &str) -> Self {
        Self::launch(edit, Wiring::LocalFlags, Some(koteli_toml))
    }

    /// Start a daemon after `koteli-cli login stub --key - --base-url
    /// <fixture>` ran in its home with [`LOGIN_KEY`]; the daemon's command
    /// line names only the provider and model.
    pub fn logged_in(edit: WorkerEdit) -> Self {
        Self::launch(edit, Wiring::Login, None)
    }

    /// The daemon starts with no model flags after a login and a kept
    /// choice of `stub/stub-large`, as a user's daemon restarts.
    pub fn remembered_model(edit: WorkerEdit) -> Self {
        Self::launch(edit, Wiring::Remembered, None)
    }

    /// As [`Self::logged_in`], with no model picked, so the daemon has none
    /// of its own.
    pub fn logged_in_with_no_model(edit: WorkerEdit) -> Self {
        Self::launch(edit, Wiring::LoginNoModel, None)
    }

    /// A daemon started with `--llm-provider mock`, the offline model named.
    pub fn on_mock() -> Self {
        fn unchanged(_path: &str, content: &str) -> String {
            content.to_owned()
        }
        Self::launch(unchanged, Wiring::Mock, None)
    }

    /// A daemon with no model of its own whose `agents.toml` declares a read-only
    /// [`PICKED_PROFILE`] on the fixture's `stub-large`, as a user's daemon
    /// is when they pick an `agents.toml` profile as the model in the TUI,
    /// with chat turns offered `run_coding_task` ([`DELEGATING`]).
    pub fn profile_with_no_model_delegating(edit: WorkerEdit) -> Self {
        Self::launch(edit, Wiring::ProfileNoModel, Some(DELEGATING))
    }

    /// A daemon with no model of its own in a home logged in, with no key, to a provider
    /// koteli has no preset for ([`KEYLESS_PROVIDER`]) at the fixture model,
    /// as `koteli-cli login kilo --base-url …` leaves it (I-083 R6).
    pub fn keyless_login(edit: WorkerEdit) -> Self {
        Self::launch(edit, Wiring::KeylessNoModel, None)
    }

    /// A daemon with no model of its own in a home logged in to the live model's server
    /// ([`live_base_url`]), as a user's daemon is before they pick a model.
    /// The fixture model runs but nothing points at it.
    pub fn live() -> Self {
        Self::launch(unchanged, Wiring::Live, None)
    }

    /// As [`Self::live`], with [`DELEGATING`].
    pub fn live_delegating() -> Self {
        Self::launch(unchanged, Wiring::Live, Some(DELEGATING))
    }

    /// Start a daemon as a user's first run does: an empty home, no
    /// `agents.toml`, and no model flags, only the ports a test needs. The
    /// fixture model runs but nothing is pointed at it, so its log shows
    /// whether anything reached for a model.
    pub fn first_run() -> Self {
        fn unchanged(_path: &str, content: &str) -> String {
            content.to_owned()
        }
        Self::launch(unchanged, Wiring::None, None)
    }

    fn launch(edit: WorkerEdit, wiring: Wiring, koteli_toml: Option<&str>) -> Self {
        Self::launch_in(edit, wiring, koteli_toml, &FIXTURE_FILES)
    }

    fn launch_in(
        edit: WorkerEdit,
        wiring: Wiring,
        koteli_toml: Option<&str>,
        files: &[(&str, &str)],
    ) -> Self {
        let root = TempDir::new().expect("scenario directory");
        let home = root.path().join("home");
        let project = home.join("project");
        std::fs::create_dir_all(&project).expect("fixture project");
        std::fs::create_dir_all(home.join(".koteli")).expect("koteli home");
        for (path, contents) in files {
            let path = project.join(path);
            if let Some(parent) = path.parent() {
                std::fs::create_dir_all(parent).expect("fixture directory");
            }
            std::fs::write(path, contents).expect("fixture file");
        }

        if let Some(config) = koteli_toml {
            std::fs::write(home.join(".koteli/koteli.toml"), config).expect("koteli.toml");
        }
        let model = FixtureModel::start(edit);
        // WHY written before the daemon starts: it seeds `agents.toml` only
        // when the file is missing. A wired scenario declares the one role
        // it drives, with a short prompt and no web tool; a first run keeps
        // the seeded file.
        if matches!(wiring, Wiring::Flags | Wiring::LocalFlags) {
            std::fs::write(
            home.join(".koteli/agents.toml"),
            format!(
                "[default]\nprovider = \"{provider}\"\napi-key = \"stub-key\"\nbase_url = \"{url}\"\nmodel = \"stub\"\n\n\
                 [agent.build]\nmodel = \"stub\"\ndescription = \"Build\"\n\
                 prompt = {{ inline = \"You are a coding agent.\" }}\n\
                 tools = {{ write = true, read = true, bash = true, web = false }}\n",
                url = model.base_url(),
                provider = fixture_provider(wiring)
            ),
        )
        .expect("agents.toml");
        }
        if wiring == Wiring::ProfileNoModel {
            std::fs::write(
                home.join(".koteli/agents.toml"),
                format!(
                    "[agent.{PICKED_PROFILE}]\nprovider = \"stub\"\napi-key = \"stub-key\"\n\
                     base_url = \"{url}\"\nmodel = \"stub-large\"\ndescription = \"Ask (read-only)\"\n\
                     prompt = {{ inline = \"You are an architect.\" }}\n\
                     tools = {{ write = false, read = true, bash = false }}\n",
                    url = model.base_url()
                ),
            )
            .expect("agents.toml");
        }

        if matches!(
            wiring,
            Wiring::Login | Wiring::LoginNoModel | Wiring::Remembered
        ) {
            login(&home, &model.base_url());
        }
        if wiring == Wiring::Live {
            login_to(&home, "lm-studio", &live_base_url(), None);
        }
        if wiring == Wiring::KeylessNoModel {
            login_to(&home, KEYLESS_PROVIDER, &model.base_url(), None);
        }
        if wiring == Wiring::Remembered {
            let runtime = home.join(".koteli").join("runtime");
            std::fs::create_dir_all(&runtime).expect("runtime directory");
            std::fs::write(
                runtime.join("model.json"),
                r#"{"version":1,"model":"stub/stub-large"}"#,
            )
            .expect("model.json");
        }
        let daemon = spawn_daemon(root.path(), &daemon_model_args(wiring, &model));
        let mut scenario = Self {
            daemon,
            model,
            root,
            wiring,
        };
        if !scenario.wait_until_serving() {
            // WHY once more: the ports were free when chosen, but another
            // process may have taken one before the daemon bound it.
            let args = daemon_model_args(scenario.wiring, &scenario.model);
            scenario.daemon = spawn_daemon(scenario.root.path(), &args);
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

    /// Stop the daemon and start it again on the same home and project, as a
    /// user's restart does, so only what it stored carries over (I-093 S2).
    /// The port the scenario's daemon serves its clients on.
    pub fn daemon_port(&self) -> u16 {
        koteli_client::discovery::read_endpoint_file(&self.home().join(".koteli/daemon.json"))
            .expect("daemon.json")
            .port
    }

    /// Stop the daemon as `kill` or a service manager does (SIGTERM), wait
    /// for it to exit on its own, and start it again (I-092 S3).
    #[cfg(unix)]
    pub fn restart_daemon_gracefully(&mut self) {
        self.restart_daemon_gracefully_with(|_| {});
    }

    /// As [`Self::restart_daemon_gracefully`], running `between` on the
    /// scenario's home once the daemon has exited and before it starts again.
    #[cfg(unix)]
    pub fn restart_daemon_gracefully_with(&mut self, between: impl FnOnce(&Path)) {
        let sent = Command::new("kill")
            .args(["-TERM", &self.daemon.id().to_string()])
            .status()
            .expect("send SIGTERM");
        assert!(sent.success(), "kill -TERM failed");
        let started = Instant::now();
        while self.daemon.try_wait().expect("poll kotelid").is_none() {
            assert!(
                started.elapsed() < Duration::from_secs(30),
                "kotelid did not stop on SIGTERM\n{}",
                self.daemon_log()
            );
            std::thread::sleep(Duration::from_millis(50));
        }
        between(&self.home());
        self.start_daemon_again();
    }

    pub fn restart_daemon(&mut self) {
        if let Err(error) = self.daemon.kill()
            && error.kind() != std::io::ErrorKind::InvalidInput
        {
            panic!("could not stop kotelid: {error}");
        }
        self.daemon.wait().expect("reap kotelid");
        self.start_daemon_again();
    }

    /// Start the daemon after it stopped, once its endpoint records are gone.
    fn start_daemon_again(&mut self) {
        // WHY removed: a killed daemon leaves its endpoint records, and the
        // wait below takes a record's presence for the new daemon serving.
        let koteli = self.home().join(".koteli");
        let mut records = vec![koteli.join("daemon.json")];
        if let Ok(projects) = std::fs::read_dir(koteli.join("runtime")) {
            records.extend(
                projects
                    .flatten()
                    .map(|entry| entry.path().join("daemon.json")),
            );
        }
        for record in records {
            match std::fs::remove_file(&record) {
                Ok(()) => {}
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                Err(error) => panic!("remove {}: {error}", record.display()),
            }
        }
        let args = daemon_model_args(self.wiring, &self.model);
        self.daemon = spawn_daemon(self.root.path(), &args);
        assert!(
            self.wait_until_serving(),
            "kotelid did not start again\n{}",
            self.daemon_log()
        );
    }

    /// Start `koteli-cli <args>` in the project and return at once, for a
    /// command another one acts on while it runs (a cancel).
    pub fn spawn_cli(&self, args: &[&str]) -> Child {
        let mut command = Command::new(env!("CARGO_BIN_EXE_koteli-cli"));
        command
            .args(args)
            .current_dir(self.project())
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        isolate(&mut command, &self.home());
        command.spawn().expect("start koteli-cli")
    }

    /// Start a chat turn in the project with `params` as a TUI sends them,
    /// over the daemon's own protocol, and return its conversation id; the
    /// daemon runs it to the end whether or not anyone follows it.
    ///
    /// WHY not `koteli-cli`: only the TUI and GUI send some fields, such as
    /// `model_profile` (I-083 R1). The endpoint and token come from the
    /// scenario's home, so the test process's own home is never read.
    pub fn start_turn(&self, mut params: koteli_protocol::ChatAgentStartParams) -> String {
        params.root = self.project().to_string_lossy().into_owned();
        let conversation = params.conversation_id.clone();
        self.with_client(|mut client| async move {
            client.chat_agent_start(params).await.expect("turn started");
        });
        conversation
    }

    /// Start a turn as [`Self::start_turn`] does and return its session,
    /// the id `chat_agent.undo` takes.
    pub fn start_turn_session(&self, mut params: koteli_protocol::ChatAgentStartParams) -> String {
        params.root = self.project().to_string_lossy().into_owned();
        self.with_client(|mut client| async move {
            client
                .chat_agent_start(params)
                .await
                .expect("turn started")
                .session_id
        })
    }

    /// Cancel `conversation`'s running turn, as a client's interrupt does;
    /// whether a turn was running to cancel.
    pub fn cancel_conversation(&self, conversation: &str) -> bool {
        let conversation = conversation.to_owned();
        self.with_client(|mut client| async move {
            client
                .chat_session_cancel(conversation)
                .await
                .expect("chat_session.cancel")
                .cancelled
        })
    }

    /// Undo `session`'s file changes in `conversation`, as `/undo` does.
    pub fn undo_turn(
        &self,
        conversation: &str,
        session: &str,
    ) -> Result<koteli_protocol::ChatAgentUndoResult, String> {
        let (conversation, session) = (conversation.to_owned(), session.to_owned());
        self.with_client(|mut client| async move {
            client
                .chat_agent_undo(conversation, session)
                .await
                .map_err(|error| error.to_string())
        })
    }

    /// Start a turn as [`Self::start_turn`] does, answering the daemon's
    /// refusal instead of panicking on it.
    pub fn try_start_turn(
        &self,
        mut params: koteli_protocol::ChatAgentStartParams,
    ) -> Result<(), String> {
        params.root = self.project().to_string_lossy().into_owned();
        self.with_client(|mut client| async move {
            client
                .chat_agent_start(params)
                .await
                .map(|_| ())
                .map_err(|error| error.to_string())
        })
    }

    /// The stored messages of the daemon's only session, as
    /// `conversation.get` returns them (each with its `scope`).
    pub fn only_session_messages(&self) -> Vec<koteli_protocol::ChatMessage> {
        let list = self.cli(
            &["--output", "json", "session", "list"],
            Duration::from_secs(30),
        );
        assert_eq!(list.code, Some(0), "session list failed\n{list}");
        let sessions: Vec<serde_json::Value> = list
            .stdout
            .lines()
            .map(|line| serde_json::from_str(line).expect("a session summary"))
            .collect();
        assert_eq!(sessions.len(), 1, "expected one session\n{list}");
        let session_id = sessions[0]["session_id"]
            .as_str()
            .expect("session_id")
            .to_owned();
        self.with_client(|mut client| async move {
            client
                .session_messages(koteli_protocol::SessionMessagesParams {
                    session_id,
                    offset: 0,
                    limit: None,
                })
                .await
                .expect("conversation.get")
                .messages
        })
    }

    /// Fork `session` over the daemon's protocol (`session.fork`, I-094),
    /// answering the daemon's refusal instead of panicking on it.
    pub fn fork_session(
        &self,
        session: &str,
        title: Option<&str>,
    ) -> Result<koteli_protocol::SessionSummary, String> {
        let (session, title) = (session.to_owned(), title.map(str::to_owned));
        self.with_client(|mut client| async move {
            client
                .session_fork(&session, title)
                .await
                .map_err(|error| error.to_string())
        })
    }

    /// The stored messages of `session`, as `session.messages` returns them.
    pub fn session_messages(&self, session: &str) -> Vec<koteli_protocol::ChatMessage> {
        let session = session.to_owned();
        self.with_client(|mut client| async move {
            client
                .session_read_all(&session)
                .await
                .expect("session.messages")
                .messages
        })
    }

    /// Ask `question` aside of `session` (`session.side_question`, I-094):
    /// the whole answer and the text its deltas streamed, or the refusal.
    pub fn side_question(
        &self,
        session: &str,
        question: &str,
        history: Vec<koteli_protocol::SideQuestionExchange>,
    ) -> Result<(String, String), String> {
        let params = koteli_protocol::SessionSideQuestionParams {
            session_id: session.to_owned(),
            question: question.to_owned(),
            history,
        };
        self.with_client(|mut client| async move {
            let (tx, mut rx) = tokio::sync::mpsc::channel::<koteli_protocol::ChatStreamDelta>(64);
            let collect = async move {
                let mut streamed = String::new();
                while let Some(delta) = rx.recv().await {
                    streamed.push_str(&delta.content);
                }
                streamed
            };
            let (answered, streamed) =
                tokio::join!(client.session_side_question(params, tx), collect);
            answered
                .map(|result| (result.answer, streamed))
                .map_err(|error| error.to_string())
        })
    }

    /// Ask `question` aside of `session`, then close the request once the
    /// first piece of the answer arrives, as a client that dismisses it does.
    /// The text that arrived, or the refusal.
    pub fn side_question_then_leave(
        &self,
        session: &str,
        question: &str,
    ) -> Result<String, String> {
        let params = koteli_protocol::SessionSideQuestionParams {
            session_id: session.to_owned(),
            question: question.to_owned(),
            history: Vec::new(),
        };
        self.with_client(|mut client| async move {
            let (tx, mut rx) = tokio::sync::mpsc::channel::<koteli_protocol::ChatStreamDelta>(64);
            let asked = client.session_side_question(params, tx);
            tokio::pin!(asked);
            loop {
                tokio::select! {
                    answered = &mut asked => {
                        return Err(match answered {
                            Ok(result) => format!("answered whole before any delta: {}", result.answer),
                            Err(error) => error.to_string(),
                        });
                    }
                    delta = rx.recv() => match delta {
                        Some(delta) if !delta.content.is_empty() => return Ok(delta.content),
                        Some(_) => {}
                        None => return Err("the answer's stream closed".to_owned()),
                    },
                }
            }
            // WHY returned here: the client, and with it the request's
            // connection, is dropped as this closure ends.
        })
    }

    /// The id of `session`'s newest run, as a client following it finds it.
    pub fn newest_run(&self, session: &str) -> Option<String> {
        let session = session.to_owned();
        self.with_client(|mut client| async move {
            client
                .chat_session_resolve(session)
                .await
                .ok()
                .map(|binding| binding.session_id)
        })
    }

    /// Answer "allow for this session" for `session`, as a client's
    /// confirmation does: its turns then run destructive tools unasked.
    pub fn allow_session(&self, session: &str) {
        let session = session.to_owned();
        self.with_client(|mut client| async move {
            client
                .session_permissions(&session, true)
                .await
                .expect("session.permissions");
        });
    }

    /// Run `call` on a client of this scenario's daemon, authenticated with
    /// its per-start token.
    fn with_client<T, F>(&self, call: impl FnOnce(koteli_client::DaemonClient) -> F) -> T
    where
        F: std::future::Future<Output = T>,
    {
        let koteli = self.home().join(".koteli");
        let mut endpoint =
            koteli_client::discovery::read_endpoint_file(&koteli.join("daemon.json"))
                .expect("daemon.json");
        let token = std::fs::read_to_string(koteli.join(format!("auth/{}.token", endpoint.port)))
            .expect("client token");
        endpoint.auth_token = Some(koteli_protocol::ClientToken::new(token.trim()));
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("runtime")
            .block_on(async {
                let client = koteli_client::DaemonClient::connect_endpoint(endpoint)
                    .await
                    .expect("connect to kotelid");
                call(client).await
            })
    }

    /// Run `koteli-cli <args>` in the project with `typed` on its stdin,
    /// closed after it as a user's end of input; killed after `deadline`.
    pub fn cli_typed(&self, args: &[&str], typed: &str, deadline: Duration) -> Run {
        self.cli_typed_in(&self.project(), args, typed, deadline)
    }

    /// [`Self::cli_typed`], started in `directory`.
    pub fn cli_typed_in(
        &self,
        directory: &Path,
        args: &[&str],
        typed: &str,
        deadline: Duration,
    ) -> Run {
        let mut command = Command::new(env!("CARGO_BIN_EXE_koteli-cli"));
        command
            .args(args)
            .current_dir(directory)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        isolate(&mut command, &self.home());
        let mut child = command.spawn().expect("start koteli-cli");
        child
            .stdin
            .take()
            .expect("koteli-cli stdin")
            .write_all(typed.as_bytes())
            .expect("type into koteli-cli");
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

    /// Run `koteli-cli <args>` in the project, killed after `deadline`.
    pub fn cli(&self, args: &[&str], deadline: Duration) -> Run {
        self.cli_in(&self.project(), args, deadline)
    }

    /// [`Self::cli`], started in `directory`.
    pub fn cli_in(&self, directory: &Path, args: &[&str], deadline: Duration) -> Run {
        let mut command = Command::new(env!("CARGO_BIN_EXE_koteli-cli"));
        command
            .args(args)
            .current_dir(directory)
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

/// The key [`Scenario::logged_in`] stores with `koteli-cli login`.
pub const LOGIN_KEY: &str = "logged-in-key";

/// Run `koteli-cli login stub --key - --base-url <url>` in `home`, the key
/// on stdin as a user pipes it.
fn login(home: &Path, url: &str) {
    login_to(home, "stub", url, Some(LOGIN_KEY));
}

/// Run `koteli-cli login <provider> --base-url <url>` in `home`, with `key`
/// on stdin (`--key -`) when there is one.
fn login_to(home: &Path, provider: &str, url: &str, key: Option<&str>) {
    let mut command = Command::new(env!("CARGO_BIN_EXE_koteli-cli"));
    command.args(["login", provider, "--base-url", url]);
    if key.is_some() {
        command.args(["--key", "-"]);
    }
    command
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    isolate(&mut command, home);
    let mut child = command.spawn().expect("start koteli-cli login");
    let mut stdin = child.stdin.take().expect("login stdin");
    if let Some(key) = key {
        stdin
            .write_all(format!("{key}\n").as_bytes())
            .expect("write the key");
    }
    drop(stdin);
    let run = Run::from(child.wait_with_output().expect("koteli-cli login output"));
    assert_eq!(run.code, Some(0), "koteli-cli login failed\n{run}");
}

/// The provider the fixture is served as under `wiring`'s flags.
fn fixture_provider(wiring: Wiring) -> &'static str {
    match wiring {
        Wiring::LocalFlags => "lm-studio",
        _ => "stub",
    }
}

/// The model flags `kotelid` starts with under `wiring`.
fn daemon_model_args(wiring: Wiring, model: &FixtureModel) -> Vec<String> {
    match wiring {
        Wiring::Flags | Wiring::LocalFlags => vec![
            "--llm-provider".into(),
            fixture_provider(wiring).into(),
            "--llm-base-url".into(),
            model.base_url(),
            "--llm-model".into(),
            "stub".into(),
            "--llm-api-key".into(),
            "stub-key".into(),
        ],
        Wiring::Login => ["--llm-provider", "stub", "--llm-model", "stub"]
            .map(String::from)
            .to_vec(),
        Wiring::Mock => ["--llm-provider", "mock"].map(String::from).to_vec(),
        Wiring::None
        | Wiring::LoginNoModel
        | Wiring::Remembered
        | Wiring::Live
        | Wiring::ProfileNoModel
        | Wiring::KeylessNoModel => Vec::new(),
    }
}

/// Start `kotelid` for the scenario under `root` on two free loopback ports,
/// with `model_args` naming its model (none: the model the home configures).
///
/// WHY chosen here: `kotelid` refuses port 0, so the test asks the OS for
/// free ports and passes them.
fn spawn_daemon(root: &Path, model_args: &[String]) -> Child {
    let home = root.join("home");
    let log = std::fs::File::create(root.join("daemon.log")).expect("daemon log");
    let (port, http_port) = free_ports();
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
    command.args(model_args);
    isolate(&mut command, &home);
    command.spawn().expect("start kotelid")
}

/// Two different free loopback ports.
///
/// WHY both held until both are known: a port released and asked for again
/// can come back, and `kotelid` refuses to start on equal ports ("port and
/// http_port must be different" failed a gate run, 2026-12-13).
fn free_ports() -> (u16, u16) {
    let bind = || std::net::TcpListener::bind("127.0.0.1:0").expect("a free loopback port");
    let (first, second) = (bind(), bind());
    let port =
        |listener: &std::net::TcpListener| listener.local_addr().expect("its address").port();
    (port(&first), port(&second))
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
    // WHY: a provider key in the developer's environment would make the
    // daemon list (and call) that real provider; a linked test reaches only
    // its fixture model.
    for (name, _) in std::env::vars_os() {
        let name = name.to_string_lossy();
        if name.ends_with("_API_KEY") || name == "LM_API_TOKEN" {
            command.env_remove(name.as_ref());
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
