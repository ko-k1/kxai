use std::sync::LazyLock;

use regex::Regex;

static TERMINAL_ESCAPE_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"\x1B(?:\][^\x07\x1B]*(?:\x07|\x1B\\)?|\[[0-?]*[ -/]*[@-~]|[@-Z\\-_])").unwrap()
});

/// HTML elements the renderer recognizes. Any other `<name>` is text the
/// writer meant literally.
///
/// WHY: LLM answers write generics unquoted (`Vec<String>`, `Option<T>`), and
/// the markdown parser reports those as inline HTML; stripping every tag
/// deleted them from the answer.
const KNOWN_HTML_TAGS: &[&str] = &[
    "a",
    "abbr",
    "article",
    "aside",
    "b",
    "big",
    "blockquote",
    "br",
    "caption",
    "center",
    "cite",
    "code",
    "dd",
    "del",
    "details",
    "dfn",
    "div",
    "dl",
    "dt",
    "em",
    "figcaption",
    "figure",
    "font",
    "footer",
    "h1",
    "h2",
    "h3",
    "h4",
    "h5",
    "h6",
    "header",
    "hr",
    "i",
    "img",
    "ins",
    "kbd",
    "li",
    "main",
    "mark",
    "nav",
    "ol",
    "p",
    "picture",
    "pre",
    "q",
    "s",
    "samp",
    "section",
    "small",
    "source",
    "span",
    "strike",
    "strong",
    "sub",
    "summary",
    "sup",
    "table",
    "tbody",
    "td",
    "tfoot",
    "th",
    "thead",
    "time",
    "tr",
    "tt",
    "u",
    "ul",
    "var",
    "wbr",
];

/// Where an HTML fragment sits, which decides how line-level tags read.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum HtmlContext {
    /// Inside a paragraph: breaks become spaces.
    Inline,
    /// A whole HTML block whose text is parsed as markdown again: breaks
    /// become line or paragraph breaks.
    Block,
}

/// Text an HTML fragment renders as: known tags are dropped (`<summary>`
/// becomes a disclosure marker), comments and declarations disappear, and
/// unknown tags such as `<String>` stay as written.
pub(crate) fn html_to_text(html: &str, context: HtmlContext) -> String {
    let mut out = String::with_capacity(html.len());
    let mut rest = html;

    while let Some(open) = rest.find('<') {
        out.push_str(&rest[..open]);
        let fragment = &rest[open..];
        if let Some(body) = fragment.strip_prefix("<!--") {
            // An unterminated comment (still streaming) hides the rest.
            rest = body.find("-->").map_or("", |end| &body[end + 3..]);
            continue;
        }
        let Some(close) = fragment.find('>') else {
            out.push_str(fragment);
            rest = "";
            break;
        };
        let tag = &fragment[..=close];
        rest = &fragment[close + 1..];
        if tag.starts_with("<!") || tag.starts_with("<?") {
            continue;
        }
        let closing = tag.starts_with("</");
        let name = tag
            .trim_start_matches('<')
            .trim_start_matches('/')
            .split(|ch: char| !ch.is_ascii_alphanumeric() && ch != '-')
            .next()
            .unwrap_or_default()
            .to_ascii_lowercase();
        if !KNOWN_HTML_TAGS.contains(&name.as_str()) {
            out.push_str(tag);
            continue;
        }
        // WHY: only the opening `<summary>` marks the disclosure; the closing
        // one separates the summary from the body.
        match (name.as_str(), closing, context) {
            ("summary", false, _) => out.push_str("▶ "),
            ("br", _, HtmlContext::Inline) | ("summary", true, HtmlContext::Inline) => {
                out.push(' ')
            }
            ("br", _, HtmlContext::Block) => out.push('\n'),
            ("summary", true, HtmlContext::Block) => out.push_str("\n\n"),
            _ => {}
        }
    }
    out.push_str(rest);

    match context {
        HtmlContext::Inline => out.replace('\n', " "),
        HtmlContext::Block => out,
    }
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn terminal_text_drops_bidi_overrides_and_resolves_carriage_returns() {
        assert_eq!(
            strip_terminal_controls("a\u{202e}b\u{2066}c\u{2069}"),
            "abc"
        );
        assert_eq!(
            strip_terminal_controls("10%\r50%\r100%\r\nnext\tcol"),
            "100%\nnext    col"
        );
        // Ordinary text, including RTL letters themselves, is untouched.
        assert_eq!(strip_terminal_controls("שלום abc"), "שלום abc");
    }
}
