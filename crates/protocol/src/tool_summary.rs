//! The one-line summary a client shows beside a finished tool call: `3
//! matches`, `212 lines`, `exit 2 · 14 lines`.
//!
//! WHY here: `koteli-cli` and the TUI both fold a tool's output into one
//! line, and like the sentences in [`crate::wording`] they must word it
//! alike. The tool's output is display text, so these read its shape and
//! never its meaning.

/// Longest summary taken from a tool's own words, in characters.
pub const TOOL_SUMMARY_MAX_CHARS: usize = 60;

/// `1 match`, `3 matches`.
pub fn count_summary(count: usize, one: &str, many: &str) -> String {
    format!("{count} {}", if count == 1 { one } else { many })
}

/// What a tool that succeeded returned, in a few words.
pub fn tool_success_summary(name: &str, output: &str) -> String {
    let non_empty = || {
        output
            .lines()
            .filter(|line| !line.trim().is_empty())
            .count()
    };
    match name {
        // The paging footer describes the file; it is not lines of it.
        "read_file" => count_summary(
            koteli_shared::text_window::split_footer(output)
                .0
                .lines()
                .count(),
            "line",
            "lines",
        ),
        // WHY the headline first: a files result lists files, not lines,
        // and says its count there (I-103 S3); a result with no headline,
        // kept from before I-099, is counted by its lines.
        "grep_code" => count_summary(
            first_line(output)
                .and_then(grep_headline_count)
                .unwrap_or_else(|| {
                    output
                        .lines()
                        .filter(|line| is_grep_match_line(line))
                        .count()
                }),
            "match",
            "matches",
        ),
        "search_files" => count_summary(
            output
                .lines()
                .filter(|line| !is_search_note_line(line.trim()))
                .count(),
            "match",
            "matches",
        ),
        "bash" | "run_command" => command_output_summary(output),
        "run_coding_task" => truncate_summary(
            coding_task_outcome(first_line(output).unwrap_or_default()),
            TOOL_SUMMARY_MAX_CHARS,
        ),
        // The first line already says what was found: "2 definitions of `x`".
        "find_symbol" | "find_references" => truncate_summary(
            first_line(output).unwrap_or_default().trim_end_matches(':'),
            TOOL_SUMMARY_MAX_CHARS,
        ),
        "call_graph" => call_graph_summary(output),
        "module_graph" => count_summary(
            output.lines().filter(|line| line.starts_with("- ")).count(),
            "module",
            "modules",
        ),
        _ => count_summary(non_empty(), "line", "lines"),
    }
}

/// Why a tool failed, in a few words: the first line of its error. `None`
/// when the error has no text.
pub fn tool_failure_summary(name: &str, output: &str) -> Option<String> {
    let first = first_line(output)?;
    let first = match name {
        "run_coding_task" => coding_task_outcome(first),
        _ => first,
    };
    Some(truncate_summary(first, TOOL_SUMMARY_MAX_CHARS))
}

/// A `bash` or `run_command` result's exit code, when its output names one:
/// `none, ` and what killed it for a command that was killed.
pub fn command_exit_code(output: &str) -> Option<&str> {
    output
        .lines()
        .find_map(|line| line.strip_prefix("exit code:"))
        .map(str::trim)
}

/// Whether a `search_files` output line is a note about the search rather
/// than a path it found.
pub fn is_search_note_line(trimmed: &str) -> bool {
    trimmed.is_empty()
        || trimmed.starts_with("No ")
        || trimmed.starts_with("...")
        || trimmed.contains(" matches for ")
}

/// Whether a `grep_code` output line is a match, `<path>:<line>: <text>`,
/// rather than the result's first line or a note about the search.
///
/// WHY by shape: the first line ("3 matches; searched all 40 files:") and
/// the notes ("1 file not searched: binary.") are words about the search,
/// and counting them made "No matches" fold to "1 match".
/// The count a `grep_code` headline opens with: `No matches`, `1 match`,
/// or `<n> matches`; `None` for any other line.
fn grep_headline_count(line: &str) -> Option<usize> {
    if line.starts_with("No matches") {
        return Some(0);
    }
    let (count, rest) = line.split_once(' ')?;
    let count = count.parse().ok()?;
    (rest.starts_with("match,")
        || rest.starts_with("match;")
        || rest.starts_with("match in ")
        || rest.starts_with("matches"))
    .then_some(count)
}

fn is_grep_match_line(line: &str) -> bool {
    line.match_indices(':').any(|(colon, _)| {
        let rest = &line[colon + 1..];
        let digits = rest.bytes().take_while(u8::is_ascii_digit).count();
        digits > 0 && rest[digits..].starts_with(':')
    })
}

fn first_line(output: &str) -> Option<&str> {
    output.lines().map(str::trim).find(|line| !line.is_empty())
}

/// The outcome in a `run_coding_task` headline, without its
/// `Coding task <id> ` lead: the row already names the task.
fn coding_task_outcome(headline: &str) -> &str {
    headline
        .strip_prefix("Coding task ")
        .and_then(|rest| rest.split_once(' '))
        .map_or(headline, |(_, outcome)| outcome)
}

