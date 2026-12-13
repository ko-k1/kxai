mod diff;
mod heading;
mod output;

use ratatui::{
    style::Style,
    text::{Line, Span},
};

use crate::app::{ChatEntryRenderCache, ToolHeadingRenderCache};
use crate::markdown;
use crate::model::chat::ToolActionState;
use crate::theme::*;

use super::messages::render_labeled_plain_entry;

use self::diff::build_file_mutation_body;
use self::heading::{render_tool_heading, semantic_tool_heading};
use self::output::{
    CommandPreview, build_tool_output, command_live_lines, command_output_block, count_summary,
};

#[derive(Debug)]
struct ParsedToolCall<'a> {
    name: &'a str,
    args_text: &'a str,
    args: Option<serde_json::Value>,
    /// The progress lines after the call: a delegated task's or an agent's
    /// steps, each opening with `…`.
    progress: &'a str,
}

/// A tool call's rows before they are drawn: the heading, the body and
/// output parts, and the trailing toggle.
///
/// WHY: the decision of what a tool shows is shared; only drawing differs
/// between the line renderer and Render Blocks (ADR-0011).
struct RenderedToolCall {
    heading: Vec<Line<'static>>,
    parts: Vec<ToolPart>,
    toggle: Option<Line<'static>>,
    heading_cache: Option<ToolHeadingRenderCache>,
}

/// One piece of a tool call's body or output.
enum ToolPart {
    /// Rows drawn as they are; their text is the selectable content.
    Lines(Vec<Line<'static>>),
    /// A fenced code block in language `label`.
    Code { label: String, text: String },
    /// Source lines numbered from `start_line`, labelled with their path.
    GutterCode {
        label: String,
        text: String,
        start_line: usize,
    },
    /// Markdown output.
    Markdown(String),
    /// A folded command block, already laid out at the available width.
    Command(crate::render::BlockLayout),
}

impl ToolPart {
    /// Whether this part has nothing to draw, so it must not add blank rows.
    fn is_empty(&self) -> bool {
        matches!(self, Self::Command(layout) if layout.lines.is_empty())
    }
}

fn parse_tool_call_entry(text: &str) -> Option<ParsedToolCall<'_>> {
    // WHY split first: progress lines after the arguments would keep them
    // from parsing, and the call would lose its heading.
    let (text, progress) = crate::model::chat::split_progress(text);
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
        progress,
    })
}

#[cfg(test)]
pub(super) fn render_tool_call_entry(
    text: &str,
    avail: usize,
    action: Option<&ToolActionState>,
) -> Vec<Line<'static>> {
    render_tool_call_block(text, avail, action, &mut ChatEntryRenderCache::default())
        .lines
        .into_iter()
        .map(|line| line.line)
        .collect()
}

/// A tool call as Render Blocks (ADR-0011): the heading and toggle are
/// chrome; code and markdown sit on Surfaces; other rows are selectable text.
pub(super) fn render_tool_call_block(
    text: &str,
    avail: usize,
    action: Option<&ToolActionState>,
    cache: &mut ChatEntryRenderCache,
) -> crate::render::BlockLayout {
    use crate::render::{BlockLayout, MarkdownLayoutCache};

    let mut rendered = render_tool_call(text, avail, action);
    cache.tool_heading = rendered.heading_cache.take();
    // A call without a heading (unparsed) draws its rows as they are.
    let inset = !rendered.heading.is_empty();
    let (indent, width) = if inset {
        tool_body_inset(avail)
    } else {
        (0, avail)
    };
    let mut layout = BlockLayout::chrome(rendered.heading);
    let blank = || BlockLayout::chrome(vec![Line::default()]);
    let had_parts = !rendered.parts.is_empty();
    for part in rendered.parts {
        let fenced = |label: &str, text: &str| {
            let fence = code_fence_for(text);
            format!("{fence}{}\n{text}\n{fence}", label.trim())
        };
        let part = match part {
            ToolPart::Lines(rows) => BlockLayout::text_lines(rows),
            ToolPart::Code { label, text } => crate::render::tool_code_layout(
                &fenced(&label, &text),
                width,
                crate::render::active_profile(),
            ),
            ToolPart::GutterCode {
                label,
                text,
                start_line,
            } => gutter_code_layout(&label, &text, width, start_line),
            ToolPart::Markdown(text) => MarkdownLayoutCache::default().layout(
                &text,
                width,
                markdown::MarkdownRenderMode::Final,
                crate::render::active_profile(),
            ),
            ToolPart::Command(layout) => layout,
        };
        // Each part is set apart by a blank row, as the indent sets it in.
        if inset {
            layout.append(blank());
        }
        layout.append(if indent > 0 {
            part.prefixed(|_| Span::raw(" ".repeat(indent)))
        } else {
            part
        });
    }
    if inset && had_parts {
        layout.append(blank());
    }
    layout.append(BlockLayout::chrome(rendered.toggle.into_iter().collect()));
    layout
}

