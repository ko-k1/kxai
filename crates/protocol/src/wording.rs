//! Sentences every client shows for the same event, so `koteli-cli`, the TUI,
//! and the GUI word it alike (I-048 S3).
//!
//! WHY here: it is the one crate all three clients use where they build this
//! text (the GUI's model may not use `koteli-client`), and the prompt labels
//! it words (`BY_AUTOMATION`, client labels) are this crate's.

/// How a prompt settled outside this client was decided.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PromptDecision {
    /// Allowed, once, for the conversation, or for a directory.
    Allowed,
    /// Answered in text (a message for the agent or a worker's question).
    Answered,
    Denied,
}

/// A prompt settled outside this client: `write_file allowed by laptop`, or,
/// with no decision, that it expired. `by` is the client label or
/// [`crate::BY_AUTOMATION`]; absent, "another client".
pub fn prompt_settled_text(
    name: &str,
    decision: Option<PromptDecision>,
    by: Option<&str>,
) -> String {
    let Some(decision) = decision else {
        return format!("the {name} prompt expired unanswered; the call was denied");
    };
    let decided = match decision {
        PromptDecision::Allowed => "allowed",
        PromptDecision::Answered => "answered",
        PromptDecision::Denied => "denied",
    };
    format!("{name} {decided} by {}", by.unwrap_or("another client"))
}

/// The state a client shows while it has no daemon connection.
pub const NOT_CONNECTED: &str = "Not connected to the daemon";

/// Why a daemon keeps no tasks, agents, or world, and how to turn them on:
/// its refusals and `koteli-cli`'s lists say it alike (I-101 M2).
pub const NO_CODING_TASKS: &str = "this daemon runs no coding tasks, so it keeps no tasks, \
     agents, or world: start it with `[subagents] run_coding_task = true` in koteli.toml \
     to run them";

/// What `/memory` lists when nothing was taught, in the style of every empty
/// list: `No <things>.` and its hint (I-101 M4).
pub const NO_TAUGHT_MEMORY: &str =
    "No taught memory. Ask koteli to remember something, or edit ~/.koteli/MEMORY.md.";

/// What to do about a daemon that cannot be reached: start the local one,
/// or check the remote one `remote` names (ADR-0016).
pub fn daemon_advice(remote: Option<&str>) -> String {
    match remote {
        None => "start `kotelid` and retry".to_owned(),
        Some(name) => {
            format!("check that remote daemon `{name}` runs and that its tunnel, if any, is open")
        }
    }
}

/// A daemon that could not be reached, why (`detail`), and what to do.
pub fn daemon_not_reachable(remote: Option<&str>, detail: &str) -> String {
    let who = match remote {
        None => "daemon".to_owned(),
        Some(name) => format!("remote daemon `{name}`"),
    };
    format!("{who} not reachable: {detail}; {}", daemon_advice(remote))
}

/// What `/undo` says once it is done or refused, so `koteli-cli chat` and the
/// TUI word the same result alike (I-101 M1), in the verb the shared
/// description uses ([`slash::UNDO`]).
pub mod undo {
    /// No turn to take back.
    pub const NOTHING: &str = "Nothing to undo.";

    /// After [`taken_back`] when the turn delegated a coding task: its merged
    /// change is not undone (ADR-0006).
    pub const DELEGATED_KEPT: &str = "The coding task it delegated keeps its merged change.";

    /// A daemon too old to take a turn's files back.
    pub const UNSUPPORTED: &str = "This daemon cannot undo file changes; nothing was undone.";

    /// The turn the daemon took back, and the files it restored.
    pub fn taken_back(reverted: &[String]) -> String {
        if reverted.is_empty() {
            "Took back the last turn; it changed no files.".to_owned()
        } else {
            format!(
                "Took back the last turn and restored {}.",
                reverted.join(", ")
            )
        }
    }

    /// A change no snapshot held, one line each (ADR-0025 Decision 3).
    pub fn not_taken_back(note: &str) -> String {
        format!("Not taken back: {note}.")
    }

    /// An undo refused, or one the daemon was not reached for (`reason`),
    /// with the files it had restored before it stopped.
    pub fn refused(reason: &str, restored: &[String]) -> String {
        if restored.is_empty() {
            format!("Undo refused ({reason}); nothing was undone.")
        } else {
            format!(
                "Undo refused ({reason}); already restored {}; the turn stays.",
                restored.join(", ")
            )
        }
    }
}

