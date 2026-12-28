//! A chat turn stopped or failed before it ends keeps its work, linked
//! (I-092 S2, ADR-0017 Decision 6): its completed tool calls stay in the
//! conversation and their writes on disk, so "go on" continues from them,
//! and `/undo` takes the turn back as one; a turn stopped before any write
//! leaves the tree as it was. A daemon asked to stop keeps its running
//! turns' work too (S3, Decision 7), and a client whose link to the daemon
//! drops reconnects and follows the turn to its end (S3, Decision 9), and
//! notices a link that goes silent by the daemon's heartbeats (S3b, D37)
//! ([testing strategy]).
//!
//! [testing strategy]: ../../../../docs/quality/testing-strategy.md#linked-tests

use std::collections::BTreeMap;
use std::path::Path;
use std::time::{Duration, Instant};

use super::fixture_model::{
    CHAT_WRITE, FAIL_PROMPT, HANG_PROMPT, QUIET_DONE, QUIET_PROMPT, SLOW_DONE, SLOW_PROMPT,
    STOP_PROMPT,
};
use super::{ASK_DEADLINE, READ_DEADLINE, append_marker, ask, turn};
use crate::harness::{Run, Scenario};

/// What `ask --timeout` gives a stalled turn before it stops it.
const STOP_AFTER_SECS: &str = "3";

/// The daemon's only session, from `session list --output json`.
fn only_session(scenario: &Scenario) -> serde_json::Value {
    let list = scenario.cli(&["--output", "json", "session", "list"], READ_DEADLINE);
    assert_eq!(list.code, Some(0), "session list failed\n{list}");
    let sessions: Vec<serde_json::Value> = list
        .stdout
        .lines()
        .map(|line| serde_json::from_str(line).expect("a session summary"))
        .collect();
    assert_eq!(sessions.len(), 1, "expected one session\n{list}");
    sessions[0].clone()
}

/// `ask` whose turn is stopped after [`STOP_AFTER_SECS`], as Ctrl+C or a
/// timeout stops one.
fn ask_stopped(scenario: &Scenario, prompt: &str) -> Run {
    scenario.cli(
        &["ask", "--yes", "--timeout", STOP_AFTER_SECS, prompt],
        ASK_DEADLINE,
    )
}

fn read(scenario: &Scenario, path: &str) -> Option<String> {
    std::fs::read_to_string(scenario.project().join(path)).ok()
}

/// Every project file and its content, outside build output and state.
fn tree(root: &Path) -> BTreeMap<String, Vec<u8>> {
    let mut files = BTreeMap::new();
    let mut pending = vec![root.to_path_buf()];
    while let Some(folder) = pending.pop() {
        for entry in std::fs::read_dir(&folder)
            .expect("read the project")
            .flatten()
        {
            let path = entry.path();
            let name = entry.file_name().to_string_lossy().into_owned();
            if path.is_dir() {
                if !matches!(name.as_str(), "target" | ".git" | ".koteli") {
                    pending.push(path);
                }
            } else {
                let relative = path
                    .strip_prefix(root)
                    .unwrap()
                    .to_string_lossy()
                    .into_owned();
                files.insert(relative, std::fs::read(&path).unwrap_or_default());
            }
        }
    }
    files
}

/// Live in I-092 S1, a turn stopped after two writes kept none, and "go on"
/// found nothing: the turn and its request were dropped.
#[test]
fn an_interrupted_turn_keeps_its_write_and_go_on_continues_from_it() {
    let scenario = Scenario::start(append_marker);
    let prompt = format!("{STOP_PROMPT} notes/kept.md");

    let run = ask_stopped(&scenario, &prompt);

    assert_eq!(
        run.code,
        Some(3),
        "{run}\ndaemon log:\n{}",
        scenario.daemon_log()
    );
    assert!(run.stderr.contains("keeping what it changed"), "{run}");
    assert_eq!(
        read(&scenario, "notes/kept.md").as_deref(),
        Some(CHAT_WRITE),
        "{run}"
    );
    let session = only_session(&scenario);
    assert_eq!(session["last_outcome"], "cancelled", "{session}");
    let stored = scenario.only_session_messages();
    assert!(
        stored.iter().any(|m| m.content == prompt),
        "the request is kept: {stored:?}"
    );
    assert!(
        stored
            .iter()
            .any(|m| m.role == koteli_protocol::ChatRole::Tool),
        "the completed write is kept: {stored:?}"
    );

    let id = session["session_id"].as_str().expect("session_id");
    let resumed = scenario.cli_typed(
        &["chat", "--resume", id, "--allow-destructive"],
        "go on\n",
        ASK_DEADLINE,
    );

    assert_eq!(
        resumed.code,
        Some(0),
        "{resumed}\ndaemon log:\n{}",
        scenario.daemon_log()
    );
    let go_on = scenario
        .model
        .requests()
        .pop()
        .expect("go on reached the model");
    assert!(
        go_on
            .tool_results
            .iter()
            .any(|result| result.contains("notes/kept.md")),
        "go on carries the stopped turn's write: {go_on:?}"
    );
    let users = scenario.model.user_messages().pop().unwrap_or_default();
    assert!(
        users
            .iter()
            .any(|text| text.trim_start().starts_with(STOP_PROMPT)),
        "and its request: {users:?}"
    );
}

