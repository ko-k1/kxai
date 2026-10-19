//! Render a growing markdown document one top-level block at a time.

use std::collections::HashMap;
use std::hash::{DefaultHasher, Hash, Hasher};

use pulldown_cmark::{Event, Parser};
use ratatui::text::Line;

use crate::theme::theme_revision;

use super::code::deferred_highlight_lines;
use super::wrap::trim_blank_edges;
use super::{MarkdownRenderOptions, Renderer, parser_options, prepare_source};

/// The rows of each top-level block from the previous render.
///
/// WHY: a streaming answer re-renders every frame, yet only its last block or
/// two change, so rendering the whole answer each time made a stream
/// quadratic. The document is still parsed whole (block boundaries and link
/// reference definitions need it), but a block is rendered only when its key
/// changes: its source, whether rows precede it, the width, the reference
/// labels, and the theme. The rows equal `render_markdown` of the same source
/// because the renderer holds no state across top-level blocks except the
/// rows before a heading (`Renderer::preceded`) and the edge trim, done once
/// here.
#[derive(Debug, Default)]
pub struct MarkdownBlockCache {
    blocks: HashMap<u64, Vec<Line<'static>>>,
}

impl MarkdownBlockCache {
    pub fn render(&mut self, text: &str, options: MarkdownRenderOptions) -> Vec<Line<'static>> {
        let Some(source) = prepare_source(text, options.mode) else {
            self.blocks.clear();
            return Vec::new();
        };
        let parser = Parser::new_ext(&source, parser_options()).into_offset_iter();
        let document_key = {
            let mut labels: Vec<&str> = parser
                .reference_definitions()
                .iter()
                .map(|(label, _)| label)
                .collect();
            labels.sort_unstable();
            let mut hasher = DefaultHasher::new();
            theme_revision().hash(&mut hasher);
            options.max_width.hash(&mut hasher);
            labels.hash(&mut hasher);
            hasher.finish()
        };

        let mut render = BlockRender {
            previous: &mut self.blocks,
            current: HashMap::new(),
            lines: Vec::new(),
            options,
            document_key,
        };
        let mut events = Vec::new();
        let mut block_start = 0;
        let mut depth = 0usize;
        for (event, range) in parser {
            if depth == 0 {
                block_start = range.start;
            }
            match event {
                Event::Start(_) => depth += 1,
                Event::End(_) => depth = depth.saturating_sub(1),
                _ => {}
            }
            events.push(event);
            if depth == 0 {
                render.block(&source[block_start..range.end], events.drain(..));
            }
        }
        if !events.is_empty() {
            render.block(&source[block_start..], events.drain(..));
        }

        let BlockRender {
            current, mut lines, ..
        } = render;
        self.blocks = current;
        trim_blank_edges(&mut lines);
        lines
    }

    #[cfg(test)]
    fn len(&self) -> usize {
        self.blocks.len()
    }
}

struct BlockRender<'a> {
    previous: &'a mut HashMap<u64, Vec<Line<'static>>>,
    current: HashMap<u64, Vec<Line<'static>>>,
    lines: Vec<Line<'static>>,
    options: MarkdownRenderOptions,
    document_key: u64,
}

