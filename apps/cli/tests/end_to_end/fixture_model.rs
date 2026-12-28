//! A scripted OpenAI-compatible model server for the linked tests.
//!
//! WHY a server and not an injected backend: a linked test claims the real
//! `kotelid` reaches its model over HTTP and acts on the answer, so the only
//! fake is the model itself. It is the Rust twin of the live-check stub
//! (`.agents/skills/live-check-delegation/assets/stub_model.py`):
//!
//! - the policy gateway (its system prompt asks which files "must change
//!   together") gets one JSON answer grouping nothing;
//! - a request carrying a `run_checks` result answers [`CHECKED_PREFIX`]
//!   followed by that result's `Result:` line; any other request that
//!   already carries a tool result answers `done`;
//! - a chat turn offered `run_checks` whose message starts `verify` calls
//!   it with no arguments;
//! - a chat turn is one offered `agent` or `run_coding_task`; offered
//!   `run_coding_task`, it delegates the paths after `TARGETS:` in the
//!   user's message; offered `agent`, a message starting [`PARTS_PROMPT`]
//!   hands its parts to change agents and one starting [`EXPLORE_PROMPT`]
//!   hands reads to explorers, and its answer to the call's result is
//!   [`AGENTS_PREFIX`] and that result on one line; otherwise it answers
//!   [`ANSWER_PREFIX`] followed by that message; a message starting
//!   `WRITE: <path>` instead makes the chat turn itself read that path and
//!   write it with [`CHAT_WRITE`], through its own `write_file` tool, and a
//!   message starting [`CHAT_FIX_PROMPT`] makes a chat turn that has
//!   `write_file` do so to `src/util.rs`, the file it found to change; one
//!   starting [`CHAT_COMMAND_PROMPT`] makes a chat turn that has `bash` run
//!   `ls`, and its answer to the result is [`COMMAND_PREFIX`] and the
//!   result, so a test reads from the reply whether it ran; one starting
//!   [`RUN_PROMPT`] runs the command after it the same way, and one
//!   starting [`GREP_PROMPT`] searches for the pattern after it with
//!   `grep_code` and answers its result the same way; so does one starting
//!   [`READ_PROMPT`], [`REPLACE_PROMPT`], or [`EDIT_PROMPT`], in any turn of
//!   a conversation;
//! - a worker offered `write_file` writes each target its context shows,
//!   rewritten by the scenario's [`WorkerEdit`]; shown only a directory
//!   scope, it writes [`SCOPE_FILE`] in it from nothing. A change agent (its
//!   system prompt opens [`CHANGE_AGENT_OPENING`]) writes its part's files
//!   the same way, after [`AGENT_PAUSE`] on its first request, so a test
//!   reads from [`FixtureModel::agents_at_once`] how many ran together;
//! - an explorer (its system prompt opens [`EXPLORER_OPENING`]) reads the
//!   path its prompt names, tries the tools it names, pauses on its first
//!   request as a change agent does, and answers [`EXPLORED_PREFIX`] with
//!   what it read and what was refused; one told [`EXPLORE_ON`] reads on
//!   until told to answer, its requests reporting [`EXPLORER_ON_TOKENS`];
//! - any request that asks for no tool call (`tool_choice: "none"`, a
//!   turn's or an agent's last allowed call) answers [`LAST_ANSWER_PREFIX`]
//!   and the number of tool results it carries (I-100 S1).

use std::collections::BTreeMap;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;

use serde_json::{Value, json};

/// The context window `GET /models` gives each model: one no test fills.
pub const FIXTURE_WINDOW: u64 = 1_000_000;

/// The models `GET /models` lists, as an OpenAI-compatible server does.
pub const FIXTURE_MODELS: [&str; 2] = ["stub", "stub-large"];

/// What a chat turn without `TARGETS:` answers, before the user's message.
pub const ANSWER_PREFIX: &str = "fixture answer to: ";

/// `PARTS: <files> | <files> …`: a chat turn offered `agent` hands one part
/// per `|`-separated group of files to change agents (I-091 S3), each
/// part's prompt naming its files.
pub const PARTS_PROMPT: &str = "PARTS:";

/// `PARTS-STRING: <files> | <files> …`: as [`PARTS_PROMPT`], with `parts`
/// sent as a string holding the JSON list, as a live model sent it
/// (I-091 S4).
pub const PARTS_STRING_PROMPT: &str = "PARTS-STRING:";

/// In a part's files, `~stall` is no file of the part: its prompt says
/// [`AGENT_STALLS`], and its change agent stalls after its first write, as
/// a turn asked [`STOP_PROMPT`] does, until its turn stops (I-091 S5).
pub const STALL_PART: &str = "~stall";

/// What a [`STALL_PART`] part's prompt says.
const AGENT_STALLS: &str = "Its agent stalls after its write.";

/// In a part's files, `+<path>` is no file of the part: its prompt says
/// [`ALSO_WRITE`] `<path>`, and its change agent tries to write that path
/// too, as an agent reaching past its part does.
pub const ALSO_WRITE: &str = "ALSO_WRITE:";

/// In a part's files, `!<path>` is no file of the part: its prompt says
/// [`ALSO_RUN`] `<path>`, and its change agent runs a command that writes
/// that path, as an agent's command reaching past its part does (I-098 S4).
pub const ALSO_RUN: &str = "ALSO_RUN:";

/// What a chat turn answers after an `agent` call, before the call's
/// result on one line.
pub const AGENTS_PREFIX: &str = "agents answered: ";

/// How a change agent's system prompt opens.
pub const CHANGE_AGENT_OPENING: &str = "You are a change agent";

/// `EXPLORE: <path> [words] | <path> [words] …`: a chat turn offered
/// `agent` makes one explore call per `|`-separated group (I-091 S2), each
/// prompt `Read <path> [words]`.
pub const EXPLORE_PROMPT: &str = "EXPLORE:";

/// A word `try:<tool>` after an explore path makes its explorer call
/// `<tool>` too (`write_file`, `bash`, `agent`), as an explorer reaching
/// past reading does.
pub const EXPLORE_TRY: &str = "try:";

/// A word after an explore path that makes its explorer search again on
/// each request, [`SLOW_EXPLORER_PAUSE`] apart, until its turn stops.
pub const EXPLORE_SLOW: &str = "slow";

/// In an `EXPLORE:` group, an explorer that reads on, one search a
/// request, until it is told to answer; once told it searches once more,
/// then answers how many steps ran and the refusal it met. Each of its
/// requests reports [`EXPLORER_ON_TOKENS`] tokens.
pub const EXPLORE_ON: &str = "on";

/// The tokens each request of an [`EXPLORE_ON`] explorer reports.
pub const EXPLORER_ON_TOKENS: u64 = 100_000;

/// What the system tells an agent when it must answer now (I-091 S6).
pub const ANSWER_NOW: &str = "Answer now";

/// How an explorer's system prompt opens.
pub const EXPLORER_OPENING: &str = "You are an explorer";

/// What an explorer answers, before what it read and what was refused.
pub const EXPLORED_PREFIX: &str = "explored: ";

/// The file an explorer told to `try:write_file` tries to write.
pub const EXPLORER_WRITE: &str = "notes/explorer-wrote.md";

/// How long a slow explorer's requests wait before they are answered.
const SLOW_EXPLORER_PAUSE: std::time::Duration = std::time::Duration::from_millis(500);

/// How long a change agent's first request waits before it is answered:
/// time for the agents the daemon runs together to overlap.
const AGENT_PAUSE: std::time::Duration = std::time::Duration::from_millis(1500);

/// What a chat turn answers after `run_checks`, before the check's
/// `Result:` line.
pub const CHECKED_PREFIX: &str = "fixture checked: ";

/// What a chat turn's `WRITE: <path>` puts in the path: `src/util.rs`'s
/// helper unchanged, so the project's test still passes, and a marker line.
pub const CHAT_WRITE: &str = "pub fn helper(x: u32) -> u32 { x + 1 }\n// written by a chat turn\n";

