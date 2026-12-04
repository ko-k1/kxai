//! A finished tool call's output: the one-line summary beside its heading
//! and the folded body drawn for commands, searches, and plain results.

use ratatui::{
    style::{Color, Modifier, Style},
    text::{Line, Span},
};

use crate::markdown;
use crate::model::chat::ToolActionState;
use crate::theme::*;
use crate::view::chat::{messages::render_labeled_plain_entry, wrap_line_raw};

use super::heading::path_span;
use super::{ParsedToolCall, ToolPart};

const TOOL_SUMMARY_MAX_CHARS: usize = 60;

/// The finished tool result: its rendered body plus the one-line heading summary.
pub(super) struct ToolOutput {
    pub(super) parts: Vec<ToolPart>,
    pub(super) summary: Option<String>,
    /// Display rows a folded command block left behind its preview.
    pub(super) hidden_rows: usize,
}

pub(super) fn build_tool_output(
    parsed: &ParsedToolCall<'_>,
    action: Option<&ToolActionState>,
    avail: usize,
    render: bool,
    expanded: bool,
) -> Option<ToolOutput> {
    let ToolActionState::Finished {
        succeeded, output, ..
    } = action?
    else {
        return None;
    };
    if output.is_empty() {
        return None;
    }

    let clean = markdown::strip_terminal_controls(output);
    let mut hidden_rows = 0;
    let (part, summary) = if *succeeded {
        let part = render.then(|| {
            let (part, hidden) = success_output_part(parsed, &clean, avail, expanded);
            hidden_rows = hidden;
            part
        });
        (part, success_output_summary(parsed, &clean))
    } else if matches!(parsed.name, "bash" | "run_command") {
        let part = render.then(|| {
            let preview = if expanded {
                CommandPreview::All
            } else {
                CommandPreview::LiveTail
            };
            let (layout, hidden) =
                command_output_block(command_display_lines(&clean), avail, preview, theme().error);
            hidden_rows = hidden;
            ToolPart::Command(layout)
        });
        (part, failure_output_summary(parsed, &clean))
    } else {
        (
            render.then(|| {
                ToolPart::Lines(render_labeled_plain_entry(
                    "error",
                    theme().error,
                    &clean,
                    avail,
                ))
            }),
            failure_output_summary(parsed, &clean),
        )
    };
    Some(ToolOutput {
        parts: part.into_iter().collect(),
        summary,
        hidden_rows,
    })
}

/// One-line description of the hidden tool result, shown in the heading.
fn success_output_summary(parsed: &ParsedToolCall<'_>, output: &str) -> Option<String> {
    let non_empty = || {
        output
            .lines()
            .filter(|line| !line.trim().is_empty())
            .count()
    };
    let summary = match parsed.name {
        // The paging footer describes the file; it is not lines of it.
        "read_file" => count_summary(
            koteli_shared::text_window::split_footer(output)
                .0
                .lines()
                .count(),
            "line",
            "lines",
        ),
        "grep_code" => count_summary(non_empty(), "match", "matches"),
        "search_files" => count_summary(parse_search_file_paths(output).len(), "match", "matches"),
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
    };
    Some(summary)
}

fn failure_output_summary(parsed: &ParsedToolCall<'_>, output: &str) -> Option<String> {
    let first = first_line(output)?;
    let first = match parsed.name {
        "run_coding_task" => coding_task_outcome(first),
        _ => first,
    };
    Some(truncate_summary(first, TOOL_SUMMARY_MAX_CHARS))
}

fn first_line(output: &str) -> Option<&str> {
    output.lines().map(str::trim).find(|line| !line.is_empty())
}

/// The outcome in a `run_coding_task` headline, without its
/// `Coding task <id> ` lead: the heading already names the task.
fn coding_task_outcome(headline: &str) -> &str {
    headline
        .strip_prefix("Coding task ")
        .and_then(|rest| rest.split_once(' '))
        .map_or(headline, |(_, outcome)| outcome)
}

