use std::sync::LazyLock;

use regex::Regex;

static TERMINAL_ESCAPE_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"\x1B(?:\][^\x07\x1B]*(?:\x07|\x1B\\)?|\[[0-?]*[ -/]*[@-~]|[@-Z\\-_])").unwrap()
});

pub(super) fn strip_html_tags(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut in_tag = false;
    let mut tag = String::new();

    for ch in s.chars() {
        match ch {
            '<' => {
                in_tag = true;
                tag.clear();
            }
            '>' => {
                in_tag = false;
                // WHY: `</summary>` trims to `summary` too; only the opening tag
                // marks the disclosure, the closing one just separates the body.
                let closing = tag.trim_start().starts_with('/');
                match (tag.trim_matches('/').trim(), closing) {
                    ("br", _) | ("summary", true) => out.push(' '),
                    ("summary", false) => out.push_str("▶ "),
                    _ => {}
                }
            }
            _ if in_tag => tag.push(ch),
            _ => out.push(ch),
        }
    }

    collapse_ws(&out)
}

/// Remove only escape sequences, keeping tabs and line breaks.
///
/// WHY: markdown must see the escape-free source before it parses. `[` and
/// `]` are markdown syntax, so the parser splits `ESC[31m` / `ESC]0;…` across
/// text events; per-event stripping then sees a lone `ESC` and leaves the
/// visible `[31m` remnant behind. Tabs and newlines stay: they are syntax.
pub(super) fn strip_escape_sequences(s: &str) -> std::borrow::Cow<'_, str> {
    TERMINAL_ESCAPE_RE.replace_all(s, "")
}

/// Text safe to place in a terminal cell: escape sequences, control and
/// bidirectional-override characters removed, tabs expanded, and carriage
/// returns resolved the way a terminal shows them.
pub(crate) fn strip_terminal_controls(s: &str) -> String {
    let cleaned = strip_escape_sequences(s);
    let mut out = String::with_capacity(cleaned.len());
    for (idx, line) in cleaned.split('\n').enumerate() {
        if idx > 0 {
            out.push('\n');
        }
        // WHY: a lone `\r` returns the cursor and the rest overwrites the line
        // (progress output), so only the last segment is what a terminal shows.
        // Dropping the `\r` instead would glue the segments together.
        let line = line.strip_suffix('\r').unwrap_or(line);
        let line = line.rsplit('\r').next().unwrap_or(line);
        for ch in line.chars() {
            match ch {
                '\t' => out.push_str("    "),
                ch if ch.is_control() || is_bidi_control(ch) => {}
                ch => out.push(ch),
            }
        }
    }
    out
}

/// Bidirectional embedding, override and isolate controls.
///
/// WHY: they are format characters, not controls, so ratatui forwards them,
/// and a terminal applying them can visually reorder the surrounding text.
fn is_bidi_control(ch: char) -> bool {
    matches!(
        ch,
        '\u{061C}' | '\u{200E}' | '\u{200F}' | '\u{202A}'..='\u{202E}' | '\u{2066}'..='\u{2069}'
    )
}

fn collapse_ws(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut prev_space = false;
    for ch in s.chars() {
        if ch.is_whitespace() {
            if !prev_space {
                out.push(' ');
                prev_space = true;
            }
        } else {
            out.push(ch);
            prev_space = false;
        }
    }
    out.trim().to_string()
}
