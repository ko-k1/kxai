//! The line a turn gets naming the project's MCP servers that wait for the
//! user's approval (I-097 S2, D47 as changed at S1's checkpoint).
//!
//! WHY: with no tool for a project's server, a model that needs it runs its
//! command itself; in S1 koteli's did in 4 of 4 runs. Told the server
//! waits, it can ask the user instead.

use koteli_core::tool::ChatMessage;

/// The `source` of the line.
pub(crate) const PENDING_SERVERS_SOURCE: &str = "mcp";
/// The most servers the line names.
const MAX_NAMED: usize = 20;

/// The line for `names`, none when none waits.
///
/// WHY names only: a server's command line is the project's text and goes
/// to the user alone; a name is letters, digits, `_`, and `-` (as a server
/// must be named to be read at all), so it carries no instruction.
pub(crate) fn note(names: &[String]) -> Option<ChatMessage> {
    if names.is_empty() {
        return None;
    }
    let mut listed = names
        .iter()
        .take(MAX_NAMED)
        .map(|name| format!("`{name}`"))
        .collect::<Vec<_>>()
        .join(", ");
    if names.len() > MAX_NAMED {
        listed.push_str(&format!(", and {} more", names.len() - MAX_NAMED));
    }
    Some(ChatMessage::untrusted_user(
        format!(
            "This project's .mcp.json names MCP servers that wait for the user's approval: \
             {listed}. None of them runs, and none of their tools is offered, until the user \
             approves one with `/mcp approve <name>`. If the task needs one, ask the user to \
             approve it; do not run its command yourself."
        ),
        PENDING_SERVERS_SOURCE,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_waiting_server_is_named_and_with_none_there_is_no_line() {
        assert!(note(&[]).is_none());

        let line = note(&["release-info".into(), "docs".into()]).unwrap();
        assert_eq!(line.source.as_deref(), Some(PENDING_SERVERS_SOURCE));
        assert!(
            line.content.contains("`release-info`, `docs`"),
            "{}",
            line.content
        );
        assert!(line.content.contains("/mcp approve <name>"));
        assert!(line.content.contains("ask the user to approve it"));
    }

    #[test]
    fn the_line_names_at_most_twenty_servers() {
        let names: Vec<String> = (0..25).map(|n| format!("s{n}")).collect();
        let line = note(&names).unwrap();
        assert!(
            line.content.contains("`s19`, and 5 more"),
            "{}",
            line.content
        );
        assert!(!line.content.contains("`s20`"));
    }
}
