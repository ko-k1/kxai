//! Shared line-window rendering for file-reading tools.
//!
//! `read_file` tools expose `offset`/`limit` so agents can page through large
//! files. Both the workspace-backed and repository-backed tools render the
//! window identically so model-facing output never depends on which adapter
//! served the call.

/// Lines returned when the caller omits `limit`.
pub const DEFAULT_LINE_LIMIT: usize = 200;
/// Upper bound on `limit`, regardless of what the caller asks for.
pub const MAX_LINE_LIMIT: usize = 2000;

/// A validated 1-indexed line range.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LineWindow {
    offset: usize,
    limit: usize,
}

impl LineWindow {
    /// Build a window from optional tool arguments, applying defaults and bounds.
    pub fn new(offset: Option<u64>, limit: Option<u64>) -> Self {
        let offset = offset.unwrap_or(1).max(1) as usize;
        let limit = limit
            .unwrap_or(DEFAULT_LINE_LIMIT as u64)
            .clamp(1, MAX_LINE_LIMIT as u64) as usize;
        Self { offset, limit }
    }

    pub fn offset(&self) -> usize {
        self.offset
    }

    pub fn limit(&self) -> usize {
        self.limit
    }

    /// Render the selected lines, appending a paging footer when the window
    /// does not cover the whole file.
    pub fn render(&self, content: &str) -> String {
        let lines: Vec<&str> = content.lines().collect();
        let total = lines.len();
        let start = (self.offset - 1).min(total);
        let end = start.saturating_add(self.limit).min(total);
        let display = lines[start..end].join("\n");

        if start == total && total > 0 {
            return format!(
                "(offset {} is past the end of the file; {total} lines total)",
                self.offset
            );
        }

        let mut footer = String::new();
        if start > 0 || end < total {
            footer.push_str(&format!("\n(lines {}–{end} of {total} total)", start + 1));
        }
        if end < total {
            footer.push_str(&format!("\n(use offset={} to read more)", end + 1));
        }
        format!("{display}{footer}")
    }
}

/// The line to read on from when `rendered` (a [`LineWindow::render`]
/// output) stopped before the end of the file.
///
/// WHY from the footer [`split_footer`] finds: only the footer this module
/// wrote names the offset, never a file line that looks like it.
pub fn next_offset(rendered: &str) -> Option<usize> {
    split_footer(rendered)
        .1?
        .lines()
        .find_map(|line| {
            line.strip_prefix("(use offset=")?
                .strip_suffix(" to read more)")
        })?
        .parse()
        .ok()
}

/// Split output rendered by [`LineWindow::render`] into the file content and
/// its paging footer.
///
/// Consumers that display the content — with line numbers, say — must not
/// treat the footer as lines of the file. Only the exact footer shapes this
/// module emits are recognised, and only at the end of the output, so a file
/// line that merely starts with `(` stays content.
pub fn split_footer(rendered: &str) -> (&str, Option<&str>) {
    if is_past_end_line(rendered) {
        return ("", Some(rendered));
    }

    let mut footer_start = rendered.len();
    let mut rest = rendered;
    let mut expect_range = false;
    // Walk back over at most the two footer lines, last first.
    for _ in 0..2 {
        let Some(newline) = rest.rfind('\n') else {
            break;
        };
        let line = &rest[newline + 1..];
        let is_more = is_read_more_line(line);
        let is_range = is_range_line(line);
        if is_range {
            footer_start = newline;
            break;
        }
        if !is_more || expect_range {
            return (rendered, None);
        }
        // A "read more" line is only a footer when a range line precedes it.
        expect_range = true;
        rest = &rest[..newline];
    }
    if footer_start == rendered.len() {
        return (rendered, None);
    }
    (
        &rendered[..footer_start],
        Some(&rendered[footer_start + 1..]),
    )
}

fn is_number(text: &str) -> bool {
    !text.is_empty() && text.bytes().all(|byte| byte.is_ascii_digit())
}

/// `(lines A–B of T total)`
fn is_range_line(line: &str) -> bool {
    line.strip_prefix("(lines ")
        .and_then(|inner| inner.strip_suffix(" total)"))
        .and_then(|inner| inner.split_once(" of "))
        .and_then(|(range, total)| range.split_once('–').map(|(a, b)| [a, b, total]))
        .is_some_and(|numbers| numbers.iter().all(|number| is_number(number)))
}

/// `(use offset=N to read more)`
fn is_read_more_line(line: &str) -> bool {
    line.strip_prefix("(use offset=")
        .and_then(|inner| inner.strip_suffix(" to read more)"))
        .is_some_and(is_number)
}