#[test]
fn a_stopped_turn_is_undone_as_one() {
    let scenario = Scenario::start(append_marker);
    let conversation = "01a25f00-0000-7000-8000-000000000092";
    let session = scenario.start_turn_session(turn(
        conversation,
        Vec::new(),
        &format!("{STOP_PROMPT} notes/undone.md"),
    ));
    let started = Instant::now();
    while !scenario
        .model
        .seen()
        .iter()
        .any(|line| line == "chat stalls after its write")
    {
        assert!(
            started.elapsed() < ASK_DEADLINE,
            "the turn never wrote: {:?}",
            scenario.model.seen()
        );
        std::thread::sleep(Duration::from_millis(100));
    }

    assert!(
        scenario.cancel_conversation(conversation),
        "the turn was running"
    );
    assert_eq!(
        read(&scenario, "notes/undone.md").as_deref(),
        Some(CHAT_WRITE)
    );

    scenario
        .undo_turn(conversation, &session)
        .unwrap_or_else(|error| {
            panic!(
                "undo refused: {error}\ndaemon log:\n{}",
                scenario.daemon_log()
            )
        });
    assert_eq!(
        read(&scenario, "notes/undone.md"),
        None,
        "the stopped turn's write is taken back"
    );
}

#[test]
fn a_turn_that_fails_after_writing_keeps_its_write_and_says_how_to_go_on() {
    let scenario = Scenario::start(append_marker);

    let run = ask(&scenario, &format!("{FAIL_PROMPT} notes/failed.md"));

    // WHY 1: `ask` exits as a provider failure always did (I-092 keeps its
    // statuses); the answer says what was kept.
    assert_eq!(
        run.code,
        Some(1),
        "{run}\ndaemon log:\n{}",
        scenario.daemon_log()
    );
    let printed = format!("{}{}", run.stdout, run.stderr);
    assert!(
        printed.contains("fixture refuses this request")
            && printed.contains("say \"go on\" to continue"),
        "{run}"
    );
    assert_eq!(
        read(&scenario, "notes/failed.md").as_deref(),
        Some(CHAT_WRITE),
        "{run}"
    );
    assert_eq!(only_session(&scenario)["last_outcome"], "failed");
}

#[test]
fn a_turn_stopped_before_any_write_leaves_the_tree_as_it_was() {
    let scenario = Scenario::start(append_marker);
    let before = tree(&scenario.project());

    let run = ask_stopped(&scenario, HANG_PROMPT);

    assert_eq!(
        run.code,
        Some(3),
        "{run}\ndaemon log:\n{}",
        scenario.daemon_log()
    );
    assert_eq!(tree(&scenario.project()), before, "nothing changed");
    let session = only_session(&scenario);
    assert_eq!(session["last_outcome"], "cancelled", "{session}");
    assert_eq!(
        session["retry_available"], true,
        "its retry is offered: {session}"
    );
}

