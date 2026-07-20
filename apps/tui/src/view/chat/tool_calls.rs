use ratatui::{
    style::{Color, Style},
    text::{Line, Span},
};

use crate::markdown;
use crate::model::chat::{ChatModel, ToolActionState};
use crate::view::theme::*;

use super::{messages::render_labeled_plain_entry, pad_line_to_width};

const TOOL_DIFF_LINE_LIMIT: usize = 160;

#[derive(Debug)]
struct ParsedToolCall<'a> {
    name: &'a str,
    args_text: &'a str,
    args: Option<serde_json::Value>,
}

fn parse_tool_call_entry(text: &str) -> Option<ParsedToolCall<'_>> {
    let rest = text.strip_prefix('[')?;
    let end = rest.find(']')?;
    let name = rest[..end].trim();
    if name.is_empty() {
        return None;
    }
    let args_text = rest[end + 1..].trim_start();
    let args = serde_json::from_str(args_text).ok();
    Some(ParsedToolCall {
        name,
        args_text,
        args,
    })
}

pub(super) fn render_tool_call_entry(
    text: &str,
    avail: usize,
    action: Option<&ToolActionState>,
) -> Vec<Line<'static>> {
    let Some(parsed) = parse_tool_call_entry(text) else {
        return render_labeled_plain_entry("tool", theme().warn, text, avail);
    };

    if parsed.name == "write_file"
        && let Some(lines) = render_write_file_tool_call(&parsed, avail, action)
    {
        return lines;
    }

    render_generic_tool_call(&parsed, avail, action)
}

fn render_generic_tool_call(
    parsed: &ParsedToolCall<'_>,
    avail: usize,
    action: Option<&ToolActionState>,
) -> Vec<Line<'static>> {
    let mut lines = render_tool_heading(parsed.name, action, avail);
    let args_text = parsed.args_text.trim();
    if !args_text.is_empty() {
        lines.extend(render_schemed_code_block("json", args_text, avail));
    }
    lines
}

fn render_write_file_tool_call(
    parsed: &ParsedToolCall<'_>,
    avail: usize,
    action_state: Option<&ToolActionState>,
) -> Option<Vec<Line<'static>>> {
    let args = parsed.args.as_ref()?;
    let path = args.get("path").and_then(|value| value.as_str())?;
    let content = args.get("content").and_then(|value| value.as_str())?;
    let before = write_file_before_content(args, path);
    let is_modify = before.as_deref().is_some_and(|old| old != content);
    let action = if is_modify { "modify" } else { "create" };

    let mut lines = render_tool_heading(&format!("{action} file {path}"), action_state, avail);
    let diff_rows = if is_modify {
        build_modify_diff_rows(path, before.as_deref().unwrap_or_default(), content)
    } else {
        build_create_diff_rows(path, content)
    };
    lines.extend(render_write_file_diff_block(diff_rows, avail, Some(path)));
    Some(lines)
}

fn render_tool_heading(
    title: &str,
    action: Option<&ToolActionState>,
    avail: usize,
) -> Vec<Line<'static>> {
    let (label, color, elapsed) = match action {
        Some(ToolActionState::Running {
            started_at,
            animation,
            ..
        }) => (
            animation.current(),
            theme().warn,
            ChatModel::format_elapsed_short(started_at.elapsed()),
        ),
        Some(ToolActionState::Finished {
            duration,
            succeeded,
        }) => (
            if *succeeded { "✓" } else { "✗" },
            if *succeeded {
                theme().success
            } else {
                theme().error
            },
            ChatModel::format_elapsed(*duration),
        ),
        None => return render_labeled_plain_entry("tool", theme().warn, title, avail),
    };
    render_labeled_plain_entry(label, color, &format!("{title} · {elapsed}"), avail)
}

fn write_file_before_content(args: &serde_json::Value, path: &str) -> Option<String> {
    for key in [
        "old_content",
        "previous_content",
        "original_content",
        "before",
        "before_content",
    ] {
        if let Some(value) = args.get(key).and_then(|value| value.as_str()) {
            return Some(value.to_string());
        }
    }

    std::fs::read_to_string(path).ok()
}

