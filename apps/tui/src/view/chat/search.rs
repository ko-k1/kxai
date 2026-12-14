//! Transcript search over Text Projections (ADR-0011 decision 7): the text
//! each entry is searched in, the match list, and where the current match
//! sits once laid out.

use std::hash::{DefaultHasher, Hash, Hasher};
use std::time::Instant;

use crate::app::{ChatEntryRenderCache, SearchMatch, TranscriptSearch};
use crate::markdown::{self, MarkdownRenderMode};
use crate::model::chat::{ChatEntry, ChatEntryKind, ChatModel, ToolActionState};

/// The search has read every entry and found nothing for its query.
pub(in crate::view::chat) fn finds_nothing(search: &TranscriptSearch) -> bool {
    !search.query.is_empty() && search.complete && search.matches.is_empty()
}

/// What an entry's search text depends on: its kind, text, tool result, and
/// whether it streams. Expansion is left out, because the search text is
/// always the expanded one.
fn search_key(entry: &ChatEntry, mode: MarkdownRenderMode) -> u64 {
    let mut hasher = DefaultHasher::new();
    (mode == MarkdownRenderMode::Streaming).hash(&mut hasher);
    std::mem::discriminant(&entry.kind).hash(&mut hasher);
    if let ChatEntryKind::Thought { duration, .. } = &entry.kind {
        duration.is_some().hash(&mut hasher);
    }
    entry.text.hash(&mut hasher);
    match &entry.action {
        Some(ToolActionState::Running { id, .. }) => (0_u8, id).hash(&mut hasher),
        Some(ToolActionState::Finished {
            succeeded, output, ..
        }) => (1_u8, succeeded, output).hash(&mut hasher),
        None => 2_u8.hash(&mut hasher),
    }
    hasher.finish()
}

/// `entry` with its collapsible parts expanded, or `None` when nothing is
/// collapsed. A collapsed thought already projects its whole text.
fn expanded(entry: &ChatEntry) -> Option<ChatEntry> {
    match &entry.action {
        Some(ToolActionState::Finished {
            duration,
            succeeded,
            output,
            expanded: false,
        }) => Some(ChatEntry {
            kind: ChatEntryKind::ToolCall,
            text: entry.text.clone(),
            action: Some(ToolActionState::Finished {
                duration: *duration,
                succeeded: *succeeded,
                output: output.clone(),
                expanded: true,
            }),
        }),
        _ => None,
    }
}

/// The projection `entry` has at `avail` once every collapsible part is
/// expanded.
///
/// INVARIANT: equal to the projection a real layout of the expanded entry
/// stores, so a match's bytes highlight the right columns once its block is
/// open. Code is laid out plain (`without_highlighting`): colours do
/// not change the text, and search must not wait on syntect.
pub(super) fn search_text(entry: &ChatEntry, mode: MarkdownRenderMode, avail: usize) -> String {
    if entry.kind == ChatEntryKind::AssistantToken {
        return crate::render::markdown_projection(&entry.text, mode);
    }
    let expanded = expanded(entry);
    let entry = expanded.as_ref().unwrap_or(entry);
    let input = super::EntryRenderInput {
        key: 0,
        markdown_mode: mode,
        live_thought: None,
        // The projection ignores chrome, so any agent's rail colour will do.
        agent: crate::model::chat::AgentType::Build,
        lead_rows: 0,
        indent: 0,
    };
    let mut scratch = ChatEntryRenderCache::default();
    markdown::without_highlighting(|| super::entry_body_layout(entry, &mut scratch, input, avail))
        .text
}

