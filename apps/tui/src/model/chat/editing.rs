//! Terminal-style editing of the chat composer: line and word movement,
//! deletion into a one-slot kill buffer, yank, transpose, and reverse
//! history search (`Ctrl+R`), as in readline and Claude Code.
//!
//! WHY only keys the workspace leaves free: `Ctrl+W`, `Ctrl+B`, `Ctrl+F`,
//! `Ctrl+H/J/K/L` already close tabs, toggle the sidebar, find, and move
//! focus, and the user chose to keep them.

use std::ops::Range;

use super::ChatModel;

fn is_word_char(ch: char) -> bool {
    ch.is_alphanumeric() || ch == '_'
}

/// Start of the word before `cursor`: skip separators, then word characters.
pub(crate) fn word_start_before(text: &str, cursor: usize) -> usize {
    let mut chars = text[..cursor].char_indices().rev().peekable();
    while chars.next_if(|(_, ch)| !is_word_char(*ch)).is_some() {}
    let mut start = cursor;
    for (index, ch) in chars {
        if !is_word_char(ch) {
            break;
        }
        start = index;
    }
    // WHY: with only separators before the cursor, the word start is the
    // first of them, so the deletion still removes them.
    if start == cursor {
        text[..cursor]
            .char_indices()
            .rev()
            .take_while(|(_, ch)| !is_word_char(*ch))
            .last()
            .map_or(cursor, |(index, _)| index)
    } else {
        start
    }
}

/// End of the word after `cursor`: skip separators, then word characters.
pub(crate) fn word_end_after(text: &str, cursor: usize) -> usize {
    let rest = &text[cursor..];
    let mut chars = rest.char_indices().peekable();
    while chars.next_if(|(_, ch)| !is_word_char(*ch)).is_some() {}
    for (index, ch) in chars {
        if !is_word_char(ch) {
            return cursor + index;
        }
    }
    text.len()
}

/// Start of the line `cursor` is on.
pub(crate) fn line_start(text: &str, cursor: usize) -> usize {
    text[..cursor].rfind('\n').map_or(0, |index| index + 1)
}

/// End of the line `cursor` is on.
pub(crate) fn line_end(text: &str, cursor: usize) -> usize {
    text[cursor..]
        .find('\n')
        .map_or(text.len(), |index| cursor + index)
}

/// An open `Ctrl+R` search through the composer's sent inputs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HistorySearch {
    pub query: String,
    /// Index into the input history of the shown match, newest first.
    pub matched: Option<usize>,
    /// The draft before the search began, restored on cancel.
    saved_input: String,
}

impl ChatModel {
    /// Remove `range` from the input, keeping completed mentions and the
    /// mention trigger consistent, and return the removed text.
    pub(crate) fn delete_input_range(&mut self, range: Range<usize>) -> String {
        if range.start >= range.end || range.end > self.input.len() {
            return String::new();
        }
        let removed = self.input[range.clone()].to_string();
        self.shift_mentions_for_deletion(range.clone());
        self.input.replace_range(range.clone(), "");
        if let Some(trigger) = self.mention_trigger {
            if range.end <= trigger {
                self.mention_trigger = Some(trigger - removed.len());
            } else if range.start <= trigger {
                self.mention_trigger = None;
            }
        }
        if self.cursor >= range.end {
            self.cursor -= removed.len();
        } else if self.cursor > range.start {
            self.cursor = range.start;
        }
        self.sync_mention_picker();
        if self.input.starts_with('/') {
            self.reset_slash_selection();
        }
        removed
    }

    fn kill(&mut self, range: Range<usize>) {
        let removed = self.delete_input_range(range);
        if !removed.is_empty() {
            self.kill_buffer = removed;
        }
    }

    fn move_cursor_to(&mut self, target: usize) {
        let right = target > self.cursor;
        self.cursor = self.snap_cursor_out_of_mentions(target, right);
        self.sync_mention_picker();
    }

    /// `Ctrl+A`, `Home`.
    pub fn cursor_line_start(&mut self) {
        self.move_cursor_to(line_start(&self.input, self.cursor));
    }

    /// `Ctrl+E`, `End`.
    pub fn cursor_line_end(&mut self) {
        self.move_cursor_to(line_end(&self.input, self.cursor));
    }

    /// `Alt+B`, `Ctrl+Left`.
    pub fn cursor_word_left(&mut self) {
        self.move_cursor_to(word_start_before(&self.input, self.cursor));
    }

    /// `Alt+F`, `Ctrl+Right`.
    pub fn cursor_word_right(&mut self) {
        self.move_cursor_to(word_end_after(&self.input, self.cursor));
    }

