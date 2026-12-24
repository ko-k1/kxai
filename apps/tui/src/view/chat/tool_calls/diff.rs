//! `write_file` and `edit_file` calls drawn as diffs: the rows a change
//! makes, compacted to its context, unified or side by side.

use koteli_shared::text_edits::{TextEdit, requested_edits};
use ratatui::{
    style::{Color, Style},
    text::{Line, Span},
};

use crate::markdown;
use crate::model::chat::ToolActionState;
use crate::theme::*;
use crate::view::chat::pad_line_to_width;

use super::heading::{path_span, tense, verb_span};
use super::{ParsedToolCall, ToolCallBody, ToolPart};

const TOOL_DIFF_LINE_LIMIT: usize = 160;

const SIDE_BY_SIDE_DIFF_MIN_WIDTH: usize = 48;

pub(super) fn build_file_mutation_body(
    parsed: &ParsedToolCall<'_>,
    avail: usize,
    action_state: Option<&ToolActionState>,
    render: bool,
) -> Option<ToolCallBody> {
    let args = parsed.args.as_ref()?;
    let path = args.get("path").and_then(|value| value.as_str())?;
    let finished = !matches!(action_state, Some(ToolActionState::Running { .. }));
    let (verb, diff_rows) = if parsed.name == "edit_file" {
        (
            tense(finished, "Editing", "Edited"),
            build_edit_diff_rows(
                path,
                &requested_edits(args).ok()?,
                &edit_result_source_lines(action_state),
            ),
        )
    } else {
        let historical = matches!(
            action_state,
            Some(ToolActionState::Finished { duration: None, .. })
        );
        let content = args.get("content").and_then(|value| value.as_str())?;
        let before = (!historical)
            .then(|| write_file_before_content(args))
            .flatten()
            .filter(|before| before != content);
        (
            tense(finished, "Writing", "Wrote"),
            match before {
                Some(before) => build_modify_diff_rows(path, &before, content),
                None => build_create_diff_rows(path, content),
            },
        )
    };
    let summary = diff_rows_summary(&diff_rows);
    let parts = if render {
        vec![ToolPart::Lines(render_write_file_diff_block(
            diff_rows,
            avail,
            Some(path),
        ))]
    } else {
        Vec::new()
    };
    Some(ToolCallBody {
        heading: vec![verb_span(verb), Span::raw(" "), path_span(path)],
        parts,
        summary,
    })
}

/// `+12 −3`, counting only real content rows so the `--- path` headers stay out of it.
fn diff_rows_summary(rows: &[ToolDiffRow]) -> Option<String> {
    let mut added = 0usize;
    let mut removed = 0usize;
    for row in rows {
        match row {
            ToolDiffRow::Added { line: Some(_), .. } => added += 1,
            ToolDiffRow::Removed { line: Some(_), .. } => removed += 1,
            ToolDiffRow::Changed {
                removed_line,
                added_line,
                ..
            } => {
                added += usize::from(added_line.is_some());
                removed += usize::from(removed_line.is_some());
            }
            _ => {}
        }
    }
    match (added, removed) {
        (0, 0) => None,
        (added, 0) => Some(format!("+{added}")),
        (0, removed) => Some(format!("−{removed}")),
        (added, removed) => Some(format!("+{added} −{removed}")),
    }
}

fn write_file_before_content(args: &serde_json::Value) -> Option<String> {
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

    None
}

fn edit_result_source_lines(action: Option<&ToolActionState>) -> Vec<usize> {
    let Some(ToolActionState::Finished {
        succeeded: true,
        output,
        ..
    }) = action
    else {
        return Vec::new();
    };

    for marker in [" at lines ", " at line "] {
        let Some((_, suffix)) = output.rsplit_once(marker) else {
            continue;
        };
        let values = suffix.trim_end_matches(')');
        let lines = values
            .split(',')
            .filter_map(|value| value.trim().parse::<usize>().ok())
            .filter(|line| *line > 0)
            .collect::<Vec<_>>();
        if !lines.is_empty() {
            return lines;
        }
    }
    Vec::new()
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum ToolDiffRow {
    Context {
        old_line: Option<usize>,
        new_line: Option<usize>,
        text: String,
    },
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
    Omitted,
}

fn render_write_file_diff_block(
    rows: Vec<ToolDiffRow>,
    avail: usize,
    syntax_hint: Option<&str>,
) -> Vec<Line<'static>> {
    let width = avail.max(1);
    let rows = compact_tool_diff_rows(rows, 3);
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
    build_modify_diff_rows_at(path, before, after, Some(1))
}

