//! Markdown behavior, ported from the line renderer's tests when Render
//! Blocks replaced it (ADR-0011 P1c).

use ratatui::style::Modifier;
use ratatui::text::Line;

use crate::markdown::MarkdownRenderMode;
use crate::theme::theme;

use super::*;

fn layout_mode(text: &str, width: usize, mode: MarkdownRenderMode) -> Vec<RenderedLine> {
    MarkdownLayoutCache::default()
        .layout(text, width, mode, TerminalWidthProfile::PerCluster)
        .lines
}

fn render(text: &str, width: usize) -> Vec<RenderedLine> {
    layout_mode(text, width, MarkdownRenderMode::Final)
}

fn line_text(line: &Line<'static>) -> String {
    line.spans
        .iter()
        .map(|span| span.content.as_ref())
        .collect()
}

fn plain(lines: &[RenderedLine]) -> Vec<String> {
    lines.iter().map(|line| line_text(&line.line)).collect()
}

fn assert_no_terminal_controls(lines: &[RenderedLine]) {
    assert!(
        !lines
            .iter()
            .flat_map(|line| line.line.spans.iter())
            .flat_map(|span| span.content.chars())
            .any(char::is_control)
    );
}

// ── inline rendering ─────────────────────────────────────────

#[test]
fn renders_heading_emphasis_inline_code_links_and_strike() {
    let text = plain(&render(
        "# Title\nA **bold** _em_ `code` [link](https://x) ~~old~~",
        80,
    ))
    .join("\n");
    for word in ["Title", "bold", "em", "code", "link", "old"] {
        assert!(text.contains(word), "{word} in {text:?}");
    }
}

#[test]
fn wraps_long_paragraphs() {
    let lines = render("alpha beta gamma delta epsilon", 12);
    assert!(lines.len() > 1);
    assert!(plain(&lines).iter().all(|line| line.chars().count() <= 12));
}

// ── lists & blockquotes ─────────────────────────────────────

#[test]
fn renders_task_and_nested_lists() {
    let text = plain(&render("- [x] done\n- [ ] todo\n  - child", 40)).join("\n");
    assert!(text.contains("[x] done"));
    assert!(text.contains("[ ] todo"));
    assert!(text.contains("  ◦ child"));
}

#[test]
fn list_blocks_hang_under_item_text() {
    for (source, width, expected) in [
        (
            "- alpha beta gamma delta epsilon zeta",
            16,
            vec!["• alpha beta", "  gamma delta", "  epsilon zeta"],
        ),
        (
            "10. alpha beta gamma delta",
            14,
            vec!["10. alpha beta", "    gamma", "    delta"],
        ),
        (
            "- a\n  - bbb ccc ddd eee",
            12,
            vec!["• a", "  ◦ bbb ccc", "    ddd eee"],
        ),
        (
            "- First.\n\n  Second paragraph.\n\n- Next.",
            40,
            vec!["• First.", "  Second paragraph.", "• Next."],
        ),
        // Outside lists nothing is indented.
        ("alpha beta gamma", 12, vec!["alpha beta", "gamma"]),
    ] {
        assert_eq!(plain(&render(source, width)), expected, "{source:?}");
    }

    let lines = render("1. Install:\n\n   ```sh\n   cargo build\n   ```", 30);
    let text = plain(&lines);
    assert_eq!(text[0], "1. Install:");
    assert!(
        text[1..].iter().all(|line| line.starts_with("   ")),
        "{text:?}"
    );
    assert!(lines.iter().all(|line| line.width() <= 30));
}

#[test]
fn cjk_wraps_between_characters_with_line_break_rules() {
    for (source, width, expected) in [
        // The bullet keeps its text instead of stranding on its own row.
        ("- 日本語の文章です", 10, vec!["• 日本語の", "  文章です"]),
        // `。` may not start a line, so `お` moves down with it.
        ("あいうえお。かきく", 10, vec!["あいうえ", "お。かきく"]),
        (
            "English 日本語テキスト",
            12,
            vec!["English 日本", "語テキスト"],
        ),
        // Latin words still break only at spaces.
        ("alpha betagamma", 10, vec!["alpha", "betagamma"]),
    ] {
        assert_eq!(plain(&render(source, width)), expected, "{source:?}");
    }
}

