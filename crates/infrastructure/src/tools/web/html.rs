//! Dependency-free HTML to readable-text reduction for `web_fetch`.
//!
//! This is deliberately not a parser: it drops non-content elements, turns
//! block-level tags into line breaks, decodes the common entities, and collapses
//! whitespace. The goal is a compact, model-readable rendering of a page, not a
//! faithful DOM.
//!
//! Enough Markdown survives the reduction to keep a page navigable: headings
//! keep their level, list items keep a bullet, and links keep their target so a
//! follow-up `web_fetch` can walk from one page to the next.

use reqwest::Url;

use super::markup::{self, attr_value, tag_name};

/// Elements whose contents are never page text. Scripts, styles and comments
/// are already gone by the time these are looked for; see
/// [`markup::strip_non_content`].
const DROPPED_ELEMENTS: [&str; 2] = ["svg", "head"];

/// Elements that should start a new line in the rendered output.
const BLOCK_ELEMENTS: [&str; 17] = [
    "p", "div", "br", "hr", "ul", "ol", "tr", "td", "th", "table", "section", "article", "header",
    "footer", "nav", "aside", "main",
];

/// Longest link label kept inline; longer ones are elided.
const MAX_LINK_TEXT: usize = 120;

/// Longest `&…;` sequence still considered an entity.
const MAX_ENTITY_CHARS: usize = 12;

/// Extract the page `<title>` if one is present.
///
/// Comments and scripts are removed first, so a commented-out title or one
/// built in a script string is not taken for the real one.
pub(crate) fn extract_title(html: &str) -> Option<String> {
    let html = markup::strip_non_content(html);
    let lower = html.to_ascii_lowercase();
    let start = markup::find_tag(&lower, 0, "<title")?;
    let open_end = markup::tag_end(&html, start)? + 1;
    let end = markup::find_tag(&lower, open_end, "</title")?;
    let title = decode_entities(&html[open_end..end]);
    let title = collapse_whitespace(&title);
    (!title.is_empty()).then_some(title)
}

/// A link found on the page, kept for the structured rendering.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub(crate) struct Link {
    pub(crate) text: String,
    pub(crate) url: String,
}

/// A page reduced to the text an agent reads, plus the links it can follow.
#[derive(Debug, Default)]
pub(crate) struct Document {
    pub(crate) text: String,
    pub(crate) links: Vec<Link>,
}

/// Position of an open `<a>` in the output buffer, with its resolved target.
struct Anchor {
    href: Option<Url>,
    start: usize,
}

/// Reduce an HTML document to readable Markdown-ish text.
///
/// `base` is the URL the document was fetched from; relative `href`s are
/// resolved against it. Without a base only absolute links survive.
pub(crate) fn to_text(html: &str, base: Option<&Url>) -> String {
    to_document(html, base).text
}