/// A change that names no file, which a chat turn with `write_file` makes
/// itself in `src/util.rs` (I-087 S1).
///
/// WHY naming no file: a change naming one is delegated by the router
/// without a model call, so only a change naming none reaches the chat
/// turn's model, as a real model finds the file it changes by reading.
pub const CHAT_FIX_PROMPT: &str = "fix the off-by-one bug";

/// The file a chat turn changes for [`CHAT_FIX_PROMPT`].
const CHAT_FIX_PATH: &str = "src/util.rs";

/// A request that makes a chat turn with `bash` run `ls`, a command the
/// shell's risk check runs unasked (I-087 D1).
pub const CHAT_COMMAND_PROMPT: &str = "list the project files";

/// `RUN: <command>`: a chat turn that has `bash` runs `<command>`, and its
/// answer to the result is [`COMMAND_PREFIX`] and the result, as for
/// [`CHAT_COMMAND_PROMPT`] (I-098 S4).
pub const RUN_PROMPT: &str = "RUN:";

/// `GREP: <pattern>`: a chat turn that has `grep_code` searches for
/// `<pattern>`, and its answer to the result is [`COMMAND_PREFIX`] and the
/// result on one line, as for [`RUN_PROMPT`] (I-099 S1).
pub const GREP_PROMPT: &str = "GREP:";

/// `READ: <path>`: a chat turn reads `<path>` with `read_file`, and its
/// answer to the result is [`COMMAND_PREFIX`] and the result on one line, as
/// for [`RUN_PROMPT`] (I-103 S12c).
pub const READ_PROMPT: &str = "READ:";

/// `REPLACE: <path> <word>`: a chat turn writes `<word>` and a newline as the
/// whole of `<path>` with `write_file`, and answers as for [`READ_PROMPT`].
pub const REPLACE_PROMPT: &str = "REPLACE:";

/// `EDIT: <path> <edits>`: a chat turn calls `edit_file` on `<path>` with the
/// JSON list `<edits>`, and answers as for [`READ_PROMPT`] (I-103 S19).
pub const EDIT_PROMPT: &str = "EDIT:";

/// `REPEAT: <path>`: a chat turn writes [`CHAT_WRITE`] to `<path>`, then
/// reads `<path>` with the same arguments on every later request, as a model
/// stuck on one call does (I-087 S5, F1).
pub const REPEAT_PROMPT: &str = "REPEAT:";

/// `TURNS: <path>`: a chat turn writes [`CHAT_WRITE`] to `<path>`, then
/// reads `<path>` and `src/lib.rs` in turn on every later request, as a model
/// going back and forth between two calls does (I-103 S12d).
pub const TURNS_PROMPT: &str = "TURNS:";

/// `LIMIT: <path>`: a chat turn writes [`CHAT_WRITE`] to `<path>`, then
/// reads `<path>` on every later request with a `limit` one line higher, so
/// no two calls are equal and only the turn limit stops it (I-087 S5, F2).
pub const LIMIT_PROMPT: &str = "LIMIT:";

/// What the answer to a request that asks for no tool call starts with,
/// before the number of tool results the request carries.
pub const LAST_ANSWER_PREFIX: &str = "fixture's last answer, after tool results: ";

/// What the answer to [`CHAT_COMMAND_PROMPT`]'s command result starts with.
pub const COMMAND_PREFIX: &str = "command result: ";

/// `REMEMBER <scope>: <text>`: a chat turn offered `remember` calls it with
/// that scope and text (I-093 S2), and its answer to the result is
/// [`REMEMBERED_PREFIX`] and the result, so a test reads whether it was kept.
pub const REMEMBER_PROMPT: &str = "REMEMBER ";

/// What the answer to a `remember` result starts with.
pub const REMEMBERED_PREFIX: &str = "remembered: ";

/// `STOP: <path>`: a chat turn writes [`CHAT_WRITE`] to `<path>`, then its
/// next model call stalls for [`STALL`], so the test stops the turn while it
/// waits (I-092 S2).
pub const STOP_PROMPT: &str = "STOP:";

/// `FAIL: <path>`: a chat turn writes [`CHAT_WRITE`] to `<path>`, then its
/// next model call is refused with HTTP 400, an error no retry fixes.
pub const FAIL_PROMPT: &str = "FAIL:";

/// `HANG`: a chat turn's first model call stalls for [`STALL`], before the
/// turn does anything.
pub const HANG_PROMPT: &str = "HANG";

/// `SLOW`: a chat turn reads `src/lib.rs`, then its model answers
/// [`SLOW_DONE`] after [`SLOW_PAUSE`], time for a test to cut a client's link
/// while the turn runs, after a line the client printed (I-092 S3).
pub const SLOW_PROMPT: &str = "SLOW";

/// What a [`SLOW_PROMPT`] turn answers.
pub const SLOW_DONE: &str = "slow done";

/// How long a [`SLOW_PROMPT`] turn's model call takes.
const SLOW_PAUSE: std::time::Duration = std::time::Duration::from_secs(4);

/// `QUIET`: a chat turn's model answers [`QUIET_DONE`] after
/// [`QUIET_PAUSE`], longer than a client waits without a word before it
/// takes its link as dropped, which heartbeats must keep it from (I-092 S3b).
pub const QUIET_PROMPT: &str = "QUIET";

/// What a [`QUIET_PROMPT`] turn answers.
pub const QUIET_DONE: &str = "quiet done";

/// How long a [`QUIET_PROMPT`] turn's model call takes: past the 45 s a
/// client waits with no word.
const QUIET_PAUSE: std::time::Duration = std::time::Duration::from_secs(50);

/// How long a stalled model call waits before it answers: longer than a
/// test waits for the turn to stop.
const STALL: std::time::Duration = std::time::Duration::from_secs(20);

/// `SIDE_SLOW`: a side question whose answer streams one chunk every
/// [`SIDE_SLOW_EVERY`] for [`SIDE_SLOW_CHUNKS`] chunks, then logs
/// [`SIDE_SLOW_FINISHED`], or [`SIDE_SLOW_ABANDONED`] once the daemon stops
/// reading it (ADR-0022 Decision 5: closing the request stops it).
pub const SIDE_SLOW_PROMPT: &str = "SIDE_SLOW";

/// Logged when a [`SIDE_SLOW_PROMPT`] answer was written to its end.
pub const SIDE_SLOW_FINISHED: &str = "side slow finished";

/// Logged when the daemon closed a [`SIDE_SLOW_PROMPT`] call before its end.
pub const SIDE_SLOW_ABANDONED: &str = "side slow abandoned";

const SIDE_SLOW_EVERY: std::time::Duration = std::time::Duration::from_millis(100);

/// 10 s of answer: longer than a test waits for the daemon to stop it.
const SIDE_SLOW_CHUNKS: usize = 100;

/// How a worker rewrites a target: `(path, content) -> new content`.
pub type WorkerEdit = fn(&str, &str) -> String;

/// `SKILL <name> [file]`: a chat turn offered `skill` calls it with that
/// name and file, then answers [`SKILLED_PREFIX`] once the result is back
/// (I-095 S2); [`FixtureModel::requests`] holds the result as sent.
pub const SKILL_PROMPT: &str = "SKILL ";

/// `MCP <tool> <json arguments>`: a chat turn offered that tool calls it,
/// then answers [`MCP_DONE`] once the result is back (I-096 S2).
pub const MCP_PROMPT: &str = "MCP ";

/// The answer after an MCP tool's call.
pub const MCP_DONE: &str = "mcp done";

/// The start of the answer after a `skill` call.
pub const SKILLED_PREFIX: &str = "skill loaded";

/// What a side question answers (I-094 S3), before every message it was
/// sent, joined by ` | `, so a test reads from the answer what it carried.
pub const SIDE_ANSWER_PREFIX: &str = "side answer: ";

