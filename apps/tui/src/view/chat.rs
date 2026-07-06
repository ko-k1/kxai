use chrono::{DateTime, Utc};
use ratatui::{
    Frame,
    layout::{Constraint, Direction, Layout, Rect},
    style::{Color, Modifier, Style},
    text::{Line, Span, Text},
    widgets::{Block, BorderType, Borders, Clear, Paragraph},
};

use std::collections::{HashMap, hash_map::DefaultHasher};
use std::hash::{Hash, Hasher};

use crate::app::App;
use crate::markdown;
use crate::model::chat::{
    AgentType, ChatEntryKind, ChatModel, ChatNotification, PendingConfirmation,
};
use crate::session::{SessionInfo, SessionStore};
use crate::shell::ShellSession;
use crate::view::theme::*;
use tui_term::{
    vt100,
    widget::{PseudoTerminal, Screen as TerminalScreen},
};

const USER_BG: Color = Color::Rgb(27, 33, 42);
const USER_HORIZONTAL_PADDING: usize = 1;
const USER_PREFIX: &str = "> ";
const USER_VERTICAL_PADDING: usize = 1;
const ASSISTANT_PREFIX: &str = "│  ";
const ASSISTANT_RAIL: &str = "│  ";
const TOOL_CODE_BG: Color = Color::Rgb(33, 37, 45);
const TOOL_DIFF_LINE_LIMIT: usize = 160;
const TOOL_DIFF_ADD_BG: Color = Color::Rgb(25, 62, 38);
const TOOL_DIFF_REMOVE_BG: Color = Color::Rgb(72, 35, 37);
const NOTIFICATION_MAX_WIDTH: u16 = 54;
const NOTIFICATION_MIN_WIDTH: u16 = 18;
const NOTIFICATION_MAX_HEIGHT: u16 = 10;
const SHELL_OUTPUT_BAND_HEIGHT: u16 = 10;
const NEW_SESSION_MAX_INPUT_WIDTH: u16 = 72;
const NEW_SESSION_TIP_HEIGHT: u16 = 4;
const NEW_SESSION_LOGO: &[&str] = &[
    "██                    ██                ██    ██",
    "██                    ██      ██████    ██",
    "██  ▄█████████████  ██████  ██      ██  ██    ██",
    "██▄███▄     ██    ██  ██    ████████    ██    ██",
    "███▀ ▀██▄   ██    ██  ██    ██          ██    ██",
    "██     ▀██  ████████  ▀█████ ▀██████████ ▀██████",
];
const NEW_SESSION_COMPACT_LOGO: &str = "kxai";
const NEW_SESSION_TIPS: &[&str] = &[
    "Start with the outcome; mention files, commands, or constraints when they matter.",
    "Use /agent to switch Build, Plan, Ask, or Refactor before sending.",
    "Use /session to reopen earlier work, /new to reset this screen.",
];

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct NewSessionLayout {
    input_area: Rect,
    logo_area: Option<Rect>,
    tips_area: Option<Rect>,
    compact_logo: bool,
}

struct ScreenRegion<'a> {
    screen: &'a vt100::Screen,
    row_offset: u16,
    rows: u16,
    source_rows: u16,
    cols: u16,
    show_cursor: bool,
}

impl TerminalScreen for ScreenRegion<'_> {
    type C = vt100::Cell;

    fn cell(&self, row: u16, col: u16) -> Option<&Self::C> {
        if row >= self.rows || row >= self.source_rows || col >= self.cols {
            return None;
        }
        self.screen.cell(row.saturating_add(self.row_offset), col)
    }

    fn hide_cursor(&self) -> bool {
        if !self.show_cursor || self.screen.hide_cursor() {
            return true;
        }
        let (row, _) = self.screen.cursor_position();
        row < self.row_offset || row >= self.row_offset.saturating_add(self.source_rows)
    }

    fn cursor_position(&self) -> (u16, u16) {
        let (row, col) = self.screen.cursor_position();
        (row.saturating_sub(self.row_offset), col)
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct ShellScreenLayout {
    output_offset: u16,
    output_source_rows: u16,
    input_offset: u16,
    input_source_rows: u16,
}

#[derive(Clone, Copy)]
struct ShellRegionSpec {
    row_offset: u16,
    rows: u16,
    source_rows: u16,
    cols: u16,
}

fn render_cache_key(text: &str, width: u16, mode: markdown::MarkdownRenderMode) -> u64 {
    let mut hasher = DefaultHasher::new();
    text.hash(&mut hasher);
    width.hash(&mut hasher);
    mode.hash(&mut hasher);
    hasher.finish()
}

fn wrap_line(line: &Line<'static>, max_width: usize) -> Vec<Line<'static>> {
    wrap_line_skip(line, max_width, true)
}

fn wrap_line_raw(line: &Line<'static>, max_width: usize) -> Vec<Line<'static>> {
    wrap_line_skip(line, max_width, false)
}

fn wrap_line_skip(
    line: &Line<'static>,
    max_width: usize,
    skip_leading_ws: bool,
) -> Vec<Line<'static>> {
    let chars: Vec<(char, Style)> = line
        .spans
        .iter()
        .flat_map(|s| s.content.chars().map(|c| (c, s.style)))
        .collect();

    if chars.len() <= max_width && !chars.iter().any(|(c, _)| *c == '\n') {
        return vec![line.clone()];
    }

    let mut out = Vec::new();
    let mut start = 0;
    while start < chars.len() {
        let raw_end = (start + max_width).min(chars.len());

        let mut nl_at = None;
        let end = if raw_end - start <= max_width {
            // Check for \n before raw_end
            let mut found = None;
            for (i, (ch, _)) in chars.iter().enumerate().take(raw_end).skip(start) {
                if *ch == '\n' {
                    found = Some(i);
                    break;
                }
            }
            if let Some(nl) = found {
                nl_at = Some(nl);
                nl
            } else {
                raw_end
            }
        } else {
            raw_end
        };

        let break_at = if nl_at.is_some() || end >= chars.len() {
            end
        } else {
            let mut pos = end;
            while pos > start && !chars[pos - 1].0.is_whitespace() {
                pos -= 1;
            }
            if pos > start { pos } else { end }
        };

        let mut spans: Vec<(String, Style)> = Vec::new();
        for &(ch, style) in &chars[start..break_at] {
            match spans.last_mut() {
                Some((t, s)) if *s == style => t.push(ch),
                _ => spans.push((ch.to_string(), style)),
            }
        }
        out.push(Line::from(
            spans
                .into_iter()
                .map(|(t, s)| Span::styled(t, s))
                .collect::<Vec<_>>(),
        ));

        start = break_at;
        if start < chars.len() && chars[start].0 == '\n' {
            start += 1;
        }
        if skip_leading_ws {
            while start < chars.len() && chars[start].0.is_whitespace() && chars[start].0 != '\n' {
                start += 1;
            }
        }
    }
    if chars.last().map(|(c, _)| *c) == Some('\n') {
        out.push(Line::from(Vec::<Span<'static>>::new()));
    }
    out
}

fn pad_line_to_width(line: &mut Line<'static>, width: usize, style: Style) {
    let pad = width.saturating_sub(line.width());
    if pad > 0 {
        line.spans.push(Span::styled(" ".repeat(pad), style));
    }
}

fn render_user_message(text: &str, avail: usize) -> Vec<Line<'static>> {
    let prefix_width = USER_PREFIX.chars().count();
    let horizontal_padding = if avail > prefix_width + USER_HORIZONTAL_PADDING * 2 {
        USER_HORIZONTAL_PADDING
    } else {
        0
    };
    let content_width = avail
        .saturating_sub(prefix_width + horizontal_padding * 2)
        .max(1);
    let content_style = Style::default().fg(TEXT).bg(USER_BG);
    let prefix_style = Style::default()
        .fg(ACCENT)
        .bg(USER_BG)
        .add_modifier(Modifier::BOLD);
    let pane_style = Style::default().bg(USER_BG);

    let mut lines = Vec::new();
    for _ in 0..USER_VERTICAL_PADDING {
        lines.push(Line::from(Span::styled(" ".repeat(avail), pane_style)).style(pane_style));
    }

    for typed_line in text.split('\n') {
        lines.extend(
            wrap_line_raw(
                &Line::from(Span::styled(typed_line.to_string(), content_style)),
                content_width,
            )
            .into_iter()
            .enumerate()
            .map(|(idx, line)| {
                let mut spans = Vec::new();
                if horizontal_padding > 0 {
                    spans.push(Span::styled(" ".repeat(horizontal_padding), pane_style));
                }
                if idx == 0 {
                    spans.push(Span::styled(USER_PREFIX, prefix_style));
                } else {
                    spans.push(Span::styled(" ".repeat(prefix_width), pane_style));
                }
                spans.extend(line.spans);
                let mut line = Line::from(spans).style(pane_style);
                pad_line_to_width(&mut line, avail, pane_style);
                line
            }),
        );
    }

    for _ in 0..USER_VERTICAL_PADDING {
        lines.push(Line::from(Span::styled(" ".repeat(avail), pane_style)).style(pane_style));
    }

    lines
}

fn prefix_rich_line(
    prefix: &'static str,
    prefix_style: Style,
    line: Line<'static>,
) -> Line<'static> {
    let style = line.style;
    let mut spans = vec![Span::styled(prefix, prefix_style)];
    spans.extend(line.spans);
    Line::from(spans).style(style)
}

fn render_assistant_message(
    text: &str,
    avail: usize,
    mode: markdown::MarkdownRenderMode,
) -> Vec<Line<'static>> {
    let markdown_width = avail
        .saturating_sub(ASSISTANT_PREFIX.chars().count())
        .max(1);
    let mut lines = markdown::render_markdown(
        text,
        markdown::MarkdownRenderOptions {
            max_width: Some(markdown_width),
            mode,
        },
    );
    if lines.is_empty() {
        lines.push(Line::from(""));
    }

    let prefix_style = Style::default().fg(SUCCESS).add_modifier(Modifier::BOLD);
    let rail_style = Style::default().fg(SUCCESS);

    lines
        .into_iter()
        .enumerate()
        .map(|(idx, line)| {
            if idx == 0 {
                prefix_rich_line(ASSISTANT_PREFIX, prefix_style, line)
            } else {
                prefix_rich_line(ASSISTANT_RAIL, rail_style, line)
            }
        })
        .collect()
}

fn render_labeled_plain_entry(
    label: &str,
    color: Color,
    text: &str,
    avail: usize,
) -> Vec<Line<'static>> {
    let prefix_width = label.chars().count() + 1;
    let content_width = avail.saturating_sub(prefix_width).max(1);
    let content_style = Style::default().fg(TEXT);

    wrap_line(
        &Line::from(Span::styled(text.to_string(), content_style)),
        content_width,
    )
    .into_iter()
    .enumerate()
    .map(|(idx, line)| {
        let mut spans = if idx == 0 {
            vec![
                Span::styled(
                    label.to_string(),
                    Style::default().fg(color).add_modifier(Modifier::BOLD),
                ),
                Span::raw(" "),
            ]
        } else {
            vec![Span::raw(" ".repeat(prefix_width))]
        };
        spans.extend(line.spans);
        Line::from(spans)
    })
    .collect()
}