/// Bring `search` up to date with the transcript: rebuild the text of each
/// changed entry, re-run the matches when the query or a text changed, and
/// keep the current match. A new query makes the first match at or below
/// `top_entry` current and asks for it to be revealed.
///
/// Texts are built until `deadline`, at least one a call; the rest wait for
/// later calls and `search.complete` stays false until every entry has one.
/// WHY: a long session's first search lays out every tool pane (~140 µs
/// each, ~100 ms for the 887 KB probe session), which must not stall a frame.
pub(super) fn refresh(
    search: &mut TranscriptSearch,
    chat: &ChatModel,
    avail: usize,
    top_entry: usize,
    deadline: Instant,
) {
    let streaming = super::streaming_answer_idx(chat);
    let was_complete = search.complete;
    // Removed entries (compaction, `/clear`) take their matches with them.
    let mut changed = search.texts.len() > chat.entries.len();
    search.texts.resize(chat.entries.len(), None);
    search.complete = true;
    let mut built = false;
    for (idx, entry) in chat.entries.iter().enumerate() {
        let mode = if Some(idx) == streaming {
            MarkdownRenderMode::Streaming
        } else {
            MarkdownRenderMode::Final
        };
        let key = search_key(entry, mode);
        if matches!(&search.texts[idx], Some((k, a, _)) if *k == key && *a == avail) {
            continue;
        }
        if built && Instant::now() >= deadline {
            // A stale text must not match: drop it until it is rebuilt.
            changed |= search.texts[idx].take().is_some();
            search.complete = false;
            continue;
        }
        search.texts[idx] = Some((key, avail, search_text(entry, mode, avail)));
        built = true;
        changed = true;
    }
    let new_query = search.matched_query.as_deref() != Some(search.query.as_str());
    if !changed && !new_query {
        return;
    }
    let previous = search
        .current
        .and_then(|current| search.matches.get(current))
        .cloned();
    search.matches = search
        .texts
        .iter()
        .enumerate()
        .flat_map(|(entry, text)| {
            let text = text.as_ref().map_or("", |(_, _, text)| text.as_str());
            crate::render::find(text, &search.query)
                .into_iter()
                .map(move |range| SearchMatch { entry, range })
        })
        .collect();
    search.matched_query = Some(search.query.clone());
    let at_or_after = |entry: usize, start: usize| {
        search
            .matches
            .iter()
            .position(|found| (found.entry, found.range.start) >= (entry, start))
            .or((!search.matches.is_empty()).then_some(0))
    };
    // A query with no match yet keeps looking while texts are still built;
    // it wraps to the top only once every text is in, since a match below
    // `top_entry` may still be on its way.
    let seeking = new_query || (search.current.is_none() && !was_complete);
    search.current = if seeking {
        search.reveal = true;
        let below = search
            .matches
            .iter()
            .position(|found| found.entry >= top_entry);
        below.or_else(|| search.complete.then(|| at_or_after(top_entry, 0)).flatten())
    } else {
        // WHY: a streamed token or a new entry re-runs the matches; the
        // current one stays put rather than jumping under the reader.
        previous.and_then(|found| at_or_after(found.entry, found.range.start))
    };
}

/// Expand the block holding the current match when it is collapsed. Returns
/// the entry index when the match should be scrolled to.
pub(super) fn prepare_reveal(search: &mut TranscriptSearch, chat: &mut ChatModel) -> Option<usize> {
    if !std::mem::take(&mut search.reveal) {
        return None;
    }
    let entry = search.matches.get(search.current?)?.entry;
    match chat.entries.get_mut(entry) {
        Some(ChatEntry {
            kind: ChatEntryKind::Thought { expanded, .. },
            ..
        }) => *expanded = true,
        Some(ChatEntry {
            action: Some(ToolActionState::Finished { expanded, .. }),
            ..
        }) => *expanded = true,
        _ => {}
    }
    Some(entry)
}

