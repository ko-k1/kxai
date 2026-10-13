use std::{str::FromStr, sync::OnceLock};

use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use syntect::easy::HighlightLines;
use syntect::highlighting::{
    Color as SyntaxColor, FontStyle, ScopeSelectors, StyleModifier, Theme as SyntaxTheme,
    ThemeItem, ThemeSettings,
};
use syntect::parsing::{SyntaxReference, SyntaxSet};
use syntect::util::LinesWithEndings;
use unicode_segmentation::UnicodeSegmentation;

use crate::theme::theme;

use super::sanitize::strip_terminal_controls;
use super::wrap::{
    grapheme_width, spans_text_width, str_display_width, truncate_spans_to_width, wrap_code_spans,
};

// Syntect assigns category markers; syntax_style maps them to the active RGB or ANSI palette.
const SYNTAX_TEXT: u8 = 1;
const SYNTAX_COMMENT: u8 = 2;
const SYNTAX_STRING: u8 = 3;
const SYNTAX_CONSTANT: u8 = 4;
const SYNTAX_KEYWORD: u8 = 5;
const SYNTAX_FUNCTION: u8 = 6;
const SYNTAX_ERROR: u8 = 7;

const fn marker(id: u8) -> SyntaxColor {
    SyntaxColor {
        r: id,
        g: 0,
        b: 0,
        a: 255,
    }
}

fn syntax_set() -> &'static SyntaxSet {
    static SET: OnceLock<SyntaxSet> = OnceLock::new();
    SET.get_or_init(SyntaxSet::load_defaults_newlines)
}

fn syntax_theme() -> &'static SyntaxTheme {
    static THEME: OnceLock<SyntaxTheme> = OnceLock::new();
    THEME.get_or_init(|| {
        let item = |scope: &str, color, font_style| ThemeItem {
            scope: ScopeSelectors::from_str(scope).expect("valid syntax scope"),
            style: StyleModifier {
                foreground: Some(marker(color)),
                font_style,
                ..StyleModifier::default()
            },
        };
        SyntaxTheme {
            settings: ThemeSettings {
                foreground: Some(marker(SYNTAX_TEXT)),
                background: Some(marker(SYNTAX_TEXT)),
                ..ThemeSettings::default()
            },
            scopes: vec![
                item("comment", SYNTAX_COMMENT, Some(FontStyle::ITALIC)),
                item("string", SYNTAX_STRING, None),
                item("constant", SYNTAX_CONSTANT, None),
                item("keyword, storage", SYNTAX_KEYWORD, None),
                item("variable.language", SYNTAX_KEYWORD, None),
                item(
                    "entity.name.function, support.function",
                    SYNTAX_FUNCTION,
                    None,
                ),
                item(
                    "entity.name.type, entity.name.class, support.type, support.class",
                    SYNTAX_CONSTANT,
                    None,
                ),
                item(
                    "entity.name.tag, entity.other.attribute-name",
                    SYNTAX_KEYWORD,
                    None,
                ),
                item("markup.inserted", SYNTAX_STRING, None),
                item("markup.deleted, invalid", SYNTAX_ERROR, None),
                item("meta.diff.header", SYNTAX_FUNCTION, None),
            ],
            ..SyntaxTheme::default()
        }
    })
}

fn find_syntax(lang: Option<&str>) -> &'static SyntaxReference {
    let set = syntax_set();
    lang.and_then(|lang| {
        set.find_syntax_by_token(lang).or_else(|| {
            std::path::Path::new(lang)
                .extension()
                .and_then(|extension| extension.to_str())
                .and_then(|extension| set.find_syntax_by_extension(extension))
        })
    })
    .unwrap_or_else(|| set.find_syntax_plain_text())
}

fn syntax_style(style: &syntect::highlighting::Style, bg: Color) -> Style {
    let colors = theme();
    let foreground = match style.foreground.r {
        SYNTAX_COMMENT => colors.muted,
        SYNTAX_STRING => colors.success,
        SYNTAX_CONSTANT => colors.warn,
        SYNTAX_KEYWORD => colors.accent,
        SYNTAX_FUNCTION => colors.accent_alt,
        SYNTAX_ERROR => colors.error,
        _ => colors.code_label,
    };
    let mut out = Style::default().fg(foreground).bg(bg);
    if style.font_style.contains(FontStyle::BOLD) {
        out = out.add_modifier(Modifier::BOLD);
    }
    if style.font_style.contains(FontStyle::ITALIC) {
        out = out.add_modifier(Modifier::ITALIC);
    }
    if style.font_style.contains(FontStyle::UNDERLINE) {
        out = out.add_modifier(Modifier::UNDERLINED);
    }
    out
}

pub(super) fn highlight_code_lines(
    code: &str,
    lang: Option<&str>,
    content_width: usize,
) -> Vec<Vec<Span<'static>>> {
    let syntax = find_syntax(lang);
    let mut highlighter = HighlightLines::new(syntax, syntax_theme());
    let mut out = Vec::new();

    for raw_line in LinesWithEndings::from(code) {
        let raw_line = strip_terminal_controls(raw_line);
        let spans = highlight_code_line_with(&mut highlighter, &raw_line, theme().code_bg);
        out.extend(wrap_code_spans(spans, content_width));
    }

    out
}