fn render_notification_content(
    notifications: &[ChatNotification],
    width: usize,
) -> Vec<Line<'static>> {
    if width == 0 {
        return Vec::new();
    }

    let mut lines = Vec::new();
    for notification in notifications.iter().rev() {
        lines.extend(wrap_line(
            &Line::from(Span::styled(
                notification.text.clone(),
                Style::default().fg(TEXT),
            )),
            width,
        ));
    }

    lines
}

fn render_notification_pane(f: &mut Frame, notifications: &[ChatNotification], area: Rect) {
    if notifications.is_empty() || area.width < 12 || area.height < 3 {
        return;
    }

    let pane_width = area
        .width
        .min(NOTIFICATION_MAX_WIDTH)
        .max(NOTIFICATION_MIN_WIDTH.min(area.width));
    let content_width = pane_width.saturating_sub(2) as usize;
    let mut content = render_notification_content(notifications, content_width);
    if content.is_empty() {
        return;
    }

    let content_cap = NOTIFICATION_MAX_HEIGHT
        .saturating_sub(2)
        .min(area.height.saturating_sub(2)) as usize;
    content.truncate(content_cap.max(1));

    let pane_height = (content.len() as u16 + 2)
        .min(NOTIFICATION_MAX_HEIGHT)
        .min(area.height);
    let pane_area = Rect {
        x: area.x + area.width.saturating_sub(pane_width),
        y: area.y,
        width: pane_width,
        height: pane_height,
    };

    let block = Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Plain)
        .border_style(Style::default().fg(MUTED))
        .title(" System ")
        .title_style(
            Style::default()
                .fg(MUTED_LIGHT)
                .add_modifier(Modifier::BOLD),
        );

    f.render_widget(Clear, pane_area);
    f.render_widget(Paragraph::new(Text::from(content)).block(block), pane_area);
}

fn render_response_footer(text: &str, avail: usize) -> Vec<Line<'static>> {
    let parts: Vec<&str> = text.split('|').collect();
    let agent_name = parts.first().copied().unwrap_or("");
    let rest: &[&str] = parts.get(1..).unwrap_or(&[]);
    let agent_color = AgentType::list()
        .iter()
        .find(|a| a.name() == agent_name)
        .map(|a| a.color())
        .unwrap_or(MUTED);

    let mut spans = Vec::new();
    if !agent_name.is_empty() {
        spans.push(Span::styled(
            agent_name.to_string(),
            Style::default()
                .fg(agent_color)
                .add_modifier(Modifier::BOLD),
        ));
    }
    for part in rest {
        spans.push(Span::raw(" · "));
        let is_error = part.starts_with("error") || *part == "interrupted";
        if is_error {
            spans.push(Span::styled(part.to_string(), Style::default().fg(ERROR)));
        } else {
            spans.push(Span::styled(part.to_string(), Style::default().fg(MUTED)));
        }
    }

    wrap_line(&Line::from(spans), avail)
}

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

fn render_tool_call_entry(text: &str, avail: usize) -> Vec<Line<'static>> {
    let Some(parsed) = parse_tool_call_entry(text) else {
        return render_labeled_plain_entry("tool", WARN, text, avail);
    };

    if parsed.name == "write_file"
        && let Some(lines) = render_write_file_tool_call(&parsed, avail)
    {
        return lines;
    }

    render_generic_tool_call(&parsed, avail)
}

