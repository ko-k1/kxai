use super::ChatModel;

pub struct SlashCommand {
    pub name: &'static str,
    pub description: &'static str,
}

const fn slash_command(name: &'static str, description: &'static str) -> SlashCommand {
    SlashCommand { name, description }
}

pub const SLASH_COMMANDS: &[SlashCommand] = &[
    slash_command("/help", "Show this help"),
    slash_command("/agent", "Select agent (build/plan/ask/refactor)"),
    slash_command("/new", "New session"),
    slash_command("/tabs", "Show live tabs"),
    slash_command("/tab close", "Close focused tab"),
    slash_command("/split", "Open session in split"),
    slash_command("/unsplit", "Collapse split panes"),
    slash_command("/exit", "Back to task list"),
    slash_command("/retry", "Re-send last message"),
    slash_command("/details", "Toggle all tool output details"),
    slash_command("/compact", "Compact conversation or configure auto mode"),
    slash_command("/context", "Show context and cache telemetry"),
    slash_command("/cost", "Show cumulative token spend"),
    slash_command("/statusbar", "Choose optional status-bar metrics"),
    slash_command("/model", "Show project info"),
    slash_command("/theme", "List, select, or create a color theme"),
    slash_command("/session", "Open session picker"),
    slash_command("/init", "Create ./koteli/ project config"),
];

pub fn matching_slash_commands(input: &str) -> impl Iterator<Item = &'static SlashCommand> + '_ {
    SLASH_COMMANDS
        .iter()
        .filter(move |cmd| cmd.name.starts_with(input))
}

pub fn displayed_slash_commands(input: &str) -> (Vec<&'static SlashCommand>, bool) {
    let matching: Vec<_> = matching_slash_commands(input).collect();
    if input.len() > 1 && matching.is_empty() {
        (vec![&SLASH_COMMANDS[0]], true)
    } else {
        (matching, false)
    }
}

impl ChatModel {
    pub fn slash_cmd_count(&self) -> usize {
        displayed_slash_commands(&self.input).0.len()
    }

    pub fn reset_slash_selection(&mut self) {
        self.slash_selection = 0;
    }

    pub fn slash_selection_up(&mut self, count: usize) {
        if count == 0 {
            return;
        }
        self.slash_selection = if self.slash_selection == 0 {
            count - 1
        } else {
            self.slash_selection - 1
        };
    }

    pub fn slash_selection_down(&mut self, count: usize) {
        if count == 0 {
            return;
        }
        self.slash_selection = (self.slash_selection + 1) % count;
    }

    pub fn complete_to_selected(&mut self, cmd: &str) {
        if cmd.is_empty() || !self.input.starts_with('/') {
            return;
        }
        self.input = cmd.to_string();
        self.cursor = self.input.len();
    }
    pub fn insert_at_cursor(&mut self, c: char) {
        if self.cursor >= self.input.len() {
            self.input.push(c);
        } else {
            self.input.insert(self.cursor, c);
        }
        self.cursor += c.len_utf8();
    }

    pub fn insert_str_at_cursor(&mut self, s: &str) {
        if self.cursor >= self.input.len() {
            self.input.push_str(s);
        } else {
            self.input.insert_str(self.cursor, s);
        }
        self.cursor += s.len();
        if self.input.starts_with('/') {
            self.reset_slash_selection();
        }
    }

    pub fn delete_before_cursor(&mut self) {
        if self.cursor == 0 {
            return;
        }
        let prev = self.input[..self.cursor]
            .char_indices()
            .last()
            .map(|(i, _)| i)
            .unwrap_or(0);
        self.input.remove(prev);
        self.cursor = prev;
    }

    pub fn cursor_left(&mut self) {
        if self.cursor == 0 {
            return;
        }
        let prev = self.input[..self.cursor]
            .char_indices()
            .last()
            .map(|(i, _)| i)
            .unwrap_or(0);
        self.cursor = prev;
    }

    pub fn cursor_right(&mut self) {
        if self.cursor >= self.input.len() {
            return;
        }
        let c = self.input[self.cursor..].chars().next().unwrap();
        self.cursor += c.len_utf8();
    }

