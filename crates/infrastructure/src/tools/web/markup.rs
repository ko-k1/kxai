//! Low-level markup scanning shared by the page cleaner and the renderer.
//!
//! None of this is a parser. These are the few primitives both passes need to
//! agree on, and they agree on the rules that matter for not losing content:
//!
//! - A tag ends at the first `>` that is not inside a quoted attribute value.
//! - An element name includes `-`, so `<cookie-banner>` is one element, not a
//!   `<cookie>` followed by text.
//! - Comments and raw-text elements (`script`, `style`, …) are removed before
//!   anything looks for tags, since their contents are not markup and a string
//!   such as `"<nav>"` inside a script must not be mistaken for an element.

/// Elements whose contents are raw text, never markup and never page content.
const RAW_TEXT_ELEMENTS: [&str; 4] = ["script", "style", "template", "noscript"];

/// Whether `character` continues an element name.
fn is_name_char(character: char) -> bool {
    character.is_ascii_alphanumeric() || matches!(character, '-' | '_' | ':' | '.')
}

/// Lowercased element name of a raw tag body (without `<` and `>`), or `None`
/// for a comment, doctype, or processing instruction.
pub(super) fn tag_name(tag: &str) -> Option<String> {
    let tag = tag.strip_prefix('/').unwrap_or(tag);
    if !tag.starts_with(|c: char| c.is_ascii_alphabetic()) {
        return None;
    }
    Some(
        tag.chars()
            .take_while(|&c| is_name_char(c))
            .collect::<String>()
            .to_ascii_lowercase(),
    )
}

/// Next occurrence at or after `from` of `needle` — a `<name` or `</name`
/// prefix — that is followed by a name boundary, so `<main` does not match
/// `<mainframe>` and `<nav` does not match `<nav-item>`.
///
/// `lower` must be the ASCII-lowercased document.
pub(super) fn find_tag(lower: &str, from: usize, needle: &str) -> Option<usize> {
    let mut index = from;

    loop {
        let at = index + lower.get(index..)?.find(needle)?;
        let after = at + needle.len();
        match lower[after..].chars().next() {
            Some(character) if is_name_char(character) => index = after,
            // End of input, `>`, whitespace, or `/`: the name is complete.
            _ => return Some(at),
        }
    }
}

/// Whether `lower` begins with an opening tag for `name`.
pub(super) fn opens_element(lower: &str, name: &str) -> bool {
    lower
        .strip_prefix('<')
        .and_then(|rest| rest.strip_prefix(name))
        .is_some_and(|rest| !rest.starts_with(is_name_char))
}

/// Index of the `>` that closes the tag opening at `open`.
///
/// A `>` inside a quoted attribute value does not end the tag. If a quote is
/// never closed, the scan falls back to the first `>`, so one malformed
/// attribute cannot swallow the rest of the document.
pub(super) fn tag_end(html: &str, open: usize) -> Option<usize> {
    let bytes = html.as_bytes();
    let mut index = open + 1;
    let mut after_equals = false;

    while index < bytes.len() {
        match bytes[index] {
            b'>' => return Some(index),
            b'=' => after_equals = true,
            quote @ (b'"' | b'\'') if after_equals => {
                match html[index + 1..].find(quote as char) {
                    Some(offset) => index += offset + 1,
                    None => return html[open..].find('>').map(|offset| open + offset),
                }
                after_equals = false;
            }
            // Whitespace may separate `=` from its quoted value.
            byte if byte.is_ascii_whitespace() => {}
            _ => after_equals = false,
        }
        index += 1;
    }
    None
}

/// Remove comments and raw-text elements with their contents.
///
/// An unterminated comment or raw-text element removes everything after it:
/// what follows is, by the document's own markup, not content.
pub(super) fn strip_non_content(html: &str) -> String {
    let lower = html.to_ascii_lowercase();
    let mut out = String::with_capacity(html.len());
    let mut index = 0usize;

    while let Some(offset) = lower[index..].find('<') {
        let open = index + offset;
        out.push_str(&html[index..open]);

        if lower[open..].starts_with("<!--") {
            index = lower[open + 4..]
                .find("-->")
                .map_or(html.len(), |end| open + 4 + end + 3);
            continue;
        }

        // A prefix test, not a search: searching from every `<` would rescan
        // the rest of the document each time.
        let raw_text = RAW_TEXT_ELEMENTS
            .iter()
            .find(|name| opens_element(&lower[open..], name));
        if let Some(name) = raw_text {
            index = find_tag(&lower, open + 1, &format!("</{name}"))
                .and_then(|close| tag_end(html, close))
                .map_or(html.len(), |end| end + 1);
            continue;
        }

        out.push('<');
        index = open + 1;
    }
    out.push_str(&html[index..]);
    out
}