fn render_generic_tool_call(parsed: &ParsedToolCall<'_>, avail: usize) -> Vec<Line<'static>> {
    let mut lines = render_labeled_plain_entry("tool", WARN, parsed.name, avail);
    let args_text = parsed.args_text.trim();
    if !args_text.is_empty() {
        lines.extend(render_schemed_code_block("json", args_text, avail));
    }
    lines
}

fn render_write_file_tool_call(
    parsed: &ParsedToolCall<'_>,
    avail: usize,
) -> Option<Vec<Line<'static>>> {
    let args = parsed.args.as_ref()?;
    let path = args.get("path").and_then(|value| value.as_str())?;
    let content = args.get("content").and_then(|value| value.as_str())?;
    let before = write_file_before_content(args, path);
    let is_modify = before.as_deref().is_some_and(|old| old != content);
    let action = if is_modify { "modify" } else { "create" };

    let mut lines =
        render_labeled_plain_entry("tool", WARN, &format!("{action} file {path}"), avail);
    let diff_rows = if is_modify {
        build_modify_diff_rows(path, before.as_deref().unwrap_or_default(), content)
    } else {
        build_create_diff_rows(path, content)
    };
    lines.extend(render_write_file_diff_block(diff_rows, avail, Some(path)));
    Some(lines)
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
    let code_style = Style::default().fg(TEXT).bg(TOOL_CODE_BG);
    match row {
        ToolDiffRow::Context(text) => tool_full_width_line(
            vec![Span::styled(fit_cell(&text, width), code_style)],
            width,
            code_style,
        ),
        ToolDiffRow::Added { line, text } => {
            let fill_style = Style::default().fg(TEXT).bg(TOOL_DIFF_ADD_BG);
            tool_full_width_line(
                diff_marker_cell_spans(
                    &text,
                    line,
                    width,
                    gutter_width,
                    SUCCESS,
                    TOOL_DIFF_ADD_BG,
                    syntax_hint,
                ),
                width,
                fill_style,
            )
        }
        ToolDiffRow::Removed { line, text } => {
            let fill_style = Style::default().fg(TEXT).bg(TOOL_DIFF_REMOVE_BG);
            tool_full_width_line(
                diff_marker_cell_spans(
                    &text,
                    line,
                    width,
                    gutter_width,
                    ERROR,
                    TOOL_DIFF_REMOVE_BG,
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
                    ERROR,
                    TOOL_DIFF_REMOVE_BG,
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
                    SUCCESS,
                    TOOL_DIFF_ADD_BG,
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
            Style::default().fg(MUTED).bg(bg),
        )];
    }

    let line_width = gutter_width.saturating_sub(1);
    let gutter = match line {
        Some(line) => format!("{line:>line_width$} "),
        None => " ".repeat(gutter_width),
    };
    let mut spans = vec![Span::styled(gutter, Style::default().fg(MUTED).bg(bg))];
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
            Style::default().fg(TEXT).bg(bg),
        )];
    };
    let rest: String = chars.collect();
    let text_style = Style::default().fg(TEXT).bg(bg);
    let marker_style = if first == '+' || first == '-' {
        Style::default().fg(marker_color).bg(bg)
    } else {
        text_style
    };

    let mut spans = vec![Span::styled(first.to_string(), marker_style)];
    if line.is_some() && (first == '+' || first == '-') {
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

fn should_show_new_session_page(chat: &ChatModel, shell_visible: bool) -> bool {
    should_show_new_session_page_for_state(
        chat.entries.is_empty(),
        chat.agent_busy,
        chat.pending_confirmation.is_some(),
        shell_visible,
    )
}

fn should_show_new_session_page_for_state(
    entries_empty: bool,
    agent_busy: bool,
    pending_confirmation: bool,
    shell_visible: bool,
) -> bool {
    entries_empty && !agent_busy && !pending_confirmation && !shell_visible
}

fn new_session_input_width(area: Rect) -> u16 {
    if area.width == 0 {
        return 0;
    }

    if area.width >= NEW_SESSION_MAX_INPUT_WIDTH + 8 {
        NEW_SESSION_MAX_INPUT_WIDTH
    } else if area.width >= 40 {
        area.width.saturating_sub(8)
    } else if area.width >= 24 {
        area.width.saturating_sub(4)
    } else {
        area.width
    }
}

fn new_session_input_height(input: &str, input_width: u16, max_height: u16) -> u16 {
    if max_height == 0 {
        return 0;
    }

    let input_inner = input_width.saturating_sub(2).max(1) as usize;
    let input_wrapped = if input.is_empty() {
        1
    } else {
        wrap_line_raw(&Line::from(Span::raw(input.to_string())), input_inner).len()
    };
    (input_wrapped as u16 + 2).max(3).min(max_height)
}

fn new_session_logo_width() -> u16 {
    NEW_SESSION_LOGO
        .iter()
        .map(|line| line.chars().count() as u16)
        .max()
        .unwrap_or(0)
}

fn new_session_logo_line_text(line: &str) -> String {
    let logo_width = new_session_logo_width() as usize;
    let padding = logo_width.saturating_sub(line.chars().count());
    let mut text = String::with_capacity(line.len() + padding);
    text.push_str(line);
    text.push_str(&" ".repeat(padding));
    text
}

fn new_session_layout(area: Rect, input_height: u16) -> NewSessionLayout {
    let input_width = new_session_input_width(area);
    let input_height = input_height.min(area.height);
    let input_x = area.x + area.width.saturating_sub(input_width) / 2;

    let full_logo_height = NEW_SESSION_LOGO.len() as u16;
    let can_show_full_logo = area.width >= new_session_logo_width()
        && area.height
            >= input_height
                .saturating_add(full_logo_height)
                .saturating_add(1);
    let can_show_compact_logo = area.height >= input_height.saturating_add(2);
    let (logo_height, compact_logo) = if can_show_full_logo {
        (full_logo_height, false)
    } else if can_show_compact_logo {
        (1, true)
    } else {
        (0, false)
    };

    let logo_gap = if logo_height > 0 { 1 } else { 0 };
    let can_show_tips = area.height
        >= input_height
            .saturating_add(logo_height)
            .saturating_add(logo_gap)
            .saturating_add(1)
            .saturating_add(NEW_SESSION_TIP_HEIGHT);
    let tips_height = if can_show_tips {
        NEW_SESSION_TIP_HEIGHT
    } else {
        0
    };
    let tips_gap = if tips_height > 0 { 1 } else { 0 };
    let stack_height = logo_height
        .saturating_add(logo_gap)
        .saturating_add(input_height)
        .saturating_add(tips_gap)
        .saturating_add(tips_height);
    let start_y = area.y + area.height.saturating_sub(stack_height) / 2;

    let logo_area = if logo_height > 0 {
        Some(Rect {
            x: area.x,
            y: start_y,
            width: area.width,
            height: logo_height,
        })
    } else {
        None
    };
    let input_y = start_y.saturating_add(logo_height).saturating_add(logo_gap);
    let input_area = Rect {
        x: input_x,
        y: input_y,
        width: input_width,
        height: input_height,
    };
    let tips_area = if tips_height > 0 {
        Some(Rect {
            x: area.x,
            y: input_y
                .saturating_add(input_height)
                .saturating_add(tips_gap),
            width: area.width,
            height: tips_height,
        })
    } else {
        None
    };

    NewSessionLayout {
        input_area,
        logo_area,
        tips_area,
        compact_logo,
    }
}

pub fn draw(f: &mut Frame, area: Rect, app: &mut App) {
    let shell_visible = app.shell_pane_visible();
    let chat = match app.chat_model.as_mut() {
        Some(c) => c,
        None => return,
    };

    if should_show_new_session_page(chat, shell_visible) {
        let show_slash = should_show_slash_pane(chat, shell_visible);
        let input_area = render_new_session_page(f, area, chat, app.thinking_wave_phase);
        if show_slash && input_area.width > 0 && input_area.height > 0 {
            render_slash_pane(f, chat, app.thinking_wave_phase, input_area);
        }
        render_chat_overlays(f, chat, &app.session_store, area);
        return;
    }

    let input_inner = (area.width.saturating_sub(2) as usize).max(1);
    chat.last_input_width = input_inner;
    let input_wrapped = if chat.input.is_empty() {
        1
    } else {
        wrap_line_raw(&Line::from(Span::raw(chat.input.clone())), input_inner).len()
    };
    let input_height = if shell_visible {
        shell_input_height(area)
    } else {
        (input_wrapped + 2)
            .min(area.height.saturating_sub(3) as usize)
            .max(3) as u16
    };
    let show_slash = should_show_slash_pane(chat, shell_visible);
    let confirmation_height = confirmation_pane_height(chat, area, input_height);

    let layout_constraints = if confirmation_height > 0 {
        vec![
            Constraint::Min(1),
            Constraint::Length(confirmation_height),
            Constraint::Length(input_height),
        ]
    } else {
        vec![Constraint::Min(1), Constraint::Length(input_height)]
    };
    let chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints(layout_constraints)
        .split(area);
    let chat_area = chunks[0];
    let confirmation_area = if confirmation_height > 0 {
        Some(chunks[1])
    } else {
        None
    };
    let input_area = chunks[chunks.len().saturating_sub(1)];

    let avail = (chat_area.width.saturating_sub(3) as usize).max(1);
    let mut lines: Vec<Line> = Vec::new();

    let agent_busy = chat.agent_busy;
    let last_assistant_idx = chat
        .entries
        .iter()
        .rposition(|entry| entry.kind == ChatEntryKind::AssistantToken);

    for (entry_idx, entry) in chat.entries.iter_mut().enumerate() {
        let markdown_mode = if entry.kind == ChatEntryKind::AssistantToken
            && agent_busy
            && Some(entry_idx) == last_assistant_idx
        {
            markdown::MarkdownRenderMode::Streaming
        } else {
            markdown::MarkdownRenderMode::Final
        };
        let render_key = render_cache_key(&entry.text, chat_area.width, markdown_mode);

        if entry.render_key != Some(render_key) || entry.cached_width != chat_area.width {
            let entry_lines = match entry.kind {
                ChatEntryKind::UserMessage => render_user_message(&entry.text, avail),
                ChatEntryKind::AssistantToken => {
                    render_assistant_message(&entry.text, avail, markdown_mode)
                }
                ChatEntryKind::ToolCall => render_tool_call_entry(&entry.text, avail),
                ChatEntryKind::ToolSuccess => {
                    render_labeled_plain_entry("ok", SUCCESS, &entry.text, avail)
                }
                ChatEntryKind::ToolError => {
                    render_labeled_plain_entry("err", ERROR, &entry.text, avail)
                }
                ChatEntryKind::ResponseFooter => render_response_footer(&entry.text, avail),
                ChatEntryKind::Separator => {
                    let separator_style = Style::default().fg(MUTED).bg(Color::Reset);
                    if entry.text.is_empty() {
                        vec![
                            Line::from(Span::styled("─".repeat(avail), separator_style))
                                .style(Style::default().bg(Color::Reset)),
                        ]
                    } else {
                        let dashes = avail.saturating_sub(entry.text.len() + 1);
                        vec![
                            Line::from(vec![
                                Span::styled("─".repeat(dashes), separator_style),
                                Span::styled(" ", Style::default().bg(Color::Reset)),
                                Span::styled(entry.text.clone(), separator_style),
                            ])
                            .style(Style::default().bg(Color::Reset)),
                        ]
                    }
                }
            };
            entry.cached_lines = entry_lines;
            entry.render_key = Some(render_key);
            entry.cached_width = chat_area.width;
        }

        lines.extend(entry.cached_lines.iter().cloned());
    }

    let msg_block = Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Plain)
        .border_style(Style::default().fg(BORDER))
        .title(" Chat ")
        .title_style(Style::default().fg(ACCENT).add_modifier(Modifier::BOLD));

    f.render_widget(&msg_block, chat_area);

    let inner = msg_block.inner(chat_area);
    let (shell_output_area, transcript_outer_area) = if shell_visible {
        let shell_height = shell_output_band_height(inner);
        if shell_height == 0 {
            (None, inner)
        } else {
            let parts = Layout::default()
                .direction(Direction::Vertical)
                .constraints([Constraint::Length(shell_height), Constraint::Min(1)])
                .split(inner);
            (Some(parts[0]), parts[1])
        }
    } else {
        (None, inner)
    };

    if let Some(shell_area) = shell_output_area {
        render_shell_surfaces(
            f,
            app.active_shell_session,
            &mut app.shell_sessions,
            shell_area,
            input_area,
            chat.pending_confirmation.is_some(),
        );
    }

    let status_h: u16 = if chat.agent_busy { 1 } else { 0 };
    let transcript_height = transcript_outer_area.height.saturating_sub(status_h);
    let widget_lines = transcript_height as usize;
    let max_scroll = lines.len().saturating_sub(widget_lines);
    if chat.auto_scroll {
        chat.scroll = max_scroll;
    } else {
        chat.scroll = chat.scroll.min(max_scroll);
    }
    if chat.scroll >= max_scroll {
        chat.auto_scroll = true;
    }
    let scroll_pos = chat.scroll;
    let visible_lines: Vec<Line> = lines
        .into_iter()
        .skip(scroll_pos)
        .take(widget_lines)
        .collect();

    chat.max_scroll = max_scroll;
    let has_scrollbar = max_scroll > 0;
    let inner_chunks = Layout::default()
        .direction(Direction::Horizontal)
        .constraints([
            Constraint::Min(1),
            Constraint::Length(if has_scrollbar { 1 } else { 0 }),
        ])
        .split(transcript_outer_area);

    let raw_content_area = inner_chunks[0];
    let scrollbar_area = inner_chunks[if has_scrollbar { 1 } else { 0 }];

    chat.scrollbar_area = scrollbar_area;

    let (content_area, status_area) = if chat.agent_busy {
        let parts = Layout::default()
            .direction(Direction::Vertical)
            .constraints([Constraint::Min(1), Constraint::Length(1)])
            .split(raw_content_area);
        (parts[0], Some(parts[1]))
    } else {
        (raw_content_area, None)
    };

    f.render_widget(Paragraph::new(Text::from(visible_lines)), content_area);

    if let Some(status_rect) = status_area {
        let elapsed = chat
            .elapsed_while_thinking()
            .map(ChatModel::format_elapsed_short)
            .unwrap_or_else(|| "00:00".to_string());
        let left_text = if chat.is_interrupt_armed() {
            let remaining = chat
                .interrupt_arm_at
                .map(|t| {
                    let rem = 2.0 - t.elapsed().as_secs_f64();
                    if rem > 0.0 { rem } else { 0.0 }
                })
                .unwrap_or(0.0);
            format!("■ Esc {remaining:.1}s")
        } else {
            "■ Esc to interrupt".to_string()
        };
        let right_text = elapsed;
        let pad = status_rect
            .width
            .saturating_sub(left_text.len() as u16 + right_text.len() as u16 + 1);
        let status_line = Line::from(vec![
            Span::styled(left_text, Style::default().fg(WARN)),
            Span::raw(" ".repeat(pad as usize)),
            Span::styled(right_text, Style::default().fg(MUTED)),
        ]);
        f.render_widget(Paragraph::new(Text::from(vec![status_line])), status_rect);
    }

    if has_scrollbar {
        let track_h = scrollbar_area.height as usize;
        let total_lines = widget_lines + max_scroll;
        let thumb_h = 1.max(widget_lines * track_h / total_lines).min(track_h);
        let thumb_pos = (scroll_pos * track_h / max_scroll).min(track_h.saturating_sub(thumb_h));

        let mut scroll_lines: Vec<Line> = Vec::with_capacity(track_h);
        for i in 0..track_h {
            let ch = if i >= thumb_pos && i < thumb_pos + thumb_h {
                Span::styled(
                    "█",
                    Style::default().fg(ACCENT).add_modifier(Modifier::BOLD),
                )
            } else {
                Span::styled("█", Style::default().fg(BORDER))
            };
            scroll_lines.push(Line::from(ch));
        }
        f.render_widget(Paragraph::new(Text::from(scroll_lines)), scrollbar_area);
    }

    render_notification_pane(f, &chat.notifications, content_area);

    if let Some(confirmation_area) = confirmation_area {
        render_confirmation_pane(f, chat, confirmation_area);
    }

    if !shell_visible {
        render_input(f, chat, app.thinking_wave_phase, input_area);
        if show_slash {
            render_slash_pane(f, chat, app.thinking_wave_phase, input_area);
        }
    }

    render_chat_overlays(f, chat, &app.session_store, area);
}

fn render_chat_overlays(f: &mut Frame, chat: &mut ChatModel, store: &SessionStore, area: Rect) {
    if chat.show_help {
        render_help_overlay(f, chat, area);
    }

    if chat.show_agent_picker {
        render_agent_picker(f, chat, area);
    }

    if chat.show_session_picker {
        render_session_picker(f, chat, store, area);
    }
}