/// Reduce an HTML document to readable text and the links it offers.
pub(crate) fn to_document(html: &str, base: Option<&Url>) -> Document {
    let cleaned = markup::strip_non_content(html);
    let html = cleaned.as_str();
    // Lowercased once for the whole document; per-element lowering would make
    // a page with many dropped elements quadratic.
    let lower = html.to_ascii_lowercase();

    let mut links: Vec<Link> = Vec::new();
    let mut out = String::with_capacity(html.len() / 2);
    let mut anchor: Option<Anchor> = None;
    let bytes = html.as_bytes();
    let mut index = 0usize;

    while index < bytes.len() {
        // As in a browser, `<` opens a tag only before a name, `/`, `!` or `?`;
        // otherwise it is text, as in `1 < 2`.
        let opens_tag = bytes[index] == b'<'
            && bytes.get(index + 1).is_some_and(|next| {
                next.is_ascii_alphabetic() || matches!(next, b'/' | b'!' | b'?')
            });
        if opens_tag {
            let Some(tag_end) = markup::tag_end(html, index) else {
                break;
            };
            let tag = &html[index + 1..tag_end];
            let closing = tag.starts_with('/');

            if let Some(name) = tag_name(tag).as_deref() {
                if DROPPED_ELEMENTS.contains(&name) && !closing {
                    index = skip_element(html, &lower, tag_end + 1, name);
                    continue;
                }
                match name {
                    "a" => {
                        // A nested or unclosed anchor ends the previous one.
                        close_anchor(&mut out, anchor.take(), &mut links);
                        if !closing {
                            anchor = Some(Anchor {
                                href: resolve_href(tag, base),
                                start: out.len(),
                            });
                        }
                    }
                    // `alt` is the text a sighted reader gets from the image,
                    // and it is what gives an image-only link its label.
                    "img" => {
                        if let Some(alt) = attr_value(tag, "alt").filter(|alt| !alt.is_empty()) {
                            out.push_str(&decode_entities(&alt));
                        }
                    }
                    "li" => out.push_str(if closing { "\n" } else { "\n- " }),
                    "h1" | "h2" | "h3" | "h4" | "h5" | "h6" => {
                        out.push('\n');
                        if !closing {
                            let level = name[1..].parse::<usize>().unwrap_or(1);
                            out.push_str(&"#".repeat(level));
                            out.push(' ');
                        }
                    }
                    _ if BLOCK_ELEMENTS.contains(&name) => out.push('\n'),
                    _ => {}
                }
            }
            index = tag_end + 1;
            continue;
        }

        // Search from past the current character: when it is a literal `<`,
        // searching from `index` would find it again and never advance. Step
        // by the character's width, since a text run can begin with a
        // multibyte character.
        let from = index + html[index..].chars().next().map_or(1, char::len_utf8);
        let next = html[from..]
            .find('<')
            .map_or(bytes.len(), |offset| from + offset);
        // Entities are decoded exactly once, as text is read. Decoding the
        // assembled output instead would decode link labels and `alt` text a
        // second time — `&amp;lt;` would become `<` — and would reach into the
        // URLs written into Markdown links. A run ends only at `<`, which no
        // entity contains, so no entity is ever split across two runs.
        out.push_str(&decode_entities(&html[index..next]));
        index = next;
    }
    close_anchor(&mut out, anchor.take(), &mut links);

    // Pages repeat the same link in a header, a body and a footer; `dedup` only
    // removes neighbours, which would let one link fill the whole list.
    let mut seen = std::collections::HashSet::new();
    links.retain(|link| seen.insert((link.url.clone(), link.text.clone())));
    Document {
        text: normalize_lines(&out),
        links,
    }
}

/// Rewrite the text collected since `<a>` opened into a Markdown link, and
/// record it so the structured rendering can list it.
fn close_anchor(out: &mut String, anchor: Option<Anchor>, links: &mut Vec<Link>) {
    let Some(Anchor { href, start }) = anchor else {
        return;
    };
    let Some(href) = href else { return };
    if start > out.len() {
        return;
    }

    // Already decoded: the text was decoded as it was read.
    let label = collapse_whitespace(&out[start..]);
    out.truncate(start);
    let target = href.as_str();
    let label = elide(&label, MAX_LINK_TEXT);
    links.push(Link {
        text: label.clone(),
        url: target.to_string(),
    });
    // A link with no text is an icon or a widget — a vote arrow, a logo, a bare
    // permalink. Writing its URL into the prose is noise, so it survives only
    // in the link list.
    if label.is_empty() {
        return;
    }
    if label == target {
        out.push_str(target);
        return;
    }
    out.push_str(&format!("[{label}]({target})"));
}

/// Resolve an anchor's `href` to an absolute http(s) URL, or drop it.
fn resolve_href(tag: &str, base: Option<&Url>) -> Option<Url> {
    // Attribute values carry entities too: `?a=1&amp;b=2` means `?a=1&b=2`.
    let raw = decode_entities(&attr_value(tag, "href")?);
    let raw = raw.trim();
    if raw.is_empty() || raw.starts_with('#') {
        return None;
    }
    let resolved = match base {
        Some(base) => base.join(raw).ok()?,
        None => Url::parse(raw).ok()?,
    };
    matches!(resolved.scheme(), "http" | "https").then_some(resolved)
}

/// Cut `text` to at most `max_chars` characters, ending in `…` when cut.
pub(crate) fn elide(text: &str, max_chars: usize) -> String {
    if text.chars().count() <= max_chars {
        return text.to_string();
    }
    let head: String = text.chars().take(max_chars.saturating_sub(1)).collect();
    format!("{head}…")
}

/// Skip past the close tag of a dropped element.
///
/// `</head>` is optional in HTML, so a head with no close tag ends where the
/// body begins rather than taking the whole document with it.
fn skip_element(html: &str, lower: &str, from: usize, name: &str) -> usize {
    if let Some(close) = markup::find_tag(lower, from, &format!("</{name}")) {
        return markup::tag_end(html, close).map_or(html.len(), |end| end + 1);
    }
    if name == "head" {
        return markup::find_tag(lower, from, "<body").unwrap_or(html.len());
    }
    html.len()
}