/// The row, counted from the entry's first row, that shows the first byte of
/// `range`; the entry's first content row when no row shows it.
pub(super) fn match_row(cache: &ChatEntryRenderCache, range: &std::ops::Range<usize>) -> usize {
    cache
        .meta
        .iter()
        .position(|meta| {
            meta.segments
                .iter()
                .any(|segment| segment.text.end > range.start && segment.text.start <= range.start)
        })
        .or_else(|| {
            cache
                .meta
                .iter()
                .position(|meta| meta.segments.iter().any(|s| s.text.start >= range.start))
        })
        .unwrap_or(cache.lead_rows)
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;

    fn entry(kind: ChatEntryKind, text: &str) -> ChatEntry {
        ChatEntry {
            kind,
            text: text.into(),
            action: None,
        }
    }

    fn tool(text: &str, output: &str, succeeded: bool, expanded: bool) -> ChatEntry {
        ChatEntry {
            kind: ChatEntryKind::ToolCall,
            text: text.into(),
            action: Some(ToolActionState::Finished {
                duration: Some(Duration::from_millis(1_200)),
                succeeded,
                output: output.into(),
                expanded,
            }),
        }
    }

    const ANSWER: &str = "## Plan\n\nThe **adapter** keeps `Vec<String>` buffers.\n\n- one\n- two\n\n```rust\nfn needle() -> usize {\n    42\n}\n```\n\n| a | b |\n| --- | --- |\n| needle | 2 |\n";

    /// One entry of every searchable kind; collapsible ones collapsed unless
    /// `expanded`.
    fn samples(expanded: bool) -> Vec<ChatEntry> {
        vec![
            entry(ChatEntryKind::UserMessage, "find the needle in src/lib.rs"),
            entry(ChatEntryKind::AssistantToken, ANSWER),
            entry(
                ChatEntryKind::Thought {
                    duration: Some(Duration::from_secs(2)),
                    expanded,
                },
                "The needle is **probably** in `lib.rs`.",
            ),
            tool(
                r#"[read_file] {"path":"src/lib.rs"}"#,
                "fn needle() {}\nfn other() {}\n",
                true,
                expanded,
            ),
            tool(
                r#"[run_command] {"command":"cargo test","workdir":"apps/tui"}"#,
                "error: needle not found\n",
                false,
                expanded,
            ),
            tool(
                r#"[grep_code] {"pattern":"needle","path_glob":"*.rs"}"#,
                "src/lib.rs:1: fn needle() {}\n",
                true,
                true,
            ),
            entry(ChatEntryKind::ToolSuccess, "needle written"),
            entry(ChatEntryKind::ToolError, "needle failed"),
        ]
    }

    /// The projection a real, highlighted layout of `entry` stores.
    fn laid_out_projection(entry: &ChatEntry, avail: usize) -> String {
        let input = super::super::EntryRenderInput {
            key: 0,
            markdown_mode: MarkdownRenderMode::Final,
            live_thought: None,
            agent: crate::model::chat::AgentType::Build,
            lead_rows: 0,
            indent: 0,
        };
        let mut cache = ChatEntryRenderCache::default();
        super::super::entry_body_layout(entry, &mut cache, input, avail).text
    }

    fn chat_with(entries: Vec<ChatEntry>) -> ChatModel {
        let mut chat = super::super::tests::chat();
        chat.entries = entries;
        chat
    }

    fn unlimited() -> Instant {
        Instant::now() + Duration::from_secs(3_600)
    }

    #[test]
    fn texts_build_over_calls_past_the_deadline_and_matches_appear_as_they_do() {
        let chat = chat_with(samples(false));
        let mut full = search_for("needle");
        refresh(&mut full, &chat, 80, 3, unlimited());
        assert!(full.complete);

        let mut search = search_for("needle");
        let mut calls = 0;
        loop {
            refresh(&mut search, &chat, 80, 3, Instant::now());
            calls += 1;
            if search.complete {
                break;
            }
            assert!(search.matches.len() < full.matches.len());
        }
        // One text a call once the deadline has passed.
        assert_eq!(calls, chat.entries.len());
        assert_eq!(search.matches, full.matches);
        assert_eq!(search.current, full.current);
        assert!(search.reveal);
    }

    fn search_for(query: &str) -> TranscriptSearch {
        TranscriptSearch {
            query: query.into(),
            ..TranscriptSearch::default()
        }
    }

    #[test]
    fn search_text_equals_the_expanded_projection_at_every_width() {
        for (collapsed, expanded) in samples(false).iter().zip(samples(true)) {
            for avail in [40, 80, 200] {
                assert_eq!(
                    search_text(collapsed, MarkdownRenderMode::Final, avail),
                    laid_out_projection(&expanded, avail),
                    "{:?} at {avail}",
                    collapsed.text
                );
            }
        }
    }

    #[test]
    fn collapsed_tool_output_is_searchable() {
        let collapsed = tool(
            r#"[read_file] {"path":"a.rs"}"#,
            "hidden needle\n",
            true,
            false,
        );
        assert!(!laid_out_projection(&collapsed, 80).contains("hidden needle"));
        let text = search_text(&collapsed, MarkdownRenderMode::Final, 80);
        assert!(text.contains("hidden needle"), "{text:?}");
    }

    #[test]
    fn matches_cover_every_entry_and_a_new_query_starts_at_the_top_entry() {
        let chat = chat_with(samples(false));
        let mut search = search_for("needle");
        refresh(&mut search, &chat, 80, 3, unlimited());

        let entries: Vec<usize> = search.matches.iter().map(|found| found.entry).collect();
        for idx in 0..8 {
            assert!(
                entries.contains(&idx),
                "no match in entry {idx}: {entries:?}"
            );
        }
        assert_eq!(search.matches[search.current.unwrap()].entry, 3);
        assert!(search.reveal);
        for found in &search.matches {
            let (_, _, text) = search.texts[found.entry].as_ref().unwrap();
            assert!(text[found.range.clone()].eq_ignore_ascii_case("needle"));
        }
    }

    #[test]
    fn a_new_query_past_the_last_match_wraps_to_the_first() {
        let mut entries = samples(false);
        entries.push(entry(ChatEntryKind::UserMessage, "nothing here"));
        let chat = chat_with(entries);
        let mut search = search_for("needle");
        refresh(&mut search, &chat, 80, 8, unlimited());
        assert_eq!(search.current, Some(0));
    }

    #[test]
    fn smart_case_and_empty_queries() {
        let chat = chat_with(samples(false));
        let mut search = search_for("Needle");
        refresh(&mut search, &chat, 80, 0, unlimited());
        assert!(search.matches.is_empty());
        assert_eq!(search.current, None);

        search.query.clear();
        refresh(&mut search, &chat, 80, 0, unlimited());
        assert!(search.matches.is_empty());
        assert_eq!(search.current, None);
    }

    #[test]
    fn new_matches_keep_the_current_one() {
        let mut chat = chat_with(samples(false));
        let mut search = search_for("needle");
        refresh(&mut search, &chat, 80, 3, unlimited());
        let before = search.matches[search.current.unwrap()].clone();
        let total = search.matches.len();
        search.reveal = false;

        chat.entries
            .push(entry(ChatEntryKind::AssistantToken, "one more needle"));
        refresh(&mut search, &chat, 80, 0, unlimited());

        assert_eq!(search.matches.len(), total + 1);
        assert_eq!(search.matches[search.current.unwrap()], before);
        assert!(!search.reveal);
    }

    #[test]
    fn a_vanished_current_match_moves_to_the_next_one() {
        let mut chat = chat_with(samples(false));
        let mut search = search_for("needle");
        refresh(&mut search, &chat, 80, 6, unlimited());
        assert_eq!(search.matches[search.current.unwrap()].entry, 6);

        chat.entries.truncate(6);
        refresh(&mut search, &chat, 80, 0, unlimited());
        // Entries were cut below the current match: it wraps to the first.
        assert_eq!(search.current, Some(0));

        chat.entries.clear();
        refresh(&mut search, &chat, 80, 0, unlimited());
        assert_eq!(search.current, None);
    }

    #[test]
    fn revealing_expands_a_collapsed_thought_and_tool() {
        let mut chat = chat_with(samples(false));
        for target in [2, 3] {
            let mut search = search_for("needle");
            refresh(&mut search, &chat, 80, target, unlimited());
            assert_eq!(prepare_reveal(&mut search, &mut chat), Some(target));
            assert!(!search.reveal);
        }
        assert!(matches!(
            chat.entries[2].kind,
            ChatEntryKind::Thought { expanded: true, .. }
        ));
        assert!(matches!(
            chat.entries[3].action,
            Some(ToolActionState::Finished { expanded: true, .. })
        ));
    }

    /// First search and a later keystroke over an ~887 KB transcript of
    /// prompts, answers, and collapsed tool calls (the probe session size).
    /// `cargo test --release -p koteli --bin koteli search_probe -- --ignored --nocapture`
    #[test]
    #[ignore = "timing probe; run in release by hand"]
    fn search_probe() {
        let mut entries = Vec::new();
        let mut bytes = 0;
        let mut index = 0;
        while bytes < 887_000 {
            let answer = format!(
                "## Section {index}\n\nThe **adapter** keeps `Vec<String>` buffers. {}\n\n```rust\nfn handle(input: &[u8]) -> Result<usize, Error> {{\n    Ok(parse(input)?.len())\n}}\n```\n\n| Package | Status |\n| --- | --- |\n| core | green |\n",
                "Lorem ipsum dolor sit amet, consectetur adipiscing elit. ".repeat(6)
            );
            let output = format!("fn item_{index}() {{}}\n").repeat(40);
            bytes += answer.len() + output.len();
            entries.push(entry(ChatEntryKind::UserMessage, "explain the adapter"));
            entries.push(entry(ChatEntryKind::AssistantToken, &answer));
            entries.push(tool(
                r#"[read_file] {"path":"src/lib.rs"}"#,
                &output,
                true,
                false,
            ));
            index += 1;
        }
        let count = entries.len();
        for kind in ["UserMessage", "AssistantToken", "ToolCall"] {
            let started = Instant::now();
            for entry in entries.iter().filter(|e| format!("{:?}", e.kind) == kind) {
                std::hint::black_box(search_text(entry, MarkdownRenderMode::Final, 120));
            }
            eprintln!("search-probe: {kind} texts {:?}", started.elapsed());
        }
        let chat = chat_with(entries);
        let mut search = search_for("p");
        let started = Instant::now();
        refresh(&mut search, &chat, 120, 0, unlimited());
        let first = started.elapsed();
        search.query = "parse".into();
        let started = Instant::now();
        refresh(&mut search, &chat, 120, 0, unlimited());
        let keystroke = started.elapsed();
        eprintln!(
            "search-probe: {count} entries, {bytes} source bytes, unbudgeted first {first:?}, keystroke {keystroke:?}, {} matches",
            search.matches.len()
        );

        // As drawn: each frame builds texts for the frame budget.
        let mut search = search_for("parse");
        let (mut frames, mut longest) = (0, std::time::Duration::ZERO);
        let started = Instant::now();
        while !search.complete || frames == 0 {
            let frame = Instant::now();
            refresh(
                &mut search,
                &chat,
                120,
                0,
                frame + super::super::HIGHLIGHT_FRAME_BUDGET,
            );
            longest = longest.max(frame.elapsed());
            frames += 1;
        }
        eprintln!(
            "search-probe: budgeted {frames} frames, longest {longest:?}, total {:?}, {} matches",
            started.elapsed(),
            search.matches.len()
        );
    }

    #[test]
    fn no_matches_reveals_nothing() {
        let mut chat = chat_with(samples(false));
        let mut search = search_for("absent");
        refresh(&mut search, &chat, 80, 0, unlimited());
        assert_eq!(search.current, None);
        assert_eq!(prepare_reveal(&mut search, &mut chat), None);
    }
}