fn render_new_session_page(
    f: &mut Frame,
    area: Rect,
    chat: &mut ChatModel,
    thinking_wave_phase: f64,
) -> Rect {
    use ratatui::widgets::Wrap;

    let block = Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Plain)
        .border_style(Style::default().fg(BORDER))
        .title(" New Session ")
        .title_style(Style::default().fg(ACCENT).add_modifier(Modifier::BOLD));

    f.render_widget(&block, area);
    let inner = block.inner(area);
    let input_width = new_session_input_width(inner);
    let input_height = new_session_input_height(&chat.input, input_width, inner.height);
    let layout = new_session_layout(inner, input_height);
    chat.last_input_width = layout.input_area.width.saturating_sub(2).max(1) as usize;
    chat.scrollbar_area = Rect::default();
    chat.max_scroll = 0;

    if let Some(logo_area) = layout.logo_area {
        let logo_lines = if layout.compact_logo {
            vec![Line::from(Span::styled(
                NEW_SESSION_COMPACT_LOGO,
                Style::default().fg(ACCENT).add_modifier(Modifier::BOLD),
            ))]
        } else {
            NEW_SESSION_LOGO
                .iter()
                .map(|line| {
                    Line::from(Span::styled(
                        new_session_logo_line_text(line),
                        Style::default().fg(ACCENT).add_modifier(Modifier::BOLD),
                    ))
                })
                .collect()
        };
        f.render_widget(Paragraph::new(Text::from(logo_lines)).centered(), logo_area);
    }

    if layout.input_area.width > 0 && layout.input_area.height > 0 {
        render_input(f, chat, thinking_wave_phase, layout.input_area);
    }

    if let Some(tips_area) = layout.tips_area {
        let mut lines = vec![Line::from(Span::styled(
            "Tips",
            Style::default()
                .fg(MUTED_LIGHT)
                .add_modifier(Modifier::BOLD),
        ))];
        lines.extend(NEW_SESSION_TIPS.iter().map(|tip| {
            Line::from(vec![
                Span::styled("- ", Style::default().fg(MUTED)),
                Span::styled((*tip).to_string(), Style::default().fg(MUTED)),
            ])
        }));
        f.render_widget(
            Paragraph::new(Text::from(lines))
                .centered()
                .wrap(Wrap { trim: false }),
            tips_area,
        );
    }

    render_notification_pane(f, &chat.notifications, inner);
    layout.input_area
}

fn should_show_slash_pane(chat: &ChatModel, shell_visible: bool) -> bool {
    should_show_slash_pane_for_state(
        &chat.input,
        chat.pending_confirmation.is_some(),
        shell_visible,
    )
}

fn should_show_slash_pane_for_state(
    input: &str,
    pending_confirmation: bool,
    shell_visible: bool,
) -> bool {
    !shell_visible && !pending_confirmation && input.starts_with('/')
}

fn shell_input_height(area: Rect) -> u16 {
    3.min(area.height).max(1)
}

fn shell_output_band_height(area: Rect) -> u16 {
    if area.height == 0 {
        return 0;
    }
    if area.height <= 3 {
        return area.height;
    }
    SHELL_OUTPUT_BAND_HEIGHT
        .min(area.height.saturating_sub(1))
        .max(3)
}

fn confirmation_pane_height(chat: &ChatModel, area: Rect, input_height: u16) -> u16 {
    let Some(pc) = chat.pending_confirmation.as_ref() else {
        return 0;
    };

    let available = area.height.saturating_sub(input_height).saturating_sub(1);
    if available < 3 {
        return 0;
    }

    let content_width = area.width.saturating_sub(2).max(1) as usize;
    let max_content_height = 7;
    let desired =
        (confirmation_lines(pc, content_width, max_content_height).len() as u16 + 2).clamp(3, 9);
    desired.min(available)
}

fn render_shell_surfaces(
    f: &mut Frame,
    active_shell_session: Option<uuid::Uuid>,
    shell_sessions: &mut HashMap<uuid::Uuid, ShellSession>,
    output_area: Rect,
    input_area: Rect,
    muted: bool,
) {
    let Some(session_id) = active_shell_session else {
        return;
    };
    let Some(shell) = shell_sessions.get_mut(&session_id) else {
        return;
    };

    let output_rows = output_area.height.saturating_sub(2);
    let input_rows = input_area.height.saturating_sub(2);
    let inner_cols = output_area
        .width
        .min(input_area.width)
        .saturating_sub(2)
        .max(1);
    let total_rows = output_rows.saturating_add(input_rows).max(1);
    shell.resize(inner_cols, total_rows);

    let title = if shell.is_alive() {
        " Shell Output "
    } else {
        " Shell Exited "
    };
    let output_block = Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Plain)
        .border_style(Style::default().fg(if muted { MUTED } else { ACCENT }))
        .title(title)
        .title_style(
            Style::default()
                .fg(if muted { MUTED } else { ACCENT })
                .add_modifier(Modifier::BOLD),
        );

    let input_title = if muted {
        " Shell paused "
    } else if shell.is_alive() {
        " Shell | Ctrl+X close "
    } else {
        " Shell exited | Ctrl+X close, $ restarts "
    };
    let input_block = Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Plain)
        .border_style(Style::default().fg(if muted { MUTED } else { ACCENT }))
        .title(input_title)
        .title_style(
            Style::default()
                .fg(if muted { MUTED } else { ACCENT })
                .add_modifier(Modifier::BOLD),
        );

    if let Some(screen) = shell.screen_snapshot() {
        let screen_layout = shell_screen_layout(&screen, output_rows, input_rows);
        if muted {
            render_muted_shell_region(
                f,
                &screen,
                output_area,
                output_block,
                ShellRegionSpec {
                    row_offset: screen_layout.output_offset,
                    rows: output_rows,
                    source_rows: screen_layout.output_source_rows,
                    cols: inner_cols,
                },
            );
            render_muted_shell_region(
                f,
                &screen,
                input_area,
                input_block,
                ShellRegionSpec {
                    row_offset: screen_layout.input_offset,
                    rows: input_rows,
                    source_rows: screen_layout.input_source_rows,
                    cols: inner_cols,
                },
            );
        } else if !shell.has_output() {
            render_pending_shell_region(f, output_area, output_block);
            f.render_widget(
                Paragraph::new(Text::from(vec![Line::from("")])).block(input_block),
                input_area,
            );
        } else {
            let output_region = ScreenRegion {
                screen: &screen,
                row_offset: screen_layout.output_offset,
                rows: output_rows,
                source_rows: screen_layout.output_source_rows,
                cols: inner_cols,
                show_cursor: cursor_in_region(
                    &screen,
                    screen_layout.output_offset,
                    screen_layout.output_source_rows,
                ),
            };
            let input_region = ScreenRegion {
                screen: &screen,
                row_offset: screen_layout.input_offset,
                rows: input_rows,
                source_rows: screen_layout.input_source_rows,
                cols: inner_cols,
                show_cursor: true,
            };
            f.render_widget(
                PseudoTerminal::new(&output_region).block(output_block),
                output_area,
            );
            f.render_widget(
                PseudoTerminal::new(&input_region).block(input_block),
                input_area,
            );
        }
    } else {
        f.render_widget(
            Paragraph::new(Text::from(vec![Line::from(Span::styled(
                "Shell output unavailable",
                Style::default().fg(ERROR),
            ))]))
            .block(output_block),
            output_area,
        );
        f.render_widget(
            Paragraph::new(Text::from(vec![Line::from("")])).block(input_block),
            input_area,
        );
    }
}

fn shell_screen_layout(
    screen: &vt100::Screen,
    output_rows: u16,
    input_rows: u16,
) -> ShellScreenLayout {
    let (screen_rows, _) = screen.size();
    let Some(last_screen_row) = screen_rows.checked_sub(1) else {
        return ShellScreenLayout {
            output_offset: 0,
            output_source_rows: 0,
            input_offset: 0,
            input_source_rows: 0,
        };
    };

    let cursor_row = screen.cursor_position().0.min(last_screen_row);
    let input_source_rows = input_rows.min(screen_rows);
    let input_offset = cursor_row
        .saturating_add(1)
        .saturating_sub(input_source_rows);
    let output_source_rows = output_rows.min(input_offset);
    let output_offset = input_offset.saturating_sub(output_source_rows);

    ShellScreenLayout {
        output_offset,
        output_source_rows,
        input_offset,
        input_source_rows,
    }
}

fn cursor_in_region(screen: &vt100::Screen, row_offset: u16, rows: u16) -> bool {
    let (row, _) = screen.cursor_position();
    row >= row_offset && row < row_offset.saturating_add(rows)
}

fn render_pending_shell_region(f: &mut Frame, area: Rect, block: Block) {
    f.render_widget(
        Paragraph::new(Text::from(vec![Line::from(Span::styled(
            "Starting shell...",
            Style::default().fg(MUTED),
        ))]))
        .block(block),
        area,
    );
}

fn render_muted_shell_region(
    f: &mut Frame,
    screen: &vt100::Screen,
    area: Rect,
    block: Block,
    spec: ShellRegionSpec,
) {
    let mut lines: Vec<Line> = screen
        .rows(0, spec.cols)
        .skip(spec.row_offset as usize)
        .take(spec.source_rows as usize)
        .map(|row| Line::from(Span::styled(row, Style::default().fg(MUTED))))
        .collect();
    while lines.len() < spec.rows as usize {
        lines.push(Line::from(""));
    }
    f.render_widget(Paragraph::new(Text::from(lines)).block(block), area);
}

fn render_confirmation_pane(f: &mut Frame, chat: &ChatModel, area: Rect) {
    let Some(pc) = chat.pending_confirmation.as_ref() else {
        return;
    };

    let title = if pc.ask_mode {
        " Ask agent "
    } else {
        " Destructive command required "
    };
    let block = Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Plain)
        .border_style(Style::default().fg(WARN))
        .title(title)
        .title_style(Style::default().fg(WARN).add_modifier(Modifier::BOLD));

    let content_width = area.width.saturating_sub(2).max(1) as usize;
    let content_height = area.height.saturating_sub(2) as usize;
    let lines = confirmation_lines(pc, content_width, content_height);

    f.render_widget(Paragraph::new(Text::from(lines)).block(block), area);
}

fn clip_line(line: Line<'static>, max_width: usize) -> Line<'static> {
    let max_width = max_width.max(1);
    let mut remaining = max_width;
    let mut spans = Vec::new();

    for span in line.spans {
        if remaining == 0 {
            break;
        }

        let clipped: String = span.content.chars().take(remaining).collect();
        let used = clipped.chars().count();
        if used > 0 {
            spans.push(Span::styled(clipped, span.style));
            remaining = remaining.saturating_sub(used);
        }
    }

    Line::from(spans)
}

fn truncated_line_marker(line: Line<'static>, max_width: usize) -> Line<'static> {
    let max_width = max_width.max(1);
    let marker = if max_width >= 3 { "..." } else { "." };
    let marker_width = marker.chars().count().min(max_width);
    let prefix_width = max_width.saturating_sub(marker_width);
    let mut spans = if prefix_width > 0 {
        clip_line(line, prefix_width).spans
    } else {
        Vec::new()
    };
    spans.push(Span::styled(
        marker.chars().take(marker_width).collect::<String>(),
        Style::default().fg(MUTED),
    ));
    Line::from(spans)
}

fn truncate_lines(
    mut lines: Vec<Line<'static>>,
    max_lines: usize,
    max_width: usize,
) -> Vec<Line<'static>> {
    if max_lines == 0 {
        return Vec::new();
    }
    if lines.len() > max_lines {
        let last = truncated_line_marker(lines[max_lines - 1].clone(), max_width);
        lines.truncate(max_lines);
        lines[max_lines - 1] = last;
    }
    lines
}

fn wrapped_confirmation_text(text: String, style: Style, max_width: usize) -> Vec<Line<'static>> {
    let max_width = max_width.max(1);
    wrap_line_raw(&Line::from(Span::styled(text, style)), max_width)
        .into_iter()
        .map(|line| clip_line(line, max_width))
        .collect()
}

