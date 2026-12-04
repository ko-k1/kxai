use ratatui::{
    style::{Color, Modifier, Style},
    text::{Line, Span},
};

use crate::app::{ChatEntryRenderCache, ToolHeadingRenderCache};
use crate::markdown;
use crate::model::chat::{ChatModel, ToolActionState};
use crate::theme::*;

use super::{messages::render_labeled_plain_entry, pad_line_to_width, wrap_line, wrap_line_raw};

const TOOL_SUMMARY_MAX_CHARS: usize = 60;
const TOOL_DIFF_LINE_LIMIT: usize = 160;
const SIDE_BY_SIDE_DIFF_MIN_WIDTH: usize = 48;

#[derive(Debug)]
struct ParsedToolCall<'a> {
    name: &'a str,
    args_text: &'a str,
    args: Option<serde_json::Value>,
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
    let parts = if render && show_args && !args_text.is_empty() {
        vec![ToolPart::Code {
            label: "json".to_string(),
            text: args_text.to_string(),
        }]
    } else {
        Vec::new()
    };
    ToolCallBody {
        heading,
        parts,
        summary: None,
    }
}

fn build_file_mutation_body(
    parsed: &ParsedToolCall<'_>,
    avail: usize,
    action_state: Option<&ToolActionState>,
    render: bool,
) -> Option<ToolCallBody> {
    let args = parsed.args.as_ref()?;
    let path = args.get("path").and_then(|value| value.as_str())?;
    let finished = !matches!(action_state, Some(ToolActionState::Running { .. }));
    let (verb, before, content) = if parsed.name == "edit_file" {
        (
            tense(finished, "Editing", "Edited"),
            Some(
                args.get("old_text")
                    .and_then(|value| value.as_str())?
                    .to_string(),
            ),
            args.get("new_text").and_then(|value| value.as_str())?,
        )
    } else {
        let historical = matches!(
            action_state,
            Some(ToolActionState::Finished { duration: None, .. })
        );
        (
            tense(finished, "Writing", "Wrote"),
            (!historical)
                .then(|| write_file_before_content(args))
                .flatten(),
            args.get("content").and_then(|value| value.as_str())?,
        )
    };

    let diff_rows = before
        .as_deref()
        .filter(|old| *old != content)
        .map(|old| {
            if parsed.name == "edit_file" {
                build_edit_diff_rows(path, old, content, &edit_result_source_lines(action_state))
            } else {
                build_modify_diff_rows(path, old, content)
            }
        })
        .unwrap_or_else(|| build_create_diff_rows(path, content));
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

/// The heading: icon, title, and duration on the left, `status` (such as
/// `3 matches`) ending where the body ends; it takes a row of its own when
/// both do not fit on one.
fn render_tool_heading(
    content: Vec<Span<'static>>,
    status: Option<&str>,
    action: Option<&ToolActionState>,
    avail: usize,
) -> Vec<Line<'static>> {
    let (label, color, elapsed) = match action {
        // WHY a word, not a clock: a call held by the user's approval is
        // not running (I-082 F15).
        Some(ToolActionState::Running {
            waiting_since: Some(_),
            animation,
            ..
        }) => (
            animation.current().to_string(),
            theme().warn,
            Some(WAITING_LABEL.to_owned()),
        ),
        Some(ToolActionState::Running {
            started_at,
            animation,
            waited,
            ..
        }) => (
            animation.current().to_string(),
            theme().warn,
            shown_elapsed(Some(crate::model::chat::running_elapsed(
                *started_at,
                *waited,
                None,
            ))),
        ),
        Some(ToolActionState::Finished {
            duration,
            succeeded,
            ..
        }) => (
            if *succeeded { "✓" } else { "✗" }.to_string(),
            if *succeeded {
                theme().success
            } else {
                theme().error
            },
            shown_elapsed(*duration),
        ),
        None => ("tool".to_string(), theme().warn, None),
    };

    let prefix_width = label.chars().count() + 1;
    let content_width = avail.saturating_sub(prefix_width).max(1);
    let mut content = content;
    if let Some(elapsed) = elapsed {
        content.extend([
            Span::styled(" · ", Style::default().fg(theme().muted)),
            Span::styled(elapsed, Style::default().fg(theme().muted)),
        ]);
    }

    let mut lines: Vec<Line<'static>> = wrap_line(&Line::from(content), content_width)
        .into_iter()
        .enumerate()
        .map(|(idx, line)| {
            let mut spans = if idx == 0 {
                vec![
                    Span::styled(
                        label.clone(),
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
        .collect();
    if let Some(status) = status.filter(|status| !status.is_empty()) {
        let (indent, body) = tool_body_inset(avail);
        let right = indent + body;
        let status_width = markdown::str_display_width(status);
        let style = Style::default().fg(theme().muted);
        let used = lines.last().map_or(0, Line::width);
        match lines.last_mut() {
            Some(last) if used + 2 + status_width <= right => {
                last.spans
                    .push(Span::raw(" ".repeat(right - used - status_width)));
                last.spans.push(Span::styled(status.to_string(), style));
            }
            _ => lines.push(Line::from(vec![
                Span::raw(" ".repeat(right.saturating_sub(status_width))),
                Span::styled(status.to_string(), style),
            ])),
        }
    }
    lines
}

/// A call's elapsed time as its heading shows it: none under a second, where
/// every call would read `0s` and the count only adds noise.
fn shown_elapsed(elapsed: Option<std::time::Duration>) -> Option<String> {
    elapsed
        .filter(|elapsed| *elapsed >= std::time::Duration::from_secs(1))
        .map(ChatModel::format_elapsed)
}

/// Heading verb tense: progressive while the call runs, past once it has finished.
fn tense(finished: bool, running: &'static str, done: &'static str) -> &'static str {
    if finished { done } else { running }
}

fn semantic_tool_heading(
    parsed: &ParsedToolCall<'_>,
    finished: bool,
) -> (Vec<Span<'static>>, bool) {
    let verb = |running, done| verb_span(tense(finished, running, done));
    let args = parsed.args.as_ref();
    let value = |key| {
        args.and_then(|args| args.get(key))
            .and_then(|value| value.as_str())
    };

    match parsed.name {
        "read_file" => value("path")
            .map(|path| vec![verb("Reading", "Read"), Span::raw(" "), path_span(path)])
            .map(|heading| (heading, false)),
        "bash" | "run_command" => value("command")
            .map(str::to_owned)
            .or_else(|| {
                value("program").map(|program| {
                    let arguments = args
                        .and_then(|args| args.get("args"))
                        .and_then(|args| args.as_array())
                        .into_iter()
                        .flatten()
                        .filter_map(|argument| argument.as_str())
                        .collect::<Vec<_>>()
                        .join(" ");
                    if arguments.is_empty() {
                        program.to_owned()
                    } else {
                        format!("{program} {arguments}")
                    }
                })
            })
            .map(|command| {
                let mut heading = vec![
                    verb("Running", "Ran"),
                    Span::raw(" "),
                    command_span(&command),
                ];
                if let Some(workdir) = value("workdir") {
                    heading.extend([
                        Span::styled(" in ", Style::default().fg(theme().muted)),
                        path_span(workdir),
                    ]);
                }
                (heading, false)
            }),
        "grep_code" => value("pattern").map(|pattern| {
            let mut heading = vec![
                verb("Searching", "Searched"),
                Span::raw(" "),
                pattern_span(pattern),
            ];
            if let Some(path) = value("path_glob") {
                heading.extend([
                    Span::styled(" in ", Style::default().fg(theme().muted)),
                    path_span(path),
                ]);
            }
            (heading, false)
        }),
        "search_files" => value("pattern")
            .map(|pattern| {
                vec![
                    verb("Finding", "Found"),
                    Span::raw(" "),
                    pattern_span(pattern),
                ]
            })
            .map(|heading| (heading, false)),
        "find_symbol" => value("name")
            .map(|name| vec![verb("Finding", "Found"), Span::raw(" "), pattern_span(name)])
            .map(|heading| (heading, false)),
        "find_references" => value("name")
            .map(|name| {
                vec![
                    verb("Finding references to", "Found references to"),
                    Span::raw(" "),
                    pattern_span(name),
                ]
            })
            .map(|heading| (heading, false)),
        "call_graph" => value("symbol")
            .map(|symbol| {
                let heading = if value("direction") == Some("callees") {
                    verb("Tracing callees of", "Traced callees of")
                } else {
                    verb("Tracing callers of", "Traced callers of")
                };
                vec![heading, Span::raw(" "), pattern_span(symbol)]
            })
            .map(|heading| (heading, false)),
        "module_graph" => value("module")
            .map(|module| {
                let heading = if value("direction") == Some("dependents") {
                    verb("Mapping dependents of", "Mapped dependents of")
                } else {
                    verb("Mapping dependencies of", "Mapped dependencies of")
                };
                vec![heading, Span::raw(" "), pattern_span(module)]
            })
            .map(|heading| (heading, false)),
        // `run_agent_task` is the retired client-side name, still in old sessions.
        "run_coding_task" | "run_agent_task" => value("description")
            .map(|description| {
                vec![
                    verb("Delegating", "Delegated"),
                    Span::raw(" "),
                    primary_span(description),
                ]
            })
            .map(|heading| (heading, false)),
        "learn_add" => value("content")
            .map(|content| {
                vec![
                    verb("Remembering", "Remembered"),
                    Span::raw(" "),
                    primary_span(content),
                ]
            })
            .map(|heading| (heading, false)),
        "learn_search" => value("query")
            .map(|query| {
                vec![
                    verb("Recalling", "Recalled"),
                    Span::raw(" "),
                    pattern_span(query),
                ]
            })
            .map(|heading| (heading, false)),
        "learn_consolidate" => Some((vec![verb("Consolidating", "Consolidated")], false)),
        _ => None,
    }
    .unwrap_or_else(|| {
        (
            vec![verb_span(&humanize_tool_name(parsed.name))],
            !parsed.args_text.trim().is_empty(),
        )
    })
}

fn verb_span(text: &str) -> Span<'static> {
    Span::styled(
        text.to_string(),
        Style::default()
            .fg(theme().text)
            .add_modifier(Modifier::BOLD),
    )
}

fn path_span(path: &str) -> Span<'static> {
    Span::styled(
        markdown::strip_terminal_controls(path),
        Style::default().fg(theme().link),
    )
}

/// A command in a tool call's heading, drawn as inline code is: in its
/// colour, with no background.
fn command_span(command: &str) -> Span<'static> {
    Span::styled(
        markdown::strip_terminal_controls(command),
        Style::default().fg(theme().inline_code_fg),
    )
}

fn pattern_span(pattern: &str) -> Span<'static> {
    Span::styled(
        markdown::strip_terminal_controls(pattern),
        Style::default().fg(theme().warn),
    )
}