/// The hunks of an edit's replacements, in the file's order. `lines` are
/// where they start, as the tool's result lists them: one for each of
/// `edits`, or every place that one edit replaced. Without them, as while the
/// call runs, the hunks have no line numbers and the call's order.
fn build_edit_diff_rows(path: &str, edits: &[TextEdit], lines: &[usize]) -> Vec<ToolDiffRow> {
    let mut hunks: Vec<(Option<usize>, &TextEdit)> = match edits {
        [edit] if !lines.is_empty() => lines.iter().map(|line| (Some(*line), edit)).collect(),
        _ if lines.len() == edits.len() => lines.iter().copied().map(Some).zip(edits).collect(),
        _ => edits.iter().map(|edit| (None, edit)).collect(),
    };
    hunks.sort_by_key(|(line, _)| *line);

    let mut rows = diff_file_headers(path);
    // How far the hunks above moved the lines below them. WHY line breaks and
    // not lines: `}` and `}` with a break after it are one line each to
    // `str::lines`, and the second makes a line more of the file.
    let breaks = |text: &str| text.matches('\n').count();
    let (mut added, mut removed) = (0usize, 0usize);
    for (index, (line, edit)) in hunks.into_iter().enumerate() {
        if index > 0 {
            rows.push(ToolDiffRow::Omitted);
        }
        rows.extend(build_line_diff_rows_at(
            &edit.old_text,
            &edit.new_text,
            line,
            line.map(|line| line.saturating_add(added).saturating_sub(removed)),
        ));
        added = added.saturating_add(breaks(&edit.new_text));
        removed = removed.saturating_add(breaks(&edit.old_text));
    }
    push_no_changes_row(&mut rows);
    rows
}

fn build_modify_diff_rows_at(
    path: &str,
    before: &str,
    after: &str,
    start_line: Option<usize>,
) -> Vec<ToolDiffRow> {
    let mut rows = diff_file_headers(path);
    rows.extend(build_line_diff_rows_at(
        before, after, start_line, start_line,
    ));
    push_no_changes_row(&mut rows);
    rows
}

fn diff_file_headers(path: &str) -> Vec<ToolDiffRow> {
    vec![
        ToolDiffRow::Removed {
            line: None,
            text: format!("--- {path}"),
        },
        ToolDiffRow::Added {
            line: None,
            text: format!("+++ {path}"),
        },
    ]
}

fn push_no_changes_row(rows: &mut Vec<ToolDiffRow>) {
    if rows.len() == 2 {
        rows.push(ToolDiffRow::Context {
            old_line: None,
            new_line: None,
            text: " no changes".to_string(),
        });
    }
}

