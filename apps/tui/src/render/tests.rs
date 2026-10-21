use std::ops::Range;

use ratatui::style::Color;
use ratatui::text::Line;
use unicode_segmentation::UnicodeSegmentation;
use unicode_width::UnicodeWidthChar;

use crate::markdown::{MarkdownRenderMode, grapheme_width, highlight_code_line_spans};
use crate::theme::theme;

use super::*;

const CORPUS: &[&str] = &[
    "# Title\n\nIntro with **bold**, `code`, and a [link](https://example.com).\n\n## Next\n\n- one\n- two\n  - nested ▶️\n\n1. first\n2. second\n\n> quote\n> > nested\n\n> [!NOTE]\n> alert\n\n---\n\n```rust\nfn main() {\n    println!(\"hi\");\n}\n```\n\n| a | b |\n|---|---|\n| 1 | 2 |\n\nDone.\n",
    "Setext\n===\n\nText with [ref][r] link.\n\n[r]: https://example.com\n\n    indented code\n\n<div>\n**html** block\n</div>\n\n<details><summary>More</summary>\n\nbody\n</details>\n\n- [x] done\n- [ ] todo\n\n## Heading after list\n",
    "```python\ndef a():\n    return 1\n```\n## H\n```\nplain\n```\n| h | long header text |\n|---|---|\n| 漢字かな交じりの文章です | a cell long enough to wrap in a narrow table |\n\n* a\n\n  b\n* c\n",
    "Emoji ▶️ keycap 1️⃣ family 👨\u{200D}👩\u{200D}👧 flag 🇯🇵 tone 👍🏽 and CJK 日本語のテキストが続きます、句読点も。\nTabs\tin prose and a very-long-unbreakable-identifier-that-must-split-somewhere-in-narrow-widths.\n\n```\n\tindented\twith tabs ▶️\n```\n",
];

const PROFILES: [TerminalWidthProfile; 2] = [
    TerminalWidthProfile::PerCluster,
    TerminalWidthProfile::PerCodePoint,
];

fn layout(text: &str, width: usize, profile: TerminalWidthProfile) -> BlockLayout {
    MarkdownLayoutCache::default().layout(text, width, MarkdownRenderMode::Final, profile)
}

/// What `line` shows in `columns`.
fn shown(line: &Line<'static>, columns: Range<u16>) -> String {
    let mut column = 0u16;
    let mut out = String::new();
    for span in &line.spans {
        for grapheme in span.content.graphemes(true) {
            if columns.contains(&column) {
                out.push_str(grapheme);
            }
            column += grapheme_width(grapheme) as u16;
        }
    }
    out
}

fn displayed(text: &str, profile: TerminalWidthProfile) -> String {
    text.graphemes(true)
        .map(|grapheme| profile.display(grapheme).into_owned())
        .collect()
}

#[test]
fn every_segment_shows_its_projection_slice_at_every_width() {
    for profile in PROFILES {
        for document in CORPUS {
            let projection = markdown_projection(document, MarkdownRenderMode::Final);
            for width in (20..=200).step_by(7) {
                let block = layout(document, width, profile);
                assert_eq!(
                    block.text, projection,
                    "projection depends on width {width}"
                );
                for line in &block.lines {
                    // WHY: in order within a line only; wrapped table cells
                    // show later text of one cell beside earlier text of the
                    // next.
                    let mut last_text = 0;
                    let mut last_column = 0;
                    for segment in &line.segments {
                        assert!(segment.columns.start >= last_column, "overlap in {line:?}");
                        assert!(
                            segment.text.start >= last_text,
                            "text out of order in {line:?}"
                        );
                        assert_eq!(
                            shown(&line.line, segment.columns.clone()),
                            displayed(&block.text[segment.text.clone()], profile),
                            "width {width} {profile:?} line {line:?}"
                        );
                        last_column = segment.columns.end;
                        last_text = segment.text.end;
                    }
                }
            }
        }
    }
}

#[test]
fn lines_never_exceed_the_width() {
    for profile in PROFILES {
        for document in CORPUS {
            for width in [20, 33, 48, 80] {
                for line in layout(document, width, profile).lines {
                    assert!(line.width() <= width, "{width}: {:?}", line.line);
                }
            }
        }
    }
}

