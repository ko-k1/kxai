use super::diff::{ToolDiffRow, diff_pair_widths, tool_diff_row_line};
use super::heading::{render_tool_heading, shown_elapsed};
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
        (
            r#"[agent] {"kind":"change","parts":[{"prompt":"p","files":["a.rs"]},{"prompt":"q","files":["b.rs"]}]}"#,
            "tool Changed with agents a.rs | b.rs",
        ),
        // As a live model sent `parts`: a string holding the list, its
        // backticks escaped as JSON does not allow (I-091 S4).
        (
            r#"[agent] {"kind":"change","parts":"[{\"prompt\":\"q \\`x\\`\",\"files\":[\"a.rs\"]},{\"prompt\":\"p\",\"files\":[\"b.rs\"]}]"}"#,
            "tool Changed with agents a.rs | b.rs",
        ),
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
        match_line
            .spans
            .iter()
            .any(|span| { span.content.as_ref() == "12" && span.style.fg == Some(theme().warn) })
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

/// I-103 S19: each replacement of a call is a hunk at its own line, in the
/// file's order, and the lines a hunk adds move the new numbers below it.
#[test]
fn an_edit_of_several_places_draws_each_at_its_own_line() {
    let args = serde_json::json!({
        "path": "src/lib.rs",
        "edits": [
            {"old_text": "fn last() {}", "new_text": "fn end() {}"},
            {"old_text": "use a;", "new_text": "use a;\nuse b;\nuse c;"},
        ]
    });
    let call = format!("[edit_file] {args}");
    let result = finished(
        "edited src/lib.rs (2 replacements at lines 40, 7)",
        true,
        true,
    );
    let lines = unindented(render_tool_call_entry(&call, 44, Some(&result)));
    let text = lines_text(&lines);
    let row = |part: &str| {
        text.iter()
            .position(|line| line.contains(part))
            .unwrap_or_else(|| panic!("no {part}: {text:#?}"))
    };
    let number = |part: &str| lines[row(part)].spans[0].content.trim().to_owned();

    assert_eq!(number("use c;"), "9");
    assert_eq!(number("fn last()"), "40");
    assert_eq!(number("fn end()"), "42");
    assert!(row("use c;") < row("fn last()"), "{text:#?}");
    assert!(text[0].contains("+3 −1"), "{text:#?}");
    // Wide enough for both sides, a changed line has both its numbers.
    let wide = lines_text(&render_tool_call_entry(&call, 80, Some(&result)));
    assert!(
        wide.iter()
            .any(|line| line.contains("40 - fn last() {}") && line.contains("42 + fn end() {}")),
        "{wide:#?}"
    );

    // While the call runs its places are not known, so no number is made up.
    let running = unindented(render_tool_call_entry(&call, 80, None));
    for text in ["fn last()", "use c;"] {
        let line = running
            .iter()
            .find(|line| line_text(line).contains(text))
            .unwrap_or_else(|| panic!("no {text}: {:#?}", lines_text(&running)));
        assert_eq!(line.spans[0].content.trim(), "", "{text}");
    }
}

/// A hunk moves the lines below it by the line breaks it adds and removes,
/// which are not the lines its texts hold (I-103 S22).
#[test]
fn an_edit_that_adds_or_removes_a_line_break_moves_the_numbers_below_it() {
    for (old_text, new_text, below) in [
        ("}", "}\n", "41"),
        ("use b;\n", "", "39"),
        ("\nuse b;", "", "39"),
        ("use b;", "", "40"),
        ("use b;", "use c;", "40"),
    ] {
        let args = serde_json::json!({
            "path": "src/lib.rs",
            "edits": [
                {"old_text": old_text, "new_text": new_text},
                {"old_text": "fn last() {}", "new_text": "fn end() {}"},
            ]
        });
        let result = finished(
            "edited src/lib.rs (2 replacements at lines 3, 40)",
            true,
            true,
        );
        let call = format!("[edit_file] {args}");
        let lines = unindented(render_tool_call_entry(&call, 44, Some(&result)));
        let number = |part: &str| {
            let line = lines
                .iter()
                .find(|line| line_text(line).contains(part))
                .unwrap_or_else(|| panic!("no {part}: {:#?}", lines_text(&lines)));
            line.spans[0].content.trim().to_owned()
        };
        assert_eq!(number("fn last()"), "40", "{old_text:?} to {new_text:?}");
        assert_eq!(number("fn end()"), below, "{old_text:?} to {new_text:?}");
    }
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
    assert!(
        !text
            .iter()
            .any(|line| { line.contains("- let value = 1;") && line.contains("+ let value = 2;") })
    );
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

fn block(text: &str, avail: usize, action: Option<&ToolActionState>) -> crate::render::BlockLayout {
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