fn command_output_summary(output: &str) -> String {
    let mut exit_code = None;
    let mut rows = 0usize;
    for line in output.lines() {
        if let Some(code) = line.strip_prefix("exit code:") {
            exit_code = Some(code.trim().to_string());
        } else if line == "stdout:" || line == "stderr:" || line.trim().is_empty() {
            continue;
        } else {
            rows += 1;
        }
    }
    let rows = count_summary(rows, "line", "lines");
    match exit_code {
        Some(code) if code != "0" => format!("exit {code} · {rows}"),
        _ => rows,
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

pub(super) fn count_summary(count: usize, one: &str, many: &str) -> String {
    format!("{count} {}", if count == 1 { one } else { many })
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

fn success_output_part(
    parsed: &ParsedToolCall<'_>,
    output: &str,
    avail: usize,
    expanded: bool,
) -> (ToolPart, usize) {
    match parsed.name {
        "read_file" => {
            let path = parsed
                .args
                .as_ref()
                .and_then(|args| args.get("path"))
                .and_then(|path| path.as_str())
                .unwrap_or("");
            let start_line = parsed
                .args
                .as_ref()
                .and_then(|args| args.get("offset"))
                .and_then(|offset| offset.as_u64())
                .and_then(|offset| usize::try_from(offset).ok())
                .unwrap_or(1)
                .max(1);
            (
                ToolPart::GutterCode {
                    label: path.to_string(),
                    text: output.to_string(),
                    start_line,
                },
                0,
            )
        }
        "bash" | "run_command" => {
            let preview = if expanded {
                CommandPreview::All
            } else {
                CommandPreview::LiveTail
            };
            let (layout, hidden) = command_output_block(
                command_display_lines(output),
                avail,
                preview,
                command_accent(output),
            );
            (ToolPart::Command(layout), hidden)
        }
        "grep_code" => (ToolPart::Lines(render_grep_output(output, avail)), 0),
        "search_files" => (ToolPart::Lines(render_file_search_output(output, avail)), 0),
        "write_file" | "edit_file" => (
            ToolPart::Lines(render_semantic_plain_output(output, avail)),
            0,
        ),
        _ => (
            match serde_json::from_str::<serde_json::Value>(output) {
                Ok(json) => ToolPart::Code {
                    label: "json".to_string(),
                    text: serde_json::to_string_pretty(&json)
                        .unwrap_or_else(|_| output.to_string()),
                },
                Err(_) => ToolPart::Markdown(output.to_string()),
            },
            0,
        ),
    }
}

/// How much of a command block an excerpt shows.
#[derive(Clone, Copy)]
pub(super) enum CommandPreview {
    /// The newest rows: while the command runs and once it settles.
    LiveTail,
    /// Every row, when expanded.
    All,
}

/// Display rows in a folded command preview.
const COMMAND_PREVIEW_ROWS: usize = 4;

/// A command's output, split from the tool frame and styled for display.
fn command_display_lines(output: &str) -> Vec<Line<'static>> {
    enum Stream {
        Stdout,
        Stderr,
    }

    let mut stdout = Vec::new();
    let mut stderr = Vec::new();
    let mut stream = None;
    for line in output.lines() {
        if line.starts_with("exit code:") {
            stream = None;
        } else if line == "stdout:" {
            stream = Some(Stream::Stdout);
        } else if line == "stderr:" {
            stream = Some(Stream::Stderr);
        } else if line.is_empty() && stream.is_none() {
            continue;
        } else {
            match stream {
                Some(Stream::Stdout) => stdout.push(line),
                Some(Stream::Stderr) => stderr.push(line),
                None => stdout.push(line),
            }
        }
    }
    while stdout.last() == Some(&"") {
        stdout.pop();
    }
    while stderr.last() == Some(&"") {
        stderr.pop();
    }

    let mut lines = Vec::new();
    for raw in stdout {
        lines.push(Line::from(semantic_url_spans(
            raw,
            Style::default().fg(theme().text),
        )));
    }
    for raw in stderr {
        lines.push(Line::from(semantic_url_spans(
            raw,
            Style::default().fg(theme().error),
        )));
    }
    lines
}

/// A running command's raw tail, sanitized like the finished result so live
/// ANSI escapes and in-place `\r` progress updates cannot garble the block.
pub(super) fn command_live_lines(output: &str) -> Vec<Line<'static>> {
    markdown::strip_terminal_controls(output)
        .lines()
        .map(|line| Line::from(semantic_url_spans(line, Style::default().fg(theme().text))))
        .collect()
}

/// Red once the command's own frame says a nonzero exit.
fn command_accent(output: &str) -> Color {
    let failed = output
        .lines()
        .find_map(|line| line.strip_prefix("exit code:"))
        .is_some_and(|code| code.trim() != "0");
    if failed {
        theme().error
    } else {
        theme().success
    }
}

/// Lay out command output on a bordered block and choose its excerpt.
///
/// Returns the layout and how many display rows the excerpt hides.
pub(super) fn command_output_block(
    lines: Vec<Line<'static>>,
    avail: usize,
    preview: CommandPreview,
    accent: Color,
) -> (crate::render::BlockLayout, usize) {
    use crate::render::{BlockLayout, Cell, push_grapheme};
    use unicode_segmentation::UnicodeSegmentation;

    let bar_width = usize::from(avail >= 2) * 2;
    let content_width = avail.saturating_sub(bar_width).max(1);
    // WHY: a command's output is code too, so it shares a fenced code block's
    // background while keeping its own success/error accent bar.
    let background = theme().code_bg;
    let bg = Style::default().bg(background);
    let bar_style = bg.fg(accent);

    // Wrap first so the hidden-row count is exact, then materialize cells only
    // for the rows this preview shows. A 64 KiB tail re-rendered every 200 ms
    // must not turn every discarded row into graphemes and `Cell`s.
    let mut wrapped_rows: Vec<Line<'static>> = Vec::new();
    for line in lines {
        wrapped_rows.extend(wrap_line_raw(&line, content_width));
    }

    let total = wrapped_rows.len();
    let start = match preview {
        CommandPreview::All => 0,
        CommandPreview::LiveTail => total.saturating_sub(COMMAND_PREVIEW_ROWS),
    };
    let end = match preview {
        CommandPreview::All => total,
        CommandPreview::LiveTail => start.saturating_add(COMMAND_PREVIEW_ROWS).min(total),
    };
    // Count what the preview would hide, not what this excerpt hides: an
    // expanded block still needs its `show less` row.
    let hidden = total.saturating_sub(COMMAND_PREVIEW_ROWS);
    let mut projection = String::new();
    let mut framed = Vec::with_capacity(end.saturating_sub(start));
    for wrapped in wrapped_rows.into_iter().take(end).skip(start) {
        let mut cells = Vec::new();
        let mut text = String::new();
        for span in &wrapped.spans {
            for grapheme in span.content.graphemes(true) {
                let cell_start = text.len();
                text.push_str(grapheme);
                push_grapheme(
                    &mut cells,
                    grapheme,
                    span.style.bg(background),
                    cell_start..text.len(),
                    crate::render::active_profile(),
                );
            }
        }
        let offset = projection.len();
        for cell in &mut cells {
            if let Some(range) = &mut cell.text {
                range.start += offset;
                range.end += offset;
            }
        }
        projection.push_str(&text);
        projection.push('\n');
        if bar_width > 0 {
            let mut row = vec![Cell::chrome("▌ ", bar_style)];
            let used = cells.iter().map(|cell| cell.width).sum::<usize>() + bar_width;
            row.extend(cells);
            if avail > used {
                row.push(Cell::fill(avail - used, bg));
            }
            framed.push(row);
        } else {
            let used = cells.iter().map(|cell| cell.width).sum::<usize>();
            if avail > used {
                cells.push(Cell::fill(avail - used, bg));
            }
            framed.push(cells);
        }
    }
    (BlockLayout::from_rows(&framed, projection), hidden)
}

fn render_grep_output(output: &str, avail: usize) -> Vec<Line<'static>> {
    output
        .lines()
        .flat_map(|line| {
            let Some((path, line_number, source)) = split_search_match(line) else {
                return wrap_line_raw(
                    &Line::from(semantic_url_spans(
                        line,
                        Style::default().fg(theme().muted_light),
                    )),
                    avail.max(1),
                );
            };
            let mut spans = vec![
                path_span(path.trim_start()),
                Span::styled(":", Style::default().fg(theme().muted)),
                Span::styled(line_number.to_string(), Style::default().fg(theme().warn)),
                Span::styled(": ", Style::default().fg(theme().muted)),
            ];
            spans.extend(markdown::highlight_code_line_spans(
                source,
                Some(path),
                theme().background,
            ));
            wrap_line_raw(&Line::from(spans), avail.max(1))
        })
        .collect()
}