#[test]
fn per_code_point_layout_draws_only_graphemes_both_rules_size_alike() {
    let profile = TerminalWidthProfile::PerCodePoint;
    for document in CORPUS {
        for line in layout(document, 60, profile).lines {
            for span in &line.line.spans {
                for grapheme in span.content.graphemes(true) {
                    let per_code_point: usize =
                        grapheme.chars().map(|ch| ch.width().unwrap_or(0)).sum();
                    // Emoji modifier sequences stay one cluster; recorded as a
                    // known gap for ADR-0011 Decision 10.
                    if grapheme
                        .chars()
                        .any(|ch| ('\u{1F3FB}'..='\u{1F3FF}').contains(&ch))
                    {
                        continue;
                    }
                    assert_eq!(grapheme_width(grapheme), per_code_point, "{grapheme:?}");
                }
            }
        }
    }
}

/// The projection offset under a screen cell, from the line's segments.
fn offset_under(block: &BlockLayout, row: usize, column: u16) -> usize {
    let line = &block.lines[row];
    assert!(
        line.segments
            .iter()
            .any(|segment| segment.columns.contains(&column)),
        "content under the cell"
    );
    offset_at(
        &line.segments,
        &block.text,
        column,
        TerminalWidthProfile::PerCluster,
    )
    .expect("a line with content")
    .start
}

/// The screen cell showing projection byte `offset`.
fn cell_of(block: &BlockLayout, offset: usize) -> (usize, u16) {
    for (row, line) in block.lines.iter().enumerate() {
        let found = columns(
            &line.segments,
            &block.text,
            &(offset..offset + 1),
            TerminalWidthProfile::PerCluster,
        );
        if let Some(range) = found.first() {
            return (row, range.start);
        }
    }
    panic!("offset {offset} not drawn")
}

#[test]
fn a_selection_into_a_code_surface_copies_text_without_chrome_at_any_width() {
    let document = "Intro paragraph that is long enough to wrap at width forty for sure.\n\n```rust\nfn main() {\n    println!(\"hi\");\n}\n```\n";
    let expected = "paragraph that is long enough to wrap at width forty for sure.\nfn main() {\n    println!(\"hi\");\n}";
    let projection = markdown_projection(document, MarkdownRenderMode::Final);
    let start = projection.find("paragraph").unwrap();
    let end = projection.find("}\n").unwrap();

    for width in [40, 100] {
        let block = layout(document, width, TerminalWidthProfile::PerCluster);
        // Select by screen cells, as a mouse would.
        let (start_row, start_column) = cell_of(&block, start);
        let (end_row, end_column) = cell_of(&block, end);
        let from = Anchor {
            block: 0,
            offset: offset_under(&block, start_row, start_column),
        };
        let to = Anchor {
            block: 0,
            offset: offset_under(&block, end_row, end_column) + 1,
        };
        assert_eq!(
            copy_text(&[&block.text], from, to),
            expected,
            "width {width}"
        );
        // The code rows carry padding and a header the copy left out.
        assert!(
            block
                .lines
                .iter()
                .any(|line| shown(&line.line, 0..200).trim().starts_with("rust"))
        );
    }
}

#[test]
fn copy_joins_blocks_and_clamps_out_of_range_anchors() {
    let blocks = ["first\n", "second"];
    let all = copy_text(
        &blocks,
        Anchor {
            block: 9,
            offset: 99,
        },
        Anchor {
            block: 0,
            offset: 0,
        },
    );
    assert_eq!(all, "first\nsecond");
    assert_eq!(
        copy_text(
            &["ab"],
            Anchor {
                block: 0,
                offset: 1
            },
            Anchor {
                block: 0,
                offset: 1
            }
        ),
        ""
    );
    assert_eq!(
        copy_text(
            &[],
            Anchor {
                block: 0,
                offset: 0
            },
            Anchor {
                block: 0,
                offset: 1
            }
        ),
        ""
    );
    // An offset inside a multi-byte character snaps back to its start.
    assert_eq!(
        copy_text(
            &["漢字"],
            Anchor {
                block: 0,
                offset: 0
            },
            Anchor {
                block: 0,
                offset: 4
            }
        ),
        "漢"
    );
}

