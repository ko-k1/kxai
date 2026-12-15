use std::ops::Range;

use koteli_core::tool::ChatMessage;

use super::ChatModel;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum MentionKind {
    Folder,
    File,
}

impl MentionKind {
    pub(crate) fn rank(self) -> u8 {
        match self {
            Self::Folder => 0,
            Self::File => 1,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Folder => "folder",
            Self::File => "file",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MentionCandidate {
    pub kind: MentionKind,
    pub target: String,
    pub description: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InputMention {
    pub range: Range<usize>,
    pub kind: MentionKind,
    pub target: String,
    pub generated_separator: bool,
}

#[derive(Debug, Clone)]
struct AttachmentFallback {
    message_index: usize,
    metadata: String,
}

#[derive(Debug, Clone)]
pub struct PreparedChatTurn {
    pub visible_prompt: String,
    pub messages: Vec<ChatMessage>,
    /// The skill `/<name>` ran (ADR-0020).
    pub skill: Option<String>,
    attachment_fallbacks: Vec<AttachmentFallback>,
}

impl PreparedChatTurn {
    #[cfg(test)]
    pub fn text(input: String) -> Self {
        Self {
            visible_prompt: input.clone(),
            messages: vec![ChatMessage::user(input)],
            skill: None,
            attachment_fallbacks: Vec::new(),
        }
    }

    /// This turn, run by `skill`.
    pub fn with_skill(mut self, skill: String) -> Self {
        self.skill = Some(skill);
        self
    }

    pub(crate) fn with_attachment_fallbacks(
        visible_prompt: String,
        messages: Vec<ChatMessage>,
        attachment_fallbacks: Vec<(usize, String)>,
    ) -> Self {
        Self {
            visible_prompt,
            messages,
            skill: None,
            attachment_fallbacks: attachment_fallbacks
                .into_iter()
                .map(|(message_index, metadata)| AttachmentFallback {
                    message_index,
                    metadata,
                })
                .collect(),
        }
    }

    pub fn downgrade_largest_attachment(&mut self) -> bool {
        let Some(fallback) = self
            .attachment_fallbacks
            .iter()
            .filter(|fallback| self.messages[fallback.message_index].content != fallback.metadata)
            .max_by_key(|fallback| self.messages[fallback.message_index].content.len())
            .cloned()
        else {
            return false;
        };
        self.messages[fallback.message_index].content = fallback.metadata;
        true
    }
}

pub struct SlashCommand {
    pub name: &'static str,
    /// The arguments it takes, as the list shows them (`<title>`, `[file]`);
    /// empty for none.
    pub args: &'static str,
    pub description: &'static str,
}

impl SlashCommand {
    /// What `Tab` completes to: the name, with a trailing space when the
    /// command takes arguments, ready for them.
    pub fn completion(&self) -> String {
        if self.args.is_empty() {
            self.name.to_string()
        } else {
            format!("{} ", self.name)
        }
    }
}

const fn slash_command(name: &'static str, description: &'static str) -> SlashCommand {
    SlashCommand {
        name,
        args: "",
        description,
    }
}

const fn slash_command_with_args(
    name: &'static str,
    args: &'static str,
    description: &'static str,
) -> SlashCommand {
    SlashCommand {
        name,
        args,
        description,
    }
}

pub const SLASH_COMMANDS: &[SlashCommand] = &[
    slash_command("/help", "Show slash commands"),
    slash_command("/agent", "Choose this session's agent profile"),
    slash_command("/new", "Start a new session"),
    slash_command_with_args("/fork", "[request]", "Go on in a copy of this session"),
    slash_command_with_args("/btw", "<question>", "Ask aside; not added to this session"),
    slash_command_with_args("/rename", "<title>", "Rename this session"),
    slash_command("/tabs", "Show live tabs"),
    slash_command("/tab close", "Close focused tab"),
    slash_command("/split", "Open a session in a split pane"),
    slash_command("/unsplit", "Collapse split panes"),
    slash_command("/tasks", "Show background tasks"),
    slash_command("/skills", "List the skills; /<name> <request> runs one"),
    slash_command(
        "/mcp",
        "List the MCP servers; /mcp approve <name> runs a project's server",
    ),
    slash_command(
        "/plugins",
        "List the extensions (Claude Code plugins) and what each adds",
    ),
    slash_command(
        "/memory",
        "List what koteli was taught; /memory remove <n> removes one",
    ),
    slash_command("/graph", "Show this session's agent graph"),
    slash_command("/exit", "Exit the app"),
    slash_command("/quit", "Exit the app (alias of /exit)"),
    slash_command("/retry", "Retry the failed turn"),
    slash_command("/stop", "Stop the running turn"),
    slash_command("/undo", "Take back the last turn and its file changes"),
    slash_command("/details", "Toggle thoughts and tool details"),
    slash_command("/copy", "Copy the last answer's markdown"),
    slash_command_with_args(
        "/export",
        "[file]",
        "Open the transcript in $PAGER, or write it to a new file",
    ),
    slash_command_with_args(
        "/compact",
        "[auto on|off|<percent>]",
        "Compact conversation or configure auto mode",
    ),
    slash_command("/context", "Show context and cache telemetry"),
    slash_command("/cost", "Show cumulative token spend"),
    slash_command("/status", "Show agent, model, project, and session"),
    slash_command("/preferences", "Configure rendering and status-bar metrics"),
    slash_command("/statusbar", "Compatibility alias for /preferences"),
    slash_command(
        "/models",
        "Choose any model your providers serve, and its thinking level",
    ),
    slash_command(
        "/login",
        "Log in to a model provider with its key or base URL",
    ),
    slash_command_with_args("/logout", "[provider]", "Forget a provider's login"),
    slash_command_with_args(
        "/unattended",
        "[wait|automate]",
        "Show or set what prompts do while no client answers (wait, automate)",
    ),
    slash_command_with_args(
        "/theme",
        "[name | create <name>]",
        "List, select, or create a color theme",
    ),
    slash_command("/sessions", "Open the session picker"),
    slash_command_with_args(
        "/permissions",
        "[reset]",
        "Show, or reset, whether this session runs destructive tools unasked",
    ),
    slash_command("/init", "Create .koteli/ project config"),
];

/// Names other agent harnesses (Claude Code, OpenCode, Codex, Gemini CLI)
/// give a koteli command, as `(alias, command)`.
///
/// WHY typed only: they keep a migrating user's habits working without
/// doubling the completion list, so neither the list nor `/help` shows them.
pub const SLASH_ALIASES: &[(&str, &str)] = &[
    ("/q", "/exit"),
    ("/resume", "/sessions"),
    ("/continue", "/sessions"),
    ("/history", "/sessions"),
    ("/session", "/sessions"),
    ("/conversations", "/sessions"),
    ("/project", "/status"),
    ("/model", "/models"),
    ("/settings", "/preferences"),
    ("/config", "/preferences"),
    ("/usage", "/cost"),
    ("/themes", "/theme"),
    ("/mode", "/agent"),
    ("/agents", "/agent"),
    ("/compress", "/compact"),
    ("/thinking", "/details"),
    ("/effort", "/models"),
    ("/variants", "/models"),
    ("/approvals", "/permissions"),
];

/// Names other harnesses give a feature koteli does not have, with where
/// koteli covers that need instead.
///
/// WHY a hint and not "Unknown command": a migrating user typed a habit, and
/// the useful answer is koteli's way, not a pointer to `/help`.
///
/// None now: `/plugins` lists extensions (I-097 S3).
pub const SLASH_MIGRATION_HINTS: &[(&str, &[&str])] = &[];

fn slash_name(input: &str) -> &str {
    input.split_whitespace().next().unwrap_or(input)
}

fn alias_target(name: &str) -> Option<&'static str> {
    SLASH_ALIASES
        .iter()
        .find(|(alias, _)| *alias == name)
        .map(|(_, command)| *command)
}

/// `input` with a leading alias replaced by its koteli command, arguments
/// kept; any other input unchanged.
pub fn resolve_slash_alias(input: &str) -> String {
    let name = slash_name(input);
    match alias_target(name) {
        Some(command) => format!("{command}{}", &input[name.len()..]),
        None => input.to_string(),
    }
}

/// The skill `input` runs: `/<name>` or `/<name> <request>`, with a name a
/// skill can have that no command, alias, or migration hint has (ADR-0020).
///
/// WHY the name's own rule: a message such as `/etc/hosts is wrong` is not
/// taken for a skill.
pub fn skill_line(input: &str) -> Option<String> {
    let word = slash_name(input);
    let name = word.strip_prefix('/')?;
    let valid = !name.is_empty()
        && name.chars().count() <= 64
        && name
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
        && !name.starts_with('-')
        && !name.ends_with('-')
        && !name.contains("--");
    let taken = SLASH_COMMANDS
        .iter()
        .any(|command| slash_name(command.name) == word)
        || alias_target(word).is_some()
        || SLASH_MIGRATION_HINTS.iter().any(|(hint, _)| *hint == word);
    (valid && !taken).then(|| name.to_owned())
}

/// The migration hint for a command name koteli does not have.
pub fn slash_migration_hint(input: &str) -> Option<String> {
    let name = slash_name(input);
    SLASH_MIGRATION_HINTS
        .iter()
        .find(|(hint, _)| *hint == name)
        .map(|(_, parts)| parts.concat())
}

/// The command Enter runs for `input` with the list highlight at `selection`.
///
/// WHY: as in other harnesses, Enter on a partly typed command runs the
/// highlighted one instead of reporting an unknown command. Input with
/// arguments, a full command name, an alias, or a hint name runs as typed.
pub fn slash_command_to_run(input: &str, selection: usize) -> String {
    let known = SLASH_COMMANDS.iter().any(|command| command.name == input)
        || alias_target(input).is_some()
        || slash_migration_hint(input).is_some();
    if known || input.contains(char::is_whitespace) {
        return input.to_string();
    }
    let matching: Vec<_> = matching_slash_commands(input).collect();
    matching
        .get(selection.min(matching.len().saturating_sub(1)))
        .map_or_else(|| input.to_string(), |command| command.name.to_string())
}

/// How well `command` matches the typed `query` (`/` included): lower is
/// better; `None` hides it.
///
/// WHY fuzzy, as in Claude Code and OpenCode: `/ctx` should find
/// `/context`. Prefix matches stay first so a typed prefix behaves as
/// before. Input with a space is a command and its arguments, so only a
/// prefix of the name counts (`/tab ` finds `/tab close`).
fn slash_rank(command: &SlashCommand, query: &str) -> Option<u8> {
    if query.contains(char::is_whitespace) {
        return command.name.starts_with(query).then_some(0);
    }
    let query = query.trim_start_matches('/').to_lowercase();
    let name = command.name.trim_start_matches('/');
    if name.starts_with(&query) {
        return Some(0);
    }
    if name.contains(&query) {
        return Some(1);
    }
    let mut letters = name.chars();
    if query.chars().all(|wanted| letters.any(|ch| ch == wanted)) {
        return Some(2);
    }
    // WHY three letters: shorter queries would match half the descriptions.
    (query.chars().count() >= 3
        && command
            .description
            .to_lowercase()
            .split(|ch: char| !ch.is_alphanumeric())
            .any(|word| word.starts_with(&query)))
    .then_some(3)
}

/// The listed commands matching `input`, best first; ties keep the list's
/// order.
pub fn matching_slash_commands(input: &str) -> impl Iterator<Item = &'static SlashCommand> + '_ {
    let mut ranked: Vec<_> = SLASH_COMMANDS
        .iter()
        .filter_map(|command| slash_rank(command, input).map(|rank| (rank, command)))
        .collect();
    ranked.sort_by_key(|(rank, _)| *rank);
    ranked.into_iter().map(|(_, command)| command)
}

pub fn displayed_slash_commands(input: &str) -> (Vec<&'static SlashCommand>, bool) {
    // WHY: a fully typed alias shows the command it runs, not "no match".
    if let Some(target) = alias_target(slash_name(input))
        && let Some(command) = SLASH_COMMANDS.iter().find(|command| command.name == target)
    {
        return (vec![command], false);
    }
    // WHY: while its arguments are typed, a command stays shown with its
    // argument hint, as in Claude Code.
    if input.contains(char::is_whitespace)
        && let Some(command) = SLASH_COMMANDS
            .iter()
            .find(|command| command.name == slash_name(input) && !command.args.is_empty())
    {
        return (vec![command], false);
    }
    let matching: Vec<_> = matching_slash_commands(input).collect();
    if input.len() > 1 && matching.is_empty() {
        (vec![&SLASH_COMMANDS[0]], true)
    } else {
        (matching, false)
    }
}

fn mention_token_start(input: &str, cursor: usize) -> Option<usize> {
    let start = input[..cursor]
        .char_indices()
        .rev()
        .take_while(|(_, ch)| !ch.is_whitespace())
        .last()
        .map(|(index, _)| index)
        .unwrap_or(cursor);
    (input.as_bytes().get(start) == Some(&b'@')
        && (start == 0
            || input[..start]
                .chars()
                .next_back()
                .is_some_and(char::is_whitespace)))
    .then_some(start)
}

fn fuzzy_score(candidate: &MentionCandidate, query: &str) -> Option<i64> {
    if query.is_empty() {
        return Some(0);
    }
    let target = candidate.target.to_ascii_lowercase();
    let basename = target
        .trim_end_matches('/')
        .rsplit('/')
        .next()
        .unwrap_or(&target);
    let mut positions = Vec::new();
    let mut haystack = target.char_indices();
    for needle in query.chars() {
        let (position, _) = haystack.find(|(_, value)| *value == needle)?;
        positions.push(position);
    }
    let contiguous = positions
        .windows(2)
        .filter(|pair| pair[1] == pair[0] + 1)
        .count() as i64;
    Some(
        i64::from(target.trim_end_matches('/') == query) * 100_000
            + i64::from(basename.starts_with(query)) * 50_000
            + contiguous * 1_000
            - positions.first().copied().unwrap_or_default() as i64 * 10
            - target.len() as i64,
    )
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
        self.clear_mentions();
    }

    pub fn mention_picker_active(&self) -> bool {
        self.mention_trigger.is_some()
    }

    pub fn mention_candidate_count(&self) -> usize {
        self.mention_matches.len()
    }

    pub fn mention_candidate_at(&self, index: usize) -> Option<&MentionCandidate> {
        self.mention_matches
            .get(index)
            .and_then(|candidate| self.mention_candidates.get(*candidate))
    }

    pub fn completed_mentions(&self) -> &[InputMention] {
        &self.input_mentions
    }

    pub fn set_mention_candidates(&mut self, candidates: Vec<MentionCandidate>) {
        self.mention_candidates = candidates;
        self.refresh_mention_matches();
    }

    pub fn dismiss_mention_picker(&mut self) {
        self.mention_trigger = None;
        self.mention_selection = 0;
        self.mention_matches.clear();
    }

    pub fn mention_selection_up(&mut self) {
        let count = self.mention_candidate_count();
        if count > 0 {
            self.mention_selection = if self.mention_selection == 0 {
                count - 1
            } else {
                self.mention_selection - 1
            };
        }
    }

    pub fn mention_selection_down(&mut self) {
        let count = self.mention_candidate_count();
        if count > 0 {
            self.mention_selection = (self.mention_selection + 1) % count;
        }
    }

    pub fn complete_selected_mention(&mut self) -> bool {
        let Some(candidate) = self
            .mention_candidate_at(
                self.mention_selection
                    .min(self.mention_candidate_count().saturating_sub(1)),
            )
            .cloned()
        else {
            return false;
        };

        if self
            .input_mentions
            .iter()
            .any(|mention| mention.kind == candidate.kind && mention.target == candidate.target)
        {
            self.remove_active_mention_query();
            return true;
        }

        let Some(start) = self.mention_trigger else {
            return false;
        };
        let token_end = self.input[start..]
            .char_indices()
            .skip(1)
            .find(|(_, ch)| ch.is_whitespace())
            .map(|(offset, _)| start + offset)
            .unwrap_or(self.input.len());
        let display = format!("@{}", candidate.target);
        self.replace_plain_range(start..token_end, &display);
        let end = start + display.len();
        let generated_separator = end == self.input.len();
        if generated_separator {
            self.input.push(' ');
        }
        self.input_mentions.push(InputMention {
            range: start..end,
            kind: candidate.kind,
            target: candidate.target,
            generated_separator,
        });
        self.input_mentions
            .sort_by_key(|mention| mention.range.start);
        self.cursor = end + usize::from(generated_separator);
        self.dismiss_mention_picker();
        true
    }

    /// Insert a finished `@target` mention at the cursor, as accepting it
    /// from the picker would, with a space on each side where text touches
    /// it. `false` when the draft already mentions it.
    pub fn insert_mention(&mut self, kind: MentionKind, target: String) -> bool {
        if self
            .input_mentions
            .iter()
            .any(|mention| mention.kind == kind && mention.target == target)
        {
            return false;
        }
        self.dismiss_mention_picker();
        let mut start = self.snap_cursor_out_of_mentions(self.cursor.min(self.input.len()), true);
        if start > 0 && !self.input[..start].ends_with(char::is_whitespace) {
            self.replace_plain_range(start..start, " ");
            start += 1;
        }
        let display = format!("@{target}");
        self.replace_plain_range(start..start, &display);
        let end = start + display.len();
        let generated_separator = end == self.input.len();
        if generated_separator {
            self.input.push(' ');
        } else if !self.input[end..].starts_with(char::is_whitespace) {
            self.replace_plain_range(end..end, " ");
        }
        self.input_mentions.push(InputMention {
            range: start..end,
            kind,
            target,
            generated_separator,
        });
        self.input_mentions
            .sort_by_key(|mention| mention.range.start);
        self.cursor = end + 1;
        true
    }

    pub fn clear_input(&mut self) {
        self.input.clear();
        self.cursor = 0;
        self.clear_mentions();
    }

    pub fn take_input_mentions(&mut self) -> Vec<InputMention> {
        self.dismiss_mention_picker();
        std::mem::take(&mut self.input_mentions)
    }

    pub fn insert_at_cursor(&mut self, c: char) -> bool {
        let mut encoded = [0; 4];
        self.insert_str_at_cursor(c.encode_utf8(&mut encoded))
    }

    pub fn insert_str_at_cursor(&mut self, s: &str) -> bool {
        if s.is_empty() {
            return false;
        }
        let was_open = self.mention_picker_active();
        let at = self.cursor.min(self.input.len());
        self.shift_mentions_for_insertion(at, s.len());
        if let Some(trigger) = self.mention_trigger.as_mut()
            && at <= *trigger
        {
            *trigger += s.len();
        }
        if self.cursor >= self.input.len() {
            self.input.push_str(s);
        } else {
            self.input.insert_str(self.cursor, s);
        }
        self.cursor += s.len();

        if self.mention_trigger.is_none()
            && let Some(trigger) = mention_token_start(&self.input, self.cursor)
            && (at..at + s.len()).contains(&trigger)
        {
            self.mention_trigger = Some(trigger);
        }
        self.sync_mention_picker();
        if self.input.starts_with('/') {
            self.reset_slash_selection();
        }
        !was_open && self.mention_picker_active()
    }

    pub fn delete_before_cursor(&mut self) {
        if self.cursor == 0 {
            return;
        }
        if let Some(index) = self.input_mentions.iter().position(|mention| {
            self.cursor == mention.range.end
                || (mention.generated_separator && self.cursor == mention.range.end + 1)
        }) {
            let start = self.input_mentions[index].range.start;
            self.remove_completed_mention(index);
            self.cursor = start;
            self.sync_mention_picker();
            return;
        }
        let prev = self.input[..self.cursor]
            .char_indices()
            .last()
            .map(|(i, _)| i)
            .unwrap_or(0);
        let end = self.cursor;
        self.shift_mentions_for_deletion(prev..end);
        self.input.replace_range(prev..end, "");
        if let Some(trigger) = self.mention_trigger {
            if end <= trigger {
                self.mention_trigger = Some(trigger - (end - prev));
            } else if prev <= trigger {
                self.mention_trigger = None;
            }
        }
        self.cursor = prev;
        self.sync_mention_picker();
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
        self.cursor = self.snap_cursor_out_of_mentions(prev, false);
        self.sync_mention_picker();
    }

    pub fn cursor_right(&mut self) {
        if self.cursor >= self.input.len() {
            return;
        }
        let c = self.input[self.cursor..].chars().next().unwrap();
        self.cursor = self.snap_cursor_out_of_mentions(self.cursor + c.len_utf8(), true);
        self.sync_mention_picker();
    }

    fn clear_mentions(&mut self) {
        self.input_mentions.clear();
        self.dismiss_mention_picker();
    }

    fn refresh_mention_matches(&mut self) {
        let Some(trigger) = self.mention_trigger else {
            self.mention_matches.clear();
            return;
        };
        let query = self.input[trigger + 1..self.cursor].to_ascii_lowercase();
        let mut matches = self
            .mention_candidates
            .iter()
            .enumerate()
            .filter_map(|(index, candidate)| {
                fuzzy_score(candidate, &query).map(|score| (index, score))
            })
            .collect::<Vec<_>>();
        matches.sort_by(|(left_index, left_score), (right_index, right_score)| {
            let left = &self.mention_candidates[*left_index];
            let right = &self.mention_candidates[*right_index];
            right_score
                .cmp(left_score)
                .then_with(|| left.kind.rank().cmp(&right.kind.rank()))
                .then_with(|| {
                    left.target
                        .to_ascii_lowercase()
                        .cmp(&right.target.to_ascii_lowercase())
                })
                .then_with(|| left.target.cmp(&right.target))
        });
        self.mention_matches = matches.into_iter().map(|(index, _)| index).collect();
        self.mention_selection = self
            .mention_selection
            .min(self.mention_matches.len().saturating_sub(1));
    }

    pub(super) fn sync_mention_picker(&mut self) {
        let valid = self.mention_trigger.is_some_and(|trigger| {
            trigger < self.cursor
                && self.cursor <= self.input.len()
                && self.input.as_bytes().get(trigger) == Some(&b'@')
                && self.input[trigger + 1..self.cursor]
                    .chars()
                    .all(|ch| !ch.is_whitespace())
        });
        if valid {
            self.mention_selection = 0;
            self.refresh_mention_matches();
        } else {
            self.dismiss_mention_picker();
        }
    }

    fn shift_mentions_for_insertion(&mut self, at: usize, len: usize) {
        self.input_mentions.retain_mut(|mention| {
            if at > mention.range.start && at < mention.range.end {
                return false;
            }
            if at <= mention.range.start {
                mention.range.start += len;
                mention.range.end += len;
            } else if at == mention.range.end && mention.generated_separator {
                mention.generated_separator = false;
            }
            true
        });
    }

    pub(super) fn shift_mentions_for_deletion(&mut self, deleted: Range<usize>) {
        let len = deleted.end - deleted.start;
        self.input_mentions.retain_mut(|mention| {
            let separator_end = mention.range.end + usize::from(mention.generated_separator);
            if deleted.start < separator_end && deleted.end > mention.range.start {
                return false;
            }
            if deleted.end <= mention.range.start {
                mention.range.start -= len;
                mention.range.end -= len;
            }
            true
        });
    }

    fn remove_completed_mention(&mut self, index: usize) {
        let mention = self.input_mentions.remove(index);
        let end = mention.range.end + usize::from(mention.generated_separator);
        let len = end - mention.range.start;
        self.input.replace_range(mention.range.start..end, "");
        for other in &mut self.input_mentions {
            if other.range.start >= end {
                other.range.start -= len;
                other.range.end -= len;
            }
        }
        self.cursor = if self.cursor >= end {
            self.cursor - len
        } else {
            self.cursor.min(mention.range.start)
        };
        if let Some(trigger) = self.mention_trigger {
            self.mention_trigger = if trigger >= end {
                Some(trigger - len)
            } else if trigger >= mention.range.start {
                None
            } else {
                Some(trigger)
            };
        }
    }

    fn remove_active_mention_query(&mut self) {
        let Some(start) = self.mention_trigger else {
            return;
        };
        let end = self.input[start..]
            .char_indices()
            .skip(1)
            .find(|(_, ch)| ch.is_whitespace())
            .map(|(offset, _)| start + offset)
            .unwrap_or(self.input.len());
        self.replace_plain_range(start..end, "");
        self.cursor = start;
        self.dismiss_mention_picker();
    }

    fn replace_plain_range(&mut self, range: Range<usize>, replacement: &str) {
        let old_len = range.end - range.start;
        self.input.replace_range(range.clone(), replacement);
        let delta = replacement.len() as isize - old_len as isize;
        for mention in &mut self.input_mentions {
            if mention.range.start >= range.end {
                mention.range.start = mention.range.start.saturating_add_signed(delta);
                mention.range.end = mention.range.end.saturating_add_signed(delta);
            }
        }
    }

    pub(super) fn snap_cursor_out_of_mentions(&self, cursor: usize, right: bool) -> usize {
        self.input_mentions
            .iter()
            .find(|mention| mention.range.start < cursor && cursor < mention.range.end)
            .map_or(cursor, |mention| {
                if right {
                    mention.range.end
                } else {
                    mention.range.start
                }
            })
    }

    fn visual_line_starts(&self, width: usize) -> Vec<usize> {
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

    pub fn cursor_up(&mut self, input_width: usize) {
        if input_width == 0 || self.input.is_empty() {
            return;
        }
        let starts = self.visual_line_starts(input_width);
        let cur_idx = starts.iter().rposition(|&s| s <= self.cursor).unwrap_or(0);
        if cur_idx == 0 {
            return;
        }
        let col = self.cursor - starts[cur_idx];
        let prev_start = starts[cur_idx - 1];
        let prev_end = starts.get(cur_idx).copied().unwrap_or(self.input.len());
        let prev_len = prev_end - prev_start;
        self.cursor = self.valid_cursor_boundary(prev_start + col.min(prev_len));
        self.cursor = self.snap_cursor_out_of_mentions(self.cursor, false);
        self.sync_mention_picker();
    }

    pub fn cursor_down(&mut self, input_width: usize) {
        if input_width == 0 || self.input.is_empty() {
            return;
        }
        let starts = self.visual_line_starts(input_width);
        let cur_idx = starts.iter().rposition(|&s| s <= self.cursor).unwrap_or(0);
        let last_idx = starts.len() - 1;
        if cur_idx == last_idx {
            return;
        }
        let col = self.cursor - starts[cur_idx];
        let next_start = starts[cur_idx + 1];
        let next_end = starts.get(cur_idx + 2).copied().unwrap_or(self.input.len());
        let next_len = next_end - next_start;
        self.cursor = self.valid_cursor_boundary(next_start + col.min(next_len));
        self.cursor = self.snap_cursor_out_of_mentions(self.cursor, true);
        self.sync_mention_picker();
    }

    pub fn scroll_up(&mut self) {
        self.auto_scroll = false;
        self.scroll = self.scroll.saturating_sub(2);
    }

    pub fn scroll_down(&mut self) {
        self.scroll = self.scroll.saturating_add(2);
    }

    /// Rows a page scroll moves: the last viewport, keeping two rows of context.
    fn page_rows(&self) -> usize {
        self.viewport_rows.saturating_sub(2).max(1)
    }

    pub fn page_up(&mut self) {
        self.auto_scroll = false;
        self.scroll = self.scroll.saturating_sub(self.page_rows());
    }

    pub fn page_down(&mut self) {
        self.scroll = self.scroll.saturating_add(self.page_rows());
    }

    pub fn scroll_to_end(&mut self) {
        if self.auto_scroll || self.scroll >= self.max_scroll {
            self.auto_scroll = true;
        }
    }

    /// Back to the newest row from anywhere, following new output again.
    pub fn jump_to_latest(&mut self) {
        // WHY both: `scroll` reads right before the next frame lays out, and
        // `auto_scroll` keeps the end in view as output arrives.
        self.scroll = self.max_scroll;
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
        self.clear_mentions();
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
        self.clear_mentions();
    }

    fn valid_cursor_boundary(&self, mut cursor: usize) -> usize {
        cursor = cursor.min(self.input.len());
        while !self.input.is_char_boundary(cursor) {
            cursor -= 1;
        }
        cursor
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use async_trait::async_trait;
    use koteli_core::chat::{ChatBackend, ChatConfig, ChatResponse};
    use koteli_core::tool::ToolDef;
    use std::sync::Arc;

    struct NoopBackend;

    #[async_trait]
    impl ChatBackend for NoopBackend {
        async fn chat(
            &self,
            _messages: &[ChatMessage],
            _system_prompt: Option<&str>,
            _tools: &[ToolDef],
        ) -> Result<ChatResponse, koteli_core::chat::ChatFailure> {
            Ok(ChatResponse {
                content: String::new(),
                reasoning: String::new(),
                reasoning_signature: None,
                provider_state: None,
                tool_calls: Vec::new(),
                token_usage: 0,
                telemetry: None,
            })
        }
    }

    fn chat() -> ChatModel {
        ChatModel::new(Arc::new(NoopBackend), Vec::new(), ChatConfig::default())
    }

    fn candidate(kind: MentionKind, target: &str) -> MentionCandidate {
        MentionCandidate {
            kind,
            target: target.into(),
            description: kind.label().into(),
        }
    }

    #[test]
    fn aliases_resolve_to_koteli_commands_and_keep_arguments() {
        for (input, expected) in [
            ("/q", "/exit"),
            ("/resume", "/sessions"),
            ("/continue", "/sessions"),
            ("/history", "/sessions"),
            ("/session", "/sessions"),
            ("/conversations", "/sessions"),
            ("/project", "/status"),
            ("/model", "/models"),
            ("/settings", "/preferences"),
            ("/config", "/preferences"),
            ("/usage", "/cost"),
            ("/themes dark", "/theme dark"),
            ("/mode", "/agent"),
            ("/agents", "/agent"),
            ("/compress auto off", "/compact auto off"),
            ("/thinking", "/details"),
            ("/effort", "/models"),
            ("/variants", "/models"),
            // The other names of the session picker.
            ("/session", "/sessions"),
            ("/conversations list", "/sessions list"),
            // Not aliases: unchanged.
            ("/quick", "/quick"),
            ("/qq", "/qq"),
            ("/clear", "/clear"),
        ] {
            assert_eq!(resolve_slash_alias(input), expected, "{input}");
        }
        for (alias, command) in SLASH_ALIASES {
            assert!(
                SLASH_COMMANDS.iter().any(|known| known.name == *command),
                "{alias} targets {command}, which is not a command"
            );
            assert!(
                !SLASH_COMMANDS.iter().any(|known| known.name == *alias),
                "{alias} shadows a listed command"
            );
        }
    }

    #[test]
    fn model_is_no_command_of_its_own() {
        // WHY: `/model` once only printed the project directory, which
        // `/status` shows; typed in full it now opens the `/models` pane.
        assert!(
            !SLASH_COMMANDS
                .iter()
                .any(|command| command.name == "/model")
        );
        assert_eq!(resolve_slash_alias("/model"), "/models");
        assert_eq!(resolve_slash_alias("/project"), "/status");
        assert_eq!(slash_command_to_run("/mod", 0), "/models");
    }

    #[test]
    fn aliases_stay_out_of_completion_and_help() {
        // Fuzzy matching may list other commands for `/res`; never an alias.
        assert!(!matching_slash_commands("/res").any(|command| {
            SLASH_ALIASES
                .iter()
                .any(|(alias, _)| *alias == command.name)
        }));
        assert!(!matching_slash_commands("/").any(|command| command.name == "/q"));
        let (shown, no_match) = displayed_slash_commands("/resume");
        assert!(!no_match);
        assert_eq!(shown.len(), 1);
        assert_eq!(shown[0].name, "/sessions");
    }

    #[test]
    fn migration_hints_cover_names_without_a_koteli_command() {
        assert!(
            slash_migration_hint("/plugins").is_none(),
            "/plugins is a command now (I-097 S3)"
        );
        assert!(
            slash_migration_hint("/btw").is_none(),
            "/btw is a command now (I-094 S3)"
        );
        assert!(
            slash_migration_hint("/mcp").is_none(),
            "/mcp is a command now (I-096 S3)"
        );
        assert!(
            slash_migration_hint("/memory").is_none(),
            "/memory is a command now (I-093 S3)"
        );
        // Model and thinking-level names open the `/models` pane instead.
        assert_eq!(slash_migration_hint("/effort"), None);
        assert_eq!(slash_migration_hint("/variants"), None);
        assert_eq!(slash_migration_hint("/help"), None);
        assert_eq!(slash_migration_hint("/clear"), None);
    }

    #[test]
    fn enter_runs_the_highlighted_command_for_a_partial_name() {
        assert_eq!(slash_command_to_run("/det", 0), "/details");
        assert_eq!(slash_command_to_run("/re", 0), "/rename");
        assert_eq!(slash_command_to_run("/re", 1), "/retry");
        let last = matching_slash_commands("/re").last().unwrap().name;
        assert_eq!(slash_command_to_run("/re", 99), last);
        // Full names, aliases, and hint names run as typed even when they
        // prefix a longer command.
        assert_eq!(slash_command_to_run("/model", 1), "/model");
        assert_eq!(slash_command_to_run("/mode", 0), "/mode");
        assert_eq!(slash_command_to_run("/q", 0), "/q");
        assert_eq!(slash_command_to_run("/btw", 0), "/btw");
        // Arguments and unmatched input run as typed.
        assert_eq!(slash_command_to_run("/ren New title", 0), "/ren New title");
        assert_eq!(slash_command_to_run("/wat", 0), "/wat");
        assert_eq!(slash_command_to_run("/sessions", 0), "/sessions");
    }

    #[test]
    fn slash_matching_is_fuzzy_with_prefixes_first() {
        let names = |query| {
            matching_slash_commands(query)
                .map(|command| command.name)
                .collect::<Vec<_>>()
        };
        assert_eq!(names("/ctx").first(), Some(&"/context"), "letters in order");
        assert_eq!(names("/sess")[0], "/sessions", "a prefix first");
        assert!(names("/plit").contains(&"/split"), "a substring");
        assert!(
            names("/spend").contains(&"/cost"),
            "a description word of three or more letters"
        );
        assert!(
            names("/sp").iter().all(|name| *name != "/cost"),
            "not for two"
        );
        // A prefix outranks a later fuzzy match.
        let tasks = names("/ta");
        assert_eq!(&tasks[..2], ["/tabs", "/tab close"]);
        // With a space only a prefix of the name counts.
        assert_eq!(names("/tab "), ["/tab close"]);
        assert!(names("/zzz").is_empty());
    }

    #[test]
    fn commands_with_arguments_show_hints_and_complete_with_a_space() {
        let rename = SLASH_COMMANDS
            .iter()
            .find(|command| command.name == "/rename")
            .unwrap();
        assert_eq!(rename.args, "<title>");
        assert_eq!(rename.completion(), "/rename ");
        let tasks = SLASH_COMMANDS
            .iter()
            .find(|command| command.name == "/tasks")
            .unwrap();
        assert_eq!(tasks.completion(), "/tasks");

        // While its arguments are typed, the command stays listed.
        let (shown, no_match) = displayed_slash_commands("/rename New ti");
        assert!(!no_match);
        assert_eq!(shown.len(), 1);
        assert_eq!(shown[0].name, "/rename");
    }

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

    #[test]
    fn init_help_names_the_directory_it_creates() {
        let init = SLASH_COMMANDS
            .iter()
            .find(|command| command.name == "/init")
            .expect("/init is in the command list");

        // WHY: `/init` writes `.koteli/`; the help once said `./koteli/`,
        // a directory nothing reads.
        assert!(
            init.description.contains(" .koteli/ "),
            "{}",
            init.description
        );
    }

    #[test]
    fn tasks_and_graph_commands_are_available_to_autocomplete_and_help() {
        let tasks = matching_slash_commands("/ta").collect::<Vec<_>>();
        assert!(tasks.iter().any(|command| command.name == "/tasks"));

        let graph = matching_slash_commands("/gr").collect::<Vec<_>>();
        assert_eq!(graph.len(), 1);
        assert_eq!(graph[0].name, "/graph");

        for name in ["/tasks", "/graph", "/exit", "/quit"] {
            assert!(
                SLASH_COMMANDS.iter().any(|command| command.name == name),
                "missing {name} in help"
            );
        }
    }

    #[test]
    fn mention_trigger_and_fuzzy_ties_use_folder_file_order() {
        let mut chat = chat();
        chat.insert_at_cursor('x');
        assert!(!chat.insert_at_cursor('@'));
        chat.clear_input();

        assert!(chat.insert_at_cursor('@'));
        chat.set_mention_candidates(vec![
            candidate(MentionKind::File, "src/lib.rs"),
            candidate(MentionKind::Folder, "src/"),
        ]);
        for ch in "src".chars() {
            chat.insert_at_cursor(ch);
        }

        assert_eq!(chat.mention_candidate_count(), 2);
        assert_eq!(
            chat.mention_candidate_at(0).unwrap().kind,
            MentionKind::Folder
        );
        assert_eq!(
            chat.mention_candidate_at(1).unwrap().kind,
            MentionKind::File
        );

        chat.dismiss_mention_picker();
        chat.insert_at_cursor('x');
        assert!(!chat.mention_picker_active());
        chat.insert_at_cursor(' ');
        assert!(chat.insert_at_cursor('@'));
    }

    #[test]
    fn completed_mentions_are_atomic_and_shift_with_edits_before_them() {
        let mut chat = chat();
        chat.insert_str_at_cursor("look ");
        chat.insert_at_cursor('@');
        chat.set_mention_candidates(vec![candidate(MentionKind::File, "dir/my file.rs")]);
        chat.insert_at_cursor('m');

        assert!(chat.complete_selected_mention());
        assert_eq!(chat.input, "look @dir/my file.rs ");
        assert_eq!(chat.completed_mentions()[0].target, "dir/my file.rs");

        chat.cursor = 0;
        chat.insert_at_cursor('>');
        let mention = chat.completed_mentions()[0].clone();
        assert_eq!(&chat.input[mention.range.clone()], "@dir/my file.rs");
        chat.cursor = mention.range.start;
        chat.cursor_right();
        assert_eq!(chat.cursor, mention.range.end);
        chat.cursor_left();
        assert_eq!(chat.cursor, mention.range.start);

        chat.cursor = mention.range.end + 1;
        chat.delete_before_cursor();
        assert_eq!(chat.input, ">look ");
        assert!(chat.completed_mentions().is_empty());
    }

    #[test]
    fn duplicate_paths_are_deduplicated() {
        let mut chat = chat();
        chat.insert_at_cursor('@');
        chat.set_mention_candidates(vec![candidate(MentionKind::File, "src/lib.rs")]);
        chat.complete_selected_mention();
        chat.insert_at_cursor('@');
        chat.set_mention_candidates(vec![candidate(MentionKind::File, "src/lib.rs")]);
        chat.complete_selected_mention();
        assert_eq!(chat.input, "@src/lib.rs ");
        assert_eq!(chat.completed_mentions().len(), 1);
    }

    #[test]
    fn known_context_downgrades_largest_attachment_while_unknown_context_keeps_it() {
        let content = format!(
            "Repository file: large.txt\nSize: 20000 bytes\nType: UTF-8 text\n\nContents:\n{}",
            "x".repeat(20_000)
        );
        let metadata = "Repository attachment metadata\nPath: large.txt\nSize: 20000 bytes\nType: UTF-8 text file\nContent: content omitted to fit the context window";
        let original = PreparedChatTurn::with_attachment_fallbacks(
            "inspect".into(),
            vec![
                ChatMessage::user("inspect"),
                ChatMessage::untrusted_user(content, "repository_file:large.txt"),
            ],
            vec![(1, metadata.into())],
        );
        assert!(original.messages[1].content.contains("Contents:"));

        let mut unknown = original.clone();
        chat().fit_prepared_turn(&mut unknown);
        assert!(unknown.messages[1].content.contains("Contents:"));

        let constrained = ChatModel::new(
            Arc::new(NoopBackend),
            Vec::new(),
            ChatConfig {
                context_window: Some(1_000),
                system_prompt: "short".into(),
                ..ChatConfig::default()
            },
        );
        let mut fitted = original;
        constrained.fit_prepared_turn(&mut fitted);
        assert!(
            fitted.messages[1]
                .content
                .contains("content omitted to fit")
        );
        assert!(!fitted.messages[1].content.contains("Contents:"));
    }
}