fn split_search_match(line: &str) -> Option<(&str, &str, &str)> {
    for (start, _) in line.match_indices(':') {
        let tail = &line[start + 1..];
        let Some(end) = tail.find(':') else {
            continue;
        };
        let number = &tail[..end];
        if !number.is_empty() && number.chars().all(|ch| ch.is_ascii_digit()) {
            return Some((&line[..start], number, tail[end + 1..].trim_start()));
        }
    }
    None
}

/// Directory/file tree built from `search_files` output paths.
#[derive(Default)]
struct FileTreeNode {
    children: std::collections::BTreeMap<String, FileTreeNode>,
}

impl FileTreeNode {
    fn is_blob(&self) -> bool {
        self.children.is_empty()
    }

    fn insert(&mut self, path: &str) {
        let mut node = self;
        for segment in path
            .split(['/', '\\'])
            .filter(|part| !part.is_empty() && *part != ".")
        {
            node = node.children.entry(segment.to_string()).or_default();
        }
    }
}

fn is_search_note_line(trimmed: &str) -> bool {
    trimmed.is_empty()
        || trimmed.starts_with("No ")
        || trimmed.starts_with("...")
        || trimmed.contains(" matches for ")
}

fn parse_search_file_paths(output: &str) -> Vec<String> {
    output
        .lines()
        .map(str::trim)
        .filter(|line| !is_search_note_line(line))
        .map(|line| line.to_string())
        .collect()
}

