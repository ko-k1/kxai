//! `/fork` in `koteli-cli chat` (I-094, ADR-0022 Decisions 3 and 4): the
//! chat goes on in a copy of its conversation, and the conversation before
//! it is left as it was.

/// The longest title a fork's prompt gives it, in characters, as the daemon
/// derives a session's title from its first message.
const TITLE_CHARS: usize = 80;

/// What `input` asks of `/fork`: `None` when it is not `/fork`; else the
/// prompt to send in the fork, `None` for a bare `/fork`.
///
/// WHY the word alone: a message such as `/forked-repo is wrong` is a
/// message, not the command.
pub(super) fn fork_line(input: &str) -> Option<Option<String>> {
    let rest = input.strip_prefix("/fork")?;
    if rest.is_empty() {
        return Some(None);
    }
    if !rest.starts_with(char::is_whitespace) {
        return None;
    }
    let prompt = rest.trim();
    Some((!prompt.is_empty()).then(|| prompt.to_owned()))
}

/// The fork's title from its prompt: the prompt's first line, cut as a
/// session's derived title is.
pub(super) fn title_of(prompt: &str) -> String {
    let line = prompt.trim().lines().next().unwrap_or_default().trim();
    let mut title: String = line.chars().take(TITLE_CHARS).collect();
    if line.chars().count() > TITLE_CHARS {
        title.push('…');
    }
    title
}

/// The line `chat --resume` prints once the daemon made the fork.
pub(super) fn forked_line(left: &str, fork: &str) -> String {
    format!(
        "Forked: this chat goes on in session {fork}. Session {left} stays as it was \
         (koteli-cli chat --resume {left})."
    )
}

/// The line the in-process chat prints once it forked.
///
/// WHY this short: one row of an 80-column terminal.
pub(super) const FORKED_IN_PROCESS: &str =
    "Forked: this chat goes on in a copy; the conversation before it is unchanged.";

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fork_is_the_word_with_or_without_a_prompt() {
        assert_eq!(fork_line("/fork"), Some(None));
        assert_eq!(fork_line("/fork   "), Some(None));
        assert_eq!(
            fork_line("/fork try it with a map"),
            Some(Some("try it with a map".to_owned()))
        );
        assert_eq!(fork_line("/forked-repo is wrong"), None);
        assert_eq!(fork_line("fork it"), None);
        assert_eq!(fork_line("/memory"), None);
    }

    #[test]
    fn the_in_process_line_fits_one_row_of_a_small_terminal() {
        assert!(
            FORKED_IN_PROCESS.chars().count() < 80,
            "{FORKED_IN_PROCESS}"
        );
    }

    #[test]
    fn a_forks_title_is_its_prompts_first_line_cut_short() {
        assert_eq!(title_of("  add --max\nand more  "), "add --max");
        let long = "a".repeat(90);
        assert_eq!(title_of(&long), format!("{}…", "a".repeat(80)));
    }
}