fn confirmation_help_line(pc: &PendingConfirmation, max_width: usize) -> Line<'static> {
    let help = if pc.ask_mode {
        "Enter to send · Esc back"
    } else {
        "hjkl/Tab · Enter confirm · Esc deny"
    };
    clip_line(
        Line::from(Span::styled(help, Style::default().fg(MUTED))),
        max_width,
    )
}

fn confirmation_tool_line(pc: &PendingConfirmation, max_width: usize) -> Line<'static> {
    clip_line(
        Line::from(Span::styled(
            format!("Tool: {}", pc.name),
            Style::default().fg(ACCENT).add_modifier(Modifier::BOLD),
        )),
        max_width,
    )
}

fn confirmation_button_line(pc: &PendingConfirmation, max_width: usize) -> Line<'static> {
    let buttons = [
        " Allow once ",
        " Per-session ",
        " Allow on this dir ",
        " Ask agent ",
        " Deny ",
    ];

    let mut button_line = Vec::new();
    for (i, label) in buttons.iter().enumerate() {
        let is_sel = i == pc.selection;
        let style = if is_sel {
            Style::default()
                .fg(Color::Black)
                .bg(ACCENT)
                .add_modifier(Modifier::BOLD)
        } else {
            Style::default().fg(ACCENT).bg(Color::Reset)
        };
        button_line.push(Span::styled(label.to_string(), style));
        if i + 1 < buttons.len() {
            button_line.push(Span::raw("  "));
        }
    }

    clip_line(Line::from(button_line), max_width)
}

fn confirmation_lines(
    pc: &PendingConfirmation,
    max_width: usize,
    max_lines: usize,
) -> Vec<Line<'static>> {
    if max_lines == 0 {
        return Vec::new();
    }

    let max_width = max_width.max(1);

    if pc.ask_mode {
        let text = if pc.ask_text.is_empty() {
            "Message agent:".to_string()
        } else {
            pc.ask_text.clone()
        };

        let controls = if max_lines == 1 {
            vec![confirmation_help_line(pc, max_width)]
        } else if max_lines == 2 {
            let text_line = wrapped_confirmation_text(text, Style::default().fg(TEXT), max_width)
                .into_iter()
                .next()
                .unwrap_or_else(|| Line::from(""));
            vec![text_line, confirmation_help_line(pc, max_width)]
        } else {
            let text_line = wrapped_confirmation_text(text, Style::default().fg(TEXT), max_width)
                .into_iter()
                .next()
                .unwrap_or_else(|| Line::from(""));
            vec![
                clip_line(
                    Line::from(Span::styled(
                        "Ask agent:",
                        Style::default().fg(WARN).add_modifier(Modifier::BOLD),
                    )),
                    max_width,
                ),
                text_line,
                confirmation_help_line(pc, max_width),
            ]
        };

        let mut body = Vec::new();
        let body_limit = max_lines.saturating_sub(controls.len());
        if body_limit > 0 {
            body.push(confirmation_tool_line(pc, max_width));
        }
        let details_limit = body_limit.saturating_sub(body.len());
        body.extend(truncate_lines(
            wrapped_confirmation_text(pc.details.clone(), Style::default().fg(TEXT), max_width),
            details_limit,
            max_width,
        ));

        body.extend(controls);
        return body;
    }

    let controls = if max_lines == 1 {
        vec![confirmation_button_line(pc, max_width)]
    } else {
        vec![
            confirmation_button_line(pc, max_width),
            confirmation_help_line(pc, max_width),
        ]
    };

    let body_limit = max_lines.saturating_sub(controls.len());
    let mut lines = Vec::new();
    if body_limit > 0 {
        lines.push(clip_line(
            Line::from(Span::styled(
                "Allow destructive tool?",
                Style::default().fg(WARN).add_modifier(Modifier::BOLD),
            )),
            max_width,
        ));
    }
    if lines.len() < body_limit {
        lines.push(confirmation_tool_line(pc, max_width));
    }
    let details_limit = body_limit.saturating_sub(lines.len());
    lines.extend(truncate_lines(
        wrapped_confirmation_text(pc.details.clone(), Style::default().fg(TEXT), max_width),
        details_limit,
        max_width,
    ));
    if lines.len() < body_limit {
        lines.push(Line::from(""));
    }
    lines.extend(controls);
    lines
}

fn render_help_overlay(f: &mut Frame, chat: &mut ChatModel, area: Rect) {
    use ratatui::widgets::Wrap;

    fn hdr(s: &str) -> Line<'static> {
        Line::from(Span::styled(
            s.to_string(),
            Style::default().fg(ACCENT).add_modifier(Modifier::BOLD),
        ))
    }
    fn k(k: &str, d: &str) -> Line<'static> {
        Line::from(vec![
            Span::styled(format!("  {k:<14}"), Style::default().fg(ACCENT)),
            Span::styled(d.to_string(), Style::default().fg(TEXT)),
        ])
    }
    fn mutd(s: &str) -> Line<'static> {
        Line::from(Span::styled(s.to_string(), Style::default().fg(MUTED)))
    }

    let content = vec![
        Line::from(""),
        hdr(" Keyboard Shortcuts"),
        k("F1", "Toggle this help"),
        k("Esc", "Close help / Back to task list"),
        k("Enter", "Send message or command"),
        k("Shift+Enter", "New line"),
        k("Tab", "Rotate agent (slash: complete command)"),
        k("↑ / ↓", "Navigate history / command list"),
        k("PgUp / PgDn", "Scroll chat"),
        Line::from(""),
        hdr(" Shell Pane"),
        k("$", "Open shell from empty input"),
        k("Ctrl+X", "Hide shell pane"),
        Line::from(""),
        hdr(" Slash Commands"),
        k("/help", "Show this help"),
        k("/agent", "Select agent (build/plan/ask/refactor)"),
        k("/new", "Start new session"),
        k("/exit", "Back to task list"),
        k("/retry", "Re-send last message"),
        k("/compact", "Compact conversation (keep 5)"),
        k("/cost", "Show token usage"),
        k("/model", "Show project info"),
        k("/session", "Open session picker"),
        Line::from(""),
        mutd(" Click anywhere or press Esc to close"),
    ];

    let popup_area = super::centered_rect(area, 52, 52);
    chat.help_area = popup_area;

    let block = Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Plain)
        .border_style(Style::default().fg(ACCENT))
        .title(" Help ")
        .title_style(Style::default().fg(ACCENT).add_modifier(Modifier::BOLD));

    f.render_widget(Clear, popup_area);
    f.render_widget(
        Paragraph::new(Text::from(content))
            .block(block)
            .wrap(Wrap { trim: false }),
        popup_area,
    );
}

fn render_agent_picker(f: &mut Frame, chat: &mut ChatModel, area: Rect) {
    use crate::model::chat::AgentType;
    use ratatui::widgets::Wrap;

    fn agent_line(agent: &AgentType, selected: bool, is_current: bool) -> Line<'static> {
        let name_style = if selected {
            Style::default()
                .fg(agent.color())
                .add_modifier(Modifier::BOLD)
                .add_modifier(Modifier::REVERSED)
        } else {
            Style::default()
                .fg(agent.color())
                .add_modifier(Modifier::BOLD)
        };
        let desc_style = Style::default().fg(MUTED);
        let indicator = if is_current {
            Span::styled(
                "■",
                Style::default()
                    .fg(agent.color())
                    .add_modifier(Modifier::BOLD),
            )
        } else {
            Span::raw(" ")
        };
        Line::from(vec![
            indicator,
            Span::raw(" "),
            Span::styled(format!("{:>8}", agent.name()), name_style),
            Span::styled("  ", Style::default()),
            Span::styled(agent.description(), desc_style),
        ])
    }

    let mut content = vec![
        Line::from(""),
        Line::from(Span::styled(
            "  Select Agent",
            Style::default().fg(ACCENT).add_modifier(Modifier::BOLD),
        )),
        Line::from(""),
    ];
    for (i, agent) in AgentType::list().iter().enumerate() {
        content.push(agent_line(
            agent,
            i == chat.agent_picker_selection,
            *agent == chat.current_agent,
        ));
    }
    content.push(Line::from(""));
    content.push(Line::from(Span::styled(
        "  ↑/↓ or j/k select · Enter confirm · Esc cancel",
        Style::default().fg(MUTED),
    )));

    let max_content_w = content.iter().map(|l| l.width()).max().unwrap_or(40);
    let popup_w = (max_content_w as u16 + 4).min(area.width.saturating_sub(2));
    let content_h = content.len() as u16 + 2;
    let popup_h = content_h.min(area.height.saturating_sub(2));
    let popup_area = Rect {
        x: area.x + (area.width.saturating_sub(popup_w)) / 2,
        y: area.y + (area.height.saturating_sub(popup_h)) / 2,
        width: popup_w,
        height: popup_h,
    };
    chat.agent_picker_area = popup_area;

    let block = Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Plain)
        .border_style(Style::default().fg(ACCENT))
        .title(" Agent ")
        .title_style(Style::default().fg(ACCENT).add_modifier(Modifier::BOLD));

    f.render_widget(Clear, popup_area);
    f.render_widget(
        Paragraph::new(Text::from(content))
            .block(block)
            .wrap(Wrap { trim: false }),
        popup_area,
    );
}