#[test]
fn find_is_smart_case_and_highlights_exactly_the_match_once_laid_out() {
    let document = "Intro.\n\n```rust\nfn main() {\n    println!(\"Hello, World\");\n}\n```\n\nThe word println appears again here.\n";
    let projection = markdown_projection(document, MarkdownRenderMode::Final);
    assert_eq!(find(&projection, "PRINTLN"), Vec::<Range<usize>>::new());
    let matches = find(&projection, "println");
    assert_eq!(matches.len(), 2);
    assert_eq!(find(&projection, "World").len(), 1);
    assert_eq!(find(&projection, "world").len(), 1);
    assert_eq!(find(&projection, "").len(), 0);
    assert_eq!(find("Straße STRASSE", "straße").len(), 1);

    for width in [24, 60] {
        let block = layout(document, width, TerminalWidthProfile::PerCluster);
        for found in &matches {
            let highlighted: String = block
                .lines
                .iter()
                .flat_map(|line| {
                    columns(
                        &line.segments,
                        &block.text,
                        found,
                        TerminalWidthProfile::PerCluster,
                    )
                    .into_iter()
                    .map(|range| shown(&line.line, range))
                    .collect::<Vec<_>>()
                })
                .collect();
            assert_eq!(highlighted, "println", "width {width}");
        }
    }
}

#[test]
fn painting_a_highlight_changes_only_the_matched_cells() {
    use ratatui::buffer::Buffer;
    use ratatui::layout::Rect;
    use ratatui::style::Style;

    let block = layout("alpha beta gamma\n", 40, TerminalWidthProfile::PerCluster);
    let found = find(&block.text, "beta")[0].clone();
    let line = &block.lines[0];
    let mut plain = Buffer::empty(Rect::new(0, 0, 40, 1));
    plain.set_line(0, 0, &line.line, 40);
    let mut painted = plain.clone();
    let style = Style::default().bg(Color::Yellow);
    paint(
        &mut painted,
        0,
        0,
        &columns(
            &line.segments,
            &block.text,
            &found,
            TerminalWidthProfile::PerCluster,
        ),
        style,
    );
    let changed: Vec<u16> = (0..40)
        .filter(|&x| plain[(x, 0)] != painted[(x, 0)])
        .collect();
    assert_eq!(changed, vec![6, 7, 8, 9]);
}

#[test]
fn every_streamed_prefix_lays_out_like_a_fresh_layout() {
    for document in CORPUS {
        let mut cache = MarkdownLayoutCache::default();
        let boundaries = (1..=document.len()).filter(|&end| document.is_char_boundary(end));
        for end in boundaries {
            let prefix = &document[..end];
            let profile = TerminalWidthProfile::PerCluster;
            let streamed = cache.layout(prefix, 48, MarkdownRenderMode::Streaming, profile);
            let fresh = MarkdownLayoutCache::default().layout(
                prefix,
                48,
                MarkdownRenderMode::Streaming,
                profile,
            );
            assert_eq!(streamed, fresh, "prefix {prefix:?}");
        }
    }
}

#[test]
fn finished_parts_are_not_laid_out_again() {
    let mut cache = MarkdownLayoutCache::default();
    let profile = TerminalWidthProfile::PerCluster;
    let document = CORPUS[0];
    cache.layout(document, 60, MarkdownRenderMode::Final, profile);
    let first = cache.laid_out();
    cache.layout(document, 60, MarkdownRenderMode::Final, profile);
    assert_eq!(
        cache.laid_out(),
        first,
        "an unchanged document lays out nothing"
    );
    let grown = format!("{document}\nOne more paragraph.\n");
    cache.layout(&grown, 60, MarkdownRenderMode::Final, profile);
    assert_eq!(cache.laid_out(), first + 1, "only the new part is laid out");
    cache.layout(&grown, 61, MarkdownRenderMode::Final, profile);
    assert!(
        cache.laid_out() > first + 1,
        "a width change lays out again"
    );
}