/// Numbered source lines on a code Surface: the path in the header, the line
/// numbers as chrome, the code as the projection.
fn gutter_code_layout(
    label: &str,
    text: &str,
    avail: usize,
    start_line: usize,
) -> crate::render::BlockLayout {
    use crate::render::{BlockLayout, Cell, Surface, push_grapheme, wrap_graphemes};
    use unicode_segmentation::UnicodeSegmentation;

    // Only the exact paging footer `read_file` appends is set apart from the
    // code; a source line that merely starts with `(` is still a source line.
    let (code, footer) = koteli_shared::text_window::split_footer(text);
    let code_lines: Vec<&str> = code.lines().collect();
    let lang = std::path::Path::new(label)
        .extension()
        .and_then(|extension| extension.to_str());
    let code_bg = theme().code_bg;
    let surface = Surface {
        bg: code_bg,
        accent: None,
        header: Some(if label.is_empty() { "code" } else { label }.to_string()),
        header_fg: theme().muted,
    };
    let content_width = surface.content_width(avail);
    let end_line = start_line.saturating_add(code_lines.len().saturating_sub(1));
    let gutter_width = gutter_width_for_line_number(end_line).min(content_width.saturating_sub(1));
    let code_width = content_width.saturating_sub(gutter_width).max(1);
    let gutter_style =
        Style::default()
            .fg(theme().muted_light)
            .bg(blend(code_bg, theme().background, 0.3));

    let mut projection = String::new();
    let mut rows: Vec<Vec<Cell>> = Vec::new();
    // WHY: the copy button copies the code, never the line numbers, which
    // are chrome outside the projection.
    for (idx, raw_line) in code_lines.iter().enumerate() {
        let number = start_line.saturating_add(idx);
        let mut cells = Vec::new();
        for span in markdown::highlight_code_line_spans(raw_line, lang, code_bg) {
            for grapheme in span.content.graphemes(true) {
                let start = projection.len();
                projection.push_str(grapheme);
                push_grapheme(
                    &mut cells,
                    grapheme,
                    span.style,
                    start..projection.len(),
                    crate::render::active_profile(),
                );
            }
        }
        projection.push('\n');
        for (row_idx, row) in wrap_graphemes(cells, code_width).into_iter().enumerate() {
            let gutter = if row_idx == 0 {
                format!("{number:>w$} ", w = gutter_width.saturating_sub(1))
            } else {
                " ".repeat(gutter_width)
            };
            rows.push(
                std::iter::once(Cell::chrome(gutter, gutter_style))
                    .chain(row)
                    .collect(),
            );
        }
    }
    if rows.is_empty() {
        rows.push(Vec::new());
    }
    let copies = 0..projection.len().saturating_sub(1);
    let mut rows = surface.frame_with_copy(rows, avail, Some(copies));
    let footer_style = Style::default().fg(theme().muted_light);
    for line in footer.map_or_else(Vec::new, |footer| footer.lines().collect()) {
        rows.push(vec![Cell::chrome(line.to_string(), footer_style)]);
    }
    BlockLayout::from_rows(&rows, projection)
}