/// Value of `name=` in a raw tag body.
///
/// The tag is walked attribute by attribute rather than searched for the name,
/// because a substring search cannot tell `href=` from the `href=` inside
/// `title="see href=elsewhere"`. Quoting is honoured to the matching quote, so
/// an apostrophe inside a double-quoted value does not end it. A valueless
/// attribute yields an empty string.
pub(super) fn attr_value(tag: &str, name: &str) -> Option<String> {
    let bytes = tag.as_bytes();
    // Byte scanning is safe here: every delimiter below is ASCII, and a UTF-8
    // continuation byte can never equal one, so each index is a char boundary.
    let mut index = 0usize;

    // Step over the element name; attributes start after it.
    while index < bytes.len() && !bytes[index].is_ascii_whitespace() {
        index += 1;
    }

    while index < bytes.len() {
        while index < bytes.len() && bytes[index].is_ascii_whitespace() {
            index += 1;
        }
        let key_start = index;
        while index < bytes.len()
            && !bytes[index].is_ascii_whitespace()
            && bytes[index] != b'='
            && bytes[index] != b'/'
        {
            index += 1;
        }
        if index == key_start {
            // Not a name character (a stray `/` or `=`); skip it to make progress.
            index += 1;
            continue;
        }
        let key = &tag[key_start..index];

        while index < bytes.len() && bytes[index].is_ascii_whitespace() {
            index += 1;
        }
        if index >= bytes.len() || bytes[index] != b'=' {
            if key.eq_ignore_ascii_case(name) {
                return Some(String::new());
            }
            continue;
        }

        index += 1;
        while index < bytes.len() && bytes[index].is_ascii_whitespace() {
            index += 1;
        }
        let value = match bytes.get(index) {
            Some(quote @ (b'"' | b'\'')) => {
                let quote = *quote;
                index += 1;
                let start = index;
                while index < bytes.len() && bytes[index] != quote {
                    index += 1;
                }
                let value = &tag[start..index];
                index = (index + 1).min(bytes.len());
                value
            }
            _ => {
                let start = index;
                while index < bytes.len() && !bytes[index].is_ascii_whitespace() {
                    index += 1;
                }
                &tag[start..index]
            }
        };
        if key.eq_ignore_ascii_case(name) {
            return Some(value.to_string());
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn element_names_include_hyphens_and_exclude_non_elements() {
        assert_eq!(
            tag_name("cookie-banner class=x").as_deref(),
            Some("cookie-banner")
        );
        assert_eq!(tag_name("/DIV").as_deref(), Some("div"));
        assert_eq!(tag_name("!doctype html"), None);
        assert_eq!(tag_name("!-- comment --"), None);
        assert_eq!(tag_name("?xml version=1.0?"), None);
        assert_eq!(tag_name(" spaced"), None);
    }

    #[test]
    fn find_tag_respects_name_boundaries() {
        let lower = "<mainframe></mainframe><nav-item></nav-item><main id=x></main>";

        assert_eq!(find_tag(lower, 0, "<main"), lower.find("<main id"));
        assert_eq!(find_tag(lower, 0, "</main"), lower.rfind("</main>"));
        assert_eq!(find_tag(lower, 0, "<nav"), None);
    }

    #[test]
    fn find_tag_accepts_a_name_at_the_end_of_input() {
        assert_eq!(find_tag("text <main", 0, "<main"), Some(5));
    }

    #[test]
    fn find_tag_is_safe_past_the_end() {
        assert_eq!(find_tag("<p>", 10, "<p"), None);
    }

    #[test]
    fn a_quoted_greater_than_does_not_end_the_tag() {
        let html = "<a title=\"a > b\" href='/x>y'>text</a>";

        let end = tag_end(html, 0).unwrap();

        assert_eq!(&html[end..end + 5], ">text");
    }

    #[test]
    fn quotes_outside_an_attribute_value_are_ordinary_characters() {
        let html = "<p don't>text</p>";

        assert_eq!(tag_end(html, 0), Some(8));
    }

    #[test]
    fn an_unterminated_quote_falls_back_to_the_first_close() {
        let html = "<a href=\"/broken>text</a><p>more</p>";

        assert_eq!(tag_end(html, 0), Some(html.find('>').unwrap()));
    }

    #[test]
    fn comments_and_raw_text_elements_are_removed() {
        let html = "a<!-- <nav>hidden</nav> -->b<script>var s = '<nav>';</script>c\
                    <STYLE>p > a {}</STYLE>d<noscript><p>enable js</p></noscript>e";

        assert_eq!(strip_non_content(html), "abcde");
    }

    #[test]
    fn a_lookalike_raw_text_name_is_kept() {
        let html = "<scripted>kept</scripted>";

        assert_eq!(strip_non_content(html), html);
    }

    #[test]
    fn an_unterminated_comment_or_script_removes_the_remainder() {
        assert_eq!(strip_non_content("keep<!-- open"), "keep");
        assert_eq!(strip_non_content("keep<script>var a = 1;"), "keep");
    }

    #[test]
    fn a_script_closing_tag_with_attributes_or_spacing_is_found() {
        assert_eq!(strip_non_content("a<script>x</script >b"), "ab");
    }

    #[test]
    fn multibyte_text_survives_stripping() {
        assert_eq!(
            strip_non_content("日本<!--x-->語<p>テキスト</p>"),
            "日本語<p>テキスト</p>"
        );
    }

    #[test]
    fn attribute_lookup_ignores_lookalike_names() {
        let tag = "a data-href=\"/wrong\" href=\"/right\"";

        assert_eq!(attr_value(tag, "href").as_deref(), Some("/right"));
    }

    #[test]
    fn an_attribute_name_inside_another_value_is_not_mistaken_for_one() {
        let tag = "a title=\"see href=elsewhere\" href=\"/right\"";

        assert_eq!(attr_value(tag, "href").as_deref(), Some("/right"));
    }

    #[test]
    fn a_quoted_value_runs_to_its_matching_quote() {
        let double = "img alt=\"it's here\" src=\"x.png\"";
        let single = "img alt='say \"hi\"' src='x.png'";

        assert_eq!(attr_value(double, "alt").as_deref(), Some("it's here"));
        assert_eq!(attr_value(double, "src").as_deref(), Some("x.png"));
        assert_eq!(attr_value(single, "alt").as_deref(), Some("say \"hi\""));
    }

    #[test]
    fn unquoted_valueless_and_missing_attributes_are_distinguished() {
        let tag = "input type=checkbox checked disabled";

        assert_eq!(attr_value(tag, "type").as_deref(), Some("checkbox"));
        assert_eq!(attr_value(tag, "checked").as_deref(), Some(""));
        assert_eq!(attr_value(tag, "value"), None);
    }

    #[test]
    fn attribute_names_are_matched_case_insensitively() {
        assert_eq!(attr_value("a HREF='/x'", "href").as_deref(), Some("/x"));
    }

    #[test]
    fn a_self_closing_tag_does_not_trap_the_scanner() {
        let tag = "img src=\"x.png\" alt=\"An image\" /";

        assert_eq!(attr_value(tag, "alt").as_deref(), Some("An image"));
        assert_eq!(attr_value(tag, "missing"), None);
    }

    #[test]
    fn an_unterminated_quote_does_not_run_off_the_end() {
        assert_eq!(
            attr_value("a href=\"/unterminated", "href").as_deref(),
            Some("/unterminated")
        );
    }

    #[test]
    fn a_multibyte_attribute_value_is_read_whole() {
        let tag = "img alt=\"日本語の説明\" src=\"x.png\"";

        assert_eq!(attr_value(tag, "alt").as_deref(), Some("日本語の説明"));
        assert_eq!(attr_value(tag, "src").as_deref(), Some("x.png"));
    }
}