#[test]
fn a_code_surface_has_no_border_glyphs_and_keeps_the_highlighting() {
    let block = layout(
        "```rust\nfn main() {}\n```\n",
        40,
        TerminalWidthProfile::PerCluster,
    );
    let rows: Vec<String> = block
        .lines
        .iter()
        .map(|line| shown(&line.line, 0..40))
        .collect();
    assert_eq!(
        rows[0].split_whitespace().collect::<Vec<_>>(),
        ["rust", "copy"]
    );
    for (row, line) in rows.iter().zip(&block.lines) {
        assert!(!row.contains(['▏', '▕', '▁', '▔', '┌', '│']), "{row:?}");
        // The background past the text is a style-only fill to the edge.
        let (style, columns) = line.fill.clone().expect("a Surface row fills");
        assert_eq!(style.bg, Some(theme().code_bg));
        assert_eq!(usize::from(columns.start), line.width());
        assert_eq!(
            columns.end, 16,
            "2 columns in, the Surface fits the code and its padding"
        );
    }
    assert_eq!(block.text, "fn main() {}\n");

    let colors = |spans: &[ratatui::text::Span<'static>]| -> Vec<(String, Option<Color>)> {
        spans
            .iter()
            .flat_map(|span| {
                span.content
                    .graphemes(true)
                    .filter(|grapheme| !grapheme.trim().is_empty())
                    .map(|grapheme| (grapheme.to_string(), span.style.fg))
                    .collect::<Vec<_>>()
            })
            .collect()
    };
    let reference = highlight_code_line_spans("fn main() {}", Some("rust"), theme().code_bg);
    assert_eq!(colors(&block.lines[1].line.spans), colors(&reference));
}

#[test]
fn wide_graphemes_wrap_instead_of_overflowing_and_empty_input_lays_out_nothing() {
    let block = tool_output_layout("漢漢漢", true, 6, TerminalWidthProfile::PerCluster);
    assert!(block.lines.len() >= 2);
    for line in &block.lines {
        assert!(line.width() <= 6, "{:?}", line.line);
    }
    assert_eq!(block.text, "漢漢漢\n");
    assert_eq!(
        layout("", 40, TerminalWidthProfile::PerCluster),
        BlockLayout::default()
    );
    assert_eq!(
        layout("   \n", 40, TerminalWidthProfile::PerCluster),
        BlockLayout::default()
    );
}

#[test]
fn tool_output_projection_excludes_the_accent_and_padding() {
    let block = tool_output_layout(
        "cargo test\nok",
        false,
        30,
        TerminalWidthProfile::PerCluster,
    );
    assert_eq!(block.text, "cargo test\nok\n");
    let first = shown(&block.lines[0].line, 0..30);
    assert!(first.starts_with("▌ cargo test"), "{first:?}");
    assert_eq!(
        block.lines[0].segments,
        vec![Segment {
            columns: 2..12,
            text: 0..10
        }]
    );
}

#[test]
fn a_reference_definition_arriving_later_relays_out_the_link_above_it() {
    let mut cache = MarkdownLayoutCache::default();
    let profile = TerminalWidthProfile::PerCluster;
    cache.layout(
        "See [docs][d].\n\n",
        40,
        MarkdownRenderMode::Streaming,
        profile,
    );
    let document = "See [docs][d].\n\n[d]: https://example.com\n";
    let fresh =
        MarkdownLayoutCache::default().layout(document, 40, MarkdownRenderMode::Streaming, profile);
    assert_eq!(
        cache.layout(document, 40, MarkdownRenderMode::Streaming, profile),
        fresh
    );
    // The link is styled once its definition is known.
    let link = fresh.lines[0]
        .line
        .spans
        .iter()
        .find(|span| span.content.contains("docs"))
        .unwrap();
    assert_eq!(link.style.fg, Some(theme().link));
}

#[test]
fn offset_at_inverts_columns_at_every_content_cell() {
    for document in CORPUS {
        for width in [20, 40, 100] {
            for profile in PROFILES {
                let block = layout(document, width, profile);
                for (row, line) in block.lines.iter().enumerate() {
                    for segment in &line.segments {
                        for column in segment.columns.clone() {
                            let range = offset_at(&line.segments, &block.text, column, profile)
                                .expect("a line with content");
                            let back = columns(&line.segments, &block.text, &range, profile);
                            assert!(
                                back.iter().any(|cells| cells.contains(&column)),
                                "row {row} column {column} width {width} {profile:?}: {range:?} maps to {back:?}"
                            );
                        }
                    }
                }
            }
        }
    }
}