    /// `Ctrl+U`: delete back to the start of the line, the whole line when
    /// the cursor is at its end.
    pub fn kill_to_line_start(&mut self) {
        let start = line_start(&self.input, self.cursor);
        self.kill(start..self.cursor);
    }

    /// `Alt+Backspace`, `Ctrl+Backspace`.
    pub fn kill_word_before(&mut self) {
        let start = word_start_before(&self.input, self.cursor);
        self.kill(start..self.cursor);
    }

    /// `Alt+D`.
    pub fn kill_word_after(&mut self) {
        let end = word_end_after(&self.input, self.cursor);
        self.kill(self.cursor..end);
    }

    /// `Delete`, `Ctrl+D`.
    pub fn delete_after_cursor(&mut self) {
        if let Some(ch) = self.input[self.cursor..].chars().next() {
            self.delete_input_range(self.cursor..self.cursor + ch.len_utf8());
        }
    }

    /// `Ctrl+Y`: insert the last deleted text; `true` when that opened the
    /// mention picker, as for [`ChatModel::insert_str_at_cursor`].
    pub fn yank(&mut self) -> bool {
        let text = self.kill_buffer.clone();
        self.insert_str_at_cursor(&text)
    }

    /// `Ctrl+T`: swap the characters around the cursor (the last two at the
    /// end of the input), moving the cursor past them.
    pub fn transpose_chars(&mut self) {
        let at_end = self.cursor >= self.input.len();
        let right = if at_end {
            self.input[..self.cursor].char_indices().last()
        } else {
            self.input[self.cursor..]
                .chars()
                .next()
                .map(|ch| (self.cursor, ch))
        };
        let Some((right_at, right_ch)) = right else {
            return;
        };
        let Some((left_at, left_ch)) = self.input[..right_at].char_indices().last() else {
            return;
        };
        if left_ch == '\n' || right_ch == '\n' {
            return;
        }
        let end = right_at + right_ch.len_utf8();
        self.delete_input_range(left_at..end);
        self.cursor = left_at;
        self.insert_str_at_cursor(&format!("{right_ch}{left_ch}"));
    }

    /// `Ctrl+R`: open the search, or step to the next older match.
    pub fn history_search_step(&mut self) {
        match self.history_search.take() {
            None => {
                self.history_search = Some(HistorySearch {
                    query: String::new(),
                    matched: None,
                    saved_input: self.input.clone(),
                });
                self.show_history_match();
            }
            Some(mut search) => {
                let from = search.matched.map_or(0, |index| index + 1);
                if let Some(index) = self.history_match(&search.query, from) {
                    search.matched = Some(index);
                }
                self.history_search = Some(search);
                self.show_history_match();
            }
        }
    }

    /// A typed character narrows the search from the newest input.
    pub fn history_search_push(&mut self, ch: char) {
        if let Some(mut search) = self.history_search.take() {
            search.query.push(ch);
            search.matched = self.history_match(&search.query, 0);
            self.history_search = Some(search);
            self.show_history_match();
        }
    }

    pub fn history_search_pop(&mut self) {
        if let Some(mut search) = self.history_search.take() {
            search.query.pop();
            // WHY none for an empty query: as when the search opened, the
            // draft stays until a key picks a message.
            search.matched = match search.query.is_empty() {
                true => None,
                false => self.history_match(&search.query, 0),
            };
            self.history_search = Some(search);
            self.show_history_match();
        }
    }

    /// `↓`: step to the next newer match; the newest match is the end.
    pub fn history_search_newer(&mut self) {
        let Some(search) = self.history_search.as_ref() else {
            return;
        };
        let Some(current) = search.matched else {
            return;
        };
        let newer = self
            .history_matches()
            .into_iter()
            .take_while(|index| *index < current)
            .last();
        if let Some(index) = newer
            && let Some(search) = self.history_search.as_mut()
        {
            search.matched = Some(index);
            self.show_history_match();
        }
    }

    /// The open search's matches, as newest-first history indices; every
    /// sent message while the query is empty, none with no search open.
    pub fn history_matches(&self) -> Vec<usize> {
        let Some(search) = self.history_search.as_ref() else {
            return Vec::new();
        };
        let query = search.query.to_lowercase();
        self.input_history
            .iter()
            .rev()
            .enumerate()
            .filter(|(_, entry)| entry.to_lowercase().contains(&query))
            .map(|(index, _)| index)
            .collect()
    }

    /// Keep the shown match as the draft, ready to edit or send.
    pub fn history_search_accept(&mut self) {
        self.history_search = None;
    }

