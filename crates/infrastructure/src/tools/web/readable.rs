//! Boilerplate removal: reduce a fetched page to the part worth reading.
//!
//! A modern page is mostly chrome — navigation, cookie banners, share rails,
//! newsletter prompts, related-article grids. Rendering all of it wastes the
//! window and buries the article. This pass drops the chrome by element name,
//! ARIA role, and the conventional `class`/`id` vocabulary, then prefers a
//! `<main>` or `<article>` subtree when the document marks one.
//!
//! It is heuristic by nature, and a false positive deletes content the agent
//! needed, so the rules lean hard toward keeping:
//!
//! - Class and id names are matched as whole words (`ad` matches `ad-slot`, not
//!   `lead-paragraph`), and state modifiers such as `has-sidebar` on a layout
//!   wrapper are ignored.
//! - `aside`, `footer`, and their roles are chrome only outside the content:
//!   inside an `<article>` or `<main>` they are callouts and bylines.
//! - Nothing that contains a `<main>` or `<article>` is ever removed.
//! - If a reduction leaves too little text, the larger candidate is used.

use super::markup::{self, attr_value, tag_name};

/// Elements that are chrome wherever they appear.
const CHROME_ELEMENTS: [&str; 2] = ["nav", "dialog"];
/// Elements that are chrome only outside the page's content.
const PERIPHERAL_ELEMENTS: [&str; 2] = ["aside", "footer"];

/// Roles that are chrome wherever they appear.
const CHROME_ROLES: [&str; 3] = ["navigation", "banner", "search"];
/// Roles that are chrome only outside the page's content.
const PERIPHERAL_ROLES: [&str; 2] = ["contentinfo", "complementary"];

/// Class/id words that mark chrome, matched against whole words of a name.
const CHROME_WORDS: [&str; 34] = [
    "nav",
    "navbar",
    "navigation",
    "menu",
    "menubar",
    "sidebar",
    "masthead",
    "cookie",
    "cookies",
    "consent",
    "gdpr",
    "ad",
    "ads",
    "advert",
    "adverts",
    "advertisement",
    "advertising",
    "sponsor",
    "sponsored",
    "promo",
    "share",
    "sharing",
    "social",
    "newsletter",
    "subscribe",
    "subscription",
    "breadcrumb",
    "breadcrumbs",
    "pagination",
    "pager",
    "modal",
    "popup",
    "skip",
    "related",
];
/// Class/id words that mark chrome only outside the page's content.
const PERIPHERAL_WORDS: [&str; 1] = ["footer"];
/// Fragments distinctive enough to match inside a run-together name such as
/// `cookiebanner`, where word splitting cannot see them.
const CHROME_FRAGMENTS: [&str; 7] = [
    "cookie",
    "consent",
    "newsletter",
    "breadcrumb",
    "pagination",
    "advert",
    "navbar",
];

/// Leading words that make a class a state of its element (`has-sidebar`,
/// `no-ads`) rather than a description of it.
const STATE_PREFIXES: [&str; 8] = [
    "has", "with", "no", "is", "show", "hide", "enable", "disable",
];
/// Trailing words with the same effect (`nav-open`, `menu-active`).
const STATE_SUFFIXES: [&str; 8] = [
    "open",
    "opened",
    "active",
    "visible",
    "expanded",
    "collapsed",
    "enabled",
    "disabled",
];

/// Elements marking the page's own content.
const CONTENT_ELEMENTS: [&str; 2] = ["main", "article"];

/// Elements with no closing tag, which therefore never enclose a subtree.
const VOID_ELEMENTS: [&str; 13] = [
    "area", "base", "br", "col", "embed", "hr", "img", "input", "link", "meta", "source", "track",
    "wbr",
];

/// Elements whose end tag HTML lets authors omit. Their subtree cannot be found
/// by matching tags — an unclosed `<li>` would appear to run to the end of the
/// document — so they are never removed as a unit. The list or table holding
/// them is the thing that carries a chrome class in practice.
const IMPLIED_END_ELEMENTS: [&str; 10] = [
    "li", "p", "dt", "dd", "tr", "td", "th", "option", "thead", "tbody",
];

/// Below this many characters of text a candidate is treated as over-stripped.
const MIN_CONTENT_CHARS: usize = 200;

