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