#[test]
fn quoted_blocks_keep_the_quote_bar_and_alerts_keep_their_label() {
    let lines = render("> ```rust\n> let x = 1;\n> ```\n>\n> ---", 24);
    let text = plain(&lines);
    assert_eq!(text.len(), 3, "header, code, rule: {text:?}");
    assert!(text.iter().all(|line| line.starts_with("┃ ")), "{text:?}");
    assert!(lines.iter().all(|line| line.width() <= 24));

    assert_eq!(
        plain(&render("> [!WARNING]\n> Careful.", 40)),
        vec!["┃ Warning", "┃ Careful."]
    );
    // An unknown marker is not an alert: no label, text kept as written.
    assert_eq!(plain(&render("> [!FOO] text", 40)), vec!["┃ [!FOO] text"]);
}

#[test]
fn renders_blockquotes_and_rules() {
    let lines = render("> quoted\n\n---", 24);
    let text = plain(&lines).join("\n");
    assert!(text.contains("┃ quoted"));
    assert!(text.contains("────────"));
    assert!(lines.iter().any(|line| line.line.spans.iter().any(|span| {
        span.content.contains('─') && span.style.fg == Some(theme().rule) && span.style.bg.is_none()
    })));
}

#[test]
fn quote_bars_stay_aligned_beside_emoji_and_cjk() {
    for source in ["> 🎉 party ▶️ time", "> 日本語の引用文です、とても長い"] {
        let lines = render(source, 12);
        assert!(lines.len() > 1, "{source:?}");
        for line in plain(&lines) {
            assert!(line.starts_with("┃ "), "{source:?}: {line:?}");
        }
    }
}

// ── HTML & terminal sanitization ────────────────────────────

#[test]
fn details_summary_marks_only_the_summary() {
    let text = plain(&render(
        "<details><summary>Click to expand</summary>Hidden body.</details>",
        80,
    ))
    .join(" ");
    assert_eq!(text, "▶ Click to expand Hidden body.");
}

#[test]
fn strips_html_tags() {
    let text = plain(&render("a <span>hidden</span><br>b", 80)).join(" ");
    assert!(!text.contains("<span>"));
    assert!(text.contains("a hidden b"));
}

#[test]
fn unknown_inline_tags_render_as_written() {
    assert_eq!(
        plain(&render("Use Vec<String> and Option<T>, then </Foo>.", 80)),
        vec!["Use Vec<String> and Option<T>, then </Foo>."]
    );
    // Known tags and comments still disappear.
    assert_eq!(
        plain(&render("a <span>x</span> <kbd>K</kbd><!-- note --> b", 80)),
        vec!["a x K b"]
    );
}

#[test]
fn html_blocks_render_their_text_as_markdown() {
    let lines = render("<div>\n**bold** text\n\n- item\n</div>", 80);
    assert_eq!(plain(&lines), vec!["bold text", "• item"]);
    assert!(lines[0].line.spans.iter().any(|span| {
        span.content == "bold" && span.style.add_modifier.contains(Modifier::BOLD)
    }));

    for (source, expected) in [
        // Tag indentation does not turn the text into an indented code block.
        ("<div>\n    <p>Hello</p>\n</div>", vec!["Hello"]),
        ("<!-- hidden -->\n\nshown", vec!["shown"]),
        // Unknown tags stay, and their block is not parsed a second time.
        (
            "<Widget>\nbar\n</Widget>",
            vec!["<Widget>", "bar", "</Widget>"],
        ),
    ] {
        assert_eq!(plain(&render(source, 80)), expected, "{source:?}");
    }

    let quoted = plain(&render(
        "> <details>\n> <summary>More</summary>\n>\n> body\n> </details>",
        40,
    ));
    assert_eq!(quoted, vec!["┃ ▶ More", "┃ body"]);
}

#[test]
fn strips_terminal_controls_from_markdown_output() {
    let lines = render(
        "\x1b]52;c;secret\x07plain `co\x1b[31mde`\n\n```ru\x1b[31mst\nfn\x1b[2J main() {}\n```\n<span>x\x1b[2Jy</span>",
        80,
    );
    assert_no_terminal_controls(&lines);
    let text = plain(&lines).join("\n");
    assert!(text.contains("plain"));
    assert!(text.contains("code"));
    assert!(text.contains("fn main"));
}

#[test]
fn markdown_fuzz_cases_do_not_emit_terminal_controls() {
    for case in [
        "\0\x1b[31mred",
        "<a\x1b[1m>text</a>",
        "```text\n\x1b]0;title\x07body\n```",
        "| a |\n| - |\n| \x1b[2J |",
        "> quote\x08\n- item\x1f",
    ] {
        assert_no_terminal_controls(&render(case, 24));
    }
}

