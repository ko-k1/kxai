//! Per-entry render cache: the key that says when an entry's rows are stale,
//! the inputs that decide how it renders this frame, and its layout as
//! Render Blocks (ADR-0011).

use std::hash::{Hash, Hasher};
use std::time::Instant;

use ratatui::text::{Line, Span};

use crate::app::ChatEntryRenderCache;
use crate::markdown;
use crate::model::chat::{AgentType, ChatEntryKind, ChatModel};
use crate::theme::*;

use super::messages::{self, LiveThought, estimate_assistant_rows};
use super::{render_separator, tool_calls};

/// A fast, non-cryptographic hasher for render-cache keys (the FxHash
/// multiply-rotate scheme over 8-byte words).
///
/// WHY: every entry's key is recomputed on every frame, so hashing its text
/// and tool output is per-frame work over the whole transcript; with SipHash
/// it was half of each scroll frame on a 1.5 MB transcript. A key only tells
/// one process's frames apart: no adversary picks the input and nothing stores
/// the key, which is what SipHash's extra rounds guard against.
#[derive(Default)]
pub(super) struct RenderKeyHasher(u64);

impl RenderKeyHasher {
    const MULTIPLIER: u64 = 0x517c_c1b7_2722_0a95;

    fn mix(state: u64, word: u64) -> u64 {
        (state.rotate_left(5) ^ word).wrapping_mul(Self::MULTIPLIER)
    }

    fn add(&mut self, word: u64) {
        self.0 = Self::mix(self.0, word);
    }
}

impl Hasher for RenderKeyHasher {
    fn write(&mut self, bytes: &[u8]) {
        // WHY: four independent lanes keep several multiplies in flight; one
        // chain waits for each multiply before the next word. `mix` is a
        // bijection in both arguments, so a change in one lane always
        // reaches the result.
        let (blocks, rest) = bytes.as_chunks::<32>();
        if !blocks.is_empty() {
            let mut lanes = [1_u64, 2, 3, 4];
            for block in blocks {
                for (lane, word) in lanes.iter_mut().zip(block.as_chunks::<8>().0) {
                    *lane = Self::mix(*lane, u64::from_le_bytes(*word));
                }
            }
            for lane in lanes {
                self.add(lane);
            }
        }
        let (words, rest) = rest.as_chunks::<8>();
        for word in words {
            self.add(u64::from_le_bytes(*word));
        }
        if !rest.is_empty() {
            let mut word = [0; 8];
            word[..rest.len()].copy_from_slice(rest);
            self.add(u64::from_le_bytes(word));
        }
        // WHY: the zero padding above would make `ab` and `ab\0` one word.
        self.add(bytes.len() as u64);
    }

    fn finish(&self) -> u64 {
        self.0
    }
}

pub(super) fn render_cache_key(
    entry: &crate::model::chat::ChatEntry,
    mode: markdown::MarkdownRenderMode,
    thinking: bool,
) -> u64 {
    let mut hasher = RenderKeyHasher::default();
    theme_revision().hash(&mut hasher);
    (mode == markdown::MarkdownRenderMode::Streaming).hash(&mut hasher);
    thinking.hash(&mut hasher);
    std::mem::discriminant(&entry.kind).hash(&mut hasher);
    if let ChatEntryKind::Thought { duration, expanded } = &entry.kind {
        duration.hash(&mut hasher);
        expanded.hash(&mut hasher);
    }
    entry.text.hash(&mut hasher);
    match entry.action.as_ref() {
        Some(crate::model::chat::ToolActionState::Running {
            id,
            output,
            total_lines,
            expanded,
            ..
        }) => {
            0_u8.hash(&mut hasher);
            id.hash(&mut hasher);
            output.hash(&mut hasher);
            total_lines.hash(&mut hasher);
            expanded.hash(&mut hasher);
        }
        Some(crate::model::chat::ToolActionState::Finished {
            duration,
            succeeded,
            output,
            expanded,
        }) => {
            1_u8.hash(&mut hasher);
            duration.hash(&mut hasher);
            succeeded.hash(&mut hasher);
            output.hash(&mut hasher);
            expanded.hash(&mut hasher);
        }
        None => 2_u8.hash(&mut hasher),
    }
    hasher.finish()
}

/// What decides how an entry renders this frame.
#[derive(Clone, Copy)]
pub(super) struct EntryRenderInput {
    pub(super) key: u64,
    pub(super) markdown_mode: markdown::MarkdownRenderMode,
    pub(super) live_thought: Option<LiveThought>,
    /// The agent whose answer rail this entry draws with.
    pub(super) agent: AgentType,
    /// Blank rows setting the entry apart from the one before.
    pub(super) lead_rows: usize,
    /// Columns the entry's rows are indented by.
    pub(super) indent: usize,
}