fn render_tool_call(
    text: &str,
    avail: usize,
    action: Option<&ToolActionState>,
) -> RenderedToolCall {
    let Some(parsed) = parse_tool_call_entry(text) else {
        return RenderedToolCall {
            heading: Vec::new(),
            parts: vec![ToolPart::Lines(render_labeled_plain_entry(
                "tool",
                theme().warn,
                &markdown::strip_terminal_controls(text),
                avail,
            ))],
            toggle: None,
            heading_cache: None,
        };
    };

    // A command block keeps a preview even when it settles, so a long build
    // or Python run cannot flood the transcript; it keeps the newest rows,
    // the part a finished command's reader usually needs.
    let is_command = matches!(parsed.name, "bash" | "run_command");
    let running = matches!(action, Some(ToolActionState::Running { .. }));
    let collapsible = matches!(
        action,
        Some(ToolActionState::Finished { output, .. }) if !output.is_empty()
    );
    let expanded = match action {
        Some(ToolActionState::Running { expanded, .. })
        | Some(ToolActionState::Finished { expanded, .. }) => *expanded,
        _ => false,
    };
    let live_output = match action {
        Some(ToolActionState::Running { output, .. })
            if is_command && !output.trim().is_empty() =>
        {
            Some(output.as_str())
        }
        _ => None,
    };
    let render_body = if is_command {
        live_output.is_some() || collapsible
    } else {
        !collapsible || expanded
    };
    let finished = !running;

    let body_width = tool_body_inset(avail).1;
    let body = if matches!(parsed.name, "write_file" | "edit_file") {
        build_file_mutation_body(&parsed, body_width, action, render_body)
            .unwrap_or_else(|| build_generic_body(&parsed, render_body, finished))
    } else {
        build_generic_body(&parsed, render_body, finished)
    };
    let output = build_tool_output(&parsed, action, body_width, render_body, expanded);

    let heading = body.heading;
    // A running command's heading says how much has arrived without waiting
    // for the final result's own summary.
    let live_summary = match action {
        Some(ToolActionState::Running { total_lines, .. }) if is_command && *total_lines > 0 => {
            Some(count_summary(
                usize::try_from(*total_lines).unwrap_or(usize::MAX),
                "line",
                "lines",
            ))
        }
        _ => None,
    };
    let interactive_hint = match action {
        Some(ToolActionState::Running {
            interactive: true, ..
        }) => Some("interactive · Ctrl+X to answer".to_string()),
        _ => None,
    };
    let summary = [
        body.summary,
        live_summary,
        interactive_hint,
        output.as_ref().and_then(|out| out.summary.clone()),
    ]
    .into_iter()
    .flatten()
    .collect::<Vec<_>>()
    .join(" · ");
    let status = (!summary.is_empty()).then_some(summary);

    let heading_content = heading.clone();
    let heading = render_tool_heading(heading, status.as_deref(), action, avail);
    let heading_line_count = heading.len();

    let mut parts = Vec::new();
    let mut hidden_rows = 0;
    let mut has_command_block = false;
    if render_body {
        parts.extend(body.parts);
        if let Some(live) = live_output {
            let preview = if expanded {
                CommandPreview::All
            } else {
                CommandPreview::LiveTail
            };
            let (layout, hidden) =
                command_output_block(command_live_lines(live), body_width, preview, theme().warn);
            hidden_rows = hidden;
            if !layout.lines.is_empty() {
                has_command_block = true;
                parts.push(ToolPart::Command(layout));
            }
        }
        if let Some(output) = output {
            hidden_rows = hidden_rows.max(output.hidden_rows);
            // A command whose only output was the exit-code frame lays out no
            // rows; it stays a single heading line rather than a blank block.
            for part in output.parts {
                if part.is_empty() {
                    continue;
                }
                has_command_block |= matches!(part, ToolPart::Command(_));
                parts.push(part);
            }
        }
    }

    let toggle = if is_command {
        if expanded && has_command_block {
            Some(tool_toggle_line("show less"))
        } else if hidden_rows > 0 {
            Some(tool_toggle_line(&format!(
                "… +{} · show more",
                count_summary(hidden_rows, "row", "rows")
            )))
        } else {
            None
        }
    } else {
        (collapsible && expanded).then(|| tool_toggle_line("show less"))
    };

    RenderedToolCall {
        heading,
        parts,
        toggle,
        heading_cache: Some(ToolHeadingRenderCache {
            content: heading_content,
            status,
            line_count: heading_line_count,
        }),
    }
}