fn render_session_picker(f: &mut Frame, chat: &mut ChatModel, store: &SessionStore, area: Rect) {
    use ratatui::widgets::Wrap;

    let popup_area = super::centered_rect(area, 70, 62);
    chat.session_picker_area = popup_area;
    let sessions = chat.session_picker_sessions(&store.sessions);
    chat.clamp_session_picker_selection(sessions.len());

    let block = Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Plain)
        .border_style(Style::default().fg(ACCENT))
        .title(" Sessions ")
        .title_style(Style::default().fg(ACCENT).add_modifier(Modifier::BOLD));

    let mut content = vec![
        Line::from(""),
        Line::from(Span::styled(
            "  Select Session",
            Style::default().fg(ACCENT).add_modifier(Modifier::BOLD),
        )),
        session_search_line(
            &chat.session_search,
            popup_area.width.saturating_sub(4) as usize,
        ),
        Line::from(Span::styled(
            "  Type to filter · ↑/↓ navigate · Enter load · Esc close",
            Style::default().fg(MUTED),
        )),
        Line::from(""),
    ];

    if store.sessions.is_empty() {
        content.push(Line::from(Span::styled(
            "  No saved sessions",
            Style::default().fg(MUTED),
        )));
    } else if sessions.is_empty() {
        content.push(Line::from(Span::styled(
            "  No matching sessions",
            Style::default().fg(MUTED),
        )));
    } else {
        let selected = chat.session_picker_selection;

        let list_height = popup_area.height.saturating_sub(12).max(1) as usize;
        let half = list_height / 2;
        let mut start = selected.saturating_sub(half);
        if start + list_height > sessions.len() {
            start = sessions.len().saturating_sub(list_height);
        }
        let end = (start + list_height).min(sessions.len());

        for (idx, info) in sessions[start..end].iter().enumerate() {
            let actual_idx = start + idx;
            content.push(session_line(
                info,
                actual_idx == selected,
                Some(info.id) == store.current_id,
                popup_area.width.saturating_sub(6) as usize,
            ));
        }

        if sessions.len() > list_height {
            content.push(Line::from(Span::styled(
                format!("  {} of {}", selected + 1, sessions.len()),
                Style::default().fg(MUTED),
            )));
        }

        let selected_info = sessions[selected];
        content.push(Line::from(""));
        content.push(Line::from(vec![
            Span::styled("  ID: ", Style::default().fg(MUTED)),
            Span::styled(selected_info.id.to_string(), Style::default().fg(TEXT)),
        ]));
        content.push(Line::from(vec![
            Span::styled("  Model: ", Style::default().fg(MUTED)),
            Span::styled(selected_info.model.clone(), Style::default().fg(TEXT)),
        ]));
        content.push(Line::from(vec![
            Span::styled("  Tokens: ", Style::default().fg(MUTED)),
            Span::styled(
                selected_info.token_usage.to_string(),
                Style::default().fg(TEXT),
            ),
            Span::styled("  Updated: ", Style::default().fg(MUTED)),
            Span::styled(
                format_ts(selected_info.updated_at),
                Style::default().fg(TEXT),
            ),
        ]));
    }

    f.render_widget(Clear, popup_area);
    f.render_widget(
        Paragraph::new(Text::from(content))
            .block(block)
            .wrap(Wrap { trim: false }),
        popup_area,
    );

    let prefix_width = "  Search: ".chars().count() as u16;
    let search_width = popup_area.width.saturating_sub(4 + prefix_width);
    let search_cursor = chat
        .session_search
        .chars()
        .count()
        .min(search_width as usize) as u16;
    let cursor_col = (popup_area.x + 1 + prefix_width + search_cursor)
        .min(popup_area.x + popup_area.width.saturating_sub(2));
    let cursor_row = (popup_area.y + 3).min(popup_area.y + popup_area.height.saturating_sub(2));
    f.set_cursor_position((cursor_col, cursor_row));
}

fn session_search_line(query: &str, max_width: usize) -> Line<'static> {
    let prefix = "  Search: ";
    let value_width = max_width.saturating_sub(prefix.chars().count());
    let value = truncate_chars(query, value_width.max(1));
    Line::from(vec![
        Span::styled(prefix, Style::default().fg(MUTED)),
        Span::styled(value, Style::default().fg(TEXT)),
    ])
}

fn session_line(
    info: &SessionInfo,
    selected: bool,
    is_current: bool,
    max_width: usize,
) -> Line<'static> {
    let marker = if is_current { "*" } else { " " };
    let title = truncate_chars(&session_title(info), max_width.saturating_sub(36).max(12));
    let updated = format_ts(info.updated_at);
    let style = if selected {
        Style::default().bg(SELECTED)
    } else {
        Style::default()
    };
    let title_style = if selected {
        Style::default()
            .fg(ACCENT)
            .add_modifier(Modifier::BOLD)
            .add_modifier(Modifier::REVERSED)
    } else {
        Style::default().fg(ACCENT).add_modifier(Modifier::BOLD)
    };

    Line::from(vec![
        Span::styled(format!("  {marker} "), Style::default().fg(MUTED)),
        Span::styled(
            format!("{:<8}", short_session_id(info.id)),
            Style::default().fg(MUTED),
        ),
        Span::raw("  "),
        Span::styled(format!("{title:<24}"), title_style),
        Span::raw("  "),
        Span::styled(
            format!("{:>3} msg", info.message_count),
            Style::default().fg(TEXT),
        ),
        Span::raw("  "),
        Span::styled(info.agent.clone(), Style::default().fg(MUTED)),
        Span::raw("  "),
        Span::styled(updated, Style::default().fg(MUTED)),
    ])
    .style(style)
}

fn session_title(info: &SessionInfo) -> String {
    ChatModel::session_picker_title(info)
}

fn short_session_id(id: uuid::Uuid) -> String {
    ChatModel::session_picker_short_id(id)
}

fn format_ts(ts: DateTime<Utc>) -> String {
    ChatModel::session_picker_timestamp(ts)
}

fn truncate_chars(value: &str, max_chars: usize) -> String {
    let mut out = value.chars().take(max_chars).collect::<String>();
    if value.chars().count() > max_chars && max_chars > 1 {
        out.pop();
        out.push('…');
    }
    out
}

fn render_slash_pane(f: &mut Frame, chat: &ChatModel, thinking_wave_phase: f64, input_area: Rect) {
    let cmd_pairs = [
        ("/help", "Show this help"),
        ("/agent", "Select agent (build/plan/ask/refactor)"),
        ("/new", "Start new session"),
        ("/exit", "Back to task list"),
        ("/retry", "Re-send last message"),
        ("/compact", "Compact conversation (keep 5)"),
        ("/cost", "Show token usage"),
        ("/model", "Show project info"),
        ("/session", "Open session picker"),
        ("/init", "Create ./koteli/ project config"),
    ];
    let trimmed = chat.input.trim();
    let matching: Vec<&(&str, &str)> = cmd_pairs
        .iter()
        .filter(|(cmd, _)| cmd.starts_with(trimmed))
        .collect();
    let no_match = trimmed.len() > 1 && matching.is_empty();
    let display: Vec<&(&str, &str)> = if no_match {
        cmd_pairs.iter().collect()
    } else {
        matching
    };
    let sel = chat.slash_selection.min(display.len().saturating_sub(1));
    let cmd_lines: Vec<Line> = display
        .iter()
        .enumerate()
        .map(|(i, (cmd, desc))| {
            let is_sel = i == sel;
            let cmd_style = if is_sel {
                Style::default()
                    .fg(ACCENT)
                    .add_modifier(Modifier::BOLD)
                    .add_modifier(Modifier::REVERSED)
            } else {
                Style::default().fg(ACCENT).add_modifier(Modifier::BOLD)
            };
            let desc_style = if is_sel {
                Style::default()
                    .fg(MUTED_LIGHT)
                    .add_modifier(Modifier::ITALIC)
            } else {
                Style::default().fg(MUTED)
            };
            let mut line = Line::from(vec![
                Span::styled(*cmd, cmd_style),
                Span::styled(format!("  {desc}"), desc_style),
            ]);
            if is_sel {
                line = line.style(Style::default().bg(SELECTED));
            }
            line
        })
        .collect();

    let cmd_max_w = cmd_lines.iter().map(|l| l.width()).max().unwrap_or(0);
    let input_raw_w = chat
        .input
        .lines()
        .map(|l| l.chars().count())
        .max()
        .unwrap_or(0);
    let inner_w = cmd_max_w
        .max(input_raw_w)
        .min(input_area.width.saturating_sub(2) as usize)
        .max(1);

    let input_lines = if chat.agent_busy {
        let spinner = chat
            .thinking_anim
            .as_ref()
            .map(|a| a.current())
            .unwrap_or("⠸⠉");
        let phase = thinking_wave_phase;
        let spinner_spans: Vec<Span> = spinner
            .chars()
            .enumerate()
            .map(|(i, c)| {
                let angle = phase + i as f64 * 0.2;
                let shaped = angle + 0.35 * (2.0 * angle).sin();
                let w = (shaped.sin() + 1.0) * 0.5;
                let r = (90.0 + (245.0 - 90.0) * w) as u8;
                let g = (95.0 + (248.0 - 95.0) * w) as u8;
                let b = (105.0 + (250.0 - 105.0) * w) as u8;
                Span::styled(c.to_string(), Style::default().fg(Color::Rgb(r, g, b)))
            })
            .collect::<Vec<_>>();
        if chat.input.is_empty() {
            let text = "Thinking...";
            let text_spans: Vec<Span> = text
                .chars()
                .enumerate()
                .map(|(i, c)| {
                    let angle = phase + (spinner.len() + 1 + i) as f64 * 0.2;
                    let shaped = angle + 0.35 * (2.0 * angle).sin();
                    let w = (shaped.sin() + 1.0) * 0.5;
                    let r = (90.0 + (245.0 - 90.0) * w) as u8;
                    let g = (95.0 + (248.0 - 95.0) * w) as u8;
                    let b = (105.0 + (250.0 - 105.0) * w) as u8;
                    Span::styled(c.to_string(), Style::default().fg(Color::Rgb(r, g, b)))
                })
                .collect::<Vec<_>>();
            let mut spans = spinner_spans;
            spans.push(Span::raw(" "));
            spans.extend(text_spans);
            vec![Line::from(spans)]
        } else {
            let mut spans = spinner_spans;
            spans.push(Span::raw(" "));
            spans.push(Span::raw(chat.input.clone()));
            wrap_line_raw(&Line::from(spans), inner_w)
        }
    } else if chat.input.is_empty() {
        vec![Line::from(Span::raw(""))]
    } else {
        wrap_line_raw(&Line::from(Span::raw(chat.input.clone())), inner_w)
    };

    let sep = Line::from(Span::raw("─".repeat(inner_w)));

    let input_start_line = cmd_lines.len() + if no_match { 1 } else { 0 } + 1;

    let mut content = Vec::new();
    content.extend(cmd_lines);
    if no_match {
        content.push(Line::from(Span::styled(
            "  Command not found",
            Style::default().fg(ERROR),
        )));
    }
    content.push(sep);
    content.extend(input_lines.clone());

    let actual_max = content.iter().map(|l| l.width()).max().unwrap_or(0);
    let popup_w = (actual_max + 4).min(input_area.width as usize) as u16;
    let popup_h = (content.len() + 2) as u16;

    let popup_y = (input_area.y + input_area.height).saturating_sub(popup_h);

    let popup_area = Rect {
        x: input_area.x,
        y: popup_y,
        width: popup_w.max(4),
        height: popup_h,
    };

    let block = Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Plain)
        .border_style(Style::default().fg(ACCENT));

    f.render_widget(Clear, popup_area);
    f.render_widget(Paragraph::new(Text::from(content)).block(block), popup_area);

    if !(chat.agent_busy && chat.input.is_empty()) {
        let prefix_chars = if chat.agent_busy {
            chat.thinking_anim
                .as_ref()
                .map(|a| a.current().chars().count())
                .unwrap_or(0)
                + 1
        } else {
            0
        };
        let visible_cursor = prefix_chars
            + chat.input[..chat.cursor]
                .chars()
                .filter(|&c| c != '\n')
                .count();
        let mut cursor_visual_line = input_lines.len().saturating_sub(1);
        let mut cursor_visual_col = input_lines.last().map(|l| l.width()).unwrap_or(0);
        let mut char_count = 0;
        for (i, line) in input_lines.iter().enumerate() {
            let line_chars: usize = line.spans.iter().map(|s| s.content.chars().count()).sum();
            if char_count + line_chars > visible_cursor {
                cursor_visual_line = i;
                cursor_visual_col = visible_cursor - char_count;
                break;
            }
            char_count += line_chars;
        }
        let cursor_row = popup_area.y + 1 + input_start_line as u16 + cursor_visual_line as u16;
        let cursor_col = (popup_area.x + 1 + cursor_visual_col as u16)
            .min(popup_area.x + popup_area.width.saturating_sub(2));
        f.set_cursor_position((cursor_col, cursor_row));
    }
}