pub(crate) fn highlight_code_line_spans(
    code: &str,
    lang: Option<&str>,
    bg: Color,
) -> Vec<Span<'static>> {
    let code = strip_terminal_controls(code);
    let mut highlighter = HighlightLines::new(find_syntax(lang), syntax_theme());
    highlight_code_line_with(&mut highlighter, &code, bg)
}

fn highlight_code_line_with(
    highlighter: &mut HighlightLines<'_>,
    code: &str,
    bg: Color,
) -> Vec<Span<'static>> {
    highlighter
        .highlight_line(code, syntax_set())
        .unwrap_or_else(|_| vec![(syntect::highlighting::Style::default(), code)])
        .into_iter()
        .map(|(style, text)| {
            Span::styled(
                text.strip_suffix('\n').unwrap_or(text).to_string(),
                syntax_style(&style, bg),
            )
        })
        .collect()
}

pub(crate) fn code_block_width(code: &str, label: &str, max_width: usize) -> usize {
    let longest_code_line = code.lines().map(str_display_width).max().unwrap_or(0);
    let content_width = longest_code_line + 4;
    let label_width = str_display_width(&format!("▁ {label} ")) + 2;

    content_width.max(label_width).max(8).min(max_width.max(4))
}

pub(crate) fn code_block_label(label: &str, width: usize) -> String {
    // The label begins with the custom top-border glyph and the language tag.
    // We measure by display width for correctness, then truncate.
    let label_text = format!("▁ {label} ");
    let label_display_width = str_display_width(&label_text);
    let max_display_width = width.saturating_sub(2);

    if label_display_width <= max_display_width {
        return label_text;
    }

    // Truncate to fit within max_display_width display columns.
    let mut used = 0usize;
    let mut result = String::new();
    for grapheme in label_text.graphemes(true) {
        let w = grapheme_width(grapheme);
        if used + w > max_display_width {
            break;
        }
        result.push_str(grapheme);
        used += w;
    }
    result
}

pub(super) fn code_pane_line(content: Vec<Span<'static>>, width: usize) -> Line<'static> {
    let content_width = width.saturating_sub(4);
    let content = truncate_spans_to_width(content, content_width);
    let content_len = spans_text_width(&content);
    let pad = content_width.saturating_sub(content_len);
    let pane_style = Style::default().bg(theme().code_bg);
    // Side borders share the pane background so the block reads as one surface.
    let border_style = pane_style.fg(theme().code_border);

    let mut spans = vec![
        Span::styled("▏", border_style),
        Span::styled(" ", pane_style),
    ];
    spans.extend(content);
    if pad > 0 {
        spans.push(Span::styled(" ".repeat(pad), pane_style));
    }
    spans.extend([
        Span::styled(" ", pane_style),
        Span::styled("▕", border_style),
    ]);

    Line::from(spans)
}

#[cfg(test)]
mod tests {
    use super::*;
    use ratatui::text::Span;

    fn foreground_for(lines: &[Vec<Span<'static>>], text: &str) -> Option<Color> {
        lines
            .iter()
            .flatten()
            .find(|span| span.content.contains(text))
            .and_then(|span| span.style.fg)
    }

    #[test]
    fn line_comments_do_not_color_following_lines() {
        for (language, code, next_line_text) in [
            ("rust", "// one-line comment\nlet value = 1;\n", "let"),
            (
                "javascript",
                "// one-line comment\nconst value = 1;\n",
                "const",
            ),
            ("python", "# one-line comment\ndef value():\n", "def"),
            ("sql", "-- one-line comment\nSELECT 1;\n", "SELECT"),
            ("bash", "# one-line comment\nif true; then\n", "if"),
            ("yaml", "# one-line comment\nkey: value\n", "key"),
            ("c", "// one-line comment\nint value;\n", "int"),
        ] {
            let lines = highlight_code_lines(code, Some(language), 80);

            assert_eq!(
                foreground_for(&lines, "comment"),
                Some(theme().muted),
                "comment was not highlighted for {language}"
            );
            assert_ne!(
                foreground_for(&lines, next_line_text),
                Some(theme().muted),
                "comment color leaked into the next {language} line"
            );
        }
    }

    #[test]
    fn multiline_comments_remain_colored_until_they_close() {
        let lines = highlight_code_lines(
            "/* opening comment\ncontinued */\nlet value = 1;\n",
            Some("rust"),
            80,
        );

        assert_eq!(foreground_for(&lines, "continued"), Some(theme().muted));
        assert_eq!(foreground_for(&lines, "let"), Some(theme().accent));
    }

    #[test]
    fn code_pane_line_truncates_overflow_to_align_right_border() {
        let long_content: Vec<Span<'static>> = vec![Span::styled(
            "a".repeat(100),
            Style::default().fg(Color::Red),
        )];
        let line = code_pane_line(long_content, 20);
        assert_eq!(
            line.width(),
            20,
            "code pane line must fit within the box width"
        );
        let text: String = line.spans.iter().map(|s| s.content.as_ref()).collect();
        assert!(
            text.ends_with("▕"),
            "right border must be present and at the end"
        );
    }

    #[test]
    fn code_pane_line_preserves_width_at_minimum_box_size() {
        let line = code_pane_line(vec![Span::raw("overflow")], 4);

        assert_eq!(line.width(), 4);
        assert_eq!(
            line.spans
                .iter()
                .map(|span| span.content.as_ref())
                .collect::<String>(),
            "▏  ▕"
        );
    }
}