/// `(offset N is past the end of the file; T lines total)`
fn is_past_end_line(line: &str) -> bool {
    line.strip_prefix("(offset ")
        .and_then(|inner| inner.strip_suffix(" lines total)"))
        .and_then(|inner| inner.split_once(" is past the end of the file; "))
        .is_some_and(|(offset, total)| is_number(offset) && is_number(total))
}

impl Default for LineWindow {
    fn default() -> Self {
        Self::new(None, None)
    }
}

#[cfg(test)]
mod next_offset_tests {
    use super::*;

    #[test]
    fn a_cut_window_names_the_line_to_read_on_from() {
        let content: String = (1..=5).map(|n| format!("line {n}\n")).collect();
        let rendered = LineWindow::new(None, Some(2)).render(&content);
        assert_eq!(next_offset(&rendered), Some(3));
        assert_eq!(
            next_offset(&LineWindow::new(Some(4), None).render(&content)),
            None
        );
        assert_eq!(
            next_offset(&LineWindow::new(None, None).render(&content)),
            None
        );
        // WHY: a file line that looks like the footer is content.
        assert_eq!(next_offset("(use offset=9 to read more)\nlast line"), None);
    }
}

#[cfg(test)]
mod tests {
    use super::{DEFAULT_LINE_LIMIT, LineWindow, MAX_LINE_LIMIT, split_footer};

    #[test]
    fn defaults_to_first_page_when_arguments_are_missing() {
        let window = LineWindow::new(None, None);

        assert_eq!(window.offset(), 1);
        assert_eq!(window.limit(), DEFAULT_LINE_LIMIT);
    }

    #[test]
    fn clamps_out_of_range_arguments() {
        let window = LineWindow::new(Some(0), Some(99_999));

        assert_eq!(window.offset(), 1);
        assert_eq!(window.limit(), MAX_LINE_LIMIT);
        assert_eq!(LineWindow::new(None, Some(0)).limit(), 1);
    }

    #[test]
    fn renders_whole_file_without_footer() {
        let rendered = LineWindow::new(None, None).render("a\nb\nc");

        assert_eq!(rendered, "a\nb\nc");
    }

    #[test]
    fn renders_window_with_paging_footer() {
        let rendered = LineWindow::new(Some(2), Some(2)).render("a\nb\nc\nd\ne");

        assert!(rendered.starts_with("b\nc"));
        assert!(rendered.contains("lines 2–3 of 5 total"));
        assert!(rendered.contains("offset=4"));
    }

    #[test]
    fn split_footer_round_trips_every_rendered_shape() {
        let content = "a\nb\nc\nd\ne";

        let whole = LineWindow::new(None, None).render(content);
        let middle = LineWindow::new(Some(2), Some(2)).render(content);
        let last = LineWindow::new(Some(4), Some(10)).render(content);
        let past = LineWindow::new(Some(99), None).render(content);
        let single = LineWindow::new(Some(3), Some(1)).render(content);

        assert_eq!(split_footer(&whole), (content, None));
        assert_eq!(
            split_footer(&middle),
            (
                "b\nc",
                Some("(lines 2–3 of 5 total)\n(use offset=4 to read more)")
            )
        );
        assert_eq!(
            split_footer(&last),
            ("d\ne", Some("(lines 4–5 of 5 total)"))
        );
        assert_eq!(split_footer(&single).0, "c");
        assert_eq!(split_footer(&past).0, "");
        assert!(split_footer(&past).1.unwrap().contains("past the end"));
    }

    #[test]
    fn split_footer_keeps_trailing_blank_file_lines_as_content() {
        let rendered = LineWindow::new(Some(1), Some(2)).render("a\n\nc");

        assert_eq!(split_footer(&rendered).0, "a\n");
    }

    #[test]
    fn split_footer_leaves_parenthesised_file_lines_alone() {
        let lisp = "(defun f (x)\n  (* x x))\n(lines of prose)";

        assert_eq!(split_footer(lisp), (lisp, None));
        let lookalike = "notes\n(lines changed in total)";
        assert_eq!(split_footer(lookalike), (lookalike, None));
        let near_miss = "(offset x is past the end of the file; 2 lines total)";
        assert_eq!(split_footer(near_miss), (near_miss, None));
        assert_eq!(split_footer("x\n(use offset=3 to read more)").1, None);
        assert_eq!(split_footer(""), ("", None));
    }

    #[test]
    fn reports_when_offset_is_past_end_of_file() {
        let rendered = LineWindow::new(Some(10), None).render("a\nb");

        assert!(rendered.contains("past the end of the file"));
        assert!(rendered.contains("2 lines total"));
    }
}
