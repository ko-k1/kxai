use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::rc::Rc;
use std::time::Instant;
use std::{str::FromStr, sync::OnceLock};

use ratatui::style::{Color, Modifier, Style};
use ratatui::text::Span;
use syntect::easy::HighlightLines;
use syntect::highlighting::{
    Color as SyntaxColor, FontStyle, HighlightState, ScopeSelectors, Style as SyntaxStyle,
    StyleModifier, Theme as SyntaxTheme, ThemeItem, ThemeSettings,
};
use syntect::parsing::{ParseState, SyntaxReference, SyntaxSet};
use syntect::util::LinesWithEndings;

use crate::theme::theme;

use super::sanitize::strip_terminal_controls;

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

/// Complete lines kept per cache generation.
///
/// WHY: bounds memory (a line holds its spans and two syntect states) while
/// covering every code block on screen and in the streaming answer.
const LINE_CACHE_GENERATION: usize = 8192;

/// Longest unfinished line that is highlighted; a longer one shows plain.
///
/// WHY: the unfinished last line of a streaming block is highlighted again on
/// every frame, and syntect costs ~4 µs a byte, so a streamed minified file
/// would stall each frame until its newline arrives.
const MAX_UNFINISHED_LINE_HIGHLIGHT: usize = 512;

/// A highlighted complete line and the syntect state after it.
struct CachedLine {
    spans: Vec<(SyntaxStyle, String)>,
    parse: ParseState,
    highlight: HighlightState,
}

/// Highlighted code lines keyed by their syntax and every line before them.
///
/// WHY: syntect is ~96% of a markdown render (~0.6 ms per line). A streaming
/// answer re-renders every frame, and the stream-end, resize, and restore
/// renders repeat the same code; a key chained over the syntax and all
/// preceding lines covers everything that decides a line's colors, so only
/// lines never seen before reach syntect. Two generations give LRU-like
/// eviction: a hit in the old generation moves the line to the new one.
#[derive(Default)]
struct LineCache {
    current: HashMap<u64, Rc<CachedLine>>,
    previous: HashMap<u64, Rc<CachedLine>>,
}

impl LineCache {
    fn get(&mut self, key: u64) -> Option<Rc<CachedLine>> {
        if let Some(line) = self.current.get(&key) {
            return Some(Rc::clone(line));
        }
        let line = self.previous.remove(&key)?;
        self.insert(key, Rc::clone(&line));
        Some(line)
    }

    fn insert(&mut self, key: u64, line: Rc<CachedLine>) {
        if self.current.len() >= LINE_CACHE_GENERATION {
            self.previous = std::mem::take(&mut self.current);
        }
        self.current.insert(key, line);
    }
}

thread_local! {
    static LINE_CACHE: RefCell<LineCache> = RefCell::default();
    /// When syntect stops for the current frame; `None` highlights everything.
    static HIGHLIGHT_DEADLINE: Cell<Option<Instant>> = const { Cell::new(None) };
    /// Code lines ever shown plain because a deadline had passed.
    static DEFERRED_LINES: Cell<u64> = const { Cell::new(0) };
    /// Inside [`without_highlighting`]: every code line shows plain.
    static PLAIN_CODE: Cell<bool> = const { Cell::new(false) };
}

/// Run `render` with every code line plain, never calling syntect.
///
/// WHY: transcript search lays entries out only for their projection text,
/// which colours never change; highlighting each tool pane of a long session
/// for it cost ~1.2 ms a call.
pub(crate) fn without_highlighting<R>(render: impl FnOnce() -> R) -> R {
    let previous = PLAIN_CODE.replace(true);
    let out = render();
    PLAIN_CODE.set(previous);
    out
}