/// The agent each entry belongs to.
///
/// A turn's footer names the agent that answered it, and the entries of that
/// turn sit above it. Walking backwards lets every entry see its own footer;
/// a prompt starts the next turn, whose answer has no footer yet and so runs
/// as `current`. Entries before the first prompt or without a footer also
/// fall back to `current`.
pub(super) fn entry_agents(
    entries: &[crate::model::chat::ChatEntry],
    current: AgentType,
) -> Vec<AgentType> {
    let mut agents = vec![current; entries.len()];
    let mut agent = current;
    for (idx, entry) in entries.iter().enumerate().rev() {
        match entry.kind {
            ChatEntryKind::ResponseFooter => {
                agent = entry
                    .text
                    .split('|')
                    .next()
                    .map(str::trim)
                    .and_then(AgentType::from_name)
                    .unwrap_or(current);
                agents[idx] = agent;
            }
            ChatEntryKind::UserMessage => {
                agents[idx] = agent;
                agent = current;
            }
            _ => agents[idx] = agent,
        }
    }
    agents
}

/// Columns a run of two or more adjacent tool calls (such as one response's
/// parallel calls) is indented by, which sets the run in from lone entries.
pub(super) const TOOL_RUN_INDENT: usize = 1;

/// Indent of every entry: `TOOL_RUN_INDENT` for a tool call next to another.
fn entry_indents(entries: &[crate::model::chat::ChatEntry]) -> Vec<usize> {
    let is_call = |idx: Option<usize>| {
        idx.and_then(|idx| entries.get(idx))
            .is_some_and(|entry| entry.kind == ChatEntryKind::ToolCall)
    };
    (0..entries.len())
        .map(|idx| {
            let in_run =
                is_call(Some(idx)) && (is_call(idx.checked_sub(1)) || is_call(Some(idx + 1)));
            if in_run { TOOL_RUN_INDENT } else { 0 }
        })
        .collect()
}

fn is_tool_entry(kind: &ChatEntryKind) -> bool {
    matches!(
        kind,
        ChatEntryKind::ToolCall | ChatEntryKind::ToolSuccess | ChatEntryKind::ToolError
    )
}

/// Blank rows before an entry: one between unlike neighbours, such as a
/// thought and the tool calls after it, and none inside a run of tool calls,
/// between segments of one answer, or before the footer and separator that
/// close a turn.
fn lead_rows(previous: Option<&ChatEntryKind>, kind: &ChatEntryKind) -> usize {
    match (previous, kind) {
        (None, _) | (_, ChatEntryKind::ResponseFooter | ChatEntryKind::Separator) => 0,
        (Some(ChatEntryKind::Separator), _) => 0,
        (Some(ChatEntryKind::AssistantToken), ChatEntryKind::AssistantToken) => 0,
        (Some(previous), kind) if is_tool_entry(previous) && is_tool_entry(kind) => 0,
        _ => 1,
    }
}

/// The answer still streaming: the newest one while the agent is busy.
pub(super) fn streaming_answer_idx(chat: &ChatModel) -> Option<usize> {
    chat.agent_busy
        .then(|| {
            chat.entries
                .iter()
                .rposition(|entry| entry.kind == ChatEntryKind::AssistantToken)
        })
        .flatten()
}

pub(super) fn entry_render_inputs(
    chat: &ChatModel,
    thinking_wave_phase: f64,
) -> Vec<EntryRenderInput> {
    let agent_busy = chat.agent_busy;
    let streaming_idx = streaming_answer_idx(chat);
    // Thought deltas only ever extend the newest entry, so only it can still be streaming.
    let last_entry_idx = chat.entries.len().checked_sub(1);
    let thought_elapsed = chat
        .thought_started_at
        .or(chat.thinking_started_at)
        .map(|started| started.elapsed())
        .unwrap_or_default();
    let indents = entry_indents(&chat.entries);
    let agents = entry_agents(&chat.entries, chat.current_agent);
    chat.entries
        .iter()
        .enumerate()
        .map(|(entry_idx, entry)| {
            let indent = indents[entry_idx];
            let agent = agents[entry_idx];
            let lead_rows = lead_rows(
                entry_idx
                    .checked_sub(1)
                    .map(|previous| &chat.entries[previous].kind),
                &entry.kind,
            );
            let markdown_mode = if Some(entry_idx) == streaming_idx {
                markdown::MarkdownRenderMode::Streaming
            } else {
                markdown::MarkdownRenderMode::Final
            };
            let live_thought = match entry.kind {
                ChatEntryKind::Thought { duration: None, .. }
                    if agent_busy && Some(entry_idx) == last_entry_idx =>
                {
                    Some(LiveThought {
                        phase: thinking_wave_phase,
                        elapsed: thought_elapsed,
                    })
                }
                _ => None,
            };
            let mut hasher = RenderKeyHasher::default();
            render_cache_key(entry, markdown_mode, live_thought.is_some()).hash(&mut hasher);
            (lead_rows, indent, agent.name()).hash(&mut hasher);
            EntryRenderInput {
                key: hasher.finish(),
                markdown_mode,
                live_thought,
                agent,
                lead_rows,
                indent,
            }
        })
        .collect()
}