#[test]
fn escapes_split_by_markdown_brackets_leave_no_visible_remnant() {
    let text = plain(&render(
        "Red: \x1b[31mRED\x1b[0m end. OSC: \x1b]0;pwned\x07done.",
        80,
    ))
    .join("\n");
    assert_eq!(text, "Red: RED end. OSC: done.");

    // Bracketed text that is not an escape sequence stays as written.
    let text = plain(&render("keep [31m] and ]0; as typed", 80)).join("\n");
    assert_eq!(text, "keep [31m] and ]0; as typed");
}

#[test]
fn keeps_symbols_and_emoji_in_prose_and_table_cells() {
    let text = plain(&render(
        "Symbols © ™ ✓ ★ ☐ → ▶ and 🎌 emoji.\n\n| State | Note |\n| - | - |\n| ✅ | ok |",
        40,
    ))
    .join("\n");
    assert!(text.contains("Symbols © ™ ✓ ★ ☐ → ▶ and 🎌 emoji."));
    assert!(
        text.contains("✅"),
        "emoji-only cell rendered empty: {text}"
    );
}

// ── code blocks ─────────────────────────────────────────────

#[test]
fn streaming_code_blocks_are_highlighted_like_final() {
    let source = "```rust\nfn main() {}\n```";
    let streaming = layout_mode(source, 40, MarkdownRenderMode::Streaming);
    let final_lines = layout_mode(source, 40, MarkdownRenderMode::Final);
    let text = plain(&streaming).join("\n");
    assert!(text.contains("rust"));
    assert!(text.contains("fn main"));
    assert_eq!(streaming, final_lines);
    let colors: std::collections::HashSet<_> = streaming
        .iter()
        .flat_map(|line| line.line.spans.iter())
        .filter(|span| !span.content.trim().is_empty())
        .filter_map(|span| span.style.fg)
        .collect();
    assert!(colors.len() > 1, "{colors:?}");
}

#[test]
fn code_surfaces_fill_the_width_and_keep_wrapped_indentation() {
    let lines = render("```\n    abcdefghijklmnop\n```", 16);
    for line in &lines {
        let (style, columns) = line.fill.clone().expect("a code row fills its row");
        assert_eq!(style.bg, Some(theme().code_bg));
        assert_eq!(columns.end, 16);
    }
    assert!(
        plain(&lines)
            .iter()
            .any(|line| line.contains("    abcdefgh"))
    );
}

#[test]
fn code_surface_rows_share_one_width_beside_emoji_and_cjk() {
    for code in [
        "let x = \"🎉🎊🎈\";",
        "let s = \"日本語のテキスト\";",
        "let m = \"日本🎉語\"; // mixed",
        "println!(\"✅ done ▶️ 1️⃣\");",
        "let fullwidth = \"ＡＢＣ\";",
    ] {
        let source = format!("```rust\n{code}\n{code}{code}\n```");
        for width in [20, 33, 60] {
            let lines = render(&source, width);
            let ends: Vec<usize> = lines
                .iter()
                .map(|line| {
                    assert!(line.width() <= width);
                    line.fill
                        .as_ref()
                        .map_or(line.width(), |(_, columns)| usize::from(columns.end))
                })
                .collect();
            assert!(
                ends.windows(2).all(|pair| pair[0] == pair[1]),
                "{code:?} at {width}: {ends:?}"
            );
            // The doubled line is longer than 20 columns, so it wraps there,
            // a column short of the edge.
            if width == 20 {
                assert_eq!(ends[0], 19, "{code:?}");
            }
        }
    }
}

// ── tables ──────────────────────────────────────────────────

#[test]
fn renders_tables_at_wide_and_narrow_widths() {
    let source = "| Name | Description |\n| --- | --- |\n| koteli | an orchestration runtime with a terminal client |";
    let wide = render(source, 80);
    let narrow = render(source, 24);
    assert!(plain(&wide).join("\n").contains("Name"));
    assert!(narrow.iter().all(|line| line.width() <= 24));
}

#[test]
fn streaming_table_header_renders_as_a_table_before_its_delimiter_row() {
    let streaming = |source| plain(&layout_mode(source, 40, MarkdownRenderMode::Streaming));
    let is_table = |text: &[String]| text.iter().any(|line| line.contains('┼'));
    for source in [
        "| h1 | h2 |",
        "| h1 | h2 |\n",
        "| h1 | h2 |\n| --",
        "| h1 | h2 |\n-",
        "Intro.\n\n| h1 | h2 \\| x |",
    ] {
        let text = streaming(source);
        assert!(is_table(&text), "{source:?}: {text:?}");
        assert!(text.iter().any(|line| line.contains("h1")), "{source:?}");
    }

    // A finished answer, a fenced or blank-terminated row, and a body row
    // are left to the parser.
    assert_eq!(plain(&render("| h1 | h2 |", 40)), vec!["| h1 | h2 |"]);
    assert!(!is_table(&streaming("```\n| a | b |")));
    assert_eq!(streaming("| a |\n\n"), vec!["| a |"]);
    let body = streaming("| a | b |\n|---|---|\n| 1");
    assert_eq!(body.iter().filter(|line| line.contains('┼')).count(), 1);
    assert!(
        body.iter().any(|line| line.trim_start().starts_with("│ 1")),
        "{body:?}"
    );
}