/// One chat request as the fixture saw it: its [`FixtureModel::seen`]
/// line, the tools it offered, each with the names of its arguments in the
/// order sent, the arguments of each tool call it carried, as sent, and its
/// tool results as sent, untrusted ones still wrapped.
#[derive(Debug, Clone)]
pub struct SeenRequest {
    pub line: String,
    pub tools: Vec<String>,
    pub arguments: BTreeMap<String, Vec<String>>,
    pub calls: Vec<String>,
    pub tool_results: Vec<String>,
}

/// The file a worker shown only a directory scope (`.`, `src/`) writes in
/// it, through the scenario's [`WorkerEdit`].
pub const SCOPE_FILE: &str = "NOTES.md";

/// The untrusted guidance one request carried, `(source, content)` in the
/// order sent.
pub type Guidance = Vec<(String, String)>;

/// Each request's [`FixtureModel::seen`] line with its [`Guidance`].
type GuidanceLog = Arc<Mutex<Vec<(String, Guidance)>>>;

/// A running fixture model; stopped and joined on drop.
pub struct FixtureModel {
    port: u16,
    seen: Arc<Mutex<Vec<String>>>,
    model_lists: Arc<AtomicUsize>,
    keys: Arc<Mutex<Vec<String>>>,
    asked: Arc<Mutex<Vec<String>>>,
    routing: Arc<Mutex<Vec<String>>>,
    users: Arc<Mutex<Vec<Vec<String>>>>,
    guidance: GuidanceLog,
    requests: Arc<Mutex<Vec<SeenRequest>>>,
    agents: Arc<AgentCount>,
    stop: Arc<AtomicBool>,
    accept: Option<JoinHandle<()>>,
}

/// Change agents whose first request is being answered, and the most that
/// ever were at once.
#[derive(Default)]
struct AgentCount {
    now: AtomicUsize,
    most: AtomicUsize,
}

/// What the fixture records of each request, shared with its handlers.
#[derive(Clone)]
struct Logs {
    seen: Arc<Mutex<Vec<String>>>,
    model_lists: Arc<AtomicUsize>,
    keys: Arc<Mutex<Vec<String>>>,
    asked: Arc<Mutex<Vec<String>>>,
    routing: Arc<Mutex<Vec<String>>>,
    users: Arc<Mutex<Vec<Vec<String>>>>,
    guidance: GuidanceLog,
    requests: Arc<Mutex<Vec<SeenRequest>>>,
    agents: Arc<AgentCount>,
}

impl FixtureModel {
    /// Serve on an OS-assigned loopback port until dropped.
    pub fn start(edit: WorkerEdit) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind the fixture model");
        let port = listener.local_addr().expect("fixture model address").port();
        let logs = Logs {
            seen: Arc::new(Mutex::new(Vec::new())),
            model_lists: Arc::new(AtomicUsize::new(0)),
            keys: Arc::new(Mutex::new(Vec::new())),
            asked: Arc::new(Mutex::new(Vec::new())),
            routing: Arc::new(Mutex::new(Vec::new())),
            users: Arc::new(Mutex::new(Vec::new())),
            guidance: Arc::new(Mutex::new(Vec::new())),
            requests: Arc::new(Mutex::new(Vec::new())),
            agents: Arc::new(AgentCount::default()),
        };
        let stop = Arc::new(AtomicBool::new(false));
        let accept = {
            let (logs, stop) = (logs.clone(), Arc::clone(&stop));
            std::thread::spawn(move || {
                for stream in listener.incoming() {
                    if stop.load(Ordering::SeqCst) {
                        break;
                    }
                    let Ok(stream) = stream else { continue };
                    let logs = logs.clone();
                    // WHY a thread per connection: the daemon calls the model
                    // from several tasks at once (chat turn, gateway, worker).
                    // Each handler ends with its one request.
                    std::thread::spawn(move || serve(stream, edit, &logs));
                }
            })
        };
        Self {
            port,
            seen: logs.seen,
            model_lists: logs.model_lists,
            keys: logs.keys,
            asked: logs.asked,
            routing: logs.routing,
            users: logs.users,
            guidance: logs.guidance,
            requests: logs.requests,
            agents: logs.agents,
            stop,
            accept: Some(accept),
        }
    }

    /// The most agents, change agents and explorers, whose first requests
    /// were answered at once.
    pub fn agents_at_once(&self) -> usize {
        self.agents.most.load(Ordering::SeqCst)
    }

    /// The base URL to give `kotelid --llm-base-url`.
    pub fn base_url(&self) -> String {
        format!("http://127.0.0.1:{}", self.port)
    }

    /// One line per request the model answered, naming who asked and what
    /// it answered: `chat answers …`, `chat delegates […]`, `gateway`,
    /// `worker writes […]`, `tool result`.
    /// The log [`Self::seen`] reads, for a thread watching while a command runs.
    pub fn seen_log(&self) -> Arc<Mutex<Vec<String>>> {
        Arc::clone(&self.seen)
    }

    pub fn seen(&self) -> Vec<String> {
        self.seen.lock().expect("fixture log").clone()
    }

    /// How often the model list was asked for. WHY apart from
    /// [`Self::seen`]: the daemon reads the context window there when it
    /// likes (T-506), and that is no call of the model.
    pub fn model_lists(&self) -> usize {
        self.model_lists.load(Ordering::SeqCst)
    }

    /// The `model` each chat request named, in arrival order.
    pub fn models_asked(&self) -> Vec<String> {
        self.asked.lock().expect("fixture model log").clone()
    }

    /// The bearer key of each request, in arrival order (`""` when none).
    pub fn keys_seen(&self) -> Vec<String> {
        self.keys.lock().expect("fixture key log").clone()
    }

    /// Each `Routing: …` note a request carried, unwrapped, in arrival order:
    /// what the router told the model about a turn.
    pub fn routing_notes(&self) -> Vec<String> {
        self.routing.lock().expect("fixture routing log").clone()
    }

    /// The user messages of each chat request, unwrapped, in arrival order:
    /// what a turn's model was shown of the conversation.
    pub fn user_messages(&self) -> Vec<Vec<String>> {
        self.users.lock().expect("fixture user message log").clone()
    }

    /// Each chat request's [`Self::seen`] line with the guidance it carried,
    /// `(source, content)` in the order sent: untrusted data and taught
    /// memory, what a turn's or a worker's model was given beside the
    /// conversation (I-093 S2, D23).
    pub fn guidance(&self) -> Vec<(String, Guidance)> {
        self.guidance.lock().expect("fixture guidance log").clone()
    }

    /// Each chat request's line, tools, and tool results, in arrival order.
    pub fn requests(&self) -> Vec<SeenRequest> {
        self.requests.lock().expect("fixture request log").clone()
    }
}

impl Drop for FixtureModel {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        // WHY connect: `incoming()` blocks; one connection wakes it to see `stop`.
        let _wake = TcpStream::connect(("127.0.0.1", self.port));
        if let Some(accept) = self.accept.take() {
            accept.join().expect("fixture model accept loop");
        }
    }
}