/// Run `render` with syntect stopping at `deadline`.
///
/// WHY: a cold answer costs ~0.6 ms a code line, so the first look at a long
/// restored answer (or a scroll into one) stalled the frame. Past the
/// deadline, uncached lines show plain; [`deferred_highlight_lines`] tells the
/// caller to render again on a later frame, when the cached lines let syntect
/// resume where it stopped.
pub(crate) fn with_highlight_deadline<R>(deadline: Instant, render: impl FnOnce() -> R) -> R {
    let previous = HIGHLIGHT_DEADLINE.replace(Some(deadline));
    let out = render();
    HIGHLIGHT_DEADLINE.set(previous);
    out
}

/// Code lines shown plain past a deadline so far; a render that changes this
/// count is incomplete.
pub(crate) fn deferred_highlight_lines() -> u64 {
    DEFERRED_LINES.get()
}

fn past_highlight_deadline() -> bool {
    PLAIN_CODE.get()
        || HIGHLIGHT_DEADLINE
            .get()
            .is_some_and(|deadline| Instant::now() >= deadline)
}

/// Load the syntaxes and compile common grammars off the UI thread.
///
/// WHY: the first highlight otherwise spends ~47 ms loading syntect inside a
/// frame; the loaded set is shared, so the first answer draws without it.
pub(crate) fn prewarm_highlighting() {
    let _ = std::thread::Builder::new()
        .name("syntax-prewarm".into())
        .spawn(|| {
            for lang in ["rust", "python", "javascript", "bash", "json"] {
                let mut highlighter = HighlightLines::new(find_syntax(Some(lang)), syntax_theme());
                let _ = highlighter.highlight_line("x = 1\n", syntax_set());
            }
        });
}

fn chain_key(previous: u64, line: &str) -> u64 {
    let mut hasher = DefaultHasher::new();
    previous.hash(&mut hasher);
    line.hash(&mut hasher);
    hasher.finish()
}

/// Highlight `code` one line at a time, reusing every complete line seen
/// before with the same syntax and preceding lines.
///
/// INVARIANT: only lines ending in `\n` are cached; a streaming block's last,
/// unfinished line is highlighted afresh from the state before it.
fn highlight_raw_lines(code: &str, syntax: &SyntaxReference) -> Vec<Vec<(SyntaxStyle, String)>> {
    LINE_CACHE.with_borrow_mut(|cache| {
        let mut key = chain_key(0, &syntax.name);
        // State after the previous line: a cached line to resume from, or one
        // just highlighted.
        let mut resume: Option<Rc<CachedLine>> = None;
        let mut state: Option<(HighlightState, ParseState)> = None;
        let mut out = Vec::new();
        // False once a line went plain past the deadline: the state after it is
        // unknown until a cached line supplies one again.
        let mut state_known = true;

        for raw_line in LinesWithEndings::from(code) {
            let line = strip_terminal_controls(raw_line);
            key = chain_key(key, &line);
            let complete = line.ends_with('\n');
            if !complete && line.len() > MAX_UNFINISHED_LINE_HIGHLIGHT {
                out.push(vec![(SyntaxStyle::default(), line)]);
                continue;
            }
            if complete && let Some(cached) = cache.get(key) {
                out.push(cached.spans.clone());
                resume = Some(cached);
                state = None;
                state_known = true;
                continue;
            }

            if !state_known || past_highlight_deadline() {
                DEFERRED_LINES.set(DEFERRED_LINES.get() + 1);
                out.push(vec![(SyntaxStyle::default(), line)]);
                state = None;
                resume = None;
                state_known = false;
                continue;
            }
            let mut highlighter = match (state.take(), resume.take()) {
                (Some((highlight, parse)), _) => {
                    HighlightLines::from_state(syntax_theme(), highlight, parse)
                }
                (None, Some(cached)) => HighlightLines::from_state(
                    syntax_theme(),
                    cached.highlight.clone(),
                    cached.parse.clone(),
                ),
                (None, None) => HighlightLines::new(syntax, syntax_theme()),
            };
            let spans: Vec<(SyntaxStyle, String)> = highlighter
                .highlight_line(&line, syntax_set())
                .unwrap_or_else(|_| vec![(SyntaxStyle::default(), line.as_ref())])
                .into_iter()
                .map(|(style, text)| (style, text.to_string()))
                .collect();
            let (highlight, parse) = highlighter.state();
            if complete {
                cache.insert(
                    key,
                    Rc::new(CachedLine {
                        spans: spans.clone(),
                        parse: parse.clone(),
                        highlight: highlight.clone(),
                    }),
                );
            }
            state = Some((highlight, parse));
            out.push(spans);
        }
        out
    })
}