/// Redraw a running call's heading, which starts `lead` rows into `lines`
/// and `indent` columns in from the left of the `avail` columns.
pub(super) fn refresh_running_tool_heading(
    lines: &mut Vec<Line<'static>>,
    lead: usize,
    indent: usize,
    action: Option<&ToolActionState>,
    heading_cache: &mut Option<ToolHeadingRenderCache>,
    avail: usize,
) -> bool {
    let Some(action) = action else {
        return true;
    };
    let (content, status, old_line_count) = match action {
        ToolActionState::Running { .. } => match heading_cache.as_ref() {
            Some(cache) => (
                cache.content.clone(),
                cache.status.clone(),
                cache.line_count,
            ),
            None => return false,
        },
        ToolActionState::Finished { .. } => return true,
    };
    if lead + old_line_count > lines.len() {
        return false;
    }

    let heading = render_tool_heading(
        content.clone(),
        status.as_deref(),
        Some(action),
        avail.saturating_sub(indent),
    );
    let line_count = heading.len();
    let heading = heading.into_iter().map(|line| {
        if indent == 0 {
            return line;
        }
        let mut spans = vec![Span::raw(" ".repeat(indent))];
        spans.extend(line.spans);
        Line::from(spans)
    });
    lines.splice(lead..lead + old_line_count, heading);
    *heading_cache = Some(ToolHeadingRenderCache {
        content,
        status,
        line_count,
    });
    true
}

/// Heading plus the collapsible body rendered from the tool arguments.
struct ToolCallBody {
    heading: Vec<Span<'static>>,
    parts: Vec<ToolPart>,
    summary: Option<String>,
}

fn build_generic_body(parsed: &ParsedToolCall<'_>, render: bool, finished: bool) -> ToolCallBody {
    let (heading, show_args) = semantic_tool_heading(parsed, finished);
    let args_text = parsed.args_text.trim();
    let mut parts = if render && show_args && !args_text.is_empty() {
        vec![ToolPart::Code {
            label: "json".to_string(),
            text: args_text.to_string(),
        }]
    } else {
        Vec::new()
    };
    // WHY under the heading, folded with the body: a delegated task's or an
    // agent's steps show while it runs and when expanded (ADR-0024
    // Decision 7).
    let steps: Vec<Line<'static>> = parsed
        .progress
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .map(|line| {
            Line::from(Span::styled(
                line.to_owned(),
                Style::default().fg(theme().muted),
            ))
        })
        .collect();
    if render && !steps.is_empty() {
        parts.push(ToolPart::Lines(steps));
    }
    ToolCallBody {
        heading,
        parts,
        summary: None,
    }
}

/// A tool's body sits this far in from its heading, with a column free at
/// the right, as Claude Code and Codex indent tool output; a pane narrower
/// than `TOOL_INSET_MIN_WIDTH` keeps every column for content.
const TOOL_INDENT: usize = 2;

const TOOL_RIGHT_MARGIN: usize = 1;

const TOOL_INSET_MIN_WIDTH: usize = 20;

/// The body's left indent and the columns it may use.
pub(super) fn tool_body_inset(avail: usize) -> (usize, usize) {
    if avail < TOOL_INSET_MIN_WIDTH {
        (0, avail.max(1))
    } else {
        (TOOL_INDENT, avail - TOOL_INDENT - TOOL_RIGHT_MARGIN)
    }
}

/// What a call's heading and the composer say while the user's approval
/// holds the turn.
pub(crate) const WAITING_LABEL: &str = "waiting for your answer";

/// Underlining is reserved for the hovered row, so the resting state is colour only.
fn tool_toggle_line(text: &str) -> Line<'static> {
    Line::from(Span::styled(
        text.to_string(),
        Style::default().fg(theme().accent),
    ))
}

pub(super) fn is_tool_toggle_line(line: &Line<'_>) -> bool {
    line.spans.iter().any(|span| {
        let text = span.content.as_ref();
        text == "show less" || text.ends_with("· show more")
    })
}

fn gutter_width_for_line_number(line_number: usize) -> usize {
    let digits = line_number.max(1).to_string().len();
    digits.saturating_add(1)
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

#[cfg(test)]
mod tests;