fn build_line_diff_rows_at(
    before: &str,
    after: &str,
    old_start_line: Option<usize>,
    new_start_line: Option<usize>,
) -> Vec<ToolDiffRow> {
    let before_lines: Vec<&str> = before.lines().collect();
    let after_lines: Vec<&str> = after.lines().collect();
    let ops = if before_lines.len().saturating_mul(after_lines.len()) <= 40_000 {
        lcs_diff_ops(&before_lines, &after_lines)
    } else {
        index_diff_ops(&before_lines, &after_lines)
    };

    let mut rows = Vec::new();
    let mut idx = 0;
    let mut old_line = old_start_line.unwrap_or(1);
    let mut new_line = new_start_line.unwrap_or(1);
    while idx < ops.len() {
        match &ops[idx] {
            DiffOp::Equal(line) => {
                rows.push(ToolDiffRow::Context {
                    old_line: old_start_line.map(|_| old_line),
                    new_line: new_start_line.map(|_| new_line),
                    text: format!(" {line}"),
                });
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
                            removed.push((old_start_line.map(|_| old_line), line.clone()));
                            old_line += 1;
                        }
                        DiffOp::Added(line) => {
                            added.push((new_start_line.map(|_| new_line), line.clone()));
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

#[derive(Debug, Clone, PartialEq, Eq)]
enum DiffOp {
    Equal(String),
    Removed(String),
    Added(String),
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
    removed: &[(Option<usize>, String)],
    added: &[(Option<usize>, String)],
) {
    let len = removed.len().max(added.len());
    for idx in 0..len {
        match (removed.get(idx), added.get(idx)) {
            (Some((old_line, old)), Some((new_line, new))) => rows.push(ToolDiffRow::Changed {
                removed_line: *old_line,
                added_line: *new_line,
                removed: format!("-{old}"),
                added: format!("+{new}"),
            }),
            (Some((line, old)), None) => rows.push(ToolDiffRow::Removed {
                line: *line,
                text: format!("-{old}"),
            }),
            (None, Some((line, new))) => rows.push(ToolDiffRow::Added {
                line: *line,
                text: format!("+{new}"),
            }),
            (None, None) => {}
        }
    }
}

fn compact_tool_diff_rows(rows: Vec<ToolDiffRow>, context: usize) -> Vec<ToolDiffRow> {
    let mut keep = vec![false; rows.len()];
    for (index, row) in rows.iter().enumerate() {
        let is_change = matches!(
            row,
            ToolDiffRow::Added { line: Some(_), .. }
                | ToolDiffRow::Removed { line: Some(_), .. }
                | ToolDiffRow::Changed { .. }
        );
        let is_structural = match row {
            ToolDiffRow::Added { line: None, .. }
            | ToolDiffRow::Removed { line: None, .. }
            | ToolDiffRow::Omitted => true,
            ToolDiffRow::Context {
                old_line: None,
                new_line: None,
                text,
            } => text == " no changes",
            _ => false,
        };
        if is_structural {
            keep[index] = true;
        }
        if is_change {
            let start = index.saturating_sub(context);
            let end = index.saturating_add(context + 1).min(rows.len());
            keep[start..end].fill(true);
        }
    }

    let mut compacted = Vec::new();
    let mut omitted = false;
    for (row, keep_row) in rows.into_iter().zip(keep) {
        if keep_row {
            if omitted && !matches!(compacted.last(), Some(ToolDiffRow::Omitted)) {
                compacted.push(ToolDiffRow::Omitted);
            }
            omitted = false;
            if matches!(row, ToolDiffRow::Omitted)
                && matches!(compacted.last(), Some(ToolDiffRow::Omitted))
            {
                continue;
            }
            compacted.push(row);
        } else {
            omitted = true;
        }
    }
    if omitted && !matches!(compacted.last(), Some(ToolDiffRow::Omitted)) {
        compacted.push(ToolDiffRow::Omitted);
    }
    compacted
}

fn limit_tool_diff_rows(mut rows: Vec<ToolDiffRow>) -> Vec<ToolDiffRow> {
    if rows.len() <= TOOL_DIFF_LINE_LIMIT {
        return rows;
    }

    let visible = TOOL_DIFF_LINE_LIMIT.saturating_sub(1).max(1);
    rows.truncate(visible);
    if !matches!(rows.last(), Some(ToolDiffRow::Omitted)) {
        rows.push(ToolDiffRow::Omitted);
    }
    rows
}

fn render_tool_diff_code_block(
    rows: Vec<ToolDiffRow>,
    width: usize,
    syntax_hint: Option<&str>,
) -> Vec<Line<'static>> {
    let global_gutter = diff_line_gutter_width(&rows);
    rows.into_iter()
        .flat_map(|row| match row {
            ToolDiffRow::Changed {
                removed_line,
                added_line,
                removed,
                added,
            } if width < SIDE_BY_SIDE_DIFF_MIN_WIDTH => vec![
                tool_diff_row_line(
                    ToolDiffRow::Removed {
                        line: removed_line,
                        text: removed,
                    },
                    width,
                    global_gutter,
                    syntax_hint,
                ),
                tool_diff_row_line(
                    ToolDiffRow::Added {
                        line: added_line,
                        text: added,
                    },
                    width,
                    global_gutter,
                    syntax_hint,
                ),
            ],
            row => vec![tool_diff_row_line(row, width, global_gutter, syntax_hint)],
        })
        .collect()
}

pub(super) fn tool_diff_row_line(
    row: ToolDiffRow,
    width: usize,
    gutter_width: usize,
    syntax_hint: Option<&str>,
) -> Line<'static> {
    let code_style = Style::default().fg(theme().text).bg(theme().code_bg);
    let gutter_add_bg = blend(theme().diff_add_bg, theme().background, 0.3);
    let gutter_remove_bg = blend(theme().diff_remove_bg, theme().background, 0.3);
    let gutter_context_bg = blend(theme().code_bg, theme().background, 0.3);
    let gutter_color = theme().muted_light;
    match row {
        ToolDiffRow::Context {
            old_line,
            new_line,
            text,
        } => {
            let gutter_text = match new_line.or(old_line) {
                Some(line) => format!("{line:>w$} ", w = gutter_width.saturating_sub(1)),
                None => " ".repeat(gutter_width),
            };
            let gutter_style = Style::default().fg(gutter_color).bg(gutter_context_bg);
            let mut spans = vec![
                Span::styled(gutter_text, gutter_style),
                Span::styled("  ", gutter_style),
            ];
            spans.extend(marker_text_spans(
                &text,
                None,
                width.saturating_sub(gutter_width + 2),
                gutter_color,
                theme().code_bg,
                None,
                syntax_hint,
            ));
            tool_full_width_line(spans, width, code_style)
        }
        ToolDiffRow::Added { line, text } => {
            let fill_style = Style::default().fg(theme().text).bg(theme().diff_add_bg);
            let gutter_text = match line {
                Some(n) => format!("{n:>w$} ", w = gutter_width.saturating_sub(1)),
                None => " ".repeat(gutter_width),
            };
            let gutter_style = Style::default().fg(gutter_color).bg(gutter_add_bg);
            let mut spans = vec![Span::styled(gutter_text, gutter_style)];
            spans.extend(marker_text_spans(
                &text,
                line,
                width.saturating_sub(gutter_width + 1),
                theme().success,
                theme().diff_add_bg,
                Some(gutter_add_bg),
                syntax_hint,
            ));
            tool_full_width_line(spans, width, fill_style)
        }
        ToolDiffRow::Removed { line, text } => {
            let fill_style = Style::default().fg(theme().text).bg(theme().diff_remove_bg);
            let gutter_text = match line {
                Some(n) => format!("{n:>w$} ", w = gutter_width.saturating_sub(1)),
                None => " ".repeat(gutter_width),
            };
            let gutter_style = Style::default().fg(gutter_color).bg(gutter_remove_bg);
            let mut spans = vec![Span::styled(gutter_text, gutter_style)];
            spans.extend(marker_text_spans(
                &text,
                line,
                width.saturating_sub(gutter_width + 1),
                theme().error,
                theme().diff_remove_bg,
                Some(gutter_remove_bg),
                syntax_hint,
            ));
            tool_full_width_line(spans, width, fill_style)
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
                let gutter_text = match removed_line {
                    Some(n) => format!("{n:>w$} ", w = gutter_width.saturating_sub(1)),
                    None => " ".repeat(gutter_width),
                };
                let gutter_style = Style::default().fg(gutter_color).bg(gutter_remove_bg);
                spans.push(Span::styled(gutter_text, gutter_style));
                spans.extend(marker_text_spans(
                    &removed,
                    removed_line,
                    left_width.saturating_sub(gutter_width + 1),
                    theme().error,
                    theme().diff_remove_bg,
                    Some(gutter_remove_bg),
                    syntax_hint,
                ));
            }
            if gap_width > 0 {
                spans.push(Span::styled(" ".repeat(gap_width), code_style));
            }
            if right_width > 0 {
                let gutter_text = match added_line {
                    Some(n) => format!("{n:>w$} ", w = gutter_width.saturating_sub(1)),
                    None => " ".repeat(gutter_width),
                };
                let gutter_style = Style::default().fg(gutter_color).bg(gutter_add_bg);
                spans.push(Span::styled(gutter_text, gutter_style));
                spans.extend(marker_text_spans(
                    &added,
                    added_line,
                    right_width.saturating_sub(gutter_width + 1),
                    theme().success,
                    theme().diff_add_bg,
                    Some(gutter_add_bg),
                    syntax_hint,
                ));
            }
            tool_full_width_line(spans, width, code_style)
        }
        ToolDiffRow::Omitted => {
            let gutter_text = if gutter_width == 0 {
                String::new()
            } else {
                format!("{:>width$} ", "⋮", width = gutter_width.saturating_sub(1))
            };
            let gutter_style = Style::default().fg(gutter_color).bg(gutter_context_bg);
            let spans = vec![
                Span::styled(gutter_text, gutter_style),
                Span::styled("  ", gutter_style),
                Span::styled(
                    " ".repeat(width.saturating_sub(gutter_width + 2)),
                    code_style,
                ),
            ];
            tool_full_width_line(spans, width, code_style)
        }
    }
}

fn diff_line_gutter_width(rows: &[ToolDiffRow]) -> usize {
    let max_line = rows
        .iter()
        .filter_map(|row| match row {
            ToolDiffRow::Added { line, .. } | ToolDiffRow::Removed { line, .. } => *line,
            ToolDiffRow::Context {
                old_line, new_line, ..
            } => (*old_line).into_iter().chain(*new_line).max(),
            ToolDiffRow::Changed {
                removed_line,
                added_line,
                ..
            } => (*removed_line).into_iter().chain(*added_line).max(),
            ToolDiffRow::Omitted => None,
        })
        .max()
        .unwrap_or(0);

    if max_line == 0 && !rows.iter().any(|row| matches!(row, ToolDiffRow::Omitted)) {
        0
    } else {
        (max_line.to_string().len() + 1).max(2)
    }
}

fn marker_text_spans(
    text: &str,
    line: Option<usize>,
    width: usize,
    marker_color: Color,
    bg: Color,
    marker_bg: Option<Color>,
    syntax_hint: Option<&str>,
) -> Vec<Span<'static>> {
    let fitted = fit_cell(&markdown::strip_terminal_controls(text), width);
    let mut chars = fitted.chars();
    let Some(first) = chars.next() else {
        return vec![Span::styled(
            " ".repeat(width),
            Style::default().fg(theme().text).bg(bg),
        )];
    };
    let rest: String = chars.collect();
    let code_style = Style::default().fg(theme().text).bg(bg);
    let is_marker = first == '+' || first == '-';
    let effective_marker_bg = if is_marker {
        marker_bg.unwrap_or(bg)
    } else {
        bg
    };
    let marker_style = if is_marker {
        Style::default().fg(marker_color).bg(effective_marker_bg)
    } else {
        code_style
    };

    let add_space = line.is_some() && is_marker && marker_bg.is_some();
    let marker_text = if add_space {
        format!("{first} ")
    } else {
        first.to_string()
    };
    let mut spans = vec![Span::styled(marker_text, marker_style)];
    if (line.is_some() && is_marker) || first == ' ' {
        spans.extend(markdown::highlight_code_line_spans(&rest, syntax_hint, bg));
    } else {
        spans.push(Span::styled(rest, code_style));
    }
    spans
}

pub(super) fn diff_pair_widths(width: usize) -> (usize, usize, usize) {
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
    let mut line = Line::from(spans);
    pad_line_to_width(&mut line, width, fill_style);
    line
}

/// `text` in exactly `width` terminal cells: cut with an ellipsis, or padded.
///
/// WHY cells, not chars: a wide (CJK) character fills two cells, so a cell
/// counted by chars pushes the next column off the pane.
fn fit_cell(text: &str, width: usize) -> String {
    markdown::pad_to_width(markdown::ellipsize(text, width), width)
}