/// Reduce `html` to its main content, falling back whenever a step strips too
/// much. The result never contains comments or scripts.
pub(crate) fn main_content(html: &str) -> String {
    // Scripts and comments first: their contents can hold strings that look
    // like tags, which would otherwise corrupt every scan below.
    let document = markup::strip_non_content(html);
    let stripped = strip_boilerplate(&document);
    let baseline = text_len(&document);

    // A page that was mostly chrome legitimately shrinks a lot, so the guard is
    // absolute: keep the reduction while it still holds a readable amount.
    let candidate = if text_len(&stripped) >= MIN_CONTENT_CHARS.min(baseline) {
        stripped
    } else {
        document
    };

    match extract_main(&candidate) {
        Some(main) if text_len(&main) >= MIN_CONTENT_CHARS.min(text_len(&candidate)) => main,
        _ => candidate,
    }
}

/// Drop chrome elements and their subtrees, keeping everything else verbatim.
fn strip_boilerplate(html: &str) -> String {
    let lower = html.to_ascii_lowercase();
    let bytes = html.as_bytes();
    let mut out = String::with_capacity(html.len());
    let mut content_depth = 0usize;
    let mut index = 0usize;

    while let Some(offset) = lower[index..].find('<') {
        let open = index + offset;
        out.push_str(&html[index..open]);

        let Some(name) = bytes
            .get(open + 1)
            .is_some_and(|next| next.is_ascii_alphabetic() || *next == b'/')
            .then(|| markup::tag_end(html, open))
            .flatten()
            .and_then(|close| tag_name(&html[open + 1..close]).map(|name| (close, name)))
        else {
            // Not a tag: a literal `<`, or one never closed.
            out.push('<');
            index = open + 1;
            continue;
        };
        let (close, name) = name;
        let tag = &html[open + 1..close];
        let closing = tag.starts_with('/');
        let encloses = !closing && !VOID_ELEMENTS.contains(&name.as_str()) && !tag.ends_with('/');
        let removable = encloses && !IMPLIED_END_ELEMENTS.contains(&name.as_str());

        if removable && is_chrome(&name, tag, content_depth > 0) {
            let end = skip_subtree(&lower, close + 1, &name);
            // Chrome never contains the content itself. A wrapper that does is
            // layout, however it is named; keep it and keep scanning inside.
            if !contains_content_marker(&lower[close + 1..end]) {
                index = end;
                continue;
            }
        }

        if CONTENT_ELEMENTS.contains(&name.as_str()) {
            if closing {
                content_depth = content_depth.saturating_sub(1);
            } else if encloses {
                content_depth += 1;
            }
        }
        out.push_str(&html[open..=close]);
        index = close + 1;
    }
    out.push_str(&html[index..]);
    out
}

/// Whether an opening tag introduces chrome rather than content.
fn is_chrome(name: &str, tag: &str, inside_content: bool) -> bool {
    if CHROME_ELEMENTS.contains(&name) || (!inside_content && PERIPHERAL_ELEMENTS.contains(&name)) {
        return true;
    }
    // The document's own content markers are only ever removed by name above,
    // never because of a class that happens to share a chrome word.
    if CONTENT_ELEMENTS.contains(&name) || matches!(name, "html" | "body") {
        return false;
    }
    if let Some(role) = attr_value(tag, "role") {
        let role = role.trim().to_ascii_lowercase();
        if CHROME_ROLES.contains(&role.as_str())
            || (!inside_content && PERIPHERAL_ROLES.contains(&role.as_str()))
        {
            return true;
        }
    }
    if attr_value(tag, "aria-hidden").is_some_and(|value| value.trim().eq_ignore_ascii_case("true"))
    {
        return true;
    }

    let names = ["class", "id"]
        .iter()
        .filter_map(|attribute| attr_value(tag, attribute))
        .collect::<Vec<_>>();
    names
        .iter()
        .flat_map(|value| value.split_ascii_whitespace())
        .any(|class| names_chrome(class, inside_content))
}

/// Whether one class name (or id) describes chrome.
fn names_chrome(class: &str, inside_content: bool) -> bool {
    let class = class.to_ascii_lowercase();
    let words: Vec<&str> = class
        .split(|c: char| !c.is_ascii_alphanumeric())
        .filter(|word| !word.is_empty())
        .collect();
    let (Some(first), Some(last)) = (words.first(), words.last()) else {
        return false;
    };
    // `has-sidebar` describes a layout wrapper, `nav-open` a state of the page;
    // neither element *is* the chrome.
    if words.len() > 1 && (STATE_PREFIXES.contains(first) || STATE_SUFFIXES.contains(last)) {
        return false;
    }

    words.iter().any(|word| {
        CHROME_WORDS.contains(word) || (!inside_content && PERIPHERAL_WORDS.contains(word))
    }) || (words.len() == 1
        && CHROME_FRAGMENTS
            .iter()
            .any(|fragment| class.contains(fragment)))
}