fn render_schemed_code_block(label: &str, text: &str, avail: usize) -> Vec<Line<'static>> {
    let fence = code_fence_for(text);
    let source = if label.trim().is_empty() {
        format!("{fence}\n{text}\n{fence}")
    } else {
        format!("{fence}{}\n{text}\n{fence}", label.trim())
    };
    markdown::render_markdown(
        &source,
        markdown::MarkdownRenderOptions {
            max_width: Some(avail),
            mode: markdown::MarkdownRenderMode::Final,
        },
    )
}

fn code_fence_for(text: &str) -> String {
    let mut current = 0usize;
    let mut longest = 0usize;
    for ch in text.chars() {
        if ch == '`' {
            current += 1;
            longest = longest.max(current);
        } else {
            current = 0;
        }
    }
    "`".repeat(longest.saturating_add(1).max(3))
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum ToolDiffRow {
    Context(String),
    Added {
        line: Option<usize>,
        text: String,
    },
    Removed {
        line: Option<usize>,
        text: String,
    },
    Changed {
        removed_line: Option<usize>,
        added_line: Option<usize>,
        removed: String,
        added: String,
    },
}

fn render_write_file_diff_block(
    rows: Vec<ToolDiffRow>,
    avail: usize,
    syntax_hint: Option<&str>,
) -> Vec<Line<'static>> {
    let width = avail.max(1);
    render_tool_diff_code_block(limit_tool_diff_rows(rows), width, syntax_hint)
}

fn build_create_diff_rows(path: &str, content: &str) -> Vec<ToolDiffRow> {
    let mut rows = vec![ToolDiffRow::Added {
        line: None,
        text: format!("+++ {path}"),
    }];
    if content.is_empty() {
        rows.push(ToolDiffRow::Added {
            line: Some(1),
            text: "+".to_string(),
        });
    } else {
        rows.extend(
            content
                .lines()
                .enumerate()
                .map(|(idx, line)| ToolDiffRow::Added {
                    line: Some(idx + 1),
                    text: format!("+{line}"),
                }),
        );
    }
    rows
}