#[test]
fn table_columns_stay_aligned_beside_emoji_and_cjk() {
    for source in [
        "| a | b |\n|---|---|\n| 日本語 | x |\n| y | 日本 |",
        "| a | b |\n|---|---|\n| 🎉 | x |\n| ✅✅ | ▶️ |",
        "| a | b |\n|---|---|\n| 日🎉 | x |\n| y | z |",
    ] {
        let lines = render(source, 40);
        let separators: Vec<usize> = plain(&lines)
            .iter()
            .filter(|line| line.contains('│'))
            .map(|line| crate::markdown::str_display_width(&line[..line.find('│').unwrap()]))
            .collect();
        assert!(separators.len() >= 3, "{source:?}");
        assert!(
            separators.windows(2).all(|pair| pair[0] == pair[1]),
            "{source:?}: {separators:?}"
        );
    }
}

#[test]
fn inline_code_keeps_its_colour_without_a_background() {
    let lines = render("Run `cargo test` before you push.", 80);
    let code = lines
        .iter()
        .flat_map(|line| line.line.spans.iter())
        .find(|span| span.content == "cargo test")
        .expect("the inline code span");
    assert_eq!(code.style.fg, Some(theme().inline_code_fg));
    assert_eq!(code.style.bg, None, "inline code draws no background");
}

#[test]
fn stripes_every_second_table_body_row_across_the_table() {
    let lines = render(
        "| Header | Note |\n| --- | --- |\n| first | a |\n| second | b |\n| third | c |\n| fourth | d |",
        80,
    );
    let row = |text: &str| {
        lines
            .iter()
            .find(|line| line_text(&line.line).contains(text))
            .unwrap_or_else(|| panic!("missing table row {text}"))
    };
    let width = row("Header").width();
    for (text, striped) in [
        ("first", false),
        ("second", true),
        ("third", false),
        ("fourth", true),
    ] {
        let line = row(text);
        if striped {
            assert_eq!(line.width(), width, "{text}: the stripe spans the table");
            // Between the outer borders, which keep the default background
            // like the indent before them; the column separator is striped.
            let spans = &line.line.spans;
            assert_eq!(spans[0].content, "  ");
            let last = spans.len() - 1;
            for (idx, span) in spans.iter().enumerate().skip(1) {
                let outer = idx == 1 || idx == last;
                assert_eq!(
                    span.style.bg,
                    (!outer).then(|| theme().surface),
                    "{text}: {:?} at {idx}",
                    span.content
                );
            }
            assert!(
                spans[2..last].iter().any(|span| span.content == "│"),
                "{text}: the separator sits inside the stripe"
            );
        } else {
            assert!(
                line.line.spans.iter().all(|span| span.style.bg.is_none()),
                "{text}"
            );
        }
    }
}

#[test]
fn striped_rows_fill_every_wrapped_line_and_show_through_inline_code() {
    let lines = render(
        "| Value |\n| --- |\n| first `plain` |\n| a striped row with enough words to wrap `code` |",
        16,
    );
    let striped: Vec<_> = lines
        .iter()
        .filter(|line| {
            line.line
                .spans
                .iter()
                .any(|span| span.style.bg == Some(theme().surface))
        })
        .collect();
    assert!(
        striped.len() > 1,
        "the striped row wraps onto several lines"
    );
    let mut saw_code = false;
    for line in &striped {
        for span in line.line.spans.iter().filter(|span| span.content != "│") {
            assert_eq!(span.style.bg, Some(theme().surface), "{:?}", span.content);
            if span.content.contains("code") {
                saw_code = true;
                assert_eq!(span.style.fg, Some(theme().inline_code_fg));
            }
        }
    }
    assert!(saw_code, "the striped row's inline code was found");
    // An unstriped row gives inline code no background either.
    let plain = lines
        .iter()
        .flat_map(|line| line.line.spans.iter())
        .find(|span| span.content.contains("plain"))
        .expect("the first row's inline code");
    assert_eq!(plain.style.fg, Some(theme().inline_code_fg));
    assert_eq!(plain.style.bg, None, "no background of its own");
}