fn decode_entities(input: &str) -> String {
    if !input.contains('&') {
        return input.to_string();
    }
    let mut out = String::with_capacity(input.len());
    let mut rest = input;

    while let Some(start) = rest.find('&') {
        out.push_str(&rest[..start]);
        let tail = &rest[start..];
        // Bounded by characters, not bytes: an entity name is ASCII, and a byte
        // slice here can land inside the multibyte character that follows a
        // bare `&`.
        let semicolon = tail
            .char_indices()
            .take(MAX_ENTITY_CHARS)
            .find_map(|(index, character)| (character == ';').then_some(index));
        let Some(semicolon) = semicolon else {
            out.push('&');
            rest = &tail[1..];
            continue;
        };
        let entity = &tail[1..semicolon];
        match decode_entity(entity) {
            Some(decoded) => out.push_str(&decoded),
            None => out.push_str(&tail[..=semicolon]),
        }
        rest = &tail[semicolon + 1..];
    }
    out.push_str(rest);
    out
}

fn decode_entity(entity: &str) -> Option<String> {
    if let Some(digits) = entity.strip_prefix('#') {
        let code = match digits.strip_prefix(['x', 'X']) {
            Some(hex) => u32::from_str_radix(hex, 16).ok()?,
            None => digits.parse::<u32>().ok()?,
        };
        // As in a browser: NUL and values that are not scalar values (such as
        // surrogates) become the replacement character rather than raw bytes.
        return Some(
            char::from_u32(code)
                .filter(|&character| character != '\0')
                .unwrap_or(char::REPLACEMENT_CHARACTER)
                .to_string(),
        );
    }
    named_entity(entity).map(str::to_string)
}

/// The named entities that turn up in real pages. The full HTML table has over
/// two thousand names; an unknown one is left as written rather than guessed.
fn named_entity(name: &str) -> Option<&'static str> {
    Some(match name {
        "amp" => "&",
        "lt" => "<",
        "gt" => ">",
        "quot" => "\"",
        "apos" => "'",
        "nbsp" => " ",
        "ensp" => "\u{2002}",
        "emsp" => "\u{2003}",
        "thinsp" => "\u{2009}",
        "zwnj" => "\u{200C}",
        "zwj" => "\u{200D}",
        "shy" => "\u{AD}",
        "hellip" => "…",
        "mdash" => "—",
        "ndash" => "–",
        "lsquo" => "‘",
        "rsquo" => "’",
        "sbquo" => "‚",
        "ldquo" => "“",
        "rdquo" => "”",
        "bdquo" => "„",
        "laquo" => "«",
        "raquo" => "»",
        "lsaquo" => "‹",
        "rsaquo" => "›",
        "middot" => "·",
        "bull" => "•",
        "prime" => "′",
        "Prime" => "″",
        "dagger" => "†",
        "Dagger" => "‡",
        "sect" => "§",
        "para" => "¶",
        "copy" => "©",
        "reg" => "®",
        "trade" => "™",
        "deg" => "°",
        "plusmn" => "±",
        "times" => "×",
        "divide" => "÷",
        "minus" => "−",
        "le" => "≤",
        "ge" => "≥",
        "ne" => "≠",
        "asymp" => "≈",
        "infin" => "∞",
        "frac12" => "½",
        "frac14" => "¼",
        "frac34" => "¾",
        "sup2" => "²",
        "sup3" => "³",
        "micro" => "µ",
        "larr" => "←",
        "rarr" => "→",
        "uarr" => "↑",
        "darr" => "↓",
        "harr" => "↔",
        "cent" => "¢",
        "pound" => "£",
        "euro" => "€",
        "yen" => "¥",
        "iexcl" => "¡",
        "iquest" => "¿",
        "szlig" => "ß",
        "agrave" => "à",
        "aacute" => "á",
        "acirc" => "â",
        "atilde" => "ã",
        "auml" => "ä",
        "aring" => "å",
        "aelig" => "æ",
        "ccedil" => "ç",
        "egrave" => "è",
        "eacute" => "é",
        "ecirc" => "ê",
        "euml" => "ë",
        "igrave" => "ì",
        "iacute" => "í",
        "icirc" => "î",
        "iuml" => "ï",
        "ntilde" => "ñ",
        "ograve" => "ò",
        "oacute" => "ó",
        "ocirc" => "ô",
        "otilde" => "õ",
        "ouml" => "ö",
        "oslash" => "ø",
        "ugrave" => "ù",
        "uacute" => "ú",
        "ucirc" => "û",
        "uuml" => "ü",
        "yacute" => "ý",
        "yuml" => "ÿ",
        "Agrave" => "À",
        "Aacute" => "Á",
        "Acirc" => "Â",
        "Auml" => "Ä",
        "Aring" => "Å",
        "Ccedil" => "Ç",
        "Egrave" => "È",
        "Eacute" => "É",
        "Ntilde" => "Ñ",
        "Oacute" => "Ó",
        "Ouml" => "Ö",
        "Uacute" => "Ú",
        "Uuml" => "Ü",
        _ => return None,
    })
}