fn render_file_search_output(output: &str, avail: usize) -> Vec<Line<'static>> {
    let mut lines: Vec<Line<'static>> = output
        .lines()
        .filter(|line| is_search_note_line(line.trim()) && !line.trim().is_empty())
        .flat_map(|line| {
            wrap_line_raw(
                &Line::from(semantic_url_spans(
                    line.trim(),
                    Style::default().fg(theme().muted_light),
                )),
                avail.max(1),
            )
        })
        .collect();

    let mut root = FileTreeNode::default();
    for path in parse_search_file_paths(output) {
        root.insert(&path);
    }
    render_file_tree_node(&root, "", avail, &mut lines);
    lines
}

fn render_file_tree_node(
    node: &FileTreeNode,
    prefix: &str,
    avail: usize,
    lines: &mut Vec<Line<'static>>,
) {
    let mut entries: Vec<(&String, &FileTreeNode)> = node.children.iter().collect();
    entries.sort_by(|(left_name, left), (right_name, right)| {
        left.is_blob()
            .cmp(&right.is_blob())
            .then_with(|| left_name.cmp(right_name))
    });

    let last_idx = entries.len().saturating_sub(1);
    for (idx, (name, child)) in entries.into_iter().enumerate() {
        let is_last = idx == last_idx;
        let (branch, child_prefix) = if is_last {
            ("└─ ", "   ")
        } else {
            ("├─ ", "│  ")
        };

        // Collapse single-child directory chains (`a/ > b/ > c.rs` renders as `a/b/`).
        let mut label = name.clone();
        let mut node = child;
        while !node.is_blob() && node.children.len() == 1 {
            let (child_name, grandchild) = node
                .children
                .iter()
                .next()
                .expect("single-child directory has one entry");
            if grandchild.is_blob() {
                break;
            }
            label = format!("{label}/{child_name}");
            node = grandchild;
        }

        let name_span = if node.is_blob() {
            path_span(&label)
        } else {
            Span::styled(
                format!("{label}/"),
                Style::default()
                    .fg(theme().accent)
                    .add_modifier(Modifier::BOLD),
            )
        };
        let line = Line::from(vec![
            Span::styled(
                format!("{prefix}{branch}"),
                Style::default().fg(theme().muted),
            ),
            name_span,
        ]);
        lines.extend(wrap_line_raw(&line, avail.max(1)));

        if !node.is_blob() {
            render_file_tree_node(node, &format!("{prefix}{child_prefix}"), avail, lines);
        }
    }
}

fn render_semantic_plain_output(output: &str, avail: usize) -> Vec<Line<'static>> {
    output
        .lines()
        .flat_map(|line| {
            wrap_line_raw(
                &Line::from(semantic_url_spans(
                    line,
                    Style::default().fg(theme().muted_light),
                )),
                avail.max(1),
            )
        })
        .collect()
}

fn semantic_url_spans(text: &str, base_style: Style) -> Vec<Span<'static>> {
    text.split_inclusive(char::is_whitespace)
        .map(|part| {
            let token = part.trim_end_matches(char::is_whitespace);
            let style = if token.starts_with("https://") || token.starts_with("http://") {
                base_style
                    .fg(theme().link)
                    .add_modifier(Modifier::UNDERLINED)
            } else {
                base_style
            };
            Span::styled(part.to_string(), style)
        })
        .collect()
}