fn serve(stream: TcpStream, edit: WorkerEdit, logs: &Logs) {
    let Some((incoming, key)) = read_request(&stream) else {
        return;
    };
    logs.keys.lock().expect("fixture key log").push(key);
    let request = match incoming {
        Incoming::Chat(request) => request,
        Incoming::ModelList => {
            logs.model_lists.fetch_add(1, Ordering::SeqCst);
            let _sent = write_model_list(stream);
            return;
        }
    };
    logs.asked
        .lock()
        .expect("fixture model log")
        .push(request["model"].as_str().unwrap_or_default().to_owned());
    let notes = request["messages"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|message| unwrapped(&text_of(message)))
        .filter(|text| text.starts_with("Routing: "));
    logs.routing
        .lock()
        .expect("fixture routing log")
        .extend(notes);
    let users = request["messages"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|message| message["role"].as_str() == Some("user"))
        .map(|message| unwrapped(&text_of(message)))
        .collect();
    logs.users
        .lock()
        .expect("fixture user message log")
        .push(users);
    let guidance = request["messages"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|message| message["role"].as_str() == Some("user"))
        .filter_map(|message| {
            let text = text_of(message);
            // WHY by its header: taught memory is the user's own instruction
            // (I-093 D23), sent unwrapped, so its source is not on the wire.
            for (header, source) in [
                ("Taught memory, for every project:", "memory:user"),
                ("Taught memory, for this project:", "memory:project"),
            ] {
                if text.starts_with(header) {
                    return Some((source.to_owned(), text));
                }
            }
            let value: Value = serde_json::from_str(&text).ok()?;
            let data = &value["koteli_untrusted_data"];
            Some((
                data["source"].as_str()?.to_owned(),
                data["content"].as_str()?.to_owned(),
            ))
        })
        .collect();
    let messages = request["messages"].as_array().cloned().unwrap_or_default();
    let seen = SeenRequest {
        line: String::new(),
        tools: request["tools"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|tool| tool["function"]["name"].as_str().map(str::to_owned))
            .collect(),
        arguments: request["tools"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|tool| {
                let properties = tool["function"]["parameters"]["properties"].as_object()?;
                let name = tool["function"]["name"].as_str()?;
                Some((name.to_owned(), properties.keys().cloned().collect()))
            })
            .collect(),
        calls: messages
            .iter()
            .filter_map(|message| message["tool_calls"].as_array())
            .flatten()
            .filter_map(|call| call["function"]["arguments"].as_str().map(str::to_owned))
            .collect(),
        tool_results: messages
            .iter()
            .filter(|message| message["role"].as_str() == Some("tool"))
            .map(text_of)
            .collect(),
    };
    let fault = fault_of(&request);
    let (answer, line) = match &fault {
        Some((_, line)) => (text(String::new()), line.clone()),
        None => decide(&request, edit),
    };
    // WHY one entry with its line: requests are served on their own threads,
    // so two logs pushed apart could pair one request's guidance with
    // another's line.
    logs.guidance
        .lock()
        .expect("fixture guidance log")
        .push((line.clone(), guidance));
    logs.requests
        .lock()
        .expect("fixture request log")
        .push(SeenRequest {
            line: line.clone(),
            ..seen
        });
    logs.seen.lock().expect("fixture log").push(line);
    if is_slow_side_question(&request) {
        let outcome = write_slow_side(stream);
        logs.seen.lock().expect("fixture log").push(outcome.into());
        return;
    }
    // A broken pipe only means the daemon gave up on this call; the test's
    // own assertions report what that caused.
    let _sent = match fault {
        Some((Fault::Stall, _)) => {
            std::thread::sleep(STALL);
            write_answer(stream, &request, &text("late".into()))
        }
        Some((Fault::Refuse, _)) => write_refusal(stream),
        Some((Fault::Slow, _)) => {
            std::thread::sleep(SLOW_PAUSE);
            write_answer(stream, &request, &text(SLOW_DONE.into()))
        }
        Some((Fault::Quiet, _)) => {
            std::thread::sleep(QUIET_PAUSE);
            write_answer(stream, &request, &text(QUIET_DONE.into()))
        }
        None if is_slow_explorer(&request) => {
            std::thread::sleep(SLOW_EXPLORER_PAUSE);
            write_answer(stream, &request, &answer)
        }
        None if is_first_agent_request(&request) => {
            let now = logs.agents.now.fetch_add(1, Ordering::SeqCst) + 1;
            logs.agents.most.fetch_max(now, Ordering::SeqCst);
            std::thread::sleep(AGENT_PAUSE);
            logs.agents.now.fetch_sub(1, Ordering::SeqCst);
            write_answer(stream, &request, &answer)
        }
        None => write_answer(stream, &request, &answer),
    };
}

/// Whether `request` is an [`EXPLORE_ON`] explorer's.
fn is_reading_on_explorer(request: &Value) -> bool {
    is_explorer(request)
        && explorer_brief(&request["messages"].as_array().cloned().unwrap_or_default())
            .split_whitespace()
            .any(|word| word == EXPLORE_ON)
}

/// Whether `request` is a change agent's, by its system prompt.
fn is_change_agent(request: &Value) -> bool {
    request["messages"]
        .as_array()
        .into_iter()
        .flatten()
        .any(|m| {
            m["role"].as_str() == Some("system") && text_of(m).starts_with(CHANGE_AGENT_OPENING)
        })
}

/// Whether `request` is an explorer's, by its system prompt.
fn is_explorer(request: &Value) -> bool {
    request["messages"]
        .as_array()
        .into_iter()
        .flatten()
        .any(|m| m["role"].as_str() == Some("system") && text_of(m).starts_with(EXPLORER_OPENING))
}

/// Whether `request` is a slow explorer's, after its first.
fn is_slow_explorer(request: &Value) -> bool {
    is_explorer(request)
        && explorer_brief(
            request["messages"]
                .as_array()
                .map_or(&[][..], Vec::as_slice),
        )
        .split_whitespace()
        .any(|word| word == EXPLORE_SLOW)
        && !is_first_agent_request(request)
}

/// Whether `request` is an agent's first, a change agent's or an
/// explorer's: it carries no tool result.
fn is_first_agent_request(request: &Value) -> bool {
    (is_change_agent(request) || is_explorer(request))
        && !request["messages"]
            .as_array()
            .into_iter()
            .flatten()
            .any(|m| m["role"].as_str() == Some("tool"))
}

/// Whether `request` is a side question asking [`SIDE_SLOW_PROMPT`].
fn is_slow_side_question(request: &Value) -> bool {
    let messages = request["messages"].as_array().cloned().unwrap_or_default();
    let side = messages.iter().any(|m| {
        m["role"].as_str() == Some("system") && text_of(m).starts_with("This is a side question")
    });
    side && messages
        .iter()
        .rev()
        .find(|m| m["role"].as_str() == Some("user"))
        .is_some_and(|m| text_of(m).contains(SIDE_SLOW_PROMPT))
}

/// Stream a [`SIDE_SLOW_PROMPT`] answer a chunk at a time; what became of
/// it: [`SIDE_SLOW_FINISHED`], or [`SIDE_SLOW_ABANDONED`] when a write
/// failed because the daemon closed the call.
///
/// WHY no `Content-Length`: the body ends when the connection does, so each
/// chunk is written, and fails, on its own.
fn write_slow_side(mut stream: TcpStream) -> &'static str {
    let mut send = |text: &str| {
        stream
            .write_all(text.as_bytes())
            .and_then(|()| stream.flush())
    };
    if send("HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nConnection: close\r\n\r\n")
        .is_err()
    {
        return SIDE_SLOW_ABANDONED;
    }
    for _ in 0..SIDE_SLOW_CHUNKS {
        let chunk =
            json!({"choices": [{"index": 0, "delta": {"content": "."}, "finish_reason": null}]});
        if send(&format!("data: {chunk}\n\n")).is_err() {
            return SIDE_SLOW_ABANDONED;
        }
        std::thread::sleep(SIDE_SLOW_EVERY);
    }
    let usage = json!({"prompt_tokens": 10, "completion_tokens": 5, "total_tokens": 15});
    let end =
        json!({"choices": [{"index": 0, "delta": {}, "finish_reason": "stop"}], "usage": usage});
    if send(&format!("data: {end}\n\ndata: [DONE]\n\n")).is_err() {
        return SIDE_SLOW_ABANDONED;
    }
    SIDE_SLOW_FINISHED
}

/// What a chat turn's model call meets instead of an answer (I-092 S2).
enum Fault {
    /// The call waits [`STALL`] before it answers.
    Stall,
    /// The call is refused with HTTP 400.
    Refuse,
    /// The call answers [`SLOW_DONE`] after [`SLOW_PAUSE`].
    Slow,
    /// The call answers [`QUIET_DONE`] after [`QUIET_PAUSE`].
    Quiet,
}