/// Join every run of whitespace into one space and trim the ends.
pub(crate) fn collapse_whitespace(input: &str) -> String {
    input.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Trim each line and drop the empties — and the bare markers — left behind by
/// tag-to-newline rewriting.
fn normalize_lines(input: &str) -> String {
    input
        .lines()
        .map(collapse_whitespace)
        .filter(|line| !line.is_empty() && !is_bare_marker(line))
        .collect::<Vec<_>>()
        .join("\n")
}

/// A line left holding only a bullet or heading marker carries no content.
fn is_bare_marker(line: &str) -> bool {
    line == "-" || line.chars().all(|c| c == '#')
}

#[cfg(test)]
mod tests {
    use super::*;

    fn base() -> Url {
        Url::parse("https://example.com/docs/guide").unwrap()
    }

    fn render(html: &str) -> String {
        to_text(html, Some(&base()))
    }

    #[test]
    fn drops_scripts_styles_and_keeps_block_structure() {
        let html = "<html><head><title>Doc</title></head><body>\
            <script>var x = '<p>not text</p>';</script>\
            <style>p { color: red }</style>\
            <h1>Heading</h1><p>First   paragraph.</p><p>Second.</p></body></html>";

        let text = render(html);

        assert_eq!(text, "# Heading\nFirst paragraph.\nSecond.");
        assert_eq!(extract_title(html).as_deref(), Some("Doc"));
    }

    #[test]
    fn a_bare_ampersand_before_a_multibyte_character_is_not_a_panic() {
        assert_eq!(render("<p>Q&A 🔬 done</p>"), "Q&A 🔬 done");
        assert_eq!(render("<p>&🔬;</p>"), "&🔬;");
    }

    #[test]
    fn the_title_ignores_comments_and_lookalike_elements() {
        let html = "<head><!-- <title>old</title> --><titlebar>x</titlebar>                    <title data-x=\"a > b\">Real &amp; current</title ></head>";

        assert_eq!(extract_title(html).as_deref(), Some("Real & current"));
        assert_eq!(extract_title("<p>no title</p>"), None);
        assert_eq!(extract_title("<title>   </title>"), None);
    }

    #[test]
    fn entities_are_decoded_exactly_once() {
        assert_eq!(render("<p>write &amp;lt; for &lt;</p>"), "write &lt; for <");
        assert_eq!(
            render("<a href=\"/x\">a &amp;amp; b</a>"),
            "[a &amp; b](https://example.com/x)"
        );
        assert_eq!(render("<img alt=\"&amp;lt;tag&amp;gt;\">"), "&lt;tag&gt;");
    }

    #[test]
    fn entities_in_an_href_are_decoded_before_the_url_is_resolved() {
        let document = to_document("<a href=\"/q?a=1&amp;b=2\">query</a>", Some(&base()));

        assert_eq!(document.links[0].url, "https://example.com/q?a=1&b=2");
        assert_eq!(document.text, "[query](https://example.com/q?a=1&b=2)");
    }

    #[test]
    fn a_url_in_link_text_is_not_mangled_by_entity_decoding() {
        // `&times;` is a real entity, but inside a written URL it is text.
        let document = to_document("<a href=\"/q?x=1&amp;times;y\">link</a>", Some(&base()));

        assert!(
            document.links[0].url.ends_with("x=1&times;y"),
            "{:?}",
            document.links
        );
    }

    #[test]
    fn common_named_entities_and_malformed_numerics_decode_like_a_browser() {
        assert_eq!(
            render(
                "<p>&copy; 2026 &middot; &laquo;Q&raquo; &eacute;t&eacute; &euro;5 &lsquo;x&rsquo;</p>"
            ),
            "© 2026 · «Q» été €5 ‘x’"
        );
        assert_eq!(render("<p>a&#0;b&#xD800;c</p>"), "a\u{FFFD}b\u{FFFD}c");
        assert_eq!(render("<p>&#99999999999;</p>"), "&#99999999999;");
    }

    #[test]
    fn decodes_named_and_numeric_entities() {
        let text = render("<p>a &amp; b &lt;c&gt; &#65; &#x42; &nbsp;d &unknown;</p>");

        assert_eq!(text, "a & b <c> A B d &unknown;");
    }

    #[test]
    fn unterminated_dropped_element_does_not_leak_content() {
        let text = render("<p>before</p><script>secret");

        assert_eq!(text, "before");
    }

    #[test]
    fn collapses_empty_block_elements() {
        let text = render("<div>a</div><div></div><div></div><div>b</div>");

        assert_eq!(text, "a\nb");
    }

    #[test]
    fn closing_block_tag_separates_following_text() {
        let text = render("<h1>Heading</h1>trailing");

        assert_eq!(text, "# Heading\ntrailing");
    }

    #[test]
    fn headings_keep_their_level_and_list_items_keep_a_bullet() {
        let text = render("<h3>Sub</h3><ul><li>one</li><li>two</li></ul>");

        assert_eq!(text, "### Sub\n- one\n- two");
    }

    #[test]
    fn links_become_markdown_with_absolute_targets() {
        let text = render(
            "<p>See <a href=\"../api/index.html\">the API</a> and \
             <a href='https://other.test/x'>other</a>.</p>",
        );

        assert_eq!(
            text,
            "See [the API](https://example.com/api/index.html) and [other](https://other.test/x)."
        );
    }

    #[test]
    fn non_navigable_links_keep_only_their_text() {
        let text = render(
            "<a href=\"#section\">anchor</a> <a href=\"mailto:x@y.test\">mail</a> \
             <a>bare</a>",
        );

        assert_eq!(text, "anchor mail bare");
    }

    #[test]
    fn an_image_link_is_labelled_by_its_alt_text() {
        let text = render("<a href=\"/pricing\"><img src=\"logo.png\" alt=\"Pricing\"></a>");

        assert_eq!(text, "[Pricing](https://example.com/pricing)");
    }

    #[test]
    fn a_link_repeated_across_the_page_is_listed_once() {
        let document = to_document(
            "<a href=\"/a\">A</a><p>x</p><a href=\"/a\">A</a><a href=\"/a\">Also A</a>",
            Some(&base()),
        );

        assert_eq!(
            document.links,
            vec![
                Link {
                    text: "A".into(),
                    url: "https://example.com/a".into()
                },
                Link {
                    text: "Also A".into(),
                    url: "https://example.com/a".into()
                },
            ]
        );
    }

    #[test]
    fn a_link_with_no_text_is_kept_out_of_the_prose_but_listed() {
        let document = to_document(
            "<a href=\"/vote?id=1\"><img src=\"up.gif\"></a>",
            Some(&base()),
        );

        assert_eq!(document.text, "");
        assert_eq!(
            document.links,
            vec![Link {
                text: String::new(),
                url: "https://example.com/vote?id=1".into()
            }]
        );
    }

    #[test]
    fn unclosed_anchor_is_still_rendered() {
        let text = render("<a href=\"/a\">first<a href=\"/b\">second");

        assert_eq!(
            text,
            "[first](https://example.com/a)[second](https://example.com/b)"
        );
    }

    #[test]
    fn a_quoted_greater_than_inside_an_attribute_does_not_leak_markup() {
        let text = render("<p><a title=\"a > b\" href=\"/x\">link</a> after</p>");

        assert_eq!(text, "[link](https://example.com/x) after");
    }

    #[test]
    fn a_literal_less_than_in_prose_is_text_not_a_tag() {
        assert_eq!(render("<p>1 < 2 and 3 > 2</p>"), "1 < 2 and 3 > 2");
        assert_eq!(render("<p>a <</p>"), "a <");
        assert_eq!(render("x < y <b>bold</b>"), "x < y bold");
    }

    #[test]
    fn a_document_starting_with_multibyte_text_is_not_a_panic() {
        assert_eq!(render("日本語<p>テキスト</p>"), "日本語\nテキスト");
        assert_eq!(render("é"), "é");
    }

    #[test]
    fn comments_do_not_leak_into_the_text() {
        let text = render("<p>before<!-- a > b <p>hidden</p> -->after</p>");

        assert_eq!(text, "beforeafter");
    }

    #[test]
    fn a_head_without_a_close_tag_does_not_swallow_the_body() {
        let text = render("<html><head><title>T</title><body><p>the body</p></body>");

        assert_eq!(text, "the body");
    }

    #[test]
    fn a_header_element_is_not_mistaken_for_the_head() {
        let text = render("<head><title>T</title></head><header>site</header><p>text</p>");

        assert_eq!(
            text,
            "site
text"
        );
    }

    #[test]
    fn a_custom_element_is_rendered_as_text() {
        let text = render("<p>a <my-widget>inner</my-widget> b</p>");

        assert_eq!(text, "a inner b");
    }

    #[test]
    fn relative_links_are_dropped_without_a_base() {
        let text = to_text("<a href=\"/pricing\">plans</a>", None);

        assert_eq!(text, "plans");
    }
}