fn primary_span(text: &str) -> Span<'static> {
    Span::styled(
        markdown::strip_terminal_controls(text),
        Style::default().fg(theme().accent_alt),
    )
}

fn humanize_tool_name(name: &str) -> String {
    let words = markdown::strip_terminal_controls(name).replace(['_', '-'], " ");
    let mut chars = words.chars();
    match chars.next() {
        Some(first) => first.to_uppercase().collect::<String>() + chars.as_str(),
        None => "Tool".to_string(),
    }
}

/// The finished tool result: its rendered body plus the one-line heading summary.
struct ToolOutput {
    parts: Vec<ToolPart>,
    summary: Option<String>,
    /// Display rows a folded command block left behind its preview.
    hidden_rows: usize,
}

fn build_tool_output(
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

fn count_summary(count: usize, one: &str, many: &str) -> String {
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
enum CommandPreview {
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
fn command_live_lines(output: &str) -> Vec<Line<'static>> {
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
fn command_output_block(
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

#[derive(Debug, Clone, PartialEq, Eq)]
enum ToolDiffRow {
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

fn build_edit_diff_rows(
    path: &str,
    before: &str,
    after: &str,
    source_lines: &[usize],
) -> Vec<ToolDiffRow> {
    let mut rows = diff_file_headers(path);
    if source_lines.is_empty() {
        rows.extend(build_line_diff_rows_at(before, after, None, None));
    } else {
        let before_line_count = before.lines().count();
        let after_line_count = after.lines().count();
        for (index, source_line) in source_lines.iter().copied().enumerate() {
            if index > 0 {
                rows.push(ToolDiffRow::Omitted);
            }
            let new_source_line = if after_line_count >= before_line_count {
                source_line.saturating_add(
                    after_line_count
                        .saturating_sub(before_line_count)
                        .saturating_mul(index),
                )
            } else {
                source_line.saturating_sub(
                    before_line_count
                        .saturating_sub(after_line_count)
                        .saturating_mul(index),
                )
            };
            rows.extend(build_line_diff_rows_at(
                before,
                after,
                Some(source_line),
                Some(new_source_line),
            ));
        }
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

fn tool_diff_row_line(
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
    let mut line = Line::from(spans);
    pad_line_to_width(&mut line, width, fill_style);
    line
}

/// `text` in exactly `width` terminal cells: cut with an ellipsis, or padded.
///
/// WHY cells, not chars: a wide (CJK) character fills two cells, so a cell
/// counted by chars pushes the next column off the pane.
fn fit_cell(text: &str, width: usize) -> String {
    let mut out = markdown::ellipsize(text, width);
    let pad = width.saturating_sub(markdown::str_display_width(&out));
    out.extend(std::iter::repeat_n(' ', pad));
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

    fn finished(output: impl Into<String>, succeeded: bool, expanded: bool) -> ToolActionState {
        ToolActionState::Finished {
            duration: None,
            succeeded,
            output: output.into(),
            expanded,
        }
    }

    fn running(output: &str, total_lines: u64, expanded: bool) -> ToolActionState {
        let mut action = ToolActionState::running("call-1".into());
        let ToolActionState::Running {
            output: live,
            total_lines: lines,
            expanded: is_expanded,
            ..
        } = &mut action
        else {
            unreachable!();
        };
        *live = output.into();
        *lines = total_lines;
        *is_expanded = expanded;
        action
    }

    /// F15: a call held by an approval prompt shows that it waits instead
    /// of a running clock.
    #[test]
    fn a_call_waiting_on_approval_shows_a_wait_not_a_clock() {
        use std::time::{Duration, Instant};
        let mut action = ToolActionState::running("call-1".into());
        let ToolActionState::Running {
            started_at,
            waiting_since,
            ..
        } = &mut action
        else {
            unreachable!();
        };
        *started_at = Instant::now() - Duration::from_secs(132);
        *waiting_since = Some(Instant::now() - Duration::from_secs(130));
        let text = |action: &ToolActionState| {
            render_tool_heading(
                vec![Span::raw("Delegating add sub")],
                None,
                Some(action),
                80,
            )
            .iter()
            .flat_map(|line| line.spans.iter().map(|span| span.content.to_string()))
            .collect::<String>()
        };

        let waiting = text(&action);
        assert!(waiting.contains(WAITING_LABEL), "{waiting}");
        assert!(!waiting.contains("2m"), "{waiting}");

        if let ToolActionState::Running {
            waiting_since,
            waited,
            ..
        } = &mut action
        {
            *waited = waiting_since.take().unwrap().elapsed();
        }
        let resumed = text(&action);
        assert!(
            resumed.contains("2s"),
            "the wait is left out once answered: {resumed}"
        );
    }

    #[test]
    fn running_heading_refresh_preserves_static_body_and_handles_wider_elapsed_time() {
        use std::time::{Duration, Instant};

        let mut action = ToolActionState::running("call".into());
        let ToolActionState::Running { started_at, .. } = &mut action else {
            unreachable!();
        };
        *started_at = Instant::now() - Duration::from_secs(3_599);
        let mut cache = ChatEntryRenderCache::default();
        let mut lines: Vec<Line<'static>> = render_tool_call_block(
            r#"[custom_tool] {"command":"cargo test","path":"src/lib.rs"}"#,
            28,
            Some(&action),
            &mut cache,
        )
        .lines
        .into_iter()
        .map(|line| line.line)
        .collect();
        let heading_lines = cache
            .tool_heading
            .as_ref()
            .expect("running action should cache its heading")
            .line_count;
        let body = lines[heading_lines..].to_vec();

        let ToolActionState::Running { started_at, .. } = &mut action else {
            unreachable!();
        };
        *started_at = Instant::now() - Duration::from_secs(3_600);
        assert!(refresh_running_tool_heading(
            &mut lines,
            0,
            0,
            Some(&action),
            &mut cache.tool_heading,
            28
        ));
        let heading_lines = cache.tool_heading.as_ref().unwrap().line_count;
        assert!(
            lines_text(&lines[..heading_lines])
                .join(" ")
                .contains("1h 00m 00s")
        );
        assert_eq!(&lines[heading_lines..], body);

        let uncached = ToolActionState::running("missing".into());
        let mut sentinel = vec![Line::from("body")];
        let mut missing_heading = None;
        assert!(!refresh_running_tool_heading(
            &mut sentinel,
            0,
            0,
            Some(&uncached),
            &mut missing_heading,
            28
        ));
        assert_eq!(lines_text(&sentinel), ["body"]);
    }

    #[test]
    fn a_running_call_keeps_its_lead_row_on_refresh() {
        use std::time::{Duration, Instant};

        let mut action = ToolActionState::running("call".into());
        let ToolActionState::Running { started_at, .. } = &mut action else {
            unreachable!();
        };
        *started_at = Instant::now() - Duration::from_millis(200);
        let mut cache = ChatEntryRenderCache::default();
        let mut lines = vec![Line::default()];
        lines.extend(
            render_tool_call_block(
                r#"[run_command] {"command":"cargo test"}"#,
                60,
                Some(&action),
                &mut cache,
            )
            .lines
            .into_iter()
            .map(|line| line.line),
        );
        assert_eq!(lines_text(&lines[1..2]), ["⠋ Running cargo test"]);

        let ToolActionState::Running { started_at, .. } = &mut action else {
            unreachable!();
        };
        *started_at = Instant::now() - Duration::from_secs(3);
        assert!(refresh_running_tool_heading(
            &mut lines,
            1,
            0,
            Some(&action),
            &mut cache.tool_heading,
            60
        ));
        assert_eq!(lines_text(&lines), ["", "⠋ Running cargo test · 3s"]);

        // An indented call's redrawn heading keeps its indent.
        let mut indented = vec![Line::default(), Line::from(" ⠋ Running cargo test")];
        let mut heading = cache.tool_heading.take();
        heading.as_mut().unwrap().line_count = 1;
        assert!(refresh_running_tool_heading(
            &mut indented,
            1,
            1,
            Some(&action),
            &mut heading,
            60
        ));
        assert_eq!(lines_text(&indented), ["", " ⠋ Running cargo test · 3s"]);
    }

    #[test]
    fn instant_calls_drop_their_elapsed_time() {
        assert_eq!(shown_elapsed(None), None);
        assert_eq!(
            shown_elapsed(Some(std::time::Duration::from_millis(999))),
            None
        );
        assert_eq!(
            shown_elapsed(Some(std::time::Duration::from_millis(2_300))).as_deref(),
            Some("2s")
        );
    }

    #[test]
    fn unknown_tool_call_uses_humanized_heading_and_pretty_json() {
        let lines = render_tool_call_entry("[custom_tool] {\n  \"command\": \"ls\"\n}", 60, None);
        let text = lines_text(&lines);
        let joined = text.join("\n");

        assert!(text[0].starts_with("tool Custom tool"));
        assert!(joined.contains("json"));
        assert!(joined.contains("\"command\""));
        assert!(!joined.contains("[custom_tool]"));
        // A code Surface, not a box.
        assert!(!joined.contains(['▁', '▔', '▏', '▕']));
        assert!(lines.iter().all(|line| line.width() <= 60));
        assert!(
            lines
                .iter()
                .flat_map(|line| &line.spans)
                .any(|span| span.style.bg == Some(theme().code_bg))
        );
    }

    #[test]
    fn known_tools_use_semantic_headings_and_spans() {
        let cases = [
            (
                r#"[read_file] {"path":"src/lib.rs"}"#,
                "tool Read src/lib.rs",
            ),
            (
                r#"[run_command] {"command":"cargo test","workdir":"apps/tui"}"#,
                "tool Ran cargo test in apps/tui",
            ),
            (
                r#"[bash] {"command":"cargo test","workdir":"apps/tui"}"#,
                "tool Ran cargo test in apps/tui",
            ),
            (
                r#"[grep_code] {"pattern":"ChatModel","path_glob":"*.rs"}"#,
                "tool Searched ChatModel in *.rs",
            ),
            (
                r#"[search_files] {"pattern":"**/*.rs"}"#,
                "tool Found **/*.rs",
            ),
            (
                r#"[run_coding_task] {"description":"add a parser","targets":["src/parse.rs"]}"#,
                "tool Delegated add a parser",
            ),
            (
                r#"[run_agent_task] {"description":"fix the parser"}"#,
                "tool Delegated fix the parser",
            ),
            (
                r#"[find_symbol] {"name":"Parser::new"}"#,
                "tool Found Parser::new",
            ),
            (
                r#"[find_references] {"name":"helper"}"#,
                "tool Found references to helper",
            ),
            (
                r#"[call_graph] {"symbol":"tokenize","direction":"callees"}"#,
                "tool Traced callees of tokenize",
            ),
            (
                r#"[call_graph] {"symbol":"tokenize","direction":"callers"}"#,
                "tool Traced callers of tokenize",
            ),
            (
                r#"[learn_add] {"content":"prefer stdlib"}"#,
                "tool Remembered prefer stdlib",
            ),
            (
                r#"[learn_search] {"query":"parser"}"#,
                "tool Recalled parser",
            ),
            (r#"[learn_consolidate] {}"#, "tool Consolidated"),
        ];

        for (call, expected) in cases {
            let lines = render_tool_call_entry(call, 80, None);
            assert_eq!(line_text(&lines[0]), expected);
            assert!(!lines_text(&lines).join("\n").contains("json"));
        }

        let run = render_tool_call_entry(
            r#"[run_command] {"command":"cargo test","workdir":"apps/tui"}"#,
            80,
            None,
        );
        assert!(run[0].spans.iter().any(|span| {
            span.content.as_ref() == "cargo test"
                && span.style.fg == Some(theme().inline_code_fg)
                && span.style.bg.is_none()
        }));
        assert!(run[0].spans.iter().any(|span| {
            span.content.as_ref() == "apps/tui" && span.style.fg == Some(theme().link)
        }));
    }

    #[test]
    fn heading_verbs_are_progressive_while_running_and_past_once_finished() {
        let cases = [
            (
                r#"[read_file] {"path":"a.rs"}"#,
                "Reading a.rs",
                "Read a.rs",
            ),
            (r#"[bash] {"command":"ls"}"#, "Running ls", "Ran ls"),
            (
                r#"[write_file] {"path":"a.rs","content":"x"}"#,
                "Writing a.rs",
                "Wrote a.rs",
            ),
            (
                r#"[edit_file] {"path":"a.rs","old_text":"x","new_text":"y"}"#,
                "Editing a.rs",
                "Edited a.rs",
            ),
            (
                r#"[grep_code] {"pattern":"x"}"#,
                "Searching x",
                "Searched x",
            ),
            (
                r#"[run_coding_task] {"description":"fix it","targets":["a.rs"]}"#,
                "Delegating fix it",
                "Delegated fix it",
            ),
            (r#"[find_symbol] {"name":"x"}"#, "Finding x", "Found x"),
            (
                r#"[call_graph] {"symbol":"x","direction":"callers"}"#,
                "Tracing callers of x",
                "Traced callers of x",
            ),
            (
                r#"[module_graph] {"module":"koteli_core","direction":"dependents"}"#,
                "Mapping dependents of koteli_core",
                "Mapped dependents of koteli_core",
            ),
            (
                r#"[module_graph] {"module":"src/a.rs","direction":"dependencies"}"#,
                "Mapping dependencies of src/a.rs",
                "Mapped dependencies of src/a.rs",
            ),
            (r#"[custom_tool] {}"#, "Custom tool", "Custom tool"),
        ];

        for (call, running, done) in cases {
            let active = ToolActionState::running("call".into());
            let running_heading = line_text(&render_tool_call_entry(call, 80, Some(&active))[0]);
            assert!(
                running_heading.contains(running),
                "{call}: {running_heading:?}"
            );
            let done_heading =
                line_text(&render_tool_call_entry(call, 80, Some(&finished("ok", true, false)))[0]);
            assert!(done_heading.contains(done), "{call}: {done_heading:?}");
        }
    }

    #[test]
    fn finished_tools_collapse_to_a_single_heading_line_with_a_summary() {
        let cases = [
            (
                r#"[read_file] {"path":"src/lib.rs"}"#,
                "fn main() {}\nfn other() {}",
                "Read src/lib.rs · 2 lines",
            ),
            (
                r#"[grep_code] {"pattern":"value"}"#,
                "src/lib.rs:12: let value = true;",
                "· 1 match",
            ),
            (
                r#"[search_files] {"pattern":"**/*.rs"}"#,
                "src/lib.rs\nsrc/main.rs\nsrc/app/mod.rs",
                "Found **/*.rs · 3 matches",
            ),
            (
                r#"[run_coding_task] {"description":"add a parser","targets":["src/parse.rs"]}"#,
                "Coding task task-1 merged: its change is applied to the working tree.\nTargets: src/parse.rs",
                "Delegated add a parser · merged: its change is applied to the working tree.",
            ),
            (
                r#"[find_symbol] {"name":"new"}"#,
                "2 definitions of `new`:\nsrc/a.rs:3  method  A::new  pub\nsrc/b.rs:3  method  B::new  pub",
                "Found new · 2 definitions of `new`",
            ),
            (
                r#"[call_graph] {"symbol":"run","direction":"callees"}"#,
                "Callees of run (src/a.rs:1), 2 levels deep:\n- step  src/a.rs:4  [by name; line 2]\n  - leaf  src/a.rs:6  [by name; line 5]\n(Syntactic index of 1 Rust file.)",
                "Traced callees of run · 2 edges",
            ),
            (
                r#"[call_graph] {"symbol":"refresh","direction":"callers"}"#,
                "Callers of S::refresh (src/a.rs:9), 1 level deep:\n+ 2 callers call .refresh() on a value whose type syntax cannot see\n(Syntactic index of 1 Rust file.)",
                "Traced callers of refresh · 0 edges, more by name only",
            ),
            (
                r#"[module_graph] {"module":"src/a.rs","direction":"dependencies"}"#,
                "`src/a.rs` depends on 1 file and 1 outside crate (line numbers are where it names them):\n- src/b.rs  [line 1]\n- serde (outside the index)  [line 2]\n(Syntactic index of 2 Rust files.)",
                "Mapped dependencies of src/a.rs · 2 modules",
            ),
            ("[custom_tool] {}", r#"{"enabled":true}"#, "· 1 line"),
        ];

        for (call, output, summary) in cases {
            let collapsed = render_tool_call_entry(call, 80, Some(&finished(output, true, false)));
            assert_eq!(collapsed.len(), 1, "{call} should collapse to one line");
            assert!(
                heading_text(&collapsed[0]).contains(summary),
                "{call} heading should carry {summary:?}: {:?}",
                heading_text(&collapsed[0])
            );

            let expanded = render_tool_call_entry(call, 80, Some(&finished(output, true, true)));
            assert!(expanded.len() > 1, "{call} should expand");
            assert!(heading_text(&expanded[0]).contains(summary));
            assert_eq!(line_text(expanded.last().unwrap()), "show less");
        }
    }

    #[test]
    fn bash_output_uses_the_code_background() {
        let call = r#"[bash] {"command":"ls"}"#;
        let output = "exit code: 0\nstdout:\nfile.txt";
        let lines = render_tool_call_entry(call, 60, Some(&finished(output, true, false)));
        let body: Vec<&Line<'static>> = lines
            .iter()
            .filter(|line| line_text(line).trim_start().starts_with("▌ "))
            .collect();

        assert_eq!(body.len(), 1, "{lines:#?}");
        let visible: Vec<_> = body[0]
            .spans
            .iter()
            .filter(|span| !span.content.trim().is_empty())
            .collect();
        assert!(!visible.is_empty(), "{lines:#?}");
        for span in visible {
            assert_eq!(
                span.style.bg,
                Some(theme().code_bg),
                "the command output span {:?} must use the code background",
                span.content
            );
        }
    }

    #[test]
    fn finished_bash_keeps_the_last_four_rows_and_expands() {
        let call = r#"[bash] {"command":"python3 run.py"}"#;
        let output = "exit code: 0\nstdout:\nline 1\nline 2\nline 3\nline 4\nline 5\nline 6";
        let collapsed = render_tool_call_entry(call, 60, Some(&finished(output, true, false)));
        let text = lines_text(&collapsed);
        assert!(heading_text(&collapsed[0]).contains("6 lines"), "{text:#?}");
        let body: Vec<&Line<'static>> = collapsed
            .iter()
            .filter(|line| line_text(line).trim_start().starts_with("▌ "))
            .collect();
        assert_eq!(body.len(), 4, "a four-row tail preview: {text:#?}");
        assert!(
            text.iter().any(|line| line.contains("+2 rows · show more")),
            "{text:#?}"
        );
        assert!(
            !text.iter().any(|line| line.contains("line 1")),
            "the earliest rows stay hidden: {text:#?}"
        );
        assert!(text.iter().any(|line| line.contains("line 3")));
        assert!(
            text.iter().any(|line| line.contains("line 6")),
            "the newest rows stay visible: {text:#?}"
        );

        let expanded = render_tool_call_entry(call, 60, Some(&finished(output, true, true)));
        let text = lines_text(&expanded);
        assert!(text.iter().any(|line| line.contains("line 1")), "{text:#?}");
        assert!(text.iter().any(|line| line.contains("line 6")), "{text:#?}");
        assert_eq!(text.last().unwrap(), "show less");

        // A failed command folds the same way and keeps the error accent.
        let failed = "exit code: 2\nstdout:\nout 1\nout 2\nout 3\nout 4\nstderr:\nerr 1\nerr 2";
        let collapsed = render_tool_call_entry(call, 60, Some(&finished(failed, false, false)));
        let text = lines_text(&collapsed);
        let body = collapsed
            .iter()
            .filter(|line| line_text(line).trim_start().starts_with("▌ "))
            .count();
        assert_eq!(body, 4, "{text:#?}");
        assert!(
            text.iter().any(|line| line.contains("+2 rows · show more")),
            "{text:#?}"
        );
        let accent = collapsed
            .iter()
            .flat_map(|line| line.spans.iter())
            .find(|span| span.content.contains('▌'))
            .expect("the failed command body has an accent bar");
        assert_eq!(
            accent.style.fg,
            Some(theme().error),
            "the failed command keeps its error accent: {text:#?}"
        );
        assert!(
            text.iter().any(|line| line.contains("err 2")),
            "a failed command keeps its newest rows: {text:#?}"
        );
    }

    #[test]
    fn running_bash_shows_a_four_row_live_tail_and_expands() {
        let call = r#"[bash] {"command":"make"}"#;
        let output = "line 1\nline 2\nline 3\nline 4\nline 5\nline 6";
        let collapsed = render_tool_call_entry(call, 60, Some(&running(output, 6, false)));
        let text = lines_text(&collapsed);
        assert!(heading_text(&collapsed[0]).contains("6 lines"), "{text:#?}");
        let body = collapsed
            .iter()
            .filter(|line| line_text(line).trim_start().starts_with("▌ "))
            .count();
        assert_eq!(body, 4, "a four-row live tail: {text:#?}");
        assert!(text.iter().any(|line| line.contains("line 6")), "{text:#?}");
        assert!(
            !text.iter().any(|line| line.contains("line 1")),
            "the oldest rows stay hidden: {text:#?}"
        );
        assert!(
            text.iter().any(|line| line.contains("+2 rows · show more")),
            "{text:#?}"
        );

        let expanded = render_tool_call_entry(call, 60, Some(&running(output, 6, true)));
        let text = lines_text(&expanded);
        assert!(
            text.iter().any(|line| line.contains("line 1")),
            "the whole tail shows: {text:#?}"
        );
        assert_eq!(text.last().unwrap(), "show less");
    }

    #[test]
    fn running_bash_sanitizes_live_terminal_controls() {
        let call = r#"[bash] {"command":"make"}"#;
        let output = "\u{1b}[31mred\u{1b}[0m\n10%\r20%";
        let lines = render_tool_call_entry(call, 60, Some(&running(output, 2, false)));
        let text = lines_text(&lines);
        assert!(text.iter().any(|line| line.contains("red")), "{text:#?}");
        assert!(
            !text
                .iter()
                .any(|line| line.contains('\u{1b}') || line.contains("[31m")),
            "escape sequences are stripped: {text:#?}"
        );
        assert!(text.iter().any(|line| line.contains("20%")), "{text:#?}");
        assert!(
            !text.iter().any(|line| line.contains("10%20%")),
            "a carriage return keeps its last segment: {text:#?}"
        );
    }

    #[test]
    fn finished_bash_without_output_stays_one_line() {
        let call = r#"[bash] {"command":"mkdir out"}"#;
        for output in ["exit code: 0", "exit code: 0\nstdout:\n", "exit code: 3"] {
            let lines = render_tool_call_entry(call, 60, Some(&finished(output, true, false)));
            assert_eq!(
                lines.len(),
                1,
                "{output:?} stays one heading line: {lines:#?}"
            );
        }
    }

    #[test]
    fn a_failed_coding_task_summarizes_its_outcome_without_the_task_id() {
        let call = r#"[run_coding_task] {"description":"add a parser","targets":["src/parse.rs"]}"#;
        let output = "Coding task task-01a0c7df failed: Validation failed\nNothing was applied.";

        let collapsed = render_tool_call_entry(call, 80, Some(&finished(output, false, false)));

        let heading = heading_text(&collapsed[0]);
        assert!(
            heading.contains("· failed: Validation failed"),
            "{heading:?}"
        );
        assert!(!heading.contains("task-01a0c7df"), "{heading:?}");
        // Any other failed tool keeps its whole first line.
        let other = render_tool_call_entry(
            r#"[custom_tool] {}"#,
            80,
            Some(&finished("Coding task x failed", false, false)),
        );
        assert!(heading_text(&other[0]).contains("· Coding task x failed"));
    }

    #[test]
    fn a_paged_read_counts_only_file_lines_in_its_summary() {
        let call = r#"[read_file] {"path":"src/lib.rs","offset":3,"limit":2}"#;
        let output = "line3\nline4\n(lines 3–4 of 9 total)\n(use offset=5 to read more)";

        let collapsed = render_tool_call_entry(call, 80, Some(&finished(output, true, false)));

        assert!(
            heading_text(&collapsed[0]).contains("· 2 lines"),
            "{:?}",
            heading_text(&collapsed[0])
        );
    }

    #[test]
    fn a_paged_read_numbers_only_file_lines_and_keeps_the_footer_outside_the_box() {
        let output = "line3\nline4\n(lines 3–4 of 9 total)\n(use offset=5 to read more)";

        let lines = render_code_block_with_gutter_at("src/lib.rs", output, 60, 3);
        let text: Vec<String> = lines.iter().map(line_text).collect();

        let boxed: Vec<&String> = text
            .iter()
            .skip(1)
            .filter(|line| line.starts_with(' '))
            .collect();
        assert_eq!(
            boxed.len(),
            2,
            "only the two file lines are boxed: {text:#?}"
        );
        assert!(
            boxed[0].contains("3 line3") && boxed[1].contains("4 line4"),
            "{text:#?}"
        );
        assert_eq!(text[text.len() - 2], "(lines 3–4 of 9 total)");
        assert_eq!(text[text.len() - 1], "(use offset=5 to read more)");
    }

    #[test]
    fn a_source_line_starting_with_a_parenthesis_stays_in_the_code_block() {
        let output = "(defun square (x)\n  (* x x))\n(square 4)";

        let lines = render_code_block_with_gutter_at("sq.lisp", output, 60, 1);
        let boxed = lines
            .iter()
            .map(line_text)
            .skip(1)
            .filter(|line| line.starts_with(' '))
            .count();

        assert_eq!(boxed, 3, "every source line belongs in the box");
    }

    #[test]
    fn failed_tool_heading_summarises_the_error() {
        let lines = render_tool_call_entry(
            r#"[read_file] {"path":"src/missing.rs"}"#,
            80,
            Some(&finished("no such file: src/missing.rs", false, false)),
        );

        assert_eq!(lines.len(), 1);
        assert!(heading_text(&lines[0]).contains("· no such file: src/missing.rs"));
    }

    #[test]
    fn write_file_heading_summarises_the_diff() {
        let call = format!(
            "[write_file] {}",
            serde_json::json!({
                "path": "src/lib.rs",
                "old_content": "let value = 1;\ndrop(value);\n",
                "content": "let value = 2;\n"
            })
        );
        let heading = heading_text(&render_tool_call_entry(&call, 80, None)[0]);

        assert!(heading.contains("Wrote src/lib.rs · +1 −2"), "{heading:?}");
    }

    #[test]
    fn tools_without_output_stay_expanded() {
        let call = r#"[read_file] {"path":"src/lib.rs"}"#;
        let lines = render_tool_call_entry(call, 80, Some(&finished("", true, false)));

        assert_eq!(lines.len(), 1);
        assert!(!lines.iter().any(is_tool_toggle_line));
    }

    #[test]
    fn expanded_search_files_output_renders_a_file_tree() {
        let call = r#"[search_files] {"pattern":"**/*.rs"}"#;
        let output = "2 matches for '**/*.rs':
  crates/core/src/lib.rs
  crates/core/src/tool.rs
  README.md";
        let lines = render_tool_call_entry(call, 80, Some(&finished(output, true, true)));
        let text = lines_text(&lines);

        assert!(text.iter().any(|line| line.contains("2 matches for")));
        assert!(
            text.iter().any(|line| line.contains("├─ crates/core/src/")),
            "single-child directory chains collapse: {text:?}"
        );
        assert!(text.iter().any(|line| line.contains("│  ├─ lib.rs")));
        assert!(text.iter().any(|line| line.contains("│  └─ tool.rs")));
        assert!(text.iter().any(|line| line.contains("└─ README.md")));
    }

    #[test]
    fn tool_results_style_search_json_code_errors_urls_and_strip_ansi() {
        let grep = render_tool_call_entry(
            r#"[grep_code] {"pattern":"value"}"#,
            80,
            Some(&finished("src/lib.rs:12: let value = true;", true, true)),
        );
        let match_line = grep
            .iter()
            .find(|line| line_text(line).contains("src/lib.rs:12"))
            .unwrap();
        assert!(match_line.spans.iter().any(|span| {
            span.content.as_ref() == "src/lib.rs" && span.style.fg == Some(theme().link)
        }));
        assert!(
            match_line.spans.iter().any(|span| {
                span.content.as_ref() == "12" && span.style.fg == Some(theme().warn)
            })
        );

        let json = render_tool_call_entry(
            "[custom_tool] {}",
            40,
            Some(&finished(r#"{"enabled":true,"count":2}"#, true, true)),
        );
        let json_text = lines_text(&json).join("\n");
        assert!(json_text.contains("\"enabled\""));
        assert!(json_text.contains("true"));
        assert!(json.iter().any(|line| {
            line.spans
                .iter()
                .any(|span| span.style.bg == Some(theme().code_bg))
        }));

        let code = render_tool_call_entry(
            "[custom_tool] {}",
            40,
            Some(&finished("```rust\nfn main() {}\n```", true, true)),
        );
        assert!(lines_text(&code).join("\n").contains("fn main() {}"));

        let error = render_tool_call_entry(
            "[custom_tool] {}",
            12,
            Some(&finished("\x1b[31m失敗 界\x1b[0m", false, false)),
        );
        let error_text = lines_text(&error).join("\n");
        assert!(error_text.contains("失敗"));
        assert!(error_text.contains('界'));
        assert!(!error_text.contains('\x1b'));
        assert!(error.iter().all(|line| line.width() <= 12));

        let url = render_tool_call_entry(
            r#"[write_file] {"path":"out.txt","content":"ok"}"#,
            80,
            Some(&finished("saved https://example.com/out", true, true)),
        );
        assert!(url.iter().flat_map(|line| &line.spans).any(|span| {
            span.content.as_ref().contains("https://example.com/out")
                && span.style.fg == Some(theme().link)
        }));
    }

    #[test]
    fn write_file_create_uses_borderless_full_width_add_rows() {
        let args = serde_json::json!({
            "path": "target/create-preview.rs",
            "content": "fn main() {}\nlet value = 1;\n"
        });
        let call = format!(
            "[write_file] {}",
            serde_json::to_string_pretty(&args).unwrap()
        );
        let lines = render_tool_call_entry(&call, 44, None);
        let lines = unindented(lines);
        let text = lines_text(&lines);
        let joined = text.join("\n");

        assert!(joined.starts_with("tool Wrote"), "{joined}");
        assert!(heading_text(&lines[0]).contains("target/create-preview.rs · +2"));
        assert!(joined.contains("+++ target/create-preview.rs"));
        assert!(joined.contains("+ fn main() {}"));
        assert!(!joined.contains("[write_file]"));
        assert!(!joined.contains('┌'));
        assert!(!joined.contains('└'));
        assert!(!joined.contains('│'));
        assert!(lines.iter().all(|line| line.width() <= 44));

        let add_line = lines
            .iter()
            .find(|line| line_text(line).contains("+ fn main() {}"))
            .unwrap();
        assert_eq!(add_line.spans[0].content.as_ref(), "1 ");
        assert_eq!(add_line.spans[0].style.fg, Some(theme().muted_light));
        assert_eq!(
            add_line.spans[0].style.bg,
            Some(blend(theme().diff_add_bg, theme().background, 0.3))
        );
        assert_eq!(add_line.spans[1].content.as_ref(), "+ ");
        assert_eq!(add_line.spans[1].style.fg, Some(theme().success));
        assert_eq!(
            add_line.spans[1].style.bg,
            Some(blend(theme().diff_add_bg, theme().background, 0.3))
        );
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
    fn edit_file_renders_an_exact_replacement_diff() {
        let args = serde_json::json!({
            "path": "src/lib.rs",
            "old_text": "fn old() {}",
            "new_text": "fn new() {}"
        });
        let call = format!("[edit_file] {args}");
        let rendered = render_tool_call_entry(&call, 80, None);
        let text = rendered
            .iter()
            .map(line_text)
            .collect::<Vec<_>>()
            .join("\n");

        assert!(text.contains("Edited src/lib.rs"));
        assert!(text.contains("fn old()"));
        assert!(text.contains("fn new()"));
    }

    #[test]
    fn finished_edit_file_diff_uses_real_source_rows() {
        let args = serde_json::json!({
            "path": "src/lib.rs",
            "old_text": "fn old() {}",
            "new_text": "fn new() {}"
        });
        let call = format!("[edit_file] {args}");
        let action = finished("edited src/lib.rs (1 replacement at line 40)", true, true);
        let lines = render_tool_call_entry(&call, 80, Some(&action));
        let lines = unindented(lines);
        let removed = lines
            .iter()
            .find(|line| line_text(line).contains("fn old()"))
            .unwrap();

        assert_eq!(removed.spans[0].content.as_ref(), "40 ");
        assert!(!lines_text(&lines).iter().any(|line| line.starts_with("1 ")));
    }

    #[test]
    fn running_edit_file_diff_suppresses_synthetic_source_rows() {
        let args = serde_json::json!({
            "path": "src/lib.rs",
            "old_text": "fn old() {}",
            "new_text": "fn new() {}"
        });
        let call = format!("[edit_file] {args}");
        let lines = render_tool_call_entry(&call, 80, None);
        let lines = unindented(lines);
        let removed = lines
            .iter()
            .find(|line| line_text(line).contains("fn old()"))
            .unwrap();

        assert_eq!(removed.spans[0].content.as_ref(), "");
        assert!(!line_text(removed).starts_with("1 "));
    }

    #[test]
    fn mutation_diff_keeps_three_context_rows_and_marks_source_jumps() {
        let before = (1..=20)
            .map(|line| format!("line {line}"))
            .collect::<Vec<_>>()
            .join("\n");
        let after = (1..=20)
            .map(|line| {
                if line == 10 {
                    "line ten changed".to_string()
                } else {
                    format!("line {line}")
                }
            })
            .collect::<Vec<_>>()
            .join("\n");
        let call = format!(
            "[write_file] {}",
            serde_json::json!({
                "path": "src/lib.rs",
                "old_content": before,
                "content": after
            })
        );
        let lines = render_tool_call_entry(&call, 80, None);
        let lines = unindented(lines);
        let text = lines_text(&lines);
        let joined = text.join("\n");

        for visible in [7, 8, 9, 11, 12, 13] {
            assert!(joined.contains(&format!("line {visible}")));
        }
        for hidden in [1, 6, 14, 20] {
            assert!(!joined.contains(&format!("line {hidden}\n")));
        }
        assert_eq!(text.iter().filter(|line| line.contains('⋮')).count(), 2);

        let omitted = lines
            .iter()
            .find(|line| line_text(line).contains('⋮'))
            .unwrap();
        assert_eq!(omitted.spans[1].content.as_ref(), "  ");
        assert_eq!(
            omitted.spans[1].style.bg,
            Some(blend(theme().code_bg, theme().background, 0.3))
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
        let lines = unindented(lines);
        let text = lines_text(&lines);
        let joined = text.join("\n");

        assert!(text[0].starts_with("tool Wrote src/lib.rs"));
        assert!(joined.contains("--- src/lib.rs"));
        assert!(joined.contains("+++ src/lib.rs"));
        assert!(joined.contains("- let value = 1;"));
        assert!(joined.contains("+ let value = 2;"));
        assert!(joined.contains("+ added"));
        assert!(!joined.contains("[write_file]"));
        assert!(!joined.contains('┌'));
        assert!(!joined.contains('└'));
        assert!(!joined.contains('│'));
        assert!(lines.iter().all(|line| line.width() <= 52));

        let changed = lines
            .iter()
            .find(|line| {
                let text = line_text(line);
                text.contains("- let value = 1;") && text.contains("+ let value = 2;")
            })
            .unwrap();
        assert_eq!(changed.spans[0].content.as_ref(), "1 ");
        assert_eq!(changed.spans[0].style.fg, Some(theme().muted_light));
        assert_eq!(
            changed.spans[0].style.bg,
            Some(blend(theme().diff_remove_bg, theme().background, 0.3))
        );
        assert_eq!(changed.spans[1].content.as_ref(), "- ");
        assert_eq!(changed.spans[1].style.fg, Some(theme().error));
        assert_eq!(
            changed.spans[1].style.bg,
            Some(blend(theme().diff_remove_bg, theme().background, 0.3))
        );
        assert!(
            changed
                .spans
                .iter()
                .any(|span| span.style.fg == Some(theme().success))
        );

        let added_marker = changed
            .spans
            .iter()
            .find(|span| span.content.as_ref() == "+ ")
            .unwrap();
        assert_eq!(added_marker.style.fg, Some(theme().success));
        assert_eq!(
            added_marker.style.bg,
            Some(blend(theme().diff_add_bg, theme().background, 0.3))
        );

        let added_line = lines
            .iter()
            .find(|line| line_text(line).contains("+ added"))
            .unwrap();
        assert_eq!(added_line.spans[0].content.as_ref(), "3 ");
        assert_eq!(added_line.spans[0].style.fg, Some(theme().muted_light));
        assert_eq!(
            added_line.spans[0].style.bg,
            Some(blend(theme().diff_add_bg, theme().background, 0.3))
        );
        assert_eq!(added_line.spans[1].content.as_ref(), "+ ");
        assert_eq!(added_line.spans[1].style.fg, Some(theme().success));
        assert_eq!(
            added_line.spans[1].style.bg,
            Some(blend(theme().diff_add_bg, theme().background, 0.3))
        );

        let context = lines
            .iter()
            .find(|line| line_text(line).contains(" let keep = 3;"))
            .unwrap();
        assert_eq!(context.spans[0].content.as_ref(), "2 ");
        assert_eq!(context.spans[1].content.as_ref(), "  ");
        assert_eq!(
            context.spans[0].style.bg,
            Some(blend(theme().code_bg, theme().background, 0.3))
        );
        assert_eq!(context.spans[1].style.bg, context.spans[0].style.bg);
        assert!(line_text(context).starts_with("2    let keep = 3;"));
        assert!(!line_text(context).starts_with("2 2 "));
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

    #[test]
    fn write_file_changed_rows_stack_on_narrow_panes() {
        let call = format!(
            "[write_file] {}",
            serde_json::json!({
                "path": "src/lib.rs",
                "old_content": "let value = 1;\n",
                "content": "let value = 2;\n"
            })
        );
        let text = lines_text(&render_tool_call_entry(&call, 32, None));

        assert!(text.iter().any(|line| line.contains("- let value = 1;")));
        assert!(text.iter().any(|line| line.contains("+ let value = 2;")));
        assert!(!text.iter().any(|line| {
            line.contains("- let value = 1;") && line.contains("+ let value = 2;")
        }));
    }

    #[test]
    fn read_file_uses_gutter_with_line_numbers() {
        let call = r#"[read_file] {"path":"src/lib.rs"}"#;
        let output = "fn main() {\n    println!(\"hello\");\n}\n";
        let lines = render_tool_call_entry(call, 60, Some(&finished(output, true, true)));
        let text = lines_text(&lines);

        assert!(text.iter().any(|line| line.contains("fn main()")));
        assert!(text.iter().any(|line| line.contains("1 ")));
        assert!(text.iter().any(|line| line.contains("2 ")));
        assert!(text.iter().any(|line| line.contains("3 ")));
    }

    #[test]
    fn read_file_gutter_starts_at_requested_source_offset() {
        let call = r#"[read_file] {"path":"src/lib.rs","offset":40,"limit":3}"#;
        let output = "forty\nforty one\nforty two\n(lines 40–42 of 100 total)";
        let lines = render_tool_call_entry(call, 60, Some(&finished(output, true, true)));
        let text = lines_text(&lines);

        for expected in ["40 forty", "41 forty one", "42 forty two"] {
            assert!(
                text.iter().any(|line| line.contains(expected)),
                "{expected}: {text:?}"
            );
        }
        assert!(!text.iter().any(|line| line.trim_start().starts_with("1 ")));
    }

    #[test]
    fn read_file_gutter_width_scales_with_line_count() {
        let single = render_code_block_with_gutter("", "a\nb\nc", 60);
        let padded = render_code_block_with_gutter("", "a\nb\nc\nd\ne\nf\ng\nh\ni\nj\nk\nl", 60);
        let single_gutter = line_text(&single[1]);
        let padded_gutter = line_text(&padded[1]);

        assert!(padded_gutter.contains(" 1 ") || padded_gutter.contains("1 "));
        let single_width = single_gutter.find(|c: char| c.is_alphabetic()).unwrap_or(0);
        let padded_width = padded_gutter.find(|c: char| c.is_alphabetic()).unwrap_or(0);
        assert!(padded_width >= single_width);
    }

    #[test]
    fn read_file_preserves_longest_line_when_it_fits_with_one_digit_gutter() {
        let longest_line = "abcdefghij";
        let lines = render_code_block_with_gutter("", longest_line, 15);

        assert!(
            line_text(&lines[1]).contains(longest_line),
            "the final character should remain visible"
        );
    }

    #[test]
    fn read_file_preserves_longest_line_when_it_fits_with_multi_digit_gutter() {
        let longest_line = "abcdefghij";
        let output = ["x"; 9]
            .into_iter()
            .chain(std::iter::once(longest_line))
            .collect::<Vec<_>>()
            .join("\n");
        let lines = render_code_block_with_gutter("", &output, 16);

        assert!(
            line_text(&lines[10]).contains(longest_line),
            "the final character should remain visible with a wider gutter"
        );
    }

    #[test]
    fn read_file_preserves_wide_character_tail_when_it_fits() {
        let line = "ab界終";
        let lines = render_code_block_with_gutter("", line, 11);

        assert!(
            line_text(&lines[1]).contains(line),
            "the final wide character should remain visible"
        );
    }

    #[test]
    fn read_file_gutter_uses_blended_bg() {
        let call = r#"[read_file] {"path":"src/main.rs"}"#;
        let output = "line one\nline two\n";
        let lines = render_tool_call_entry(call, 60, Some(&finished(output, true, true)));
        let text = lines_text(&lines);
        let gutter_line = text.iter().find(|l| l.contains("1 ")).unwrap();
        assert!(gutter_line.contains("1 "));
    }

    #[test]
    fn read_file_surface_rows_fill_to_the_edge_beside_long_and_wide_lines() {
        for output in [
            format!("{}\nshort\n", "a".repeat(200)),
            format!("{}\nshort\n", "界".repeat(100)),
        ] {
            let layout = gutter_code_layout("src/lib.rs", &output, 40, 1);
            for line in &layout.lines {
                let (_, columns) = line.fill.clone().expect("a code row fills");
                assert_eq!(columns.end, 40, "{:?}", line.line);
                assert!(line.width() <= 40);
            }
        }
    }

    fn render_code_block_with_gutter_at(
        label: &str,
        text: &str,
        avail: usize,
        start_line: usize,
    ) -> Vec<Line<'static>> {
        gutter_code_layout(label, text, avail, start_line)
            .lines
            .into_iter()
            .map(|line| line.line)
            .collect()
    }

    fn render_code_block_with_gutter(label: &str, text: &str, avail: usize) -> Vec<Line<'static>> {
        render_code_block_with_gutter_at(label, text, avail, 1)
    }

    #[test]
    fn read_file_box_preserves_minimum_width() {
        let lines = render_code_block_with_gutter("x", "overflow", 4);

        assert!(lines.iter().all(|line| line.width() <= 4));
    }

    /// A heading's text with its right-aligned status joined by ` · `, the
    /// way the heading reads.
    fn heading_text(line: &Line<'static>) -> String {
        let text = line_text(line);
        let text = text.trim_end();
        match text.rfind("  ") {
            Some(at) => format!("{} · {}", text[..at].trim_end(), text[at..].trim()),
            None => text.to_string(),
        }
    }

    /// Body lines without the 2-column indent they are drawn with.
    fn unindented(lines: Vec<Line<'static>>) -> Vec<Line<'static>> {
        lines
            .into_iter()
            .map(|mut line| {
                if line.spans.first().is_some_and(|span| span.content == "  ") {
                    line.spans.remove(0);
                }
                line
            })
            .collect()
    }

    #[test]
    fn tool_output_is_indented_set_apart_and_its_status_sits_at_the_right() {
        let call = r#"[read_file] {"path":"src/lib.rs"}"#;
        let lines = render_tool_call_entry(call, 60, Some(&done("a\nb", true)));
        let text: Vec<String> = lines.iter().map(line_text).collect();

        // The duration stays with the title; the status ends where the body
        // ends, a column short of the edge.
        assert!(text[0].starts_with("✓ Read src/lib.rs · "), "{text:#?}");
        assert!(text[0].ends_with("2 lines"), "{text:#?}");
        assert_eq!(lines[0].width(), 59);
        assert_eq!(text[1], "", "a blank row above the body");
        let body = &lines[2..lines.len() - 2];
        assert!(!body.is_empty());
        for line in body {
            assert_eq!(line.spans[0].content, "  ", "{:?}", line_text(line));
            let end = line.width();
            assert!(end <= 59, "{:?} ends at {end}", line_text(line));
        }
        assert_eq!(text[text.len() - 2], "", "a blank row below the body");
        assert_eq!(text[text.len() - 1], "show less");

        // Too narrow for both, the status takes its own row, still right.
        let narrow = render_tool_call_entry(call, 24, Some(&finished("a\nb", true, false)));
        let narrow: Vec<String> = narrow.iter().map(line_text).collect();
        assert!(narrow[0].starts_with("✓ Read"), "{narrow:#?}");
        assert!(
            narrow
                .iter()
                .any(|line| line.ends_with("2 lines") && line.trim_start() == "2 lines"),
            "{narrow:#?}"
        );
    }

    fn done(output: &str, succeeded: bool) -> ToolActionState {
        ToolActionState::Finished {
            duration: Some(std::time::Duration::from_millis(1200)),
            succeeded,
            output: output.to_string(),
            expanded: true,
        }
    }

    /// What `line` shows in `columns`.
    fn shown(line: &Line<'static>, columns: std::ops::Range<u16>) -> String {
        use unicode_segmentation::UnicodeSegmentation;
        let mut column = 0u16;
        let mut out = String::new();
        for span in &line.spans {
            for grapheme in span.content.graphemes(true) {
                if columns.contains(&column) {
                    out.push_str(grapheme);
                }
                column += markdown::str_display_width(grapheme) as u16;
            }
        }
        out
    }

    fn block(
        text: &str,
        avail: usize,
        action: Option<&ToolActionState>,
    ) -> crate::render::BlockLayout {
        render_tool_call_block(text, avail, action, &mut ChatEntryRenderCache::default())
    }

    #[test]
    fn every_tool_shape_maps_its_text_as_render_blocks() {
        let read = serde_json::json!({"path": "src/lib.rs", "offset": 3});
        let edit = serde_json::json!({
            "path": "src/lib.rs", "old_text": "fn old() {}", "new_text": "fn new() {}"
        });
        let cases = [
            (
                format!("[read_file] {read}"),
                done("fn a() {}\nlet ▶️ = 1;\n", true),
            ),
            (
                "[bash] {\"command\":\"cargo test\"}".to_string(),
                done("running 3 tests\nok", true),
            ),
            (
                "[grep_code] {\"pattern\":\"fn\"}".to_string(),
                done("src/lib.rs:1:fn a() {}", true),
            ),
            (
                "[some_tool] {\"a\":1}".to_string(),
                done("{\"ok\":true}", true),
            ),
            (
                "[some_tool] {\"a\":1}".to_string(),
                done("**done** with `x`", true),
            ),
            (
                "[bash] {\"command\":\"false\"}".to_string(),
                done("exit status 1", false),
            ),
            (
                format!("[edit_file] {edit}"),
                done("Edited src/lib.rs", true),
            ),
            ("not a tool call".to_string(), done("", true)),
        ];
        for (call, action) in &cases {
            for avail in [24, 60, 120] {
                let layout = block(call, avail, Some(action));
                assert!(!layout.lines.is_empty(), "{call}");
                for line in &layout.lines {
                    for segment in &line.segments {
                        assert_eq!(
                            shown(&line.line, segment.columns.clone()),
                            layout.text[segment.text.clone()],
                            "{call} at {avail}: {line:?}"
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn read_file_output_sits_on_a_code_surface_with_numbers_outside_its_text() {
        let args = serde_json::json!({"path": "src/lib.rs", "offset": 7});
        let layout = block(
            &format!("[read_file] {args}"),
            60,
            Some(&done("fn a() {}\nfn b() {}", true)),
        );
        let rows: Vec<String> = layout
            .lines
            .iter()
            .map(|line| shown(&line.line, 0..60))
            .collect();
        assert!(
            rows.iter()
                .any(|row| row.split_whitespace().collect::<Vec<_>>() == ["src/lib.rs", "copy"]),
            "{rows:?}"
        );
        assert!(
            rows.iter().any(|row| row.contains("7 fn a() {}")),
            "{rows:?}"
        );
        for row in &rows {
            assert!(!row.contains(['▏', '▕', '▁', '▔']), "{row:?}");
        }
        assert!(
            layout.text.ends_with("fn a() {}\nfn b() {}\n"),
            "{:?}",
            layout.text
        );
        assert!(!layout.text.contains('7'), "line numbers are chrome");
    }

    #[test]
    fn the_heading_and_toggle_are_chrome() {
        let layout = block(
            "[bash] {\"command\":\"ls\"}",
            60,
            Some(&done("a\nb\nc\nd\ne\nf", true)),
        );
        assert!(layout.lines.first().unwrap().segments.is_empty());
        let last = layout.lines.last().unwrap();
        assert!(shown(&last.line, 0..60).contains("show less"));
        assert!(last.segments.is_empty());
        assert!(layout.text.contains("a\nb\n"));
        assert!(layout.text.contains("f\n"));
    }

    #[test]
    fn a_side_by_side_row_of_wide_text_keeps_both_columns_in_the_pane() {
        for (removed, added) in [
            (
                "let 名前 = \"日本語のテキストがここに長く続きます\";",
                "let name = 1;",
            ),
            (
                "let a = 1;",
                "let 名前 = \"日本語のテキストがここに長く続きます\";",
            ),
            ("ok ▶️▶️▶️▶️▶️▶️▶️▶️▶️▶️▶️▶️▶️▶️▶️▶️▶️▶️▶️▶️", "ok"),
        ] {
            let line = tool_diff_row_line(
                ToolDiffRow::Changed {
                    removed_line: Some(3),
                    added_line: Some(3),
                    removed: format!("-{removed}"),
                    added: format!("+{added}"),
                },
                60,
                2,
                None,
            );
            assert_eq!(line.width(), 60, "{removed:?} / {added:?}: {line:?}");
            let text: String = line
                .spans
                .iter()
                .map(|span| span.content.as_ref())
                .collect();
            let (left, _, _) = diff_pair_widths(60);
            let right_gutter = text
                .char_indices()
                .find(|(at, _)| crate::markdown::str_display_width(&text[..*at]) >= left + 2)
                .map(|(at, _)| &text[at..])
                .unwrap_or_default();
            assert!(
                right_gutter.trim_start().starts_with('3'),
                "the right column starts at its own gutter: {right_gutter:?}"
            );
        }
    }
}