#[test]
fn chrome_columns_snap_to_the_nearest_content_edge() {
    let segments = [
        Segment {
            columns: 2..5,
            text: 0..3,
        },
        Segment {
            columns: 8..10,
            text: 4..6,
        },
    ];
    let text = "abc de";
    let at = |column| offset_at(&segments, text, column, TerminalWidthProfile::PerCluster);
    assert_eq!(at(0), Some(0..0), "left padding snaps to the first start");
    assert_eq!(at(3), Some(1..2));
    assert_eq!(at(6), Some(4..4), "a gap snaps to the next segment");
    assert_eq!(at(9), Some(5..6));
    assert_eq!(at(30), Some(6..6), "right padding snaps to the last end");
    assert_eq!(
        offset_at(&[], text, 0, TerminalWidthProfile::PerCluster),
        None
    );
}

#[test]
fn word_and_line_ranges_follow_unicode_boundaries() {
    let text = "let größe = 日本語;\nnext ▶️ line";
    let word = |offset| &text[word_at(text, offset)];
    assert_eq!(word(5), "größe");
    assert_eq!(word(3), " ");
    // WHY: UAX #29 has no dictionary, so ideographs are a word each.
    assert_eq!(word(text.find('本').unwrap()), "本");
    assert_eq!(word(text.find('▶').unwrap()), "▶️");
    let line = |offset| &text[line_at(text, offset)];
    assert_eq!(line(0), "let größe = 日本語;");
    assert_eq!(line(text.len()), "next ▶️ line");
    assert_eq!(line(text.find('\n').unwrap()), "let größe = 日本語;");
}

#[test]
fn copy_shown_keeps_drawn_text_and_leaves_hidden_text_out() {
    let document =
        "First paragraph that wraps across a few narrow rows.\n\n```rust\nlet x = 1;\n```\n";
    let metas = |block: &BlockLayout| -> Vec<LineMeta> {
        block
            .lines
            .iter()
            .map(|line| line.clone().split().1)
            .collect()
    };
    let narrow = layout(document, 20, TerminalWidthProfile::PerCluster);
    let wide = layout(document, 80, TerminalWidthProfile::PerCluster);
    let (narrow_meta, wide_meta) = (metas(&narrow), metas(&wide));
    let from = Anchor {
        block: 0,
        offset: narrow.text.find("paragraph").unwrap(),
    };
    let to = Anchor {
        block: 0,
        offset: narrow.text.find("= 1").unwrap() + 3,
    };
    let copied = copy_shown(&[(&narrow.text, &narrow_meta)], from, to);
    assert_eq!(
        copied,
        "paragraph that wraps across a few narrow rows.\nlet x = 1"
    );
    assert_eq!(copy_shown(&[(&wide.text, &wide_meta)], from, to), copied);

    // A collapsed block draws no content: nothing of it is copied, and the
    // blocks around it join with one newline.
    let hidden = [LineMeta::default()];
    let joined = copy_shown(
        &[
            (&wide.text, &wide_meta),
            ("hidden thought", &hidden),
            (&wide.text, &wide_meta),
        ],
        Anchor {
            block: 0,
            offset: wide.text.find("= 1").unwrap(),
        },
        Anchor {
            block: 2,
            offset: wide.text.find(" paragraph").unwrap(),
        },
    );
    assert_eq!(joined, "= 1;\nFirst");
}

#[test]
fn an_answer_code_block_fits_its_content_and_a_tool_code_pane_spans_the_width() {
    let end = |line: &RenderedLine| {
        line.fill
            .as_ref()
            .map_or(line.width(), |(_, columns)| usize::from(columns.end))
    };
    let profile = TerminalWidthProfile::PerCluster;
    let ends = |block: &BlockLayout| block.lines.iter().map(end).collect::<Vec<_>>();

    // 2 columns in from the prose; the header's label, gap, and `copy`
    // set the narrowest width.
    assert_eq!(ends(&layout("```\nx\n```\n", 40, profile)), vec![14, 14]);
    assert_eq!(
        ends(&layout("```typescript\nx\n```\n", 40, profile)),
        vec![20, 20]
    );
    // A line longer than the pane caps the block a column short of the edge.
    let long = format!("```\n{}\n```\n", "y".repeat(50));
    let block = layout(&long, 30, profile);
    assert!(block.lines.len() > 2, "the long line wraps");
    assert!(ends(&block).iter().all(|&end| end == 29));
    // A narrow pane keeps every column for the code.
    assert!(
        ends(&layout(&long, 16, profile))
            .iter()
            .all(|&end| end == 16)
    );
    assert_eq!(block.text, format!("{}\n", "y".repeat(50)));

    let pane = tool_code_layout("```json\n{}\n```", 40, profile);
    assert_eq!(ends(&pane), vec![40, 40]);
    assert_eq!(pane.text, "{}\n");
}