fn build_modify_diff_rows(path: &str, before: &str, after: &str) -> Vec<ToolDiffRow> {
    let mut rows = vec![
        ToolDiffRow::Removed {
            line: None,
            text: format!("--- {path}"),
        },
        ToolDiffRow::Added {
            line: None,
            text: format!("+++ {path}"),
        },
    ];
    rows.extend(build_line_diff_rows(before, after));
    if rows.len() == 2 {
        rows.push(ToolDiffRow::Context(" no changes".to_string()));
    }
    rows
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum DiffOp {
    Equal(String),
    Removed(String),
    Added(String),
}

fn build_line_diff_rows(before: &str, after: &str) -> Vec<ToolDiffRow> {
    let before_lines: Vec<&str> = before.lines().collect();
    let after_lines: Vec<&str> = after.lines().collect();
    let ops = if before_lines.len().saturating_mul(after_lines.len()) <= 40_000 {
        lcs_diff_ops(&before_lines, &after_lines)
    } else {
        index_diff_ops(&before_lines, &after_lines)
    };

    let mut rows = Vec::new();
    let mut idx = 0;
    let mut old_line = 1;
    let mut new_line = 1;
    while idx < ops.len() {
        match &ops[idx] {
            DiffOp::Equal(line) => {
                rows.push(ToolDiffRow::Context(format!(" {line}")));
                old_line += 1;
                new_line += 1;
                idx += 1;
            }
            DiffOp::Removed(_) | DiffOp::Added(_) => {
                let mut removed = Vec::new();
                let mut added = Vec::new();
                while idx < ops.len() {
                    match &ops[idx] {
                        DiffOp::Removed(line) => {
                            removed.push((old_line, line.clone()));
                            old_line += 1;
                        }
                        DiffOp::Added(line) => {
                            added.push((new_line, line.clone()));
                            new_line += 1;
                        }
                        DiffOp::Equal(_) => break,
                    }
                    idx += 1;
                }
                push_change_rows(&mut rows, &removed, &added);
            }
        }
    }

    rows
}

fn lcs_diff_ops(before: &[&str], after: &[&str]) -> Vec<DiffOp> {
    let cols = after.len() + 1;
    let mut dp = vec![0usize; (before.len() + 1) * cols];
    let pos = |i: usize, j: usize| i * cols + j;

    for i in (0..before.len()).rev() {
        for j in (0..after.len()).rev() {
            dp[pos(i, j)] = if before[i] == after[j] {
                dp[pos(i + 1, j + 1)] + 1
            } else {
                dp[pos(i + 1, j)].max(dp[pos(i, j + 1)])
            };
        }
    }

    let mut ops = Vec::new();
    let mut i = 0;
    let mut j = 0;
    while i < before.len() && j < after.len() {
        if before[i] == after[j] {
            ops.push(DiffOp::Equal(before[i].to_string()));
            i += 1;
            j += 1;
        } else if dp[pos(i + 1, j)] >= dp[pos(i, j + 1)] {
            ops.push(DiffOp::Removed(before[i].to_string()));
            i += 1;
        } else {
            ops.push(DiffOp::Added(after[j].to_string()));
            j += 1;
        }
    }
    while i < before.len() {
        ops.push(DiffOp::Removed(before[i].to_string()));
        i += 1;
    }
    while j < after.len() {
        ops.push(DiffOp::Added(after[j].to_string()));
        j += 1;
    }
    ops
}

fn index_diff_ops(before: &[&str], after: &[&str]) -> Vec<DiffOp> {
    let mut ops = Vec::new();
    let len = before.len().max(after.len());
    for idx in 0..len {
        match (before.get(idx), after.get(idx)) {
            (Some(old), Some(new)) if old == new => ops.push(DiffOp::Equal((*old).to_string())),
            (Some(old), Some(new)) => {
                ops.push(DiffOp::Removed((*old).to_string()));
                ops.push(DiffOp::Added((*new).to_string()));
            }
            (Some(old), None) => ops.push(DiffOp::Removed((*old).to_string())),
            (None, Some(new)) => ops.push(DiffOp::Added((*new).to_string())),
            (None, None) => {}
        }
    }
    ops
}

fn push_change_rows(
    rows: &mut Vec<ToolDiffRow>,
    removed: &[(usize, String)],
    added: &[(usize, String)],
) {
    let len = removed.len().max(added.len());
    for idx in 0..len {
        match (removed.get(idx), added.get(idx)) {
            (Some((old_line, old)), Some((new_line, new))) => rows.push(ToolDiffRow::Changed {
                removed_line: Some(*old_line),
                added_line: Some(*new_line),
                removed: format!("-{old}"),
                added: format!("+{new}"),
            }),
            (Some((line, old)), None) => rows.push(ToolDiffRow::Removed {
                line: Some(*line),
                text: format!("-{old}"),
            }),
            (None, Some((line, new))) => rows.push(ToolDiffRow::Added {
                line: Some(*line),
                text: format!("+{new}"),
            }),
            (None, None) => {}
        }
    }
}

fn limit_tool_diff_rows(mut rows: Vec<ToolDiffRow>) -> Vec<ToolDiffRow> {
    if rows.len() <= TOOL_DIFF_LINE_LIMIT {
        return rows;
    }

    let visible = TOOL_DIFF_LINE_LIMIT.saturating_sub(1).max(1);
    let omitted = rows.len().saturating_sub(visible);
    rows.truncate(visible);
    rows.push(ToolDiffRow::Context(format!(
        "... {omitted} lines omitted ..."
    )));
    rows
}

fn render_tool_diff_code_block(
    rows: Vec<ToolDiffRow>,
    width: usize,
    syntax_hint: Option<&str>,
) -> Vec<Line<'static>> {
    let gutter_width = diff_line_gutter_width(&rows);
    rows.into_iter()
        .map(|row| tool_diff_row_line(row, width, gutter_width, syntax_hint))
        .collect()
}