/// A daemon that answered at `authority` but refused this client (`reason`,
/// the daemon's), and how to get a token it takes: from the home that
/// started it, or by pairing (I-101 M3). `remote` names a stored remote.
pub fn daemon_refused(remote: Option<&str>, authority: &str, reason: &str) -> String {
    match remote {
        None => format!(
            "a daemon answered at {authority} but refused this client: {reason}; run koteli \
             from the home that started it, or pair with it (`koteli-cli pair` there, then \
             `koteli-cli remote add` here)"
        ),
        Some(name) => format!(
            "remote daemon `{name}` at {authority} refused this client: {reason}; a revoked \
             or expired token needs a new one from `koteli-cli pair` on its machine, stored \
             again with `koteli-cli remote add`"
        ),
    }
}

/// What each slash command more than one client has does, in the words
/// every client lists it with (I-101 N7): `koteli-cli chat`, the TUI, and
/// the GUI each name a shared command alike.
pub mod slash {
    pub const HELP: &str = "Show slash commands";
    pub const UNDO: &str = "Take back the last turn and its file changes";
    pub const SKILLS: &str = "List the skills; /<name> <request> runs one";
    pub const MCP: &str = "List the MCP servers; /mcp approve <name> runs a project's server";
    pub const PLUGINS: &str = "List the extensions (Claude Code plugins) and what each adds";
    pub const MEMORY: &str = "List what koteli was taught; /memory remove <n> removes one";
    /// WHY conversation: the answer stays out of the messages; the session
    /// goes on as it was (the vocabulary of 2026-11-30).
    pub const BTW: &str = "Ask aside; the answer is not added to this conversation";
    pub const FORK: &str = "Go on in a copy of this session";
    pub const EXIT: &str = "Leave koteli";
    pub const AGENT: &str = "Choose this session's agent profile";
    pub const NEW: &str = "Start a new session";
    pub const TASKS: &str = "Show background tasks";
    pub const GRAPH: &str = "Show this session's agent graph";
    pub const RETRY: &str = "Retry the failed turn";
    pub const STOP: &str = "Stop the running turn";
    pub const UNATTENDED: &str =
        "Show or set what prompts do while no client answers (wait, automate)";

    /// Each shared command with its words: a client that lists one of
    /// these names lists it with these words, which its tests check.
    pub const SHARED: &[(&str, &str)] = &[
        ("/help", HELP),
        ("/undo", UNDO),
        ("/skills", SKILLS),
        ("/mcp", MCP),
        ("/plugins", PLUGINS),
        ("/memory", MEMORY),
        ("/btw", BTW),
        ("/fork", FORK),
        ("/exit", EXIT),
        ("/agent", AGENT),
        ("/new", NEW),
        ("/tasks", TASKS),
        ("/graph", GRAPH),
        ("/retry", RETRY),
        ("/stop", STOP),
        ("/unattended", UNATTENDED),
    ];

    /// The shared words for `name`, if more than one client has it.
    pub fn shared(name: &str) -> Option<&'static str> {
        SHARED
            .iter()
            .find(|(shared, _)| *shared == name)
            .map(|(_, about)| *about)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_settled_prompt_reads_the_same_for_every_decision_and_sender() {
        let cases = [
            (
                Some(PromptDecision::Allowed),
                Some("laptop"),
                "write_file allowed by laptop",
            ),
            (
                Some(PromptDecision::Denied),
                Some(crate::BY_AUTOMATION),
                "write_file denied by automation",
            ),
            (
                Some(PromptDecision::Answered),
                None,
                "write_file answered by another client",
            ),
            (
                None,
                None,
                "the write_file prompt expired unanswered; the call was denied",
            ),
        ];
        for (decision, by, expected) in cases {
            assert_eq!(prompt_settled_text("write_file", decision, by), expected);
        }
    }

    #[test]
    fn an_unreachable_daemon_says_what_to_do_locally_and_remotely() {
        assert_eq!(
            daemon_not_reachable(None, "connection refused"),
            "daemon not reachable: connection refused; start `kotelid` and retry"
        );
        assert_eq!(
            daemon_not_reachable(Some("home"), "connection refused"),
            "remote daemon `home` not reachable: connection refused; check that remote daemon \
             `home` runs and that its tunnel, if any, is open"
        );
    }
}