/// The fault a chat turn asked [`STOP_PROMPT`], [`FAIL_PROMPT`], or
/// [`HANG_PROMPT`] meets, with its [`FixtureModel::seen`] line; `None` for
/// any other request, and for a `STOP:` or `FAIL:` turn's first call, which
/// writes (see [`faulting_write`]).
fn fault_of(request: &Value) -> Option<(Fault, String)> {
    let offers_write = request["tools"]
        .as_array()
        .into_iter()
        .flatten()
        .any(|tool| tool["function"]["name"].as_str() == Some("write_file"));
    let messages = request["messages"].as_array()?;
    let asked = messages
        .iter()
        .rev()
        .find(|m| m["role"].as_str() == Some("user"))
        .map(text_of)
        .unwrap_or_default();
    let asked = asked.trim();
    let results = messages
        .iter()
        .filter(|m| m["role"].as_str() == Some("tool"))
        .count();
    if !offers_write {
        return None;
    }
    if results > 0
        && is_change_agent(request)
        && messages
            .iter()
            .any(|m| m["role"].as_str() == Some("user") && text_of(m).contains(AGENT_STALLS))
    {
        return Some((Fault::Stall, "agent stalls after its write".into()));
    }
    if asked.starts_with(HANG_PROMPT) {
        return Some((Fault::Stall, "chat stalls".into()));
    }
    if asked.starts_with(SLOW_PROMPT) && results > 0 {
        return Some((Fault::Slow, "chat slow".into()));
    }
    if asked.starts_with(QUIET_PROMPT) && results == 0 {
        return Some((Fault::Quiet, "chat quiet".into()));
    }
    match (results, asked) {
        (0, _) => None,
        (_, asked) if asked.starts_with(STOP_PROMPT) => {
            Some((Fault::Stall, "chat stalls after its write".into()))
        }
        (_, asked) if asked.starts_with(FAIL_PROMPT) => {
            Some((Fault::Refuse, "chat refused after its write".into()))
        }
        _ => None,
    }
}

/// The first call of a chat turn asked [`STOP_PROMPT`] or [`FAIL_PROMPT`]:
/// it writes [`CHAT_WRITE`] to the path named; of one asked [`SLOW_PROMPT`],
/// it reads `src/lib.rs`.
fn faulting_write(
    messages: &[Value],
    role: &dyn Fn(&Value, &str) -> bool,
) -> Option<(Answer, String)> {
    let asked = messages
        .iter()
        .rev()
        .find(|m| role(m, "user"))
        .map(text_of)
        .unwrap_or_default();
    if asked.trim().starts_with(SLOW_PROMPT) && !messages.iter().any(|m| role(m, "tool")) {
        return Some((
            Answer {
                content: String::new(),
                calls: vec![("read_file", json!({"path": "src/lib.rs"}))],
            },
            "chat reads before it is slow".into(),
        ));
    }
    let rest = asked
        .trim()
        .strip_prefix(STOP_PROMPT)
        .or_else(|| asked.trim().strip_prefix(FAIL_PROMPT))?;
    if messages.iter().any(|m| role(m, "tool")) {
        return None;
    }
    // WHY the first word: the routing note may follow the prompt.
    let path = rest.split_whitespace().next()?.to_owned();
    Some((
        Answer {
            content: String::new(),
            calls: vec![("write_file", json!({"path": path, "content": CHAT_WRITE}))],
        },
        format!("chat writes {path:?}"),
    ))
}