#[test]
fn a_table_has_an_outer_box_and_copies_only_its_cells() {
    let block = layout(
        "| a | b |\n|---|---|\n| 1 | 2 |\n",
        40,
        TerminalWidthProfile::PerCluster,
    );
    let rows: Vec<String> = block
        .lines
        .iter()
        .map(|line| shown(&line.line, 0..40).trim_end().to_string())
        .collect();
    assert_eq!(
        rows,
        vec![
            "  ┌─────┬─────┐",
            "  │ a   │ b   │",
            "  ├─────┼─────┤",
            "  │ 1   │ 2   │",
            "  └─────┴─────┘"
        ]
    );
    let metas: Vec<LineMeta> = block
        .lines
        .iter()
        .map(|line| line.clone().split().1)
        .collect();
    let all = copy_shown(
        &[(&block.text, &metas)],
        Anchor {
            block: 0,
            offset: 0,
        },
        Anchor {
            block: 0,
            offset: block.text.len(),
        },
    );
    assert_eq!(all, "a\tb\n1\t2");
}

#[test]
fn code_blocks_and_tables_are_set_apart_by_one_blank_row() {
    let block = layout(
        "Intro.\n```\nx\n```\n| a |\n|---|\n| 1 |\n\nAfter.\n\n## Next\n",
        40,
        TerminalWidthProfile::PerCluster,
    );
    let rows: Vec<String> = block
        .lines
        .iter()
        .map(|line| shown(&line.line, 0..40).trim().to_string())
        .collect();
    assert_eq!(
        rows,
        vec![
            "Intro.",
            "",
            "code  copy",
            "x",
            "",
            "┌─────┐",
            "│ a   │",
            "├─────┤",
            "│ 1   │",
            "└─────┘",
            "",
            "After.",
            "",
            "Next"
        ],
        "one blank row between blocks, never two"
    );
}

#[test]
fn a_code_header_copy_button_copies_exactly_the_code() {
    let profile = TerminalWidthProfile::PerCluster;
    let code = "fn main() {\n    println!(\"a long line that wraps in a narrow pane\");\n}";
    let block = layout(&format!("Intro.\n\n```rust\n{code}\n```\n"), 30, profile);
    let (row, header) = block
        .lines
        .iter()
        .enumerate()
        .find(|(_, line)| line.copy.is_some())
        .expect("the header has a copy button");
    let button = header.copy.clone().unwrap();
    assert_eq!(shown(&header.line, button.columns.clone()), "copy");
    let fill_end = header
        .fill
        .as_ref()
        .map_or(header.width(), |(_, columns)| usize::from(columns.end));
    assert_eq!(
        usize::from(button.columns.end) + 1,
        fill_end,
        "the button ends before the header's padding: {:?}",
        shown(&header.line, 0..30)
    );
    // Wrapped rows join back; no padding, header, or trailing newline.
    assert_eq!(&block.text[button.text.clone()], code);
    assert!(
        block
            .lines
            .iter()
            .skip(row + 1)
            .all(|line| line.copy.is_none())
    );

    // Indented, the button moves with the row.
    let shifted = block.clone().prefixed(|_| ratatui::text::Span::raw("  "));
    let moved = shifted.lines[row].copy.clone().unwrap();
    assert_eq!(
        moved.columns,
        button.columns.start + 2..button.columns.end + 2
    );

    // A tool's code pane carries one too.
    let pane = tool_code_layout("```json\n{}\n```", 40, profile);
    let button = pane.lines[0].copy.clone().expect("a pane header button");
    assert_eq!(&pane.text[button.text], "{}");
    // Too narrow for the label and the button, the header keeps the label.
    let narrow = layout("```typescript\nx\n```\n", 12, profile);
    assert!(narrow.lines.iter().all(|line| line.copy.is_none()));
}