    /// Restore the draft the search began from.
    pub fn history_search_cancel(&mut self) {
        if let Some(search) = self.history_search.take() {
            self.clear_input();
            self.insert_str_at_cursor(&search.saved_input);
        }
    }

    /// The `from`-th newest input containing `query`, as a newest-first
    /// index; an empty query matches every input.
    fn history_match(&self, query: &str, from: usize) -> Option<usize> {
        let query = query.to_lowercase();
        self.input_history
            .iter()
            .rev()
            .enumerate()
            .skip(from)
            .find(|(_, entry)| entry.to_lowercase().contains(&query))
            .map(|(index, _)| index)
    }

    fn show_history_match(&mut self) {
        let Some(search) = self.history_search.as_mut() else {
            return;
        };
        // WHY checked: `matched` counts back from the newest input, and a
        // history replaced under an open search can end before it; that
        // match is gone, so the draft shows instead of a panic.
        let entry = search
            .matched
            .and_then(|index| self.input_history.len().checked_sub(index + 1))
            .and_then(|position| self.input_history.get(position));
        if entry.is_none() {
            search.matched = None;
        }
        let shown = entry.cloned().unwrap_or_else(|| search.saved_input.clone());
        let search = self.history_search.take();
        self.clear_input();
        self.insert_str_at_cursor(&shown);
        self.history_search = search;
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use async_trait::async_trait;
    use koteli_core::chat::{ChatBackend, ChatConfig, ChatFailure};
    use koteli_core::model::ChatResponse;
    use koteli_core::tool::{ChatMessage, ToolDef};

    use super::*;

    struct NoopBackend;

    #[async_trait]
    impl ChatBackend for NoopBackend {
        async fn chat(
            &self,
            _messages: &[ChatMessage],
            _system_prompt: Option<&str>,
            _tools: &[ToolDef],
        ) -> Result<ChatResponse, ChatFailure> {
            Err(ChatFailure::invalid("unused"))
        }
    }

    fn chat(text: &str, cursor: usize) -> ChatModel {
        let mut chat = ChatModel::new(Arc::new(NoopBackend), Vec::new(), ChatConfig::default());
        chat.input = text.into();
        chat.cursor = cursor;
        chat
    }

    #[test]
    fn word_boundaries_skip_separators_then_the_word() {
        let text = "fix  the-bug now";
        for (cursor, start, end) in [
            (16, 13, 16),
            (13, 9, 16),
            (12, 9, 16),
            (9, 5, 12),
            (5, 0, 8),
            (0, 0, 3),
        ] {
            assert_eq!(
                word_start_before(text, cursor),
                start,
                "start from {cursor}"
            );
            assert_eq!(word_end_after(text, cursor), end, "end from {cursor}");
        }
        // Only separators before the cursor: they are the word.
        assert_eq!(word_start_before("  x", 2), 0);
        // Multi-byte text keeps char boundaries.
        assert_eq!(word_start_before("héllo wörld", 13), 7);
        assert_eq!(word_end_after("héllo wörld", 0), 6);
    }

    #[test]
    fn lines_bound_line_start_and_end() {
        let text = "one\ntwo\nthree";
        assert_eq!((line_start(text, 6), line_end(text, 6)), (4, 7));
        assert_eq!((line_start(text, 0), line_end(text, 0)), (0, 3));
        assert_eq!((line_start(text, 13), line_end(text, 13)), (8, 13));
    }

    #[test]
    fn ctrl_u_clears_the_line_and_ctrl_y_puts_it_back() {
        let mut chat = chat("draft message", 13);
        chat.kill_to_line_start();
        assert_eq!((chat.input.as_str(), chat.cursor), ("", 0));
        // `false`: no mention picker opened.
        assert!(!chat.yank());
        assert_eq!((chat.input.as_str(), chat.cursor), ("draft message", 13));

        // In the middle it deletes only what is before the cursor, on its line.
        let mut chat = chat_after("first\nsecond line", 12);
        chat.kill_to_line_start();
        assert_eq!(chat.input, "first\n line");
        assert_eq!(chat.cursor, 6);
    }

    fn chat_after(text: &str, cursor: usize) -> ChatModel {
        chat(text, cursor)
    }

    #[test]
    fn word_kills_and_moves_edit_around_the_cursor() {
        let mut chat = chat("git commit --amend", 18);
        chat.kill_word_before();
        assert_eq!(chat.input, "git commit --");
        chat.kill_word_before();
        assert_eq!(chat.input, "git ");
        assert_eq!(chat.kill_buffer, "commit --");

        let mut chat = chat_after("one two three", 0);
        chat.cursor_word_right();
        assert_eq!(chat.cursor, 3);
        chat.kill_word_after();
        assert_eq!(chat.input, "one three");
        chat.cursor_word_left();
        assert_eq!(chat.cursor, 0);
        chat.cursor_line_end();
        assert_eq!(chat.cursor, 9);
        chat.cursor_line_start();
        assert_eq!(chat.cursor, 0);
        chat.delete_after_cursor();
        assert_eq!(chat.input, "ne three");
    }

    #[test]
    fn transpose_swaps_around_the_cursor() {
        let mut chat = chat("teh", 3);
        chat.transpose_chars();
        assert_eq!((chat.input.as_str(), chat.cursor), ("the", 3));
        let mut chat = chat_after("abcd", 1);
        chat.transpose_chars();
        assert_eq!((chat.input.as_str(), chat.cursor), ("bacd", 2));
        let mut chat = chat_after("a", 1);
        chat.transpose_chars();
        assert_eq!(chat.input, "a", "one character has nothing to swap with");
    }

    #[test]
    fn ctrl_r_finds_older_inputs_and_esc_restores_the_draft() {
        let mut chat = chat("my draft", 8);
        chat.input_history = vec![
            "cargo test".into(),
            "git status".into(),
            "cargo build".into(),
        ];

        chat.history_search_step();
        assert_eq!(chat.input, "my draft", "an empty query shows the draft");
        for ch in "cargo".chars() {
            chat.history_search_push(ch);
        }
        assert_eq!(chat.input, "cargo build", "newest match first");
        chat.history_search_step();
        assert_eq!(chat.input, "cargo test");
        chat.history_search_step();
        assert_eq!(
            chat.input, "cargo test",
            "no older match keeps the last one"
        );
        chat.history_search_pop();
        assert_eq!(chat.input, "cargo build");

        chat.history_search_cancel();
        assert!(chat.history_search.is_none());
        assert_eq!(chat.input, "my draft");

        chat.history_search_step();
        for ch in "STATUS".chars() {
            chat.history_search_push(ch);
        }
        chat.history_search_accept();
        assert!(chat.history_search.is_none());
        assert_eq!((chat.input.as_str(), chat.cursor), ("git status", 10));
    }

    #[test]
    fn the_search_lists_its_matches_newest_first_and_steps_both_ways() {
        let mut chat = chat("my draft", 8);
        chat.input_history = vec![
            "cargo test".into(),
            "git status".into(),
            "cargo build".into(),
        ];

        chat.history_search_step();
        assert_eq!(
            chat.history_matches(),
            [0, 1, 2],
            "an empty query lists every sent message, newest first"
        );
        assert_eq!(chat.input, "my draft", "opening picks nothing yet");
        chat.history_search_step();
        assert_eq!(chat.input, "cargo build", "Ctrl+R again picks the newest");

        for ch in "cargo".chars() {
            chat.history_search_push(ch);
        }
        assert_eq!(chat.history_matches(), [0, 2]);
        chat.history_search_step();
        assert_eq!(chat.input, "cargo test");
        chat.history_search_newer();
        assert_eq!(chat.input, "cargo build");
        chat.history_search_newer();
        assert_eq!(chat.input, "cargo build", "the newest match is the end");

        for ch in "zzz".chars() {
            chat.history_search_push(ch);
        }
        assert!(chat.history_matches().is_empty());
        chat.history_search_cancel();
        assert!(chat.history_matches().is_empty(), "no search, no list");
    }

    #[test]
    fn a_reset_closes_the_search_so_its_old_match_is_never_read() {
        let mut chat = chat("", 0);
        chat.input_history = vec!["one".into(), "two".into(), "three".into()];
        for _ in 0..4 {
            chat.history_search_step();
        }
        assert_eq!(chat.input, "one", "the oldest of three is shown");

        // A session deleted from another pane resets this one under its search.
        chat.clear_deleted_current_session("Deleted.");
        assert!(chat.history_search.is_none(), "the reset closes the search");
        chat.history_search_step();
        assert_eq!(chat.input, "", "an empty history shows the empty draft");
        chat.history_search_step();
        assert_eq!(chat.input, "");
    }

    #[test]
    fn a_match_past_the_history_shows_the_draft() {
        let mut chat = chat("draft", 5);
        chat.input_history = vec!["one".into(), "two".into()];
        chat.history_search_step();
        chat.history_search_step();
        chat.history_search_step();
        assert_eq!(chat.input, "one");

        // The history shrank under an open search (as a restore replaces it).
        chat.input_history.clear();
        chat.history_search_step();
        assert_eq!(
            chat.input, "draft",
            "a match no longer there shows the draft"
        );
    }
}