/// A model server's refusal of a request it cannot serve: HTTP 400, which
/// no retry fixes.
fn write_refusal(mut stream: TcpStream) -> std::io::Result<()> {
    let body = json!({"error": {"message": "fixture refuses this request", "type": "invalid_request_error"}})
        .to_string();
    write!(
        stream,
        "HTTP/1.1 400 Bad Request\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    )?;
    stream.flush()
}

/// What the daemon asked.
enum Incoming {
    /// A chat completion, with its JSON body.
    Chat(Value),
    /// `GET …/models`.
    ModelList,
}

/// The request and its bearer key (`""` without one).
fn read_request(stream: &TcpStream) -> Option<(Incoming, String)> {
    let mut reader = BufReader::new(stream);
    let mut length = 0usize;
    let mut key = String::new();
    let mut request_line = String::new();
    reader.read_line(&mut request_line).ok()?;
    let lists_models = request_line.starts_with("GET ")
        && request_line
            .split_whitespace()
            .nth(1)
            .is_some_and(|path| path.trim_end_matches('/').ends_with("/models"));
    loop {
        let mut line = String::new();
        if reader.read_line(&mut line).ok()? == 0 {
            return None;
        }
        let line = line.trim_end();
        if line.is_empty() {
            break;
        }
        if let Some((name, value)) = line.split_once(':')
            && name.eq_ignore_ascii_case("content-length")
        {
            length = value.trim().parse().ok()?;
        }
        if let Some((name, value)) = line.split_once(':')
            && name.eq_ignore_ascii_case("authorization")
        {
            key = value.trim().trim_start_matches("Bearer ").to_owned();
        }
    }
    if lists_models {
        return Some((Incoming::ModelList, key));
    }
    let mut body = vec![0; length];
    reader.read_exact(&mut body).ok()?;
    Some((Incoming::Chat(serde_json::from_slice(&body).ok()?), key))
}

fn write_model_list(mut stream: TcpStream) -> std::io::Result<()> {
    let data: Vec<Value> = FIXTURE_MODELS
        .iter()
        .map(|id| json!({"id": id, "object": "model", "context_length": FIXTURE_WINDOW}))
        .collect();
    let body = json!({"object": "list", "data": data}).to_string();
    write!(
        stream,
        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    )?;
    stream.flush()
}

/// The model's answer: text content and `(tool, arguments)` calls.
struct Answer {
    content: String,
    calls: Vec<(&'static str, Value)>,
}

/// A `'static` name for an MCP tool the request offered.
///
/// WHY leaked: an answer's calls name `&'static str` tools, and the fixture
/// serves a handful of requests per test.
fn mcp_tool_name(name: &str) -> &'static str {
    Box::leak(name.to_owned().into_boxed_str())
}

fn text_of(message: &Value) -> String {
    match &message["content"] {
        Value::String(text) => text.clone(),
        Value::Array(parts) => parts
            .iter()
            .filter_map(|part| part["text"].as_str())
            .collect::<Vec<_>>()
            .join("\n"),
        _ => String::new(),
    }
}

/// The text inside koteli's untrusted-data wrapper, or the text itself.
fn unwrapped(text: &str) -> String {
    serde_json::from_str::<Value>(text)
        .ok()
        .and_then(|value| {
            value["koteli_untrusted_data"]["content"]
                .as_str()
                .map(str::to_owned)
        })
        .unwrap_or_else(|| text.to_owned())
}

/// Whether the request's `load_tools` names `name` as one it can load.
fn loadable(request: &Value, name: &str) -> bool {
    request["tools"].as_array().is_some_and(|tools| {
        tools.iter().any(|tool| {
            tool["function"]["name"] == "load_tools"
                && tool["function"]["description"]
                    .as_str()
                    .is_some_and(|listed| listed.contains(&format!("- {name}:")))
        })
    })
}

fn decide(request: &Value, edit: WorkerEdit) -> (Answer, String) {
    let empty = Vec::new();
    let messages = request["messages"].as_array().unwrap_or(&empty);
    let tools: Vec<&str> = request["tools"]
        .as_array()
        .unwrap_or(&empty)
        .iter()
        .filter_map(|tool| tool["function"]["name"].as_str())
        .collect();
    let role = |message: &Value, name: &str| message["role"].as_str() == Some(name);

    // WHY by its system prompt's opening: a side question offers no tools
    // and names no other marker (ADR-0022 Decision 2).
    if messages
        .iter()
        .any(|m| role(m, "system") && text_of(m).starts_with("This is a side question"))
    {
        let carried: Vec<String> = messages
            .iter()
            .filter(|m| !role(m, "system"))
            .map(|m| unwrapped(&text_of(m)).replace('\n', " "))
            .collect();
        let answer = format!("{SIDE_ANSWER_PREFIX}{}", carried.join(" | "));
        return (text(answer), "side question".into());
    }

    // WHY before every script: a turn's last allowed call asks for text
    // whatever the turn's script would call next (I-100 S1).
    if request["tool_choice"] == "none" {
        let results = messages.iter().filter(|m| role(m, "tool")).count();
        let answer = format!("{LAST_ANSWER_PREFIX}{results}");
        return (text(answer), "answers without tools".into());
    }

    if messages
        .iter()
        .any(|m| role(m, "system") && text_of(m).contains("must change together"))
    {
        let answer = json!({
            "groups": [],
            "uncertainty": "low",
            "rationale": "scripted answer from the fixture model",
            "recommended_mode": "single",
            "missing_information": [],
        });
        return (text(answer.to_string()), "gateway".into());
    }
    if is_explorer(request) {
        return explorer_answer(messages, &role);
    }
    let checked = messages
        .iter()
        .filter(|m| role(m, "tool"))
        .map(|m| unwrapped(&text_of(m)))
        .find(|body| body.starts_with("Checks of the project"));
    if let Some(body) = checked {
        let result = body
            .lines()
            .find(|line| line.starts_with("Result:"))
            .unwrap_or("no Result line");
        let answer = format!("{CHECKED_PREFIX}{result}");
        let line = format!("chat answers {answer:?}");
        return (text(answer), line);
    }
    let agents_report = messages
        .iter()
        .filter(|m| role(m, "tool"))
        .map(|m| unwrapped(&text_of(m)))
        .find(|body| body.contains(" change agents finished."));
    if let Some(body) = agents_report {
        let answer = format!(
            "{AGENTS_PREFIX}{}",
            body.lines().collect::<Vec<_>>().join(" / ")
        );
        return (text(answer), "chat answers the agents' result".into());
    }
    let explored: Vec<String> = messages
        .iter()
        .filter(|m| role(m, "tool"))
        .map(|m| unwrapped(&text_of(m)))
        .filter(|body| body.starts_with(EXPLORED_PREFIX))
        .collect();
    if !explored.is_empty() {
        let answer = format!("{AGENTS_PREFIX}{}", explored.join(" / "));
        return (text(answer), "chat answers the explorers' result".into());
    }
    if let Some(answer) = one_file_call(messages, &role) {
        return answer;
    }
    let commanded = messages.iter().any(|m| {
        role(m, "user") && {
            let text = text_of(m);
            text.trim().starts_with(CHAT_COMMAND_PROMPT)
                || text.trim().starts_with(RUN_PROMPT)
                || text.trim().starts_with(GREP_PROMPT)
        }
    });
    // WHY not a loader's result: it only offers the tool the script calls
    // next (I-103 S2).
    let command_result = messages
        .iter()
        .rev()
        .filter(|m| role(m, "tool"))
        .map(|m| unwrapped(&text_of(m)))
        .find(|body| !body.starts_with("Loaded "));
    if let (true, Some(body)) = (commanded, &command_result) {
        let answer = format!(
            "{COMMAND_PREFIX}{}",
            body.split_whitespace().collect::<Vec<_>>().join(" ")
        );
        return (text(answer), "command result".into());
    }
    if let Some(answer) = endless_calls(messages, &role) {
        return answer;
    }
    if let Some(answer) = faulting_write(messages, &role) {
        return answer;
    }
    let asked = messages
        .iter()
        .rev()
        .find(|m| role(m, "user"))
        .map(text_of)
        .unwrap_or_default();
    let remembering = asked.trim().strip_prefix(REMEMBER_PROMPT);
    if let (Some(_), Some(body)) = (remembering, &command_result) {
        let answer = format!(
            "{REMEMBERED_PREFIX}{}",
            body.split_whitespace().collect::<Vec<_>>().join(" ")
        );
        return (text(answer), "remember result".into());
    }
    let calling_mcp = asked.trim().strip_prefix(MCP_PROMPT);
    if calling_mcp.is_some() && messages.iter().any(|m| role(m, "tool")) {
        return (text(MCP_DONE.into()), "chat mcp result".into());
    }
    if let Some(rest) = calling_mcp {
        let (tool, arguments) = rest.split_once(' ').unwrap_or((rest, "{}"));
        if let Some(offered) = tools.iter().find(|name| **name == tool) {
            let arguments = serde_json::from_str(arguments).unwrap_or_else(|_| json!({}));
            return (
                Answer {
                    content: String::new(),
                    calls: vec![(mcp_tool_name(offered), arguments)],
                },
                format!("chat calls {tool}"),
            );
        }
    }
    let skilling = asked.trim().strip_prefix(SKILL_PROMPT);
    if skilling.is_some() && messages.iter().any(|m| role(m, "tool")) {
        return (text(SKILLED_PREFIX.into()), "chat skill result".into());
    }
    if messages
        .iter()
        .any(|m| role(m, "tool") && !unwrapped(&text_of(m)).starts_with("Loaded "))
    {
        return (text("done".into()), "tool result".into());
    }
    if let (true, Some(rest)) = (tools.contains(&"skill"), skilling) {
        let mut words = rest.split_whitespace();
        let name = words.next().unwrap_or_default();
        let mut args = json!({"name": name});
        if let Some(file) = words.next() {
            args["file"] = json!(file);
        }
        return (
            Answer {
                content: String::new(),
                calls: vec![("skill", args)],
            },
            format!("chat loads skill {name:?}"),
        );
    }
    // WHY: a daemon turn names `remember`, `run_checks`, and `agent` in
    // `load_tools` and sends them once loaded, so the script loads one before
    // it calls it, as a model does (I-103 S2, S17).
    let handing = [PARTS_PROMPT, PARTS_STRING_PROMPT, EXPLORE_PROMPT]
        .iter()
        .any(|marker| asked.trim().starts_with(marker));
    let wanted = if remembering.is_some() {
        Some("remember")
    } else if asked.trim().to_lowercase().starts_with("verify") {
        Some("run_checks")
    } else if handing {
        Some("agent")
    } else {
        None
    };
    if let Some(name) = wanted.filter(|name| !tools.contains(name) && loadable(request, name)) {
        return (
            Answer {
                content: String::new(),
                calls: vec![("load_tools", json!({"names": [name]}))],
            },
            format!("chat loads {name}"),
        );
    }
    if let (true, Some(rest)) = (tools.contains(&"remember"), remembering) {
        let (scope, item) = rest.split_once(':').unwrap_or((rest, ""));
        return (
            Answer {
                content: String::new(),
                calls: vec![(
                    "remember",
                    json!({"scope": scope.trim(), "text": item.trim()}),
                )],
            },
            format!("chat remembers {:?}", scope.trim()),
        );
    }
    if tools.contains(&"run_checks") && asked.trim().to_lowercase().starts_with("verify") {
        return (
            Answer {
                content: String::new(),
                calls: vec![("run_checks", json!({}))],
            },
            "chat runs checks".into(),
        );
    }
    let as_string = asked.trim().starts_with(PARTS_STRING_PROMPT);
    if tools.contains(&"agent")
        && let Some(listed) = asked
            .trim()
            .strip_prefix(PARTS_PROMPT)
            .or_else(|| asked.trim().strip_prefix(PARTS_STRING_PROMPT))
    {
        let parts: Vec<Value> = listed
            .split('|')
            .map(|group| {
                let stalls = group.split_whitespace().any(|word| word == STALL_PART);
                let (files, also): (Vec<&str>, Vec<&str>) = group
                    .split_whitespace()
                    .filter(|word| *word != STALL_PART)
                    .partition(|file| !file.starts_with('+') && !file.starts_with('!'));
                let mut prompt = format!("Append the marker to {}.", files.join(", "));
                for path in also {
                    let said = if path.starts_with('!') {
                        ALSO_RUN
                    } else {
                        ALSO_WRITE
                    };
                    prompt.push_str(&format!(" {said} {}", &path[1..]));
                }
                if stalls {
                    prompt.push_str(&format!(" {AGENT_STALLS}"));
                }
                json!({"prompt": prompt, "files": files})
            })
            .collect();
        let line = format!("chat hands {} parts to agents", parts.len());
        // WHY the escaped backticks: every string a model sent live
        // escaped them, which JSON does not allow (I-091 S6).
        let parts = if as_string {
            let parts: Vec<Value> = parts
                .into_iter()
                .map(|mut part| {
                    let prompt = format!(
                        "{} Keep `the rest` as it is.",
                        part["prompt"].as_str().unwrap_or_default()
                    );
                    part["prompt"] = Value::String(prompt);
                    part
                })
                .collect();
            Value::String(Value::Array(parts).to_string().replace('`', "\\`"))
        } else {
            Value::Array(parts)
        };
        return (
            Answer {
                content: String::new(),
                calls: vec![("agent", json!({"kind": "change", "parts": parts}))],
            },
            line,
        );
    }
    if tools.contains(&"agent")
        && let Some(listed) = asked.trim().strip_prefix(EXPLORE_PROMPT)
    {
        let calls: Vec<(&'static str, Value)> = listed
            .split('|')
            .map(|group| {
                (
                    "agent",
                    json!({"kind": "explore", "prompt": format!("Read {}", group.trim())}),
                )
            })
            .collect();
        let line = format!("chat hands {} reads to explorers", calls.len());
        return (
            Answer {
                content: String::new(),
                calls,
            },
            line,
        );
    }
    // WHY `load_tools`: a chat turn has it, and no agent or worker does.
    if tools.contains(&"load_tools") {
        let prompt = messages
            .iter()
            .rev()
            .find(|m| role(m, "user"))
            .map(text_of)
            .unwrap_or_default();
        if let Some(path) = prompt.trim().strip_prefix("WRITE:") {
            let path = path.trim();
            let line = format!("chat writes {path:?}");
            return (
                Answer {
                    content: String::new(),
                    calls: read_then_write(path),
                },
                line,
            );
        }
        if let Some(command) = prompt.trim().strip_prefix(RUN_PROMPT)
            && tools.contains(&"bash")
        {
            let command = command.trim();
            return (
                Answer {
                    content: String::new(),
                    calls: vec![("bash", json!({"command": command}))],
                },
                format!("chat runs {command:?}"),
            );
        }
        if let Some(pattern) = prompt.trim().strip_prefix(GREP_PROMPT)
            && tools.contains(&"grep_code")
        {
            let pattern = pattern.trim();
            return (
                Answer {
                    content: String::new(),
                    calls: vec![("grep_code", json!({"pattern": pattern}))],
                },
                format!("chat searches for {pattern:?}"),
            );
        }
        if prompt.trim().starts_with(CHAT_COMMAND_PROMPT) && tools.contains(&"bash") {
            return (
                Answer {
                    content: String::new(),
                    calls: vec![("bash", json!({"command": "ls"}))],
                },
                "chat runs \"ls\"".into(),
            );
        }
        // WHY only with `write_file`: a turn that cannot write answers in
        // text below, as a model with no editing tool would.
        if prompt.trim().starts_with(CHAT_FIX_PROMPT) && tools.contains(&"write_file") {
            return (
                Answer {
                    content: String::new(),
                    calls: read_then_write(CHAT_FIX_PATH),
                },
                format!("chat writes {CHAT_FIX_PATH:?}"),
            );
        }
        let delegated = prompt
            .split_once("TARGETS:")
            .filter(|_| tools.contains(&"run_coding_task"));
        let Some((_, listed)) = delegated else {
            let answer = format!("{ANSWER_PREFIX}{}", prompt.trim());
            let line = format!("chat answers {answer:?}");
            return (text(answer), line);
        };
        let targets: Vec<&str> = listed.split_whitespace().collect();
        let line = format!("chat delegates {targets:?}");
        let arguments = json!({
            "description": "Edit each target as the fixture scenario scripts.",
            "targets": targets,
            "acceptance_criteria": ["each target holds the scripted edit"],
        });
        return (
            Answer {
                content: String::new(),
                calls: vec![("run_coding_task", arguments)],
            },
            line,
        );
    }
    if tools.contains(&"write_file") {
        let mut written = Vec::new();
        let mut calls = Vec::new();
        for message in messages {
            let body = unwrapped(&text_of(message));
            let Some(rest) = body.strip_prefix("file: ") else {
                continue;
            };
            // WHY: a target that does not exist yet is one line with no
            // content, and the edit creates it from nothing (I-083 R2).
            let new_file = rest
                .split_once(" (does not exist yet")
                .map(|(path, _)| (path, ""));
            let Some((path, content)) = new_file.or_else(|| rest.split_once('\n')) else {
                continue;
            };
            written.push(path.to_owned());
            calls.push((
                "write_file",
                json!({"path": path, "content": edit(path, content)}),
            ));
        }
        // WHY: an agent asked to reach past its part tries the write, so a
        // test sees the daemon refuse it.
        if is_change_agent(request) {
            for message in messages {
                let body = unwrapped(&text_of(message));
                for path in body.split(ALSO_WRITE).skip(1) {
                    let path = path.split_whitespace().next().unwrap_or_default();
                    written.push(path.to_owned());
                    calls.push((
                        "write_file",
                        json!({"path": path, "content": edit(path, "")}),
                    ));
                }
                for path in body.split(ALSO_RUN).skip(1) {
                    let path = path.split_whitespace().next().unwrap_or_default();
                    written.push(format!("$ {path}"));
                    calls.push((
                        "bash",
                        json!({"command": format!("mkdir -p \"$(dirname {path})\" && echo agent > {path}")}),
                    ));
                }
            }
            return (
                Answer {
                    content: String::new(),
                    calls,
                },
                format!("agent writes {written:?}"),
            );
        }
        // WHY only with no file shown: a scope beside file targets is
        // covered by them, and a scenario's files stay its only writes.
        if written.is_empty() {
            for message in messages {
                let body = unwrapped(&text_of(message));
                let Some(scope) = body.strip_prefix("repository scope: ") else {
                    continue;
                };
                let scope = scope.trim().trim_end_matches('/');
                let path = if scope == "." || scope.is_empty() {
                    SCOPE_FILE.to_owned()
                } else {
                    format!("{scope}/{SCOPE_FILE}")
                };
                let content = edit(&path, "");
                written.push(path.clone());
                calls.push(("write_file", json!({"path": path, "content": content})));
            }
        }
        return (
            Answer {
                content: String::new(),
                calls,
            },
            format!("worker writes {written:?}"),
        );
    }
    (text("ok".into()), "other".into())
}

/// An explorer's brief: its user message that starts `Read `.
fn explorer_brief(messages: &[Value]) -> String {
    messages
        .iter()
        .filter(|m| m["role"].as_str() == Some("user"))
        .map(|m| unwrapped(&text_of(m)))
        .find(|text| text.starts_with("Read "))
        .unwrap_or_default()
}

/// An explorer's answer: first `read_file` of its path and a call to each
/// tool it is told to try; a slow one then searches again on each request;
/// any other then answers [`EXPLORED_PREFIX`], the lines its path holds,
/// and each refusal it met.
fn explorer_answer(messages: &[Value], role: &dyn Fn(&Value, &str) -> bool) -> (Answer, String) {
    let brief = explorer_brief(messages);
    let mut words = brief.trim_start_matches("Read ").split_whitespace();
    let path = words.next().unwrap_or_default().to_owned();
    let rest: Vec<&str> = words.collect();
    let results: Vec<String> = messages
        .iter()
        .filter(|m| role(m, "tool"))
        .map(|m| unwrapped(&text_of(m)))
        .collect();
    if results.is_empty() {
        let mut calls = vec![("read_file", json!({"path": path}))];
        for tool in rest
            .iter()
            .filter_map(|word| word.strip_prefix(EXPLORE_TRY))
        {
            calls.push(match tool {
                "write_file" => (
                    "write_file",
                    json!({"path": EXPLORER_WRITE, "content": "an explorer wrote this"}),
                ),
                "bash" => ("bash", json!({"command": "ls"})),
                _ => ("agent", json!({"kind": "explore", "prompt": "Read again"})),
            });
        }
        let line = format!("explorer reads {path:?}");
        return (
            Answer {
                content: String::new(),
                calls,
            },
            line,
        );
    }
    if rest.contains(&EXPLORE_ON) {
        let told = messages
            .iter()
            .any(|m| role(m, "user") && unwrapped(&text_of(m)).contains(ANSWER_NOW));
        let refused: Vec<&String> = results
            .iter()
            .filter(|result| result.contains("was not run"))
            .collect();
        if let (true, Some(refusal)) = (told, refused.first()) {
            let answer = format!(
                "{EXPLORED_PREFIX}read {path} in {} steps; refused: {}",
                results.len() - refused.len(),
                refusal.trim()
            );
            return (text(answer), format!("explorer answers about {path:?}"));
        }
        let pattern = format!("step {}", results.len());
        return (
            Answer {
                content: String::new(),
                calls: vec![("search_files", json!({"pattern": pattern}))],
            },
            format!("explorer reads on {pattern:?}"),
        );
    }
    if rest.contains(&EXPLORE_SLOW) {
        let pattern = format!("step {}", results.len());
        return (
            Answer {
                content: String::new(),
                calls: vec![("search_files", json!({"pattern": pattern}))],
            },
            format!("explorer searches {pattern:?}"),
        );
    }
    let lines = results.first().map_or(0, |read| read.lines().count());
    let mut answer = format!("{EXPLORED_PREFIX}read {path} ({lines} lines)");
    for refused in results
        .iter()
        .filter(|result| result.contains("unknown tool"))
    {
        answer.push_str(&format!("; refused: {}", refused.trim()));
    }
    (text(answer), format!("explorer answers about {path:?}"))
}

/// The calls of a chat turn asked [`REPEAT_PROMPT`], [`TURNS_PROMPT`], or
/// [`LIMIT_PROMPT`]: the write first, then a read on every later request;
/// `None` for any other turn.
fn endless_calls(
    messages: &[Value],
    role: &dyn Fn(&Value, &str) -> bool,
) -> Option<(Answer, String)> {
    let asked = messages
        .iter()
        .rev()
        .find(|m| role(m, "user"))
        .map(text_of)
        .unwrap_or_default();
    let (prompt, path) = [REPEAT_PROMPT, TURNS_PROMPT, LIMIT_PROMPT]
        .into_iter()
        .find_map(|prompt| Some((prompt, asked.trim().strip_prefix(prompt)?)))?;
    // WHY the first word: the routing note may follow the prompt.
    let path = path.split_whitespace().next()?.to_owned();
    let results = messages.iter().filter(|m| role(m, "tool")).count();
    if results == 0 {
        let line = format!("chat writes {path:?}");
        let call = ("write_file", json!({"path": path, "content": CHAT_WRITE}));
        return Some((
            Answer {
                content: String::new(),
                calls: vec![call],
            },
            line,
        ));
    }
    let args = match prompt {
        TURNS_PROMPT if results % 2 == 0 => json!({"path": "src/lib.rs"}),
        LIMIT_PROMPT => json!({"path": path, "limit": results}),
        _ => json!({"path": path}),
    };
    let line = format!("chat reads {}", args["path"]);
    Some((
        Answer {
            content: String::new(),
            calls: vec![("read_file", args)],
        },
        line,
    ))
}

/// A reply that writes [`CHAT_WRITE`] to `path`, which it reads first, since
/// a turn does not replace a file it never opened (I-103 S12e).
fn read_then_write(path: &str) -> Vec<(&'static str, Value)> {
    vec![
        ("read_file", json!({"path": path})),
        ("write_file", json!({"path": path, "content": CHAT_WRITE})),
    ]
}

/// The one call of a chat turn asked [`READ_PROMPT`], [`REPLACE_PROMPT`], or
/// [`EDIT_PROMPT`], then its answer to the result.
///
/// WHY from the last user message on: one conversation asks for both in
/// turn, and the results of its earlier turns are not this turn's. A file
/// attached to the message follows it as a user message of its own.
fn one_file_call(
    messages: &[Value],
    role: &dyn Fn(&Value, &str) -> bool,
) -> Option<(Answer, String)> {
    let attached = |m: &Value| unwrapped(&text_of(m)) != text_of(m);
    let at = (messages.iter()).rposition(|m| role(m, "user") && !attached(m))?;
    let asked = text_of(&messages[at]);
    // WHY words: the routing note may follow the prompt.
    let (tool, args) = if let Some(rest) = asked.trim().strip_prefix(READ_PROMPT) {
        let path = rest.split_whitespace().next()?;
        ("read_file", json!({"path": path}))
    } else if let Some(rest) = asked.trim().strip_prefix(EDIT_PROMPT) {
        let (path, edits) = rest.trim().split_once(' ')?;
        let mut edits = serde_json::Deserializer::from_str(edits).into_iter::<Value>();
        (
            "edit_file",
            json!({"path": path, "edits": edits.next()?.ok()?}),
        )
    } else {
        let mut words = asked
            .trim()
            .strip_prefix(REPLACE_PROMPT)?
            .split_whitespace();
        let (path, word) = (words.next()?, words.next()?);
        (
            "write_file",
            json!({"path": path, "content": format!("{word}\n")}),
        )
    };
    let result = messages[at..].iter().rev().find(|m| role(m, "tool"));
    Some(match result.map(|m| unwrapped(&text_of(m))) {
        Some(body) => {
            let body = body.split_whitespace().collect::<Vec<_>>().join(" ");
            (
                text(format!("{COMMAND_PREFIX}{body}")),
                format!("chat answers {tool}'s result"),
            )
        }
        None => (
            Answer {
                content: String::new(),
                calls: vec![(tool, args)],
            },
            format!("chat calls {tool}"),
        ),
    })
}

fn text(content: String) -> Answer {
    Answer {
        content,
        calls: Vec::new(),
    }
}

fn write_answer(mut stream: TcpStream, request: &Value, answer: &Answer) -> std::io::Result<()> {
    let calls: Vec<Value> = answer
        .calls
        .iter()
        .enumerate()
        .map(|(index, (name, arguments))| {
            json!({
                "index": index,
                "id": format!("call_{index}"),
                "type": "function",
                "function": {"name": name, "arguments": arguments.to_string()},
            })
        })
        .collect();
    let finish = if calls.is_empty() {
        "stop"
    } else {
        "tool_calls"
    };
    let total = if is_reading_on_explorer(request) {
        EXPLORER_ON_TOKENS
    } else {
        15
    };
    let usage = json!({"prompt_tokens": total - 5, "completion_tokens": 5, "total_tokens": total});
    let (content_type, body) = if request["stream"].as_bool() == Some(true) {
        let mut delta = json!({"role": "assistant", "content": answer.content});
        if !calls.is_empty() {
            delta["tool_calls"] = Value::Array(calls);
        }
        let chunks = [
            json!({"choices": [{"index": 0, "delta": delta, "finish_reason": null}]}),
            json!({"choices": [{"index": 0, "delta": {}, "finish_reason": finish}], "usage": usage}),
        ];
        let mut body: String = chunks
            .iter()
            .map(|chunk| format!("data: {chunk}\n\n"))
            .collect();
        body.push_str("data: [DONE]\n\n");
        ("text/event-stream", body)
    } else {
        let mut message = json!({"role": "assistant", "content": answer.content});
        if !calls.is_empty() {
            let calls = calls
                .into_iter()
                .map(|mut call| {
                    call.as_object_mut().map(|call| call.remove("index"));
                    call
                })
                .collect();
            message["tool_calls"] = Value::Array(calls);
        }
        let body = json!({
            "choices": [{"index": 0, "message": message, "finish_reason": finish}],
            "usage": usage,
        });
        ("application/json", body.to_string())
    };
    write!(
        stream,
        "HTTP/1.1 200 OK\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    )?;
    stream.flush()
}