/// Whether a subtree holds the document's content marker.
fn contains_content_marker(lower: &str) -> bool {
    CONTENT_ELEMENTS
        .iter()
        .any(|name| markup::find_tag(lower, 0, &format!("<{name}")).is_some())
}

/// Prefer the document's own content marker: `<main>`, else the longest
/// `<article>`.
fn extract_main(html: &str) -> Option<String> {
    let lower = html.to_ascii_lowercase();
    if let Some(main) = elements(&lower, html, "main").next() {
        return Some(main);
    }
    elements(&lower, html, "article").max_by_key(|article| text_len(article))
}

/// Every top-level `<name>…</name>` subtree, as owned fragments.
fn elements<'a>(lower: &'a str, html: &'a str, name: &'a str) -> impl Iterator<Item = String> + 'a {
    let opening = format!("<{name}");
    let mut index = 0usize;

    std::iter::from_fn(move || {
        let start = markup::find_tag(lower, index, &opening)?;
        let open_end = markup::tag_end(html, start)?;
        let end = skip_subtree(lower, open_end + 1, name);
        index = end.max(start + opening.len());
        Some(html[start..end].to_string())
    })
}

/// Index just past the close tag matching an element opened before `from`,
/// counting nested elements of the same name.
fn skip_subtree(lower: &str, from: usize, name: &str) -> usize {
    let opening = format!("<{name}");
    let closing = format!("</{name}");
    let mut depth = 1usize;
    let mut index = from;

    while index < lower.len() {
        let next_close = markup::find_tag(lower, index, &closing);
        let next_open = markup::find_tag(lower, index, &opening);

        match (next_open, next_close) {
            (Some(open), Some(close)) if open < close => {
                depth += 1;
                index = open + opening.len();
            }
            (_, Some(close)) => {
                depth -= 1;
                index = lower[close..]
                    .find('>')
                    .map_or(lower.len(), |end| close + end + 1);
                if depth == 0 {
                    return index;
                }
            }
            // Unclosed element: everything that follows belonged to it.
            (_, None) => return lower.len(),
        }
    }
    lower.len()
}