fn command_output_summary(output: &str) -> String {
    let rows = output
        .lines()
        .filter(|line| {
            !line.starts_with("exit code:")
                && *line != "stdout:"
                && *line != "stderr:"
                && !line.trim().is_empty()
        })
        .count();
    let rows = count_summary(rows, "line", "lines");
    match command_exit_code(output) {
        None | Some("0") => rows,
        Some(code) => match code.strip_prefix("none, ") {
            Some(killed) => format!("{killed} · {rows}"),
            None => format!("exit {code} · {rows}"),
        },
    }
}

/// The edges a call graph lists (`- ` lines), noting any calls it summed
/// up by method name (`+ ` lines) instead of listing.
fn call_graph_summary(output: &str) -> String {
    let lines = || output.lines().map(str::trim_start);
    let listed = count_summary(
        lines().filter(|line| line.starts_with("- ")).count(),
        "edge",
        "edges",
    );
    if lines().any(|line| line.starts_with("+ ")) {
        format!("{listed}, more by name only")
    } else {
        listed
    }
}

fn truncate_summary(text: &str, max_chars: usize) -> String {
    if text.chars().count() <= max_chars {
        return text.to_string();
    }
    let kept = text
        .chars()
        .take(max_chars.saturating_sub(1))
        .collect::<String>();
    format!("{}…", kept.trim_end())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The table of what each tool's result folds to.
    #[test]
    fn each_tool_result_folds_to_its_own_few_words() {
        let cases = [
            ("read_file", "fn a() {}\nfn b() {}\n", "2 lines"),
            ("grep_code", "src/a.rs:1: x\n\nsrc/b.rs:9: x\n", "2 matches"),
            // I-103 S3: the files output counts matches in its headline.
            (
                "grep_code",
                "3 matches in 2 files; searched all 3 files:\nsrc/a.rs: 2 matches\nsrc/c.rs: 1 match",
                "3 matches",
            ),
            (
                "grep_code",
                "1 match in 1 file, stopped at max_results, so more may follow; searched 1 of 2 files, 1 not reached. Narrow path_glob or the pattern to see the rest:\nsrc/a.rs: 1 match",
                "1 match",
            ),
            (
                "grep_code",
                "No matches; searched all 150 files.",
                "0 matches",
            ),
            (
                "grep_code",
                "2 matches; searched 2 of 3 files:\nsrc/a.rs:1: x\nsrc/b.rs:9: x\n1 file not searched: binary.",
                "2 matches",
            ),
            (
                "grep_code",
                "1 match, stopped at max_results, so more may follow; searched all 1 file. Narrow path_glob or the pattern to see the rest:\nsrc/a.rs:12: x",
                "1 match",
            ),
            (
                "search_files",
                "src/a.rs\nsrc/b.rs\n... 3 more\n",
                "2 matches",
            ),
            ("bash", "exit code: 0\nstdout:\nok\n", "1 line"),
            (
                "bash",
                "exit code: 101\nstdout:\na\nstderr:\nb\n",
                "exit 101 · 2 lines",
            ),
            (
                "bash",
                "exit code: none, killed by a signal: Terminated\n\nstdout:\nhi",
                "killed by a signal: Terminated · 1 line",
            ),
            (
                "run_coding_task",
                "Coding task t-1 merged: its change is applied.\nTargets: a.rs",
                "merged: its change is applied.",
            ),
            (
                "find_references",
                "7 references to `send`:\nsrc/a.rs:3",
                "7 references to `send`",
            ),
            (
                "call_graph",
                "Callers of x:\n- a\n  + b\n",
                "1 edge, more by name only",
            ),
            ("module_graph", "deps:\n- a\n- b\n", "2 modules"),
            ("web_fetch", "one\n\ntwo\n", "2 lines"),
        ];
        for (name, output, expected) in cases {
            assert_eq!(tool_success_summary(name, output), expected, "{name}");
        }
    }

    #[test]
    fn a_failure_folds_to_the_first_line_of_its_error() {
        assert_eq!(
            tool_failure_summary("read_file", "\n  no such file: a.rs\nmore"),
            Some("no such file: a.rs".into())
        );
        assert_eq!(
            tool_failure_summary("run_coding_task", "Coding task t-2 failed: tests broke"),
            Some("failed: tests broke".into())
        );
        assert_eq!(tool_failure_summary("bash", " \n"), None);
    }

    #[test]
    fn long_words_are_cut_with_an_ellipsis_on_a_character_boundary() {
        let long = format!("{}:", "あ".repeat(TOOL_SUMMARY_MAX_CHARS + 5));

        let shown = tool_success_summary("find_symbol", &long);

        assert_eq!(shown.chars().count(), TOOL_SUMMARY_MAX_CHARS);
        assert!(shown.ends_with('…'), "{shown}");
    }

    #[test]
    fn only_a_named_exit_code_is_read_from_a_command_result() {
        assert_eq!(command_exit_code("exit code: 2\nstdout:\n"), Some("2"));
        assert_eq!(command_exit_code("the exit code: 2 was printed"), None);
        // The tool writes its own code first; a later one is the command's stdout.
        assert_eq!(
            tool_success_summary("bash", "exit code: 3\nstdout:\nexit code: 0\n"),
            "exit 3 · 0 lines"
        );
    }
}