/// Wait until the fixture model has seen `line`.
fn wait_for_model(scenario: &Scenario, line: &str) {
    let started = Instant::now();
    while !scenario.model.seen().iter().any(|seen| seen == line) {
        assert!(
            started.elapsed() < ASK_DEADLINE,
            "the model never saw {line:?}: {:?}",
            scenario.model.seen()
        );
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// Live in I-092 S1, a daemon stopped mid-turn lost the turn's staged
/// writes: it closed its connections and exited, the turn dropped with it.
#[cfg(unix)]
#[test]
fn a_daemon_stopped_mid_turn_keeps_the_turns_work_and_go_on_continues_it() {
    let mut scenario = Scenario::start(append_marker);
    let conversation = "01a25f00-0000-7000-8000-000000000093";
    scenario.start_turn(turn(
        conversation,
        Vec::new(),
        &format!("{STOP_PROMPT} notes/stopped.md"),
    ));
    wait_for_model(&scenario, "chat stalls after its write");

    scenario.restart_daemon_gracefully();

    assert_eq!(
        read(&scenario, "notes/stopped.md").as_deref(),
        Some(CHAT_WRITE),
        "daemon log:\n{}",
        scenario.daemon_log()
    );
    let session = only_session(&scenario);
    assert_eq!(session["last_outcome"], "interrupted", "{session}");
    let resumed = scenario.cli_typed(
        &["chat", "--resume", conversation, "--allow-destructive"],
        "go on\n",
        ASK_DEADLINE,
    );
    assert_eq!(
        resumed.code,
        Some(0),
        "{resumed}\ndaemon log:\n{}",
        scenario.daemon_log()
    );
    let go_on = scenario
        .model
        .requests()
        .pop()
        .expect("go on reached the model");
    assert!(
        go_on
            .tool_results
            .iter()
            .any(|result| result.contains("notes/stopped.md")),
        "go on carries the stopped turn's write: {go_on:?}"
    );
}

/// ADR-0025 Decision 4: a kill keeps what is on disk, and what takes the
/// turn back was kept as it wrote, so `/undo` after the restart takes the
/// write back (D34's limit, that a kill lost the staged writes, is gone).
#[test]
fn a_daemon_killed_mid_turn_keeps_its_write_and_undo_after_the_restart_takes_it_back() {
    let mut scenario = Scenario::start(append_marker);
    let conversation = "01a25f00-0000-7000-8000-000000000094";
    let session = scenario.start_turn_session(turn(
        conversation,
        Vec::new(),
        &format!("{STOP_PROMPT} notes/killed.md"),
    ));
    wait_for_model(&scenario, "chat stalls after its write");

    scenario.restart_daemon();

    assert_eq!(
        read(&scenario, "notes/killed.md").as_deref(),
        Some(CHAT_WRITE),
        "the write landed as it was made"
    );
    assert_eq!(only_session(&scenario)["last_outcome"], "interrupted");
    scenario
        .undo_turn(conversation, &session)
        .unwrap_or_else(|error| {
            panic!(
                "undo refused: {error}\ndaemon log:\n{}",
                scenario.daemon_log()
            )
        });
    assert_eq!(
        read(&scenario, "notes/killed.md"),
        None,
        "the killed turn's write is taken back"
    );
}

/// A TCP forwarder to the daemon whose open links [`LinkCutter::cut`]
/// closes at once, as a dropped tunnel or network does; new links are
/// forwarded as before.
struct LinkCutter {
    port: u16,
    links: std::sync::Arc<std::sync::Mutex<Vec<std::net::TcpStream>>>,
    /// Each open link's flag: set, it passes nothing on, its sockets open.
    freezes: std::sync::Arc<std::sync::Mutex<Vec<std::sync::Arc<std::sync::atomic::AtomicBool>>>>,
    /// How many more links open before one that is silent from its start.
    until_silent: std::sync::Arc<std::sync::Mutex<Option<usize>>>,
    /// Until when a new link is closed at once, as a network still down.
    down_until: std::sync::Arc<std::sync::Mutex<Option<Instant>>>,
}

impl LinkCutter {
    fn start(upstream: u16) -> Self {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind the link");
        let port = listener.local_addr().expect("its port").port();
        let links = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let down_until = std::sync::Arc::new(std::sync::Mutex::new(None::<Instant>));
        let freezes = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let until_silent = std::sync::Arc::new(std::sync::Mutex::new(None::<usize>));
        let (kept, down, flags) = (links.clone(), down_until.clone(), freezes.clone());
        let countdown = until_silent.clone();
        std::thread::spawn(move || {
            for client in listener.incoming().flatten() {
                if down
                    .lock()
                    .unwrap()
                    .is_some_and(|until| Instant::now() < until)
                {
                    let _ = client.shutdown(std::net::Shutdown::Both);
                    continue;
                }
                let Ok(daemon) = std::net::TcpStream::connect(("127.0.0.1", upstream)) else {
                    continue;
                };
                let pairs = [
                    (
                        client.try_clone().expect("clone"),
                        daemon.try_clone().expect("clone"),
                    ),
                    (
                        daemon.try_clone().expect("clone"),
                        client.try_clone().expect("clone"),
                    ),
                ];
                kept.lock().unwrap().extend([client, daemon]);
                let silent = {
                    let mut left = countdown.lock().unwrap();
                    let silent = *left == Some(0);
                    *left = left.and_then(|left| left.checked_sub(1));
                    silent
                };
                let frozen = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(silent));
                flags.lock().unwrap().push(frozen.clone());
                for (mut from, mut to) in pairs {
                    let frozen = frozen.clone();
                    std::thread::spawn(move || {
                        use std::io::{Read, Write};
                        let mut buffer = [0u8; 16 * 1024];
                        // WHY read on while frozen: the link swallows what
                        // it gets, as a dead network does, and never closes.
                        while let Ok(read) = from.read(&mut buffer) {
                            if read == 0 {
                                break;
                            }
                            if frozen.load(std::sync::atomic::Ordering::SeqCst) {
                                continue;
                            }
                            if to.write_all(&buffer[..read]).is_err() {
                                break;
                            }
                        }
                        // WHY not while frozen: a dead network passes no
                        // close on either, as the daemon's of a link that
                        // never logged in.
                        if !frozen.load(std::sync::atomic::Ordering::SeqCst) {
                            let _ = to.shutdown(std::net::Shutdown::Both);
                        }
                    });
                }
            }
        });
        Self {
            port,
            links,
            freezes,
            until_silent,
            down_until,
        }
    }

    /// Make the link that opens after `count` more ones silent from its
    /// start; those before and after it pass.
    fn silence_after(&self, count: usize) {
        *self.until_silent.lock().unwrap() = Some(count);
    }

    /// Make every open link silent, as a dropped network leaves one: it
    /// passes nothing on and never closes. New links pass as before.
    fn freeze(&self) -> usize {
        let open: Vec<_> = self.freezes.lock().unwrap().drain(..).collect();
        for frozen in &open {
            frozen.store(true, std::sync::atomic::Ordering::SeqCst);
        }
        self.links.lock().unwrap().clear();
        open.len()
    }

    /// Make only the link a client sends its requests on silent, the first of
    /// the `opened` ones: it opens the turn's own once its start was answered.
    fn freeze_control(&self) {
        let started = Instant::now();
        while self.freezes.lock().unwrap().len() < 2 {
            assert!(started.elapsed() < ASK_DEADLINE, "the turn's link opened");
            std::thread::sleep(Duration::from_millis(50));
        }
        let control = self.freezes.lock().unwrap().remove(0);
        control.store(true, std::sync::atomic::Ordering::SeqCst);
    }

    /// Close every open link and refuse new ones for `down`; returns how
    /// many sockets it closed.
    fn cut_for(&self, down: Duration) -> usize {
        *self.down_until.lock().unwrap() = Some(Instant::now() + down);
        self.cut()
    }

    /// Close every open link; returns how many sockets it closed.
    fn cut(&self) -> usize {
        let open: Vec<_> = self.links.lock().unwrap().drain(..).collect();
        for socket in &open {
            let _ = socket.shutdown(std::net::Shutdown::Both);
        }
        open.len()
    }
}

/// A remote `cut` (ADR-0016's loopback form) reaching the scenario's daemon
/// through a [`LinkCutter`].
fn remote_through_a_cutter(scenario: &Scenario) -> LinkCutter {
    let cutter = LinkCutter::start(scenario.daemon_port());
    let paired = scenario.cli(
        &["pair", "--name", "linkcut", "--output", "json"],
        READ_DEADLINE,
    );
    assert_eq!(paired.code, Some(0), "{paired}");
    let token = paired.json()["token"].as_str().expect("a token").to_owned();
    let address = format!("127.0.0.1:{}", cutter.port);
    let added = scenario.cli_typed(
        &["remote", "add", "cut", &address, "--token", "-"],
        &format!("{token}\n"),
        READ_DEADLINE,
    );
    assert_eq!(added.code, Some(0), "{added}");
    cutter
}

/// Wait until `count` connections of [`remote_through_a_cutter`]'s client
/// have authenticated.
fn wait_for_logins(scenario: &Scenario, count: usize) {
    let started = Instant::now();
    while scenario.daemon_log().matches("client=linkcut").count() < count {
        assert!(
            started.elapsed() < ASK_DEADLINE,
            "{count} links never opened:\n{}",
            scenario.daemon_log()
        );
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// Wait for `child` to exit, killed past `deadline`.
fn finished(mut child: std::process::Child, deadline: Duration) -> Run {
    let started = Instant::now();
    while child.try_wait().expect("poll koteli-cli").is_none() {
        if started.elapsed() > deadline {
            let _ = child.kill();
            break;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    Run::from(child.wait_with_output().expect("koteli-cli output"))
}

/// Live in I-092 S1, `ask` through a remote whose link was cut waited
/// silently until its timeout, then said the turn was cancelled though the
/// daemon had finished it.
#[test]
fn ask_reconnects_when_its_link_drops_and_follows_the_turn_to_its_end() {
    let scenario = Scenario::start(append_marker);
    let cutter = remote_through_a_cutter(&scenario);
    let child = scenario.spawn_cli(&[
        "--daemon",
        "cut",
        "ask",
        "--yes",
        "--timeout",
        "150",
        SLOW_PROMPT,
    ]);
    wait_for_model(&scenario, "chat slow");

    // WHY down for a while: the client tries several times, and says so once.
    assert!(
        cutter.cut_for(Duration::from_secs(3)) > 0,
        "a link was open"
    );
    let run = finished(child, ASK_DEADLINE);

    assert_eq!(
        run.code,
        Some(0),
        "{run}\ndaemon log:\n{}",
        scenario.daemon_log()
    );
    assert!(run.stdout.contains(SLOW_DONE), "the answer arrived: {run}");
    assert!(
        run.stderr
            .contains("the link to the daemon dropped; reconnecting"),
        "one line says so: {run}"
    );
    assert_eq!(run.stderr.matches("reconnecting").count(), 1, "{run}");
    assert_eq!(
        run.stderr.matches("read_file").count(),
        1,
        "the updates before the cut are not shown again: {run}"
    );
}

#[test]
fn chat_resume_reconnects_when_its_link_drops() {
    let scenario = Scenario::start(append_marker);
    let first = ask(&scenario, "what does helper do");
    assert_eq!(first.code, Some(0), "{first}");
    let session = only_session(&scenario);
    let id = session["session_id"]
        .as_str()
        .expect("session_id")
        .to_owned();
    let cutter = remote_through_a_cutter(&scenario);
    let cut = std::thread::spawn({
        let seen = scenario.model.seen_log();
        move || {
            let started = Instant::now();
            while !seen.lock().unwrap().iter().any(|line| line == "chat slow") {
                assert!(
                    started.elapsed() < ASK_DEADLINE,
                    "the slow turn never started"
                );
                std::thread::sleep(Duration::from_millis(50));
            }
            cutter.cut()
        }
    });

    let resumed = scenario.cli_typed(
        &[
            "--daemon",
            "cut",
            "chat",
            "--resume",
            &id,
            "--allow-destructive",
        ],
        &format!("{SLOW_PROMPT}\n"),
        ASK_DEADLINE,
    );

    assert!(cut.join().expect("the cut") > 0, "a link was open");
    assert_eq!(
        resumed.code,
        Some(0),
        "{resumed}\ndaemon log:\n{}",
        scenario.daemon_log()
    );
    let printed = format!("{}{}", resumed.stdout, resumed.stderr);
    assert!(printed.contains(SLOW_DONE), "the answer arrived: {resumed}");
    assert!(
        printed.contains("reconnecting"),
        "one line says so: {resumed}"
    );
}

/// I-092 S1's link cut, as it was: the link went silent without closing,
/// and `ask` waited until its timeout. The daemon's heartbeats let the
/// client notice within 45 s (D37).
#[test]
fn ask_notices_a_link_gone_silent_and_reconnects() {
    let scenario = Scenario::start(append_marker);
    let cutter = remote_through_a_cutter(&scenario);
    let child = scenario.spawn_cli(&[
        "--daemon",
        "cut",
        "ask",
        "--yes",
        "--timeout",
        "150",
        SLOW_PROMPT,
    ]);
    wait_for_model(&scenario, "chat slow");
    // WHY all three of `ask`'s: one frozen while it opens is a daemon that
    // cannot be reached, which `ask` rightly gives up on after 5 s, and on a
    // busy machine the model is asked before the later two are open.
    wait_for_logins(&scenario, 3);

    assert_eq!(cutter.freeze(), 3, "every link was open");
    let run = finished(child, ASK_DEADLINE);

    assert_eq!(
        run.code,
        Some(0),
        "{run}\ndaemon log:\n{}",
        scenario.daemon_log()
    );
    assert!(run.stdout.contains(SLOW_DONE), "the answer arrived: {run}");
    assert_eq!(
        run.stderr.matches("reconnecting").count(),
        1,
        "one line says so: {run}"
    );
}

/// The connection a turn is followed on once had no limit on its opening: a
/// link gone silent at that moment left `ask` waiting until its own timeout,
/// or forever without one (T-505).
#[test]
fn ask_reconnects_when_the_link_it_follows_its_turn_on_goes_silent_as_it_opens() {
    let scenario = Scenario::start(append_marker);
    let cutter = remote_through_a_cutter(&scenario);
    // `ask` opens one link for its requests, one to see that the daemon still
    // answers, and then the one it follows the turn on.
    cutter.silence_after(2);
    let child = scenario.spawn_cli(&[
        "--daemon",
        "cut",
        "ask",
        "--yes",
        "--timeout",
        "40",
        SLOW_PROMPT,
    ]);

    let run = finished(child, ASK_DEADLINE);

    assert_eq!(
        run.code,
        Some(0),
        "{run}\ndaemon log:\n{}",
        scenario.daemon_log()
    );
    assert!(run.stdout.contains(SLOW_DONE), "the answer arrived: {run}");
    assert_eq!(
        run.stderr.matches("reconnecting").count(),
        1,
        "one line says so: {run}"
    );
}

/// Only the connection a turn is followed on has heartbeats. `ask` sends its
/// requests on another, idle while the turn runs: gone silent, it left `ask`
/// waiting for the turn's tasks forever, the answer already printed (T-475).
#[test]
fn ask_ends_when_only_the_link_of_its_requests_went_silent() {
    let scenario = Scenario::start(append_marker);
    let cutter = remote_through_a_cutter(&scenario);
    let child = scenario.spawn_cli(&["--daemon", "cut", "ask", "--yes", SLOW_PROMPT]);
    wait_for_model(&scenario, "chat slow");

    cutter.freeze_control();
    let run = finished(child, ASK_DEADLINE);

    assert_eq!(
        run.code,
        Some(0),
        "{run}\ndaemon log:\n{}",
        scenario.daemon_log()
    );
    assert!(run.stdout.contains(SLOW_DONE), "the answer arrived: {run}");
    assert!(
        !run.stderr.contains("reconnecting"),
        "the turn's own link stayed: {run}"
    );
}

/// The same silent link once kept `ask` from stopping its turn: it waited
/// past its own timeout for the stop to be answered.
#[test]
fn ask_stops_its_turn_at_the_timeout_when_the_link_of_its_requests_went_silent() {
    let scenario = Scenario::start(append_marker);
    let cutter = remote_through_a_cutter(&scenario);
    let child = scenario.spawn_cli(&[
        "--daemon",
        "cut",
        "ask",
        "--yes",
        "--timeout",
        "8",
        HANG_PROMPT,
    ]);
    wait_for_model(&scenario, "chat stalls");

    cutter.freeze_control();
    let run = finished(child, ASK_DEADLINE);

    assert_eq!(
        run.code,
        Some(3),
        "{run}\ndaemon log:\n{}",
        scenario.daemon_log()
    );
    assert!(
        run.stderr.contains("did not finish within 8s"),
        "it says why: {run}"
    );
    assert_eq!(only_session(&scenario)["last_outcome"], "cancelled");
}

/// A turn quiet for longer than a client waits without a word is not a
/// dropped link: the heartbeats keep it (D37).
#[test]
fn a_quiet_turn_on_a_live_link_is_not_reconnected() {
    let scenario = Scenario::start(append_marker);

    let run = ask(&scenario, QUIET_PROMPT);

    assert_eq!(
        run.code,
        Some(0),
        "{run}\ndaemon log:\n{}",
        scenario.daemon_log()
    );
    assert!(run.stdout.contains(QUIET_DONE), "{run}");
    assert!(
        !run.stderr.contains("reconnecting"),
        "the link stayed: {run}"
    );
}