    fn visual_line_starts(&self) -> Vec<usize> {
        let width = self.last_input_width;
        if width == 0 || self.input.is_empty() {
            return vec![0];
        }
        let byte_offsets: Vec<(usize, char)> = self.input.char_indices().collect();
        let mut starts = vec![0usize];
        let mut i: usize = 0;
        while i < byte_offsets.len() {
            let end_idx = (i + width).min(byte_offsets.len());
            let mut nl_at = None;
            for (j, (_, ch)) in byte_offsets.iter().enumerate().take(end_idx).skip(i) {
                if *ch == '\n' {
                    nl_at = Some(j);
                    break;
                }
            }
            let break_idx = if let Some(nl) = nl_at {
                nl
            } else if end_idx >= byte_offsets.len() {
                end_idx
            } else {
                let mut pos = end_idx;
                while pos > i && !byte_offsets[pos - 1].1.is_whitespace() {
                    pos -= 1;
                }
                if pos > i { pos } else { end_idx }
            };
            i = break_idx;
            if i < byte_offsets.len() && byte_offsets[i].1 == '\n' {
                i += 1;
            }
            if i < byte_offsets.len() {
                starts.push(byte_offsets[i].0);
            }
        }
        starts
    }

    pub fn cursor_up(&mut self) {
        if self.last_input_width == 0 || self.input.is_empty() {
            return;
        }
        let starts = self.visual_line_starts();
        let cur_idx = starts.iter().rposition(|&s| s <= self.cursor).unwrap_or(0);
        if cur_idx == 0 {
            return;
        }
        let col = self.cursor - starts[cur_idx];
        let prev_start = starts[cur_idx - 1];
        let prev_end = starts.get(cur_idx).copied().unwrap_or(self.input.len());
        let prev_len = prev_end - prev_start;
        self.cursor = prev_start + col.min(prev_len);
    }

    pub fn cursor_down(&mut self) {
        if self.last_input_width == 0 || self.input.is_empty() {
            return;
        }
        let starts = self.visual_line_starts();
        let cur_idx = starts.iter().rposition(|&s| s <= self.cursor).unwrap_or(0);
        let last_idx = starts.len() - 1;
        if cur_idx == last_idx {
            return;
        }
        let col = self.cursor - starts[cur_idx];
        let next_start = starts[cur_idx + 1];
        let next_end = starts.get(cur_idx + 2).copied().unwrap_or(self.input.len());
        let next_len = next_end - next_start;
        self.cursor = next_start + col.min(next_len);
    }

    pub fn scroll_up(&mut self) {
        self.auto_scroll = false;
        self.scroll = self.scroll.saturating_sub(2);
    }

    pub fn scroll_down(&mut self) {
        self.scroll = self.scroll.saturating_add(2);
    }

    pub fn scroll_to_end(&mut self) {
        self.auto_scroll = true;
    }

    pub fn history_up(&mut self) {
        if self.input_history.is_empty() {
            return;
        }
        match self.history_index {
            None => {
                self.history_saved_input = self.input.clone();
                let idx = self.input_history.len() - 1;
                self.input = self.input_history[idx].clone();
                self.history_index = Some(idx);
            }
            Some(i) if i > 0 => {
                let idx = i - 1;
                self.input = self.input_history[idx].clone();
                self.history_index = Some(idx);
            }
            _ => {}
        }
        self.cursor = 0;
    }

    pub fn history_down(&mut self) {
        if self.input_history.is_empty() {
            return;
        }
        match self.history_index {
            Some(i) if i < self.input_history.len() - 1 => {
                let idx = i + 1;
                self.input = self.input_history[idx].clone();
                self.history_index = Some(idx);
            }
            Some(_) => {
                self.input = std::mem::take(&mut self.history_saved_input);
                self.history_index = None;
            }
            None => {}
        }
        self.cursor = self.input.len();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn displayed_slash_commands_falls_back_to_help_on_no_match() {
        let (commands, no_match) = displayed_slash_commands("/wat");

        assert!(no_match);
        assert_eq!(commands.len(), 1);
        assert_eq!(commands[0].name, "/help");
    }

    #[test]
    fn details_command_is_available_to_autocomplete_and_help() {
        let commands = matching_slash_commands("/det").collect::<Vec<_>>();

        assert_eq!(commands.len(), 1);
        assert_eq!(commands[0].name, "/details");
        assert!(
            SLASH_COMMANDS
                .iter()
                .any(|command| command.name == "/details")
        );
    }
}