/// Rough count of the text a fragment carries, ignoring markup.
fn text_len(html: &str) -> usize {
    let mut count = 0usize;
    let mut inside_tag = false;

    for character in html.chars() {
        match character {
            '<' => inside_tag = true,
            '>' => inside_tag = false,
            c if !inside_tag && !c.is_whitespace() => count += 1,
            _ => {}
        }
    }
    count
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Enough body text that the length guards do not fire.
    fn article(body: &str) -> String {
        format!(
            "<article><p>{}</p><p>{body}</p></article>",
            "word ".repeat(80)
        )
    }

    #[test]
    fn drops_navigation_footers_and_asides() {
        let html = format!(
            "<body><nav><a href=\"/x\">Home</a></nav>{}<aside>Related</aside>\
             <footer>© 2026</footer></body>",
            article("keep me")
        );

        let cleaned = main_content(&html);

        assert!(cleaned.contains("keep me"));
        assert!(!cleaned.contains("Home"), "{cleaned}");
        assert!(!cleaned.contains("Related"), "{cleaned}");
        assert!(!cleaned.contains("2026"), "{cleaned}");
    }

    #[test]
    fn drops_chrome_named_by_class_id_or_role() {
        let html = format!(
            "<div class=\"cookie-consent\">Accept</div>\
             <div id=\"site-menu\">Menu</div>\
             <div role=\"banner\">Brand</div>\
             <div aria-hidden=\"true\">Decoration</div>\
             <div class=\"ad-slot\">Buy</div>\
             <div class=\"cookiebanner\">Crumbs</div>{}",
            article("real body")
        );

        let cleaned = main_content(&html);

        assert!(cleaned.contains("real body"));
        for chrome in ["Accept", "Menu", "Brand", "Decoration", "Buy", "Crumbs"] {
            assert!(!cleaned.contains(chrome), "{chrome} survived: {cleaned}");
        }
    }

    #[test]
    fn content_whose_class_merely_contains_a_chrome_word_is_kept() {
        let classes = [
            "lead-paragraph",
            "thread-body",
            "read-more",
            "head-line",
            "download-link",
            "hero-banner",
            "unavailable",
            "upload-area",
            "shared-notes",
            "load-more",
            "canvas",
        ];
        let body: String = classes
            .iter()
            .map(|class| format!("<div class=\"{class}\">text of {class}</div>"))
            .collect();
        let html = format!("<main><p>{}</p>{body}</main>", "word ".repeat(80));

        let cleaned = main_content(&html);

        for class in classes {
            assert!(
                cleaned.contains(&format!("text of {class}")),
                "{class} was stripped: {cleaned}"
            );
        }
    }

    #[test]
    fn state_classes_on_layout_wrappers_do_not_mark_chrome() {
        let html = format!(
            "<div class=\"has-sidebar\"><div class=\"nav-open\">{}</div></div>",
            "<p>the wrapped content</p>".repeat(30)
        );

        assert!(main_content(&html).contains("the wrapped content"));
    }

    #[test]
    fn a_wrapper_holding_the_content_is_never_removed() {
        let html = format!(
            "<div id=\"sidebar-layout\"><nav>menu</nav>{}</div><p>{}</p>",
            article("inside the wrapper"),
            "outside ".repeat(60)
        );

        let cleaned = main_content(&html);

        assert!(cleaned.contains("inside the wrapper"), "{cleaned}");
        assert!(
            !cleaned.contains("menu"),
            "chrome inside is still removed: {cleaned}"
        );
    }

    #[test]
    fn asides_and_footers_inside_the_content_are_kept() {
        let html = format!(
            "<article><p>{}</p><aside>Note: back up first.</aside>\
             <footer>By the author</footer></article><footer>site footer</footer>",
            "word ".repeat(80)
        );

        let cleaned = main_content(&html);

        assert!(cleaned.contains("Note: back up first."), "{cleaned}");
        assert!(cleaned.contains("By the author"), "{cleaned}");
        assert!(!cleaned.contains("site footer"), "{cleaned}");
    }

    #[test]
    fn a_form_is_content_not_chrome() {
        // ASP.NET WebForms wraps the whole page in one <form>.
        let html = format!(
            "<form id=\"form1\"><p>{}</p><p>form body</p></form>",
            "word ".repeat(80)
        );

        assert!(main_content(&html).contains("form body"));
    }

    #[test]
    fn a_custom_chrome_element_is_removed_as_one_element() {
        let html = format!(
            "<cookie-banner class=\"cookie-consent\">Accept all</cookie-banner>{}",
            article("the article")
        );

        let cleaned = main_content(&html);

        assert!(cleaned.contains("the article"), "{cleaned}");
        assert!(!cleaned.contains("Accept all"), "{cleaned}");
    }

    #[test]
    fn a_tag_like_string_in_a_script_does_not_delete_the_page() {
        let html = format!(
            "<script>document.body.innerHTML += '<nav class=\"x\">';</script>{}",
            article("the article")
        );

        let cleaned = main_content(&html);

        assert!(cleaned.contains("the article"), "{cleaned}");
        assert!(!cleaned.contains("innerHTML"), "{cleaned}");
    }

    #[test]
    fn a_quoted_greater_than_does_not_break_chrome_detection() {
        let html = format!(
            "<div class=\"share\" data-label=\"a > b\">Share this</div>{}",
            article("kept")
        );

        let cleaned = main_content(&html);

        assert!(cleaned.contains("kept"));
        assert!(!cleaned.contains("Share this"), "{cleaned}");
    }

    #[test]
    fn a_literal_less_than_in_text_is_preserved() {
        let html = format!("<main><p>{}</p><p>1 < 2</p></main>", "word ".repeat(80));

        assert!(main_content(&html).contains("1 < 2"));
    }

    #[test]
    fn list_items_with_omitted_end_tags_are_not_removed_as_subtrees() {
        // `</li>` is optional. Treating the first item as a subtree would run
        // it to the end of the document and take the article with it.
        let html = format!(
            "<ul><li class=\"menu-item\">Home<li class=\"menu-item\">About</ul>{}",
            article("the article")
        );

        assert!(main_content(&html).contains("the article"));
    }

    #[test]
    fn many_unclosed_chrome_candidates_do_not_rescan_the_document() {
        let items = "<li class=\"menu-item\">link".repeat(5_000);
        let html = format!("<ul>{items}</ul>{}", article("x".repeat(200_000).as_str()));

        let started = std::time::Instant::now();
        let cleaned = main_content(&html);

        assert!(cleaned.contains("xxxx"));
        assert!(
            started.elapsed() < std::time::Duration::from_secs(2),
            "took {:?}",
            started.elapsed()
        );
    }

    #[test]
    fn prefers_the_main_element_over_sibling_content() {
        let html = format!(
            "<div>{}</div><main><p>{}</p><p>the main story</p></main>",
            "sibling ".repeat(80),
            "word ".repeat(80)
        );

        let cleaned = main_content(&html);

        assert!(cleaned.contains("the main story"));
        assert!(!cleaned.contains("sibling"), "{cleaned}");
    }

    #[test]
    fn picks_the_article_with_the_most_text_when_there_is_no_main() {
        // The teaser carries more markup than the full article, but less text.
        let teaser = format!(
            "<article>{}<p>teaser</p></article>",
            "<span class=\"x\"></span>".repeat(40)
        );
        let html = format!("{teaser}{}", article("full text"));

        let cleaned = main_content(&html);

        assert!(cleaned.contains("full text"));
        assert!(!cleaned.contains("teaser"), "{cleaned}");
    }

    #[test]
    fn nested_elements_do_not_end_the_subtree_early() {
        let html = format!(
            "<main><div><article><p>{}</p></article></div><p>tail of main</p></main>",
            "word ".repeat(80)
        );

        let cleaned = main_content(&html);

        assert!(cleaned.contains("tail of main"), "{cleaned}");
    }

    #[test]
    fn keeps_the_document_when_stripping_would_empty_it() {
        // The whole page is inside a chrome-named wrapper.
        let html = "<div class=\"nav-wrapper\"><p>the only paragraph</p></div>";

        assert!(main_content(html).contains("the only paragraph"));
    }

    #[test]
    fn keeps_the_document_when_the_main_element_is_a_stub() {
        let html = format!("<main><p>skip</p></main><div>{}</div>", article("body"));

        let cleaned = main_content(&html);

        assert!(cleaned.contains("body"), "{cleaned}");
    }

    #[test]
    fn unclosed_chrome_does_not_swallow_the_rest_of_the_page() {
        let html = format!("{}<nav>dangling", article("kept"));

        let cleaned = main_content(&html);

        assert!(cleaned.contains("kept"));
        assert!(!cleaned.contains("dangling"), "{cleaned}");
    }

    #[test]
    fn unclosed_chrome_before_the_content_does_not_remove_it() {
        let html = format!("<nav>menu {}", article("the article"));

        assert!(main_content(&html).contains("the article"));
    }

    #[test]
    fn a_lookalike_element_does_not_unbalance_the_subtree_scan() {
        // `<mainbar>` is not a `<main>`: counting it as one leaves the depth
        // unbalanced and runs the subtree to the end of the document.
        let html = format!(
            "<main><p>{}</p><mainbar><p>tail of main</p></main><p>after the main</p>",
            "word ".repeat(80)
        );

        let cleaned = main_content(&html);

        assert!(cleaned.contains("tail of main"));
        assert!(!cleaned.contains("after the main"), "{cleaned}");
    }

    #[test]
    fn a_lookalike_chrome_element_does_not_swallow_the_page() {
        let html = format!("<nav><navbar>menu</nav>{}", article("the article survives"));

        let cleaned = main_content(&html);

        assert!(cleaned.contains("the article survives"), "{cleaned}");
        assert!(!cleaned.contains("menu"), "{cleaned}");
    }

    #[test]
    fn lookalike_element_names_are_not_treated_as_content_markers() {
        let html = format!("<div><mainframe>x</mainframe>{}</div>", article("kept"));

        assert!(main_content(&html).contains("kept"));
    }

    #[test]
    fn class_names_are_split_into_words() {
        assert!(names_chrome("site-nav", false));
        assert!(names_chrome("share_buttons", false));
        assert!(names_chrome("AD", false));
        assert!(!names_chrome("lead-paragraph", false));
        assert!(!names_chrome("has-sidebar", false));
        assert!(!names_chrome("menu-active", false));
        assert!(names_chrome("article-footer", false));
        assert!(!names_chrome("article-footer", true));
        assert!(!names_chrome("", false));
        assert!(!names_chrome("--", false));
    }
}