impl BlockRender<'_> {
    fn block<'e>(&mut self, source: &str, events: impl Iterator<Item = Event<'e>>) {
        let preceded = !self.lines.is_empty();
        let mut hasher = DefaultHasher::new();
        self.document_key.hash(&mut hasher);
        preceded.hash(&mut hasher);
        source.hash(&mut hasher);
        let key = hasher.finish();

        // A repeated block (two identical rules) finds its twin in `current`.
        if let Some(rows) = self
            .previous
            .remove(&key)
            .or_else(|| self.current.get(&key).cloned())
        {
            self.lines.extend(rows.iter().cloned());
            self.current.insert(key, rows);
            return;
        }

        let deferred_before = deferred_highlight_lines();
        let mut renderer = Renderer {
            options: self.options,
            preceded,
            ..Renderer::default()
        };
        for event in events {
            renderer.event(event);
        }
        renderer.close_open_blocks();
        self.lines.extend(renderer.lines.iter().cloned());
        // A block with code left plain past the highlight deadline renders
        // again next time instead of keeping its plain rows.
        if deferred_highlight_lines() == deferred_before {
            self.current.insert(key, renderer.lines);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::{MarkdownRenderMode, render_markdown};
    use super::*;

    const CORPUS: &[&str] = &[
        "# Title\n\nIntro with **bold**, `code`, and a [link](https://example.com).\n\n## Next\n\n- one\n- two\n  - nested ▶️\n\n1. first\n2. second\n\n> quote\n> > nested\n\n> [!NOTE]\n> alert\n\n---\n\n---\n\n```rust\nfn main() {\n    println!(\"hi\");\n}\n```\n\n| a | b |\n|---|---|\n| 1 | 2 |\n\nDone.\n",
        "Setext\n===\n\nText with [ref][r] link.\n\n[r]: https://example.com\n\n    indented code\n\n<div>\n**html** block\n</div>\n\n<details><summary>More</summary>\n\nbody\n</details>\n\n- [x] done\n- [ ] todo\n\n## Heading after list\n",
        "```python\ndef a():\n    return 1\n```\n## H\n```\nplain\n```\n| h |\n|---|\n| 漢字 |\n\n* a\n\n  b\n* c\n",
    ];

    fn options(mode: MarkdownRenderMode, width: usize) -> MarkdownRenderOptions {
        MarkdownRenderOptions {
            max_width: Some(width),
            mode,
        }
    }

    #[test]
    fn every_streamed_prefix_renders_like_a_whole_document_render() {
        for document in CORPUS {
            let mut cache = MarkdownBlockCache::default();
            let boundaries = (1..=document.len()).filter(|&end| document.is_char_boundary(end));
            for end in boundaries {
                let prefix = &document[..end];
                let options = options(MarkdownRenderMode::Streaming, 48);
                assert_eq!(
                    cache.render(prefix, options),
                    render_markdown(prefix, options),
                    "prefix {prefix:?}"
                );
            }
            let options = options(MarkdownRenderMode::Final, 48);
            assert_eq!(
                cache.render(document, options),
                render_markdown(document, options)
            );
        }
    }

    #[test]
    fn a_reference_definition_arriving_later_rerenders_the_link_above_it() {
        let mut cache = MarkdownBlockCache::default();
        let options = options(MarkdownRenderMode::Streaming, 40);
        cache.render("See [docs][d].\n\n", options);

        let document = "See [docs][d].\n\n[d]: https://example.com\n";
        assert_eq!(
            cache.render(document, options),
            render_markdown(document, options)
        );
    }

    #[test]
    fn width_changes_rerender_every_block() {
        let mut cache = MarkdownBlockCache::default();
        let document = "A paragraph long enough to wrap at a narrow width for sure.\n\n- item\n";
        cache.render(document, options(MarkdownRenderMode::Final, 60));

        let narrow = options(MarkdownRenderMode::Final, 20);
        assert_eq!(
            cache.render(document, narrow),
            render_markdown(document, narrow)
        );
    }

    #[test]
    fn a_block_left_plain_past_the_highlight_deadline_is_not_kept() {
        let mut cache = MarkdownBlockCache::default();
        let options = options(MarkdownRenderMode::Final, 40);
        let document = "Intro.\n\n```rust\nfn kept_out_of_the_block_cache() {}\n```\n";
        let expired = std::time::Instant::now() - std::time::Duration::from_secs(1);

        super::super::with_highlight_deadline(expired, || cache.render(document, options));
        assert_eq!(cache.len(), 1, "only the paragraph is kept");
        assert_eq!(
            cache.render(document, options),
            render_markdown(document, options)
        );
    }

    #[test]
    fn only_blocks_of_the_latest_render_are_kept() {
        let mut cache = MarkdownBlockCache::default();
        let options = options(MarkdownRenderMode::Streaming, 40);
        cache.render("one\n\ntwo\n\nthree", options);
        assert_eq!(cache.len(), 3);

        cache.render("one\n\nfour", options);
        assert_eq!(cache.len(), 2);
        cache.render("  ", options);
        assert_eq!(cache.len(), 0);
    }
}