fn tool_diff_row_line(
    row: ToolDiffRow,
    width: usize,
    gutter_width: usize,
    syntax_hint: Option<&str>,
) -> Line<'static> {
    let code_style = Style::default().fg(theme().text).bg(theme().code_bg);
    match row {
        ToolDiffRow::Context(text) => tool_full_width_line(
            diff_marker_cell_spans(
                &text,
                None,
                width,
                gutter_width,
                theme().code_label,
                theme().code_bg,
                syntax_hint,
            ),
            width,
            code_style,
        ),
        ToolDiffRow::Added { line, text } => {
            let fill_style = Style::default().fg(theme().text).bg(theme().diff_add_bg);
            tool_full_width_line(
                diff_marker_cell_spans(
                    &text,
                    line,
                    width,
                    gutter_width,
                    theme().success,
                    theme().diff_add_bg,
                    syntax_hint,
                ),
                width,
                fill_style,
            )
        }
        ToolDiffRow::Removed { line, text } => {
            let fill_style = Style::default().fg(theme().text).bg(theme().diff_remove_bg);
            tool_full_width_line(
                diff_marker_cell_spans(
                    &text,
                    line,
                    width,
                    gutter_width,
                    theme().error,
                    theme().diff_remove_bg,
                    syntax_hint,
                ),
                width,
                fill_style,
            )
        }
        ToolDiffRow::Changed {
            removed_line,
            added_line,
            removed,
            added,
        } => {
            let (left_width, gap_width, right_width) = diff_pair_widths(width);
            let mut spans = Vec::new();
            if left_width > 0 {
                spans.extend(diff_marker_cell_spans(
                    &removed,
                    removed_line,
                    left_width,
                    gutter_width,
                    theme().error,
                    theme().diff_remove_bg,
                    syntax_hint,
                ));
            }
            if gap_width > 0 {
                spans.push(Span::styled(" ".repeat(gap_width), code_style));
            }
            if right_width > 0 {
                spans.extend(diff_marker_cell_spans(
                    &added,
                    added_line,
                    right_width,
                    gutter_width,
                    theme().success,
                    theme().diff_add_bg,
                    syntax_hint,
                ));
            }
            tool_full_width_line(spans, width, code_style)
        }
    }
}

fn diff_line_gutter_width(rows: &[ToolDiffRow]) -> usize {
    let max_line = rows
        .iter()
        .filter_map(|row| match row {
            ToolDiffRow::Added { line, .. } | ToolDiffRow::Removed { line, .. } => *line,
            ToolDiffRow::Changed {
                removed_line,
                added_line,
                ..
            } => (*removed_line).into_iter().chain(*added_line).max(),
            ToolDiffRow::Context(_) => None,
        })
        .max()
        .unwrap_or(0);

    if max_line == 0 {
        0
    } else {
        max_line.to_string().len() + 1
    }
}

fn diff_marker_cell_spans(
    text: &str,
    line: Option<usize>,
    width: usize,
    gutter_width: usize,
    marker_color: Color,
    bg: Color,
    syntax_hint: Option<&str>,
) -> Vec<Span<'static>> {
    if width == 0 {
        return Vec::new();
    }

    if gutter_width == 0 {
        return marker_text_spans(text, line, width, marker_color, bg, syntax_hint);
    }

    if width <= gutter_width {
        let line_width = gutter_width.saturating_sub(1);
        let gutter = match line {
            Some(line) => format!("{line:>line_width$} "),
            None => " ".repeat(gutter_width),
        };
        return vec![Span::styled(
            fit_cell(&gutter, width),
            Style::default().fg(theme().muted).bg(bg),
        )];
    }

    let line_width = gutter_width.saturating_sub(1);
    let gutter = match line {
        Some(line) => format!("{line:>line_width$} "),
        None => " ".repeat(gutter_width),
    };
    let mut spans = vec![Span::styled(
        gutter,
        Style::default().fg(theme().muted).bg(bg),
    )];
    spans.extend(marker_text_spans(
        text,
        line,
        width - gutter_width,
        marker_color,
        bg,
        syntax_hint,
    ));
    spans
}

fn marker_text_spans(
    text: &str,
    line: Option<usize>,
    width: usize,
    marker_color: Color,
    bg: Color,
    syntax_hint: Option<&str>,
) -> Vec<Span<'static>> {
    let fitted = fit_cell(text, width);
    let mut chars = fitted.chars();
    let Some(first) = chars.next() else {
        return vec![Span::styled(
            " ".repeat(width),
            Style::default().fg(theme().text).bg(bg),
        )];
    };
    let rest: String = chars.collect();
    let text_style = Style::default().fg(theme().text).bg(bg);
    let marker_style = if first == '+' || first == '-' {
        Style::default().fg(marker_color).bg(bg)
    } else {
        text_style
    };

    let mut spans = vec![Span::styled(first.to_string(), marker_style)];
    if (line.is_some() && (first == '+' || first == '-')) || first == ' ' {
        spans.extend(markdown::highlight_code_line_spans(&rest, syntax_hint, bg));
    } else {
        spans.push(Span::styled(rest, text_style));
    }
    spans
}