fn render_input(f: &mut Frame, chat: &ChatModel, thinking_wave_phase: f64, area: Rect) {
    let agent_color = chat.current_agent.color();
    let input_border = if chat.agent_busy { MUTED } else { agent_color };
    let title_text = chat.current_agent.name();
    let title_label = if chat.model_name.is_empty() {
        title_text.to_string()
    } else {
        format!("{title_text} ({})", chat.model_name)
    };
    let input_block = Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Plain)
        .border_style(Style::default().fg(input_border))
        .title(format!(" {title_label} "))
        .title_style(Style::default().fg(if chat.agent_busy { MUTED } else { agent_color }));
    let input_inner = (area.width.saturating_sub(2) as usize).max(1);
    let input_lines: Vec<Line> = if chat.agent_busy {
        let spinner = chat
            .thinking_anim
            .as_ref()
            .map(|a| a.current())
            .unwrap_or("⠸⠉");
        let phase = thinking_wave_phase;
        let spinner_spans: Vec<Span> = spinner
            .chars()
            .enumerate()
            .map(|(i, c)| {
                let angle = phase + i as f64 * 0.2;
                let shaped = angle + 0.35 * (2.0 * angle).sin();
                let w = (shaped.sin() + 1.0) * 0.5;
                let r = (90.0 + (245.0 - 90.0) * w) as u8;
                let g = (95.0 + (248.0 - 95.0) * w) as u8;
                let b = (105.0 + (250.0 - 105.0) * w) as u8;
                Span::styled(c.to_string(), Style::default().fg(Color::Rgb(r, g, b)))
            })
            .collect::<Vec<_>>();
        if chat.input.is_empty() {
            let text = "Thinking...";
            let text_spans: Vec<Span> = text
                .chars()
                .enumerate()
                .map(|(i, c)| {
                    let angle = phase + (spinner.len() + 1 + i) as f64 * 0.2;
                    let shaped = angle + 0.35 * (2.0 * angle).sin();
                    let w = (shaped.sin() + 1.0) * 0.5;
                    let r = (90.0 + (245.0 - 90.0) * w) as u8;
                    let g = (95.0 + (248.0 - 95.0) * w) as u8;
                    let b = (105.0 + (250.0 - 105.0) * w) as u8;
                    Span::styled(c.to_string(), Style::default().fg(Color::Rgb(r, g, b)))
                })
                .collect::<Vec<_>>();
            let mut spans = spinner_spans;
            spans.push(Span::raw(" "));
            spans.extend(text_spans);
            vec![Line::from(spans)]
        } else {
            let mut spans = spinner_spans;
            spans.push(Span::raw(" "));
            spans.push(Span::raw(chat.input.clone()));
            wrap_line_raw(&Line::from(spans), input_inner)
        }
    } else {
        wrap_line_raw(&Line::from(Span::raw(chat.input.clone())), input_inner)
    };
    f.render_widget(
        Paragraph::new(Text::from(input_lines.clone())).block(input_block),
        area,
    );

    if !(chat.agent_busy && chat.input.is_empty()) {
        let prefix_chars = if chat.agent_busy {
            chat.thinking_anim
                .as_ref()
                .map(|a| a.current().chars().count())
                .unwrap_or(0)
                + 1
        } else {
            0
        };
        let visible_cursor = chat.input[..chat.cursor]
            .chars()
            .filter(|&c| c != '\n')
            .count()
            + prefix_chars;
        let mut cursor_visual_line = input_lines.len().saturating_sub(1);
        let mut cursor_visual_col = input_lines.last().map(|l| l.width()).unwrap_or(0);
        let mut char_count = 0;
        for (i, line) in input_lines.iter().enumerate() {
            let line_chars: usize = line.spans.iter().map(|s| s.content.chars().count()).sum();
            if char_count + line_chars > visible_cursor {
                cursor_visual_line = i;
                cursor_visual_col = visible_cursor - char_count;
                break;
            }
            char_count += line_chars;
        }
        let cursor_col =
            (area.x + 1 + cursor_visual_col as u16).min(area.x + area.width.saturating_sub(2));
        let cursor_row = area.y + 1 + cursor_visual_line as u16;
        f.set_cursor_position((cursor_col, cursor_row));
    }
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

    fn pending_confirmation_for_test(details: &str, ask_mode: bool) -> PendingConfirmation {
        let (response_tx, _response_rx) = tokio::sync::oneshot::channel();
        PendingConfirmation {
            details: details.to_string(),
            name: "run_command".to_string(),
            response_tx,
            selection: 0,
            ask_text: String::new(),
            ask_mode,
            koteli_path: std::path::PathBuf::new(),
        }
    }

    #[test]
    fn slash_popup_is_hidden_while_confirmation_is_pending() {
        assert!(should_show_slash_pane_for_state("/ag", false, false));
        assert!(!should_show_slash_pane_for_state("/ag", true, false));
        assert!(!should_show_slash_pane_for_state("/ag", false, true));
    }

    #[test]
    fn new_session_page_only_shows_for_idle_blank_chat() {
        assert!(should_show_new_session_page_for_state(
            true, false, false, false
        ));
        assert!(!should_show_new_session_page_for_state(
            false, false, false, false
        ));
        assert!(!should_show_new_session_page_for_state(
            true, true, false, false
        ));
        assert!(!should_show_new_session_page_for_state(
            true, false, true, false
        ));
        assert!(!should_show_new_session_page_for_state(
            true, false, false, true
        ));
    }

    #[test]
    fn new_session_logo_render_lines_share_width() {
        let logo_width = new_session_logo_width() as usize;
        for line in NEW_SESSION_LOGO {
            let rendered = new_session_logo_line_text(line);
            assert_eq!(rendered.chars().count(), logo_width);
            assert!(rendered.starts_with(line));
        }
    }

    #[test]
    fn new_session_layout_centers_input_between_logo_and_tips() {
        let area = Rect {
            x: 0,
            y: 0,
            width: 100,
            height: 30,
        };

        let layout = new_session_layout(area, 3);

        assert_eq!(layout.input_area.width, NEW_SESSION_MAX_INPUT_WIDTH);
        assert_eq!(layout.input_area.x, 14);
        assert!(layout.logo_area.is_some());
        assert!(!layout.compact_logo);
        assert!(layout.tips_area.is_some());
        assert!(layout.logo_area.unwrap().y < layout.input_area.y);
        assert!(layout.tips_area.unwrap().y > layout.input_area.y);
    }

    #[test]
    fn new_session_layout_keeps_centered_input_on_small_terminals() {
        let area = Rect {
            x: 4,
            y: 2,
            width: 28,
            height: 6,
        };

        let layout = new_session_layout(area, 3);

        assert_eq!(layout.input_area.x, 6);
        assert_eq!(layout.input_area.width, 24);
        assert_eq!(layout.input_area.height, 3);
        assert!(layout.input_area.y >= area.y);
        assert!(
            layout.input_area.y.saturating_add(layout.input_area.height)
                <= area.y.saturating_add(area.height)
        );
        assert!(layout.tips_area.is_none());
    }

    #[test]
    fn shell_layout_uses_top_band_and_compact_input() {
        let area = Rect {
            x: 0,
            y: 0,
            width: 100,
            height: 30,
        };

        assert_eq!(shell_input_height(area), 3);
        assert_eq!(shell_output_band_height(area), SHELL_OUTPUT_BAND_HEIGHT);

        let short = Rect { height: 4, ..area };
        assert_eq!(shell_input_height(short), 3);
        assert_eq!(shell_output_band_height(short), 3);
    }

    #[test]
    fn shell_screen_layout_keeps_fresh_prompt_in_input_pane() {
        let parser = vt100::Parser::new(9, 20, 100);
        let screen = parser.screen().clone();

        assert_eq!(
            shell_screen_layout(&screen, 8, 1),
            ShellScreenLayout {
                output_offset: 0,
                output_source_rows: 0,
                input_offset: 0,
                input_source_rows: 1,
            }
        );
    }

    #[test]
    fn shell_screen_layout_splits_output_above_active_prompt() {
        let mut parser = vt100::Parser::new(9, 20, 100);
        parser.process(b"first line\r\nsecond line\r\nPS> ");
        let screen = parser.screen().clone();

        assert_eq!(
            shell_screen_layout(&screen, 8, 1),
            ShellScreenLayout {
                output_offset: 0,
                output_source_rows: 2,
                input_offset: 2,
                input_source_rows: 1,
            }
        );
    }

    #[test]
    fn shell_cursor_is_visible_in_the_region_that_contains_it() {
        let parser = vt100::Parser::new(5, 20, 100);
        let screen = parser.screen().clone();

        assert!(cursor_in_region(&screen, 0, 3));
        assert!(!cursor_in_region(&screen, 3, 2));

        let output_region = ScreenRegion {
            screen: &screen,
            row_offset: 0,
            rows: 3,
            source_rows: 3,
            cols: 20,
            show_cursor: cursor_in_region(&screen, 0, 3),
        };
        let input_region = ScreenRegion {
            screen: &screen,
            row_offset: 3,
            rows: 2,
            source_rows: 2,
            cols: 20,
            show_cursor: true,
        };

        assert!(!output_region.hide_cursor());
        assert!(input_region.hide_cursor());
    }

    #[test]
    fn shell_cursor_moves_to_input_region_for_fresh_prompt() {
        let parser = vt100::Parser::new(5, 20, 100);
        let screen = parser.screen().clone();
        let layout = shell_screen_layout(&screen, 4, 1);

        let output_region = ScreenRegion {
            screen: &screen,
            row_offset: layout.output_offset,
            rows: 4,
            source_rows: layout.output_source_rows,
            cols: 20,
            show_cursor: cursor_in_region(&screen, layout.output_offset, layout.output_source_rows),
        };
        let input_region = ScreenRegion {
            screen: &screen,
            row_offset: layout.input_offset,
            rows: 1,
            source_rows: layout.input_source_rows,
            cols: 20,
            show_cursor: true,
        };

        assert!(output_region.hide_cursor());
        assert!(!input_region.hide_cursor());
        assert_eq!(input_region.cursor_position(), (0, 0));
    }

    #[test]
    fn confirmation_lines_keep_buttons_visible_for_long_multiline_command() {
        let pc = pending_confirmation_for_test(
            "powershell -NoProfile -Command \"Remove-Item -Recurse -Force C:\\very\\long\\directory\\name\\with\\many\\segments\"\nsecond destructive line that should be clipped",
            false,
        );

        let lines = confirmation_lines(&pc, 32, 5);
        let text = lines_text(&lines).join("\n");

        assert!(lines.len() <= 5);
        assert!(lines.iter().all(|line| line.width() <= 32));
        assert!(text.contains("Allow once"));
        assert!(text.contains("Enter confirm"));
    }

    #[test]
    fn ask_confirmation_lines_keep_send_hint_visible_for_long_command() {
        let pc = pending_confirmation_for_test(
            "rm -rf target/some/really/long/path/that/wraps\nand another line",
            true,
        );

        let lines = confirmation_lines(&pc, 28, 4);
        let text = lines_text(&lines).join("\n");

        assert!(lines.len() <= 4);
        assert!(lines.iter().all(|line| line.width() <= 28));
        assert!(text.contains("Enter to send"));
    }

    #[test]
    fn user_message_uses_marker_background_and_no_bracket_prefix() {
        let lines = render_user_message("hello from the user message", 12);

        assert!(lines.len() > 3);
        assert_eq!(line_text(lines.first().unwrap()), " ".repeat(12));
        assert_eq!(line_text(lines.last().unwrap()), " ".repeat(12));
        for line in &lines {
            let text = line_text(line);
            assert!(!text.contains("[You]"));
            assert_eq!(line.width(), 12);
            assert_eq!(line.style.bg, Some(USER_BG));
            assert!(line.spans.iter().all(|span| span.style.bg == Some(USER_BG)));
        }

        let text_lines = &lines[USER_VERTICAL_PADDING..lines.len() - USER_VERTICAL_PADDING];
        for line in text_lines {
            let text = line_text(line);
            assert!(text.starts_with(' '));
        }
        assert!(
            line_text(&text_lines[0])
                .trim_start()
                .starts_with(USER_PREFIX)
        );
        assert!(
            text_lines
                .iter()
                .skip(1)
                .any(|line| !line_text(line).trim_start().starts_with(USER_PREFIX))
        );

        let marker_span = text_lines[0]
            .spans
            .iter()
            .find(|span| span.content.as_ref() == USER_PREFIX)
            .unwrap();
        let marker_style = marker_span.style;
        assert_eq!(marker_style.fg, Some(ACCENT));
        assert!(marker_style.add_modifier.contains(Modifier::BOLD));
    }

    #[test]
    fn user_message_marks_typed_lines_but_not_soft_wraps() {
        let lines = render_user_message("alpha beta gamma\nsecond typed line", 14);
        let text_lines = &lines[USER_VERTICAL_PADDING..lines.len() - USER_VERTICAL_PADDING];
        let text = lines_text(text_lines);

        assert!(text.len() >= 4);
        assert!(text.iter().all(|line| !line.contains("[You]")));
        assert!(text_lines.iter().all(|line| line.width() == 14));
        assert!(text_lines.iter().all(|line| line.style.bg == Some(USER_BG)));
        assert!(
            text_lines
                .iter()
                .all(|line| line.spans.iter().all(|span| span.style.bg == Some(USER_BG)))
        );

        let marked_rows: Vec<usize> = text
            .iter()
            .enumerate()
            .filter_map(|(idx, line)| line.trim_start().starts_with(USER_PREFIX).then_some(idx))
            .collect();
        assert_eq!(marked_rows, vec![0, 2]);

        for idx in [1usize, 3] {
            assert!(text[idx].starts_with("   "));
            assert!(!text[idx].trim_start().starts_with(USER_PREFIX));
        }
    }

    #[test]
    fn assistant_message_uses_rail_prefix_and_markdown_width() {
        let lines = render_assistant_message(
            "**bold** words that wrap across several lines",
            11,
            markdown::MarkdownRenderMode::Final,
        );
        let text = lines_text(&lines);

        assert!(lines.len() > 1);
        assert!(text[0].starts_with(ASSISTANT_PREFIX));
        assert!(
            text.iter()
                .skip(1)
                .all(|line| line.starts_with(ASSISTANT_RAIL))
        );
        assert!(text.iter().all(|line| !line.contains("[AI]")));
        assert!(text.join("\n").contains("bold"));
        assert!(lines.iter().all(|line| line.width() <= 11));

        let prefix_style = lines[0].spans[0].style;
        assert_eq!(prefix_style.fg, Some(SUCCESS));
        assert!(prefix_style.add_modifier.contains(Modifier::BOLD));
        let rail_style = lines[1].spans[0].style;
        assert_eq!(rail_style.fg, Some(SUCCESS));
        assert!(!rail_style.add_modifier.contains(Modifier::BOLD));
    }

    #[test]
    fn labeled_plain_entries_use_semantic_labels() {
        let tool_lines =
            render_labeled_plain_entry("tool", WARN, "run command with several arguments", 15);
        let tool_text = lines_text(&tool_lines);

        assert!(tool_lines.len() > 1);
        assert!(tool_text[0].starts_with("tool "));
        assert!(
            tool_text
                .iter()
                .skip(1)
                .all(|line| line.starts_with("     "))
        );
        assert!(tool_text.iter().all(|line| !line.contains("[Tool]")));
        assert!(tool_text.iter().all(|line| !line.contains("[OK]")));
        assert!(tool_text.iter().all(|line| !line.contains("[ERR]")));

        let label_style = tool_lines[0].spans[0].style;
        assert_eq!(label_style.fg, Some(WARN));
        assert!(label_style.add_modifier.contains(Modifier::BOLD));

        let ok_lines = render_labeled_plain_entry("ok", SUCCESS, "ready", 20);
        assert!(line_text(&ok_lines[0]).starts_with("ok "));
        assert!(!line_text(&ok_lines[0]).contains("["));
    }

    #[test]
    fn notification_content_wraps_within_pane_width() {
        let notifications = vec![ChatNotification {
            text: "A notification message that should wrap cleanly within the pane".into(),
            expires_at: std::time::Instant::now() + std::time::Duration::from_secs(5),
        }];

        let lines = render_notification_content(&notifications, 24);

        assert!(lines.len() > 1);
        assert!(lines.iter().all(|line| line.width() <= 24));
        assert!(line_text(&lines[0]).starts_with("A notification"));
        assert!(!lines_text(&lines).join("\n").contains("warn "));
    }

    #[test]
    fn notification_content_does_not_render_countdown() {
        let notifications = vec![ChatNotification {
            text: "Token usage: 10 / 100 (10.0%)".into(),
            expires_at: std::time::Instant::now() + std::time::Duration::from_secs(5),
        }];

        let text = lines_text(&render_notification_content(&notifications, 40)).join("\n");

        assert!(text.contains("Token usage"));
        assert!(!text.contains("00:"));
        assert!(!text.contains("info "));
        assert!(!text.contains("warn "));
        assert!(!text.contains("error "));
        assert!(!text.contains("expires"));
        assert!(!text.contains("remaining"));
    }

    #[test]
    fn generic_tool_call_uses_bordered_content_width_args() {
        let lines = render_tool_call_entry("[run_command] {\n  \"command\": \"ls\"\n}", 60);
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
                .any(|span| span.style.bg == Some(TOOL_CODE_BG))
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
        let lines = render_tool_call_entry(&call, 44);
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
        assert_eq!(add_line.style.fg, Some(TEXT));
        assert_eq!(add_line.style.bg, Some(TOOL_DIFF_ADD_BG));
        assert_eq!(add_line.spans[0].content.as_ref(), "1 ");
        assert_eq!(add_line.spans[0].style.fg, Some(MUTED));
        assert_eq!(add_line.spans[0].style.bg, Some(TOOL_DIFF_ADD_BG));
        assert_eq!(add_line.spans[1].content.as_ref(), "+");
        assert_eq!(add_line.spans[1].style.fg, Some(SUCCESS));
        assert_eq!(add_line.spans[1].style.bg, Some(TOOL_DIFF_ADD_BG));
        assert_ne!(add_line.spans[2].style.fg, Some(TEXT));
        assert_eq!(add_line.spans[2].style.bg, Some(TOOL_DIFF_ADD_BG));
    }

    #[test]
    fn write_file_modify_uses_side_by_side_full_line_diff_colors() {
        let args = serde_json::json!({
            "path": "src/lib.rs",
            "old_content": "let value = 1;\nkeep\n",
            "content": "let value = 2;\nkeep\nadded\n"
        });
        let call = format!(
            "[write_file] {}",
            serde_json::to_string_pretty(&args).unwrap()
        );
        let lines = render_tool_call_entry(&call, 52);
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
        assert_eq!(changed.spans[0].style.fg, Some(MUTED));
        assert_eq!(changed.spans[0].style.bg, Some(TOOL_DIFF_REMOVE_BG));
        assert_eq!(changed.spans[1].content.as_ref(), "-");
        assert_eq!(changed.spans[1].style.fg, Some(ERROR));
        assert_eq!(changed.spans[1].style.bg, Some(TOOL_DIFF_REMOVE_BG));
        assert_ne!(changed.spans[2].style.fg, Some(TEXT));
        assert_eq!(changed.spans[2].style.bg, Some(TOOL_DIFF_REMOVE_BG));
        let added_marker = changed
            .spans
            .iter()
            .find(|span| span.content.as_ref() == "+")
            .unwrap();
        assert_eq!(added_marker.style.fg, Some(SUCCESS));
        assert_eq!(added_marker.style.bg, Some(TOOL_DIFF_ADD_BG));

        let added_line = lines
            .iter()
            .find(|line| line_text(line).contains("+added"))
            .unwrap();
        assert_eq!(added_line.style.fg, Some(TEXT));
        assert_eq!(added_line.style.bg, Some(TOOL_DIFF_ADD_BG));
        assert_eq!(added_line.spans[0].content.as_ref(), "3 ");
        assert_eq!(added_line.spans[0].style.fg, Some(MUTED));
        assert_eq!(added_line.spans[1].content.as_ref(), "+");
        assert_eq!(added_line.spans[1].style.fg, Some(SUCCESS));
        assert_eq!(added_line.spans[2].style.bg, Some(TOOL_DIFF_ADD_BG));
    }

    #[test]
    fn response_footer_starts_with_agent_name_without_meta_label() {
        let lines = render_response_footer("Build|tokens 10|interrupted", 80);
        let text = line_text(&lines[0]);

        assert!(text.starts_with("Build"));
        assert!(!text.contains("meta"));
        assert!(!text.contains("["));
        assert_eq!(lines[0].spans[0].style.fg, Some(AgentType::Build.color()));
        assert!(
            lines[0].spans[0]
                .style
                .add_modifier
                .contains(Modifier::BOLD)
        );
    }
}