/// Highlighted spans for each source line of `code`, unwrapped and without
/// line endings, through the line cache and the highlight deadline.
pub(crate) fn highlight_rows(code: &str, lang: Option<&str>, bg: Color) -> Vec<Vec<Span<'static>>> {
    highlight_raw_lines(code, find_syntax(lang))
        .into_iter()
        .map(|line| {
            line.into_iter()
                .map(|(style, text)| {
                    let text = text.strip_suffix('\n').map(str::to_string).unwrap_or(text);
                    Span::styled(text, syntax_style(&style, bg))
                })
                .collect()
        })
        .collect()
}

pub(crate) fn highlight_code_line_spans(
    code: &str,
    lang: Option<&str>,
    bg: Color,
) -> Vec<Span<'static>> {
    let code = strip_terminal_controls(code);
    if PLAIN_CODE.get() {
        let text = code.strip_suffix('\n').unwrap_or(&code).to_string();
        return vec![Span::styled(
            text,
            syntax_style(&syntect::highlighting::Style::default(), bg),
        )];
    }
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
            let lines = highlight_rows(code, Some(language), theme().code_bg);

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
        let lines = highlight_rows(
            "/* opening comment\ncontinued */\nlet value = 1;\n",
            Some("rust"),
            theme().code_bg,
        );

        assert_eq!(foreground_for(&lines, "continued"), Some(theme().muted));
        assert_eq!(foreground_for(&lines, "let"), Some(theme().accent));
    }

    fn uncached(code: &str, syntax: &SyntaxReference) -> Vec<Vec<(SyntaxStyle, String)>> {
        let mut highlighter = HighlightLines::new(syntax, syntax_theme());
        LinesWithEndings::from(code)
            .map(|line| {
                let line = strip_terminal_controls(line);
                highlighter
                    .highlight_line(&line, syntax_set())
                    .unwrap()
                    .into_iter()
                    .map(|(style, text)| (style, text.to_string()))
                    .collect()
            })
            .collect()
    }

    fn cached_line_count() -> usize {
        LINE_CACHE.with_borrow(|cache| cache.current.len() + cache.previous.len())
    }

    #[test]
    fn every_streamed_prefix_highlights_like_one_uncached_pass() {
        let code =
            "/* opening\n   still comment */\nfn main() {\n    let s = \"a\nb\";\n    // done\n}\n";
        let syntax = find_syntax(Some("rust"));
        let boundaries = (1..=code.len()).filter(|&end| code.is_char_boundary(end));

        for end in boundaries {
            let prefix = &code[..end];
            assert_eq!(
                highlight_raw_lines(prefix, syntax),
                uncached(prefix, syntax),
                "prefix {prefix:?}"
            );
        }
    }

    #[test]
    fn complete_lines_are_highlighted_once_and_the_unfinished_tail_is_not_kept() {
        let syntax = find_syntax(Some("python"));
        let before = cached_line_count();

        highlight_raw_lines("def a():\n    return 1\nx = a(", syntax);
        assert_eq!(cached_line_count(), before + 2);
        highlight_raw_lines("def a():\n    return 1\nx = a(", syntax);
        assert_eq!(cached_line_count(), before + 2);
        highlight_raw_lines("def a():\n    return 1\nx = a()\n", syntax);
        assert_eq!(cached_line_count(), before + 3);
    }

    #[test]
    fn a_long_unfinished_line_shows_plain_until_its_newline_arrives() {
        let syntax = find_syntax(Some("javascript"));
        let long = format!("let x = \"{}\";", "a".repeat(MAX_UNFINISHED_LINE_HIGHLIGHT));

        let streaming = highlight_raw_lines(&format!("let y = 1;\n{long}"), syntax);
        assert_eq!(streaming[1], vec![(SyntaxStyle::default(), long.clone())]);

        let finished = format!("let y = 1;\n{long}\n");
        assert_eq!(
            highlight_raw_lines(&finished, syntax),
            uncached(&finished, syntax)
        );
    }

    #[test]
    fn past_the_deadline_lines_show_plain_and_highlight_on_a_later_render() {
        let syntax = find_syntax(Some("rust"));
        let code = "fn deferred_one() {}\n/* open\nstill */\nfn deferred_two() {}\n";
        let expired = Instant::now() - std::time::Duration::from_secs(1);
        let before = deferred_highlight_lines();

        let deferred = with_highlight_deadline(expired, || highlight_raw_lines(code, syntax));
        assert_eq!(deferred_highlight_lines() - before, 4);
        assert!(deferred.iter().all(|line| {
            line.iter()
                .all(|(style, _)| *style == SyntaxStyle::default())
        }));
        assert_eq!(
            cached_line_count_for(code, syntax),
            0,
            "plain lines are not cached"
        );

        assert_eq!(highlight_raw_lines(code, syntax), uncached(code, syntax));
    }

    #[test]
    fn a_deferred_line_after_cached_ones_resumes_from_their_state() {
        let syntax = find_syntax(Some("rust"));
        let head = "/* open\nstill */\n";
        highlight_raw_lines(head, syntax);
        let code = format!("{head}fn after() {{}}\n");
        let expired = Instant::now() - std::time::Duration::from_secs(1);

        let deferred = with_highlight_deadline(expired, || highlight_raw_lines(&code, syntax));
        assert_eq!(
            deferred[..2],
            uncached(head, syntax)[..],
            "cached lines stay colored"
        );
        assert_eq!(highlight_raw_lines(&code, syntax), uncached(&code, syntax));
    }

    fn cached_line_count_for(code: &str, syntax: &SyntaxReference) -> usize {
        let mut key = chain_key(0, &syntax.name);
        LINE_CACHE.with_borrow_mut(|cache| {
            LinesWithEndings::from(code)
                .filter(|line| {
                    key = chain_key(key, &strip_terminal_controls(line));
                    cache.get(key).is_some()
                })
                .count()
        })
    }

    #[test]
    fn the_same_line_after_different_lines_is_cached_apart() {
        let syntax = find_syntax(Some("rust"));
        let in_comment = highlight_raw_lines("/*\nlet x = 1;\n", syntax);
        let in_code = highlight_raw_lines("//\nlet x = 1;\n", syntax);

        assert_ne!(in_comment[1], in_code[1]);
    }

    #[test]
    fn line_cache_keeps_recent_lines_across_a_generation_turnover() {
        let syntax = find_syntax(Some("rust"));
        let mut highlighter = HighlightLines::new(syntax, syntax_theme());
        highlighter.highlight_line("x\n", syntax_set()).unwrap();
        let (highlight, parse) = highlighter.state();
        let line = Rc::new(CachedLine {
            spans: Vec::new(),
            parse,
            highlight,
        });
        let mut cache = LineCache::default();
        cache.insert(0, Rc::clone(&line));
        for key in 1..LINE_CACHE_GENERATION as u64 {
            cache.insert(key, Rc::clone(&line));
        }
        // The next insert turns the generation over; key 0 survives in the old
        // one and moves back on a hit.
        cache.insert(u64::MAX, Rc::clone(&line));
        assert!(cache.get(0).is_some());
        assert!(cache.current.contains_key(&0));
        for key in 0..LINE_CACHE_GENERATION as u64 {
            cache.insert(u64::MAX - 1 - key, Rc::clone(&line));
        }
        cache.insert(1, Rc::clone(&line));
        assert!(
            cache.get(2).is_none(),
            "lines unused for two generations go"
        );
    }
}