pub(super) fn render_entry(
    entry: &crate::model::chat::ChatEntry,
    cache: &mut ChatEntryRenderCache,
    input: EntryRenderInput,
    avail: usize,
    width: u16,
    deadline: Instant,
) {
    let deferred_before = markdown::deferred_highlight_lines();
    let layout =
        markdown::with_highlight_deadline(deadline, || entry_layout(entry, cache, input, avail));
    cache.highlight_pending = markdown::deferred_highlight_lines() != deferred_before;
    // Only a streaming (or still highlighting) answer re-renders often enough
    // to keep its blocks; a finished one would hold its rows twice.
    if input.markdown_mode == markdown::MarkdownRenderMode::Final && !cache.highlight_pending {
        {
            cache.render_parts = crate::render::MarkdownLayoutCache::default();
        }
    }
    store_layout(cache, layout);
    cache.key = Some(input.key);
    cache.width = width;
}

/// Every entry kind as Render Blocks (ADR-0011); tool calls still draw their
/// old lines as chrome until they move (P1b).
fn entry_layout(
    entry: &crate::model::chat::ChatEntry,
    cache: &mut ChatEntryRenderCache,
    input: EntryRenderInput,
    avail: usize,
) -> crate::render::BlockLayout {
    use crate::render::BlockLayout;
    cache.lead_rows = input.lead_rows;
    cache.indent = input.indent.min(avail.saturating_sub(1));
    let mut layout = BlockLayout::chrome(vec![Line::default(); input.lead_rows]);
    let body = entry_body_layout(entry, cache, input, avail - cache.indent);
    layout.append(match cache.indent {
        0 => body,
        indent => body.prefixed(|_| Span::raw(" ".repeat(indent))),
    });
    layout
}

pub(super) fn entry_body_layout(
    entry: &crate::model::chat::ChatEntry,
    cache: &mut ChatEntryRenderCache,
    input: EntryRenderInput,
    avail: usize,
) -> crate::render::BlockLayout {
    use crate::render::BlockLayout;
    match &entry.kind {
        ChatEntryKind::UserMessage => messages::render_user_block(&entry.text, avail),
        ChatEntryKind::AssistantToken => messages::render_assistant_blocks(
            &entry.text,
            avail,
            input.markdown_mode,
            input.agent.color(),
            &mut cache.render_parts,
        ),
        ChatEntryKind::Thought { duration, expanded } => messages::render_thought_block(
            &entry.text,
            avail,
            *duration,
            *expanded,
            input.live_thought,
            &mut cache.render_parts,
        ),
        ChatEntryKind::ToolCall => {
            tool_calls::render_tool_call_block(&entry.text, avail, entry.action.as_ref(), cache)
        }
        kind @ (ChatEntryKind::ToolSuccess | ChatEntryKind::ToolError) => {
            messages::render_tool_output_block(
                *kind == ChatEntryKind::ToolSuccess,
                &entry.text,
                avail,
            )
        }
        ChatEntryKind::ResponseFooter => messages::render_footer_block(&entry.text, avail),
        ChatEntryKind::Separator => BlockLayout::chrome(vec![render_separator(&entry.text, avail)]),
    }
}

/// Keep the drawable lines where the view reads them and the text map and
/// projection beside them.
fn store_layout(cache: &mut ChatEntryRenderCache, layout: crate::render::BlockLayout) {
    let (lines, meta) = layout.lines.into_iter().map(|line| line.split()).unzip();
    cache.lines = lines;
    cache.meta = meta;
    cache.projection = layout.text;
}

/// Rows of an answer not rendered at this width, estimated from its text.
pub(super) fn estimated_rows(
    entry: &crate::model::chat::ChatEntry,
    cache: &mut ChatEntryRenderCache,
    key: u64,
    width: u16,
    avail: usize,
) -> usize {
    match cache.estimate {
        Some((estimate_key, estimate_width, rows))
            if estimate_key == key && estimate_width == width =>
        {
            rows
        }
        _ => {
            let rows = estimate_assistant_rows(&entry.text, avail);
            cache.estimate = Some((key, width, rows));
            rows
        }
    }
}

/// Keep line metadata beside `lines` after a running tool heading was
/// redrawn in place with a different row count (ADR-0011).
///
/// INVARIANT: the lead and heading rows open the entry and are all chrome, so
/// rows added or removed there take empty metadata from the front.
pub(super) fn realign_heading_meta(cache: &mut ChatEntryRenderCache, lines_before: usize) {
    let lines = cache.lines.len();
    if lines > lines_before {
        let added = lines - lines_before;
        cache.meta.splice(
            0..0,
            std::iter::repeat_with(crate::render::LineMeta::default).take(added),
        );
    } else if lines < lines_before {
        let removed = (lines_before - lines).min(cache.meta.len());
        cache.meta.drain(..removed);
    }
}
