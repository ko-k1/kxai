//! A tool call's heading: the verb, the target it acted on, and how long
//! it ran, in the tense of a running or a finished call.

use ratatui::{
    style::{Modifier, Style},
    text::{Line, Span},
};

use crate::markdown;
use crate::model::chat::{ChatModel, ToolActionState};
use crate::theme::*;
use crate::view::chat::wrap_line;

use super::{ParsedToolCall, WAITING_LABEL, tool_body_inset};

/// The heading: icon, title, and duration on the left, `status` (such as
/// `3 matches`) ending where the body ends; it takes a row of its own when
/// both do not fit on one.
pub(super) fn render_tool_heading(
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
pub(super) fn shown_elapsed(elapsed: Option<std::time::Duration>) -> Option<String> {
    elapsed
        .filter(|elapsed| *elapsed >= std::time::Duration::from_secs(1))
        .map(ChatModel::format_elapsed)
}

/// Heading verb tense: progressive while the call runs, past once it has finished.
pub(super) fn tense(finished: bool, running: &'static str, done: &'static str) -> &'static str {
    if finished { done } else { running }
}

pub(super) fn semantic_tool_heading(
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
        // An explorer names its prompt, change agents their parts' files
        // (ADR-0024 Decision 7).
        "agent" => match value("kind") {
            Some("explore") => value("prompt").map(|prompt| {
                vec![
                    verb("Exploring", "Explored"),
                    Span::raw(" "),
                    primary_span(prompt),
                ]
            }),
            _ => args
                .and_then(|args| args.get("parts"))
                .and_then(|parts| parts.as_array())
                .map(|parts| {
                    let files: Vec<String> = parts
                        .iter()
                        .map(|part| {
                            part.get("files")
                                .and_then(|files| files.as_array())
                                .into_iter()
                                .flatten()
                                .filter_map(|file| file.as_str())
                                .collect::<Vec<_>>()
                                .join(", ")
                        })
                        .collect();
                    vec![
                        verb("Changing with agents", "Changed with agents"),
                        Span::raw(" "),
                        primary_span(&files.join(" | ")),
                    ]
                }),
        }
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

pub(super) fn verb_span(text: &str) -> Span<'static> {
    Span::styled(
        text.to_string(),
        Style::default()
            .fg(theme().text)
            .add_modifier(Modifier::BOLD),
    )
}

pub(super) fn path_span(path: &str) -> Span<'static> {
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