fn diff_pair_widths(width: usize) -> (usize, usize, usize) {
    if width <= 3 {
        return (width, 0, 0);
    }
    let gap = 2.min(width.saturating_sub(2));
    let left = (width - gap) / 2;
    let right = width.saturating_sub(gap + left);
    (left, gap, right)
}

fn tool_full_width_line(
    spans: Vec<Span<'static>>,
    width: usize,
    fill_style: Style,
) -> Line<'static> {
    let mut line = Line::from(spans).style(fill_style);
    pad_line_to_width(&mut line, width, fill_style);
    line
}

fn fit_cell(text: &str, width: usize) -> String {
    if width == 0 {
        return String::new();
    }

    let mut out: String = text.chars().take(width).collect();
    if text.chars().count() > width && width > 1 {
        out.pop();
        out.push('…');
    }
    let pad = width.saturating_sub(out.chars().count());
    if pad > 0 {
        out.push_str(&" ".repeat(pad));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn line_text(line: &Line<'static>) -> String {
        line.spans
            .iter()
            .map(|span| span.content.as_ref())
            .collect::<Vec<_>>()
            .join("")
    }

    fn lines_text(lines: &[Line<'static>]) -> Vec<String> {
        lines.iter().map(line_text).collect()
    }

    #[test]
    fn generic_tool_call_uses_bordered_content_width_args() {
        let lines = render_tool_call_entry("[run_command] {\n  \"command\": \"ls\"\n}", 60, None);
        let text = lines_text(&lines);
        let joined = text.join("\n");

        assert!(text[0].starts_with("tool run_command"));
        assert!(joined.contains("json"));
        assert!(joined.contains("\"command\""));
        assert!(!joined.contains("[run_command]"));
        assert!(joined.contains('┌'));
        assert!(joined.contains('└'));
        assert!(joined.contains('│'));
        assert!(lines.iter().all(|line| line.width() <= 60));

        let code_lines: Vec<&Line<'static>> = lines
            .iter()
            .filter(|line| {
                let text = line_text(line);
                text.starts_with('┌') || text.starts_with('│') || text.starts_with('└')
            })
            .collect();
        assert!(!code_lines.is_empty());
        assert!(code_lines.iter().all(|line| line.width() == 21));
        assert!(
            lines
                .iter()
                .flat_map(|line| &line.spans)
                .any(|span| span.style.bg == Some(theme().code_bg))
        );
    }

    #[test]
    fn write_file_create_uses_borderless_full_width_add_rows() {
        let args = serde_json::json!({
            "path": "target/kxai-tui-create-preview.rs",
            "content": "fn main() {}\nlet value = 1;\n"
        });
        let call = format!(
            "[write_file] {}",
            serde_json::to_string_pretty(&args).unwrap()
        );
        let lines = render_tool_call_entry(&call, 44, None);
        let text = lines_text(&lines);
        let joined = text.join("\n");

        assert!(text[0].starts_with("tool create file"));
        assert!(joined.contains("+++ target/kxai-tui-create-preview.rs"));
        assert!(joined.contains("+fn main() {}"));
        assert!(!joined.contains("[write_file]"));
        assert!(!joined.contains('┌'));
        assert!(!joined.contains('└'));
        assert!(!joined.contains('│'));
        assert!(lines.iter().all(|line| line.width() <= 44));

        let add_line = lines
            .iter()
            .find(|line| line_text(line).contains("+fn main() {}"))
            .unwrap();
        assert_eq!(add_line.style.fg, Some(theme().text));
        assert_eq!(add_line.style.bg, Some(theme().diff_add_bg));
        assert_eq!(add_line.spans[0].content.as_ref(), "1 ");
        assert_eq!(add_line.spans[0].style.fg, Some(theme().muted));
        assert_eq!(add_line.spans[0].style.bg, Some(theme().diff_add_bg));
        assert_eq!(add_line.spans[1].content.as_ref(), "+");
        assert_eq!(add_line.spans[1].style.fg, Some(theme().success));
        assert_eq!(add_line.spans[1].style.bg, Some(theme().diff_add_bg));
        assert_ne!(add_line.spans[2].style.fg, Some(theme().text));
        assert_eq!(add_line.spans[2].style.bg, Some(theme().diff_add_bg));
        assert!(
            add_line
                .spans
                .iter()
                .any(|span| span.style.fg == Some(theme().accent))
        );
        assert!(
            add_line
                .spans
                .iter()
                .any(|span| span.style.fg == Some(theme().accent_alt))
        );
    }

    #[test]
    fn write_file_modify_uses_side_by_side_full_line_diff_colors() {
        let args = serde_json::json!({
            "path": "src/lib.rs",
            "old_content": "let value = 1;\nlet keep = 3;\n",
            "content": "let value = 2;\nlet keep = 3;\nadded\n"
        });
        let call = format!(
            "[write_file] {}",
            serde_json::to_string_pretty(&args).unwrap()
        );
        let lines = render_tool_call_entry(&call, 52, None);
        let text = lines_text(&lines);
        let joined = text.join("\n");

        assert!(text[0].starts_with("tool modify file src/lib.rs"));
        assert!(joined.contains("--- src/lib.rs"));
        assert!(joined.contains("+++ src/lib.rs"));
        assert!(joined.contains("-let value = 1;"));
        assert!(joined.contains("+let value = 2;"));
        assert!(joined.contains("+added"));
        assert!(!joined.contains("[write_file]"));
        assert!(!joined.contains('┌'));
        assert!(!joined.contains('└'));
        assert!(!joined.contains('│'));
        assert!(lines.iter().all(|line| line.width() <= 52));

        let changed = lines
            .iter()
            .find(|line| {
                let text = line_text(line);
                text.contains("-let value = 1;") && text.contains("+let value = 2;")
            })
            .unwrap();
        assert_eq!(changed.spans[0].content.as_ref(), "1 ");
        assert_eq!(changed.spans[0].style.fg, Some(theme().muted));
        assert_eq!(changed.spans[0].style.bg, Some(theme().diff_remove_bg));
        assert_eq!(changed.spans[1].content.as_ref(), "-");
        assert_eq!(changed.spans[1].style.fg, Some(theme().error));
        assert_eq!(changed.spans[1].style.bg, Some(theme().diff_remove_bg));
        assert_ne!(changed.spans[2].style.fg, Some(theme().text));
        assert_eq!(changed.spans[2].style.bg, Some(theme().diff_remove_bg));
        assert!(
            changed
                .spans
                .iter()
                .filter(|span| span.style.fg == Some(theme().accent))
                .count()
                >= 2
        );
        assert!(
            changed
                .spans
                .iter()
                .filter(|span| span.style.fg == Some(theme().warn))
                .count()
                >= 2
        );
        let added_marker = changed
            .spans
            .iter()
            .find(|span| span.content.as_ref() == "+")
            .unwrap();
        assert_eq!(added_marker.style.fg, Some(theme().success));
        assert_eq!(added_marker.style.bg, Some(theme().diff_add_bg));

        let added_line = lines
            .iter()
            .find(|line| line_text(line).contains("+added"))
            .unwrap();
        assert_eq!(added_line.style.fg, Some(theme().text));
        assert_eq!(added_line.style.bg, Some(theme().diff_add_bg));
        assert_eq!(added_line.spans[0].content.as_ref(), "3 ");
        assert_eq!(added_line.spans[0].style.fg, Some(theme().muted));
        assert_eq!(added_line.spans[1].content.as_ref(), "+");
        assert_eq!(added_line.spans[1].style.fg, Some(theme().success));
        assert_eq!(added_line.spans[2].style.bg, Some(theme().diff_add_bg));

        let context = lines
            .iter()
            .find(|line| line_text(line).contains(" let keep = 3;"))
            .unwrap();
        assert!(
            context
                .spans
                .iter()
                .any(|span| span.style.fg == Some(theme().accent))
        );
        assert!(
            context
                .spans
                .iter()
                .any(|span| span.style.fg == Some(theme().warn))
        );
    }
}
