mod agent;
mod agent_view;
mod compacting;
mod context_size;
pub(crate) mod daemon_list;
mod editing;
mod entry;
mod events;
#[cfg(test)]
mod in_process;
mod input;
mod layout;
mod login_pane;
mod model_picker;
mod moments;
mod notifications;
mod queue;
mod session;
mod side_panel;
pub(crate) mod stored;
mod turn_launch;
mod turn_log;
mod workspace;

pub use self::agent::AgentType;
pub use self::agent_view::AgentView;
pub use self::editing::HistorySearch;
pub use self::entry::{ChatEntry, ChatEntryKind};
pub(crate) use self::entry::{
    PROGRESS_MARK, ToolActionState, duration_to_millis, running_elapsed, split_progress,
    tool_call_entry_text, tool_expanded_by_default,
};
pub use self::events::PendingConfirmation;
#[cfg(test)]
pub(crate) use self::in_process::InProcessTurns;
pub use self::input::{
    InputMention, MentionCandidate, MentionKind, PreparedChatTurn, SLASH_COMMANDS,
    displayed_slash_commands, matching_slash_commands, resolve_slash_alias, skill_line,
    slash_command_to_run, slash_migration_hint,
};
#[cfg(test)]
pub use self::layout::DEFAULT_TERMINAL_ROWS;
pub use self::layout::{ChatRegion, IdeAreas, IdeLayout, RegionSeparator};
pub use self::login_pane::{LoginAction, LoginChoice, LoginPane, LoginStep};
pub use self::model_picker::{
    ModelChoice, ModelPicker, ModelRowKind, picker_rows, recent_models, restored_choice,
};
pub use self::moments::{ChatMoment, Moments, TurnMark};
pub use self::notifications::ChatNotification;
pub use self::queue::QueuedMessage;
pub use self::side_panel::SidePanel;
pub(crate) use self::turn_launch::{
    StartedRun, SteerOutcome, TurnInput, TurnLauncher, TurnRequest, TurnStream,
};
pub use self::workspace::{ChatTabId, ChatWorkspace, PaneLayout, SpatialDirection};

use std::cell::Cell;
use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::Instant;

use koteli_core::chat::ChatRetryStatus;
use koteli_core::chat::{CHAT_EVENT_CHANNEL_CAPACITY, ChatConfig, ChatEvent, FailedTurn};
use koteli_core::tool::{ChatMessage, ToolDef};
use koteli_shared::context::{ContextManifest, LlmCallTelemetry};
use tokio::sync::mpsc;
use tokio::task::JoinHandle;

use crate::model::thinking::ThinkingAnimation;
use crate::session::{AutoCompactOverride, StoredTurnLogEntry};
use crate::theme::Theme;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionRenameState {
    pub session_id: uuid::Uuid,
    pub input: String,
    pub cursor: usize,
}

pub struct ChatModel {
    pub input: String,
    pub cursor: usize,
    pub entries: Vec<ChatEntry>,
    pub notifications: Vec<ChatNotification>,
    pub scroll: usize,
    pub auto_scroll: bool,
    pub agent_busy: bool,
    /// The `/details` choice that new thoughts and tool calls start with.
    ///
    /// WHY: `/details` is a preference, not only a one-shot toggle; a call
    /// created after it must show its whole live tail and result too.
    details_expanded: bool,

    pub thinking_anim: Option<ThinkingAnimation>,
    pub slash_selection: usize,
    pub(crate) input_mentions: Vec<InputMention>,
    mention_candidates: Vec<MentionCandidate>,
    mention_matches: Vec<usize>,
    pub mention_selection: usize,
    pub(crate) mention_trigger: Option<usize>,
    pub show_help: bool,
    /// The help pane's first shown row; the view clamps it to the last
    /// screenful.
    pub help_scroll: usize,
    /// The About pane the new-session page's version label opens.
    pub show_about: bool,
    pub show_agent_picker: bool,
    pub current_agent: AgentType,
    pub agent_picker_selection: usize,
    pub show_theme_picker: bool,
    pub theme_picker_selection: usize,
    pub theme_picker_items: Vec<(String, Theme)>,
    pub theme_picker_original: Option<(String, Theme)>,
    pub theme_picker_preview_at: Option<Instant>,
    pub show_session_picker: bool,
    pub session_picker_split: bool,
    pub session_picker_selection: usize,
    pub session_search: String,
    pub session_rename: Option<SessionRenameState>,
    pub pending_session_delete: Option<uuid::Uuid>,
    pub max_scroll: usize,
    /// Transcript rows the last frame showed; a page scroll moves by this.
    pub viewport_rows: usize,

    pub messages: Vec<ChatMessage>,
    conversation_id: Option<String>,
    estimated_context_tokens_cache: Cell<Option<u64>>,
    /// What this chat's last model call showed about a request's size.
    sent_request: Option<context_size::SentRequest>,
    /// What the running turn's last model call left in the context, which
    /// `messages` holds only once the turn has ended.
    turn_context_tokens: Option<u64>,
    pub model_name: String,
    pub project_root: std::path::PathBuf,
    /// Where this tab's turns run.
    launcher: Arc<dyn TurnLauncher>,
    /// Definitions of the tools a turn offers the model — counted into context
    /// estimates. The tools themselves run wherever `launcher` runs the turn.
    tool_defs: Vec<ToolDef>,
    config: ChatConfig,
    pub(crate) input_history: Vec<String>,
    /// Text the last word or line deletion removed, for `Ctrl+Y`.
    pub(crate) kill_buffer: String,
    /// The open `Ctrl+R` history search.
    pub history_search: Option<HistorySearch>,
    pub history_index: Option<usize>,
    pub history_saved_input: String,

    pub last_key_time: Option<Instant>,

    event_rx: mpsc::Receiver<ChatEvent>,
    result_rx: tokio::sync::oneshot::Receiver<AgentTurnResult>,
    pending_input: Option<String>,
    /// Messages typed while a turn ran: sent into it, or one per completed
    /// turn.
    queued: std::collections::VecDeque<QueuedMessage>,
    /// The daemon's answers, still on their way, for messages sent into the
    /// running turn, by their ids.
    steer_replies: Vec<(String, tokio::sync::oneshot::Receiver<SteerOutcome>)>,
    /// The compaction that runs, for the row that shows it.
    compacting: Option<compacting::Compacting>,
    pending_turn: Option<Vec<ChatMessage>>,
    failed_turn: Option<FailedTurn>,
    active_failed_turn: Option<FailedTurn>,
    active_turn_had_tool: bool,
    /// Names the running turn in the daemon, once it runs there.
    active_run: StartedRun,

    pub thinking_started_at: Option<Instant>,
    retry_status: Option<(ChatRetryStatus, Instant)>,
    stream_attempt_entry_start: Option<usize>,
    /// When the streaming thought (the newest entry) received its first delta.
    pub(crate) thought_started_at: Option<Instant>,
    pub interrupt_arm_at: Option<Instant>,
    task_handle: Option<JoinHandle<()>>,
    pub last_separator_date: Option<String>,
    pub last_separator_text: Option<String>,
    /// When each prompt was sent, oldest first, keyed by a hash of its text.
    ///
    /// WHY: `messages` keeps no times, so a re-render (`render_transcript`)
    /// dates each prompt's separator from here, matching prompts in order;
    /// one it cannot match shows the current time.
    pub(crate) prompt_times: Vec<(u64, chrono::DateTime<chrono::Utc>)>,

    pub pending_confirmation: Option<PendingConfirmation>,
    /// The id of the running interactive `bash` call whose input the user is
    /// typing, or `None` when no bash call is waiting for a line.
    pub interactive_call_id: Option<String>,
    /// The line the user has typed into the active bash input, not yet sent.
    pub interactive_buffer: String,
    /// Whether the last live output line looked like a secret prompt, so the
    /// buffer should render as `•` per character.
    pub interactive_masked: bool,

    pub token_usage: u64,
    pub context_window: Option<u64>,
    pub last_telemetry: Option<LlmCallTelemetry>,
    pub last_chat_manifest: Option<ContextManifest>,
    pub auto_compact_override: Option<AutoCompactOverride>,
    /// The model and thinking level `/models` chose; kept across agent
    /// switches, sent with every turn (I-043).
    pub model_choice: ModelChoice,
    /// The open `/models` pane.
    pub model_picker: Option<ModelPicker>,
    /// The open `/btw` panel (I-094 S3); Esc closes it.
    pub side_panel: Option<SidePanel>,
    /// The open `/login` or `/logout` pane (I-082 S8b).
    pub login_pane: Option<LoginPane>,
    /// The conversation's unattended mode as this tab last knew it: chosen
    /// with `/unattended` or read from the daemon. `None`: unknown here, so
    /// the daemon's stored choice or its default applies.
    pub unattended: Option<koteli_protocol::UnattendedMode>,
    /// A mode `/unattended` chose, sent with the next turn.
    pub unattended_next: Option<koteli_protocol::UnattendedMode>,
    /// The skill `/<name>` ran, sent with the next turn (I-095 S3).
    pub skill_next: Option<String>,
    /// The user was told this tab's window is too small for automatic
    /// compaction to help; told once, not before every turn.
    unhelpful_auto_compaction_reported: bool,
    last_seen_token_usage: u64,
    session_synced_len: usize,
    session_synced_token_usage: u64,
    session_synced_telemetry: Option<LlmCallTelemetry>,
    pending_response_footer: Option<PendingResponseFooter>,
    turn_footers: Vec<TurnFooterAnchor>,
    pending_turn_footers: Vec<PendingTurnFooter>,
    /// Durations of tool calls finished since the last turn footer, keyed by call id.
    turn_tool_durations_ms: BTreeMap<String, u64>,
    pending_retry_turn: Option<Vec<ChatMessage>>,
    pending_retry_allowed: bool,
    retry_turn_synced: bool,
    pub(crate) remote_observation: bool,
    pub(crate) live_observation_suppressed_until: Option<Instant>,
    pub(crate) live_observation_stopped: bool,
    /// Completed daemon turns of this process, oldest first, bounded.
    pub(crate) undoable_turns: Vec<UndoableTurn>,
    /// The agent of this chat's session the pane shows in the transcript's
    /// place, chosen from the agent tabs above the composer; `None` shows
    /// the chat. Never stored: a reopened chat starts on its transcript.
    pub viewed_agent: Option<AgentView>,
    /// Live changes since the last frame, which the pane shows with short
    /// motions; never filled from a stored session.
    pub moments: Moments,
    /// How the last turn ended, until the tab is seen: its tab shows a mark
    /// so a turn that ended out of sight is not missed.
    pub unseen_turn: Option<TurnMark>,
}

pub(crate) struct AgentTurnResult {
    pub(crate) messages: Vec<ChatMessage>,
    pub(crate) failed_turn: Option<FailedTurn>,
    /// The daemon session that ran the turn, which `/undo` names it by;
    /// `None` for a turn run in process.
    pub(crate) session_id: Option<String>,
}

/// A completed daemon turn `/undo` can ask the daemon to take back.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct UndoableTurn {
    pub(crate) session_id: String,
    /// Index in `messages` of the user request the turn answered. Several
    /// daemon sessions can answer one request (automatic continuations).
    pub(crate) prompt_index: usize,
}

/// The turn `/undo` takes back.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct UndoPlan {
    pub(crate) prompt_index: usize,
    /// Daemon sessions that answered it, newest first; empty when this
    /// process did not run it.
    pub(crate) session_ids: Vec<String>,
    /// The request before it, with where it stands.
    pub(crate) previous: Option<(usize, String)>,
    /// How many messages the tab holds.
    pub(crate) messages: usize,
}

impl UndoPlan {
    /// The runs among `turns`, which the daemon names for a conversation of
    /// `stored` messages, that answered the request, newest first.
    ///
    /// WHY none when the lengths differ: the daemon then holds a turn this
    /// tab does not show, or the other way round, and the files of a turn
    /// the user does not see must not be taken back. A stopped turn that
    /// kept nothing is the exception: only the tab holds its prompt.
    pub(crate) fn runs_among(
        &self,
        turns: &[koteli_protocol::SessionTurn],
        stored: u64,
    ) -> Vec<String> {
        let index = |at: u64| usize::try_from(at).unwrap_or(usize::MAX);
        let kept_nothing = index(stored) <= self.prompt_index
            && turns.last().is_some_and(|turn| turn.start == stored);
        if index(stored) != self.messages && !kept_nothing {
            return Vec::new();
        }
        let previous = self.previous.as_ref().map(|(at, _)| *at);
        turns
            .iter()
            .rev()
            .take_while(|turn| previous.is_none_or(|previous| index(turn.start) > previous))
            .map(|turn| turn.run_id.clone())
            .collect()
    }
}

/// In-memory form of one turn-end footer awaiting session sync.
/// `after_local_count` is `messages.len()` at the moment the turn completed.
#[derive(Debug, Clone)]
pub struct PendingTurnFooter {
    pub after_local_count: usize,
    pub agent: String,
    pub model: String,
    pub elapsed: String,
    pub status: Option<String>,
    pub log: Vec<StoredTurnLogEntry>,
    pub tool_durations_ms: BTreeMap<String, u64>,
}

impl PendingTurnFooter {
    #[cfg(test)]
    pub fn footer_text(&self) -> String {
        format_turn_footer(
            &self.agent,
            &self.model,
            &self.elapsed,
            self.status.as_deref(),
        )
    }
}

/// One rendered turn-end footer, anchored to the message count it follows.
///
/// Entries are a projection of `messages`; anchors are what let every
/// transcript rebuild (live attach, compaction) put each footer back after
/// its own turn instead of stacking them at the bottom or drifting them by
/// entry counts (live entries do not match rebuilt ones after tool turns).
/// Anchors past `messages.len()` follow an unsent retry prompt, which
/// renders after history until it joins it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct TurnFooterAnchor {
    pub(crate) after_message_count: usize,
    pub(crate) text: String,
    /// Work log rendered before the footer (see [`StoredTurnFooter::log`]).
    ///
    /// [`StoredTurnFooter::log`]: crate::session::StoredTurnFooter::log
    pub(crate) log: Vec<StoredTurnLogEntry>,
    /// Tool call durations of the turn (see [`StoredTurnFooter::tool_durations_ms`]).
    ///
    /// [`StoredTurnFooter::tool_durations_ms`]: crate::session::StoredTurnFooter::tool_durations_ms
    pub(crate) tool_durations_ms: BTreeMap<String, u64>,
}

/// Queued `pending_input` standing in for "/retry": it carries no prompt
/// text of its own (the worker resumes from `failed_turn`), so title and
/// prompt derivations must ignore it.
pub(crate) const RETRY_QUEUED_INPUT: &str = "retry";

/// Footer status of a turn stopped on purpose, by this or another client.
pub(crate) const INTERRUPTED_STATUS: &str = "interrupted";

/// Whether a failure text reports a client stop rather than a provider
/// failure: the daemon cancelled the running session ("chat session
/// interrupted") or refused the tool loop's next continuation after a
/// cancel landed between sessions ("conversation interrupted").
pub(crate) fn is_interruption_message(text: &str) -> bool {
    text.contains("chat session interrupted") || text.contains("conversation interrupted")
}

/// Footer status for a failed turn: stops render the same canonical
/// `interrupted` marker as a local interrupt, so grouping stays stable.
pub(crate) fn turn_failure_status(error: &str) -> String {
    if is_interruption_message(error) {
        INTERRUPTED_STATUS.to_string()
    } else {
        format!("error: {error}")
    }
}

pub(crate) use crate::session::format_turn_footer;

/// Whether a footer rendered by [`format_turn_footer`] carries a status
/// (interrupted/error) rather than marking a completed turn.
pub(crate) fn turn_footer_has_status(text: &str) -> bool {
    text.splitn(4, '|').count() == 4
}

/// Whether `prepared` already closes `messages`.
/// Full equality: same role, content, tool intent, reasoning and trust.
/// A subset check (role+content only) aliases distinct turns and drops the
/// resend; a full check fails closed to a harmless duplicate instead.
pub(crate) fn message_tail_matches(messages: &[ChatMessage], prepared: &[ChatMessage]) -> bool {
    !prepared.is_empty()
        && prepared.len() <= messages.len()
        && messages[messages.len() - prepared.len()..]
            .iter()
            .zip(prepared.iter())
            .all(|(message, prepared)| message == prepared)
}

/// What automatic compaction does before a queued turn.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum AutoCompaction {
    /// Below the threshold, or automatic compaction is off.
    NotDue,
    /// Due, but only the latest turn exists and it is kept whole.
    NothingToCut,
    /// Due, but no compaction gets the request below the threshold.
    Unhelpful { fixed_tokens: u64, window: u64 },
    /// Compact, keeping the messages from `split` on.
    Compact { split: usize },
}

#[derive(Debug, Clone)]
pub(crate) struct PendingResponseFooter {
    pub(crate) agent: String,
    pub(crate) model: String,
    pub(crate) elapsed: String,
    pub(crate) status: Option<String>,
}

impl ChatModel {
    /// Tokens the next request would hold, as nearly as this client can
    /// tell: it grows with each model call of the running turn.
    pub fn estimated_context_tokens(&self) -> u64 {
        let turn = self.turn_context_tokens.unwrap_or_default();
        if self.messages.is_empty() {
            return turn;
        }
        let stored = self
            .estimated_context_tokens_cache
            .get()
            .unwrap_or_else(|| {
                let tokens = self.request_tokens(&self.messages);
                self.estimated_context_tokens_cache.set(Some(tokens));
                tokens
            });
        stored.max(turn)
    }

    /// Tokens of a request holding `messages`, measured by the last one the
    /// daemon sent for this chat; before that, from the prompt and tools this
    /// client knows.
    fn request_tokens(&self, messages: &[ChatMessage]) -> u64 {
        use koteli_core::model::context::estimate_request_tokens;
        match self.sent_request {
            Some(sent) => {
                let messages = estimate_request_tokens(None, messages, &[])
                    .saturating_sub(estimate_request_tokens(None, &[], &[]));
                sent.to_counted(sent.fixed().saturating_add(messages))
            }
            None => {
                estimate_request_tokens(Some(&self.config.system_prompt), messages, &self.tool_defs)
            }
        }
    }

    /// What `total` tokens leave for history, in the estimate compaction
    /// cuts by.
    fn history_budget(&self, total: u64) -> u64 {
        match self.sent_request {
            Some(sent) => sent.to_estimated(total).saturating_sub(sent.fixed()),
            None => total.saturating_sub(self.fixed_request_tokens()),
        }
    }

    /// Learn from a model call of this chat how large its requests are.
    fn note_sent_request(&mut self, telemetry: &LlmCallTelemetry) {
        if let Some(sent) = context_size::SentRequest::of(telemetry) {
            self.sent_request = Some(sent);
            self.invalidate_context_token_estimate();
        }
    }

    fn invalidate_context_token_estimate(&self) {
        self.estimated_context_tokens_cache.set(None);
    }

    pub fn projected_context_tokens_for(&self, turn: &[ChatMessage]) -> u64 {
        let mut messages = self.messages.clone();
        messages.extend_from_slice(turn);
        self.request_tokens(&messages)
    }

    pub fn compaction_message_target(&self) -> Option<u64> {
        Some(self.history_budget(self.context_window? / 2))
    }

    pub fn should_auto_compact_turn(&self, turn: &[ChatMessage]) -> bool {
        let Some(window) = self.context_window else {
            return false;
        };
        self.effective_auto_compact()
            && self.projected_context_tokens_for(turn).saturating_mul(100)
                >= window.saturating_mul(self.effective_auto_compact_threshold() as u64)
    }

    /// The request's fixed part: system prompt and tool definitions.
    fn fixed_request_tokens(&self) -> u64 {
        self.request_tokens(&[])
    }

    fn auto_compaction_trigger(&self, window: u64) -> u64 {
        window.saturating_mul(self.effective_auto_compact_threshold() as u64) / 100
    }

    /// The history budget an automatic compaction cuts down to.
    ///
    /// WHY half the trigger: the manual target (half the window) sits just
    /// under the lowest threshold (51%), so compacting to it put the next
    /// request straight back over the trigger and compaction ran before every
    /// turn. Half the trigger leaves as much room to grow as was freed.
    pub fn auto_compaction_message_target(&self) -> Option<u64> {
        let window = self.context_window?;
        let summary = koteli_application::compaction::summary_output_limit(Some(window));
        Some(
            self.history_budget((self.auto_compaction_trigger(window) / 2).saturating_sub(summary)),
        )
    }

    /// What automatic compaction should do before `turn` is sent.
    pub fn auto_compaction_for(&self, turn: &[ChatMessage]) -> AutoCompaction {
        let Some(window) = self.context_window else {
            return AutoCompaction::NotDue;
        };
        if !self.should_auto_compact_turn(turn) {
            return AutoCompaction::NotDue;
        }
        let user_turns = self
            .messages
            .iter()
            .filter(|message| message.is_direct_user_request())
            .count();
        // WHY: a compaction keeps the latest turn whole, so it needs an
        // earlier one to cut; early in a conversation that is normal.
        if user_turns < 2 {
            return AutoCompaction::NothingToCut;
        }
        let unhelpful = AutoCompaction::Unhelpful {
            fixed_tokens: self.fixed_request_tokens(),
            window,
        };
        let Some(split) = koteli_application::compaction::whole_turn_split(
            &self.messages,
            self.auto_compaction_message_target(),
        ) else {
            // History already fits the budget, so the fixed part and the
            // queued turn alone are what exceed the trigger.
            return unhelpful;
        };
        let counted = |messages: &[ChatMessage]| {
            let tokens = koteli_application::compaction::estimate_messages_tokens(messages);
            self.sent_request
                .map_or(tokens, |sent| sent.to_counted(tokens))
        };
        let removed = counted(&self.messages[..split]);
        let summary =
            koteli_application::compaction::summary_output_limit(Some(window)).min(removed);
        let mut kept = self.messages[split..].to_vec();
        kept.extend_from_slice(turn);
        let after = self.request_tokens(&kept).saturating_add(summary);
        // WHY room for one more turn: a compaction landing just under the
        // trigger would be due again as soon as the answer arrives.
        let next_turn = counted(turn);
        if after.saturating_add(next_turn) >= self.auto_compaction_trigger(window) {
            unhelpful
        } else {
            AutoCompaction::Compact { split }
        }
    }

    /// Tell the user, once per tab, that automatic compaction cannot help.
    pub fn warn_unhelpful_auto_compaction(&mut self, fixed_tokens: u64, window: u64) {
        if std::mem::replace(&mut self.unhelpful_auto_compaction_reported, true) {
            return;
        }
        self.notify_warn(format!(
            "Automatic compaction is off for this window: the system prompt and tools take \
             ~{fixed_tokens} of {window} tokens, so compacting history cannot get below the \
             threshold. Use a larger context window or a higher /compact auto threshold."
        ));
    }

    pub fn fit_prepared_turn(&self, turn: &mut PreparedChatTurn) {
        let Some(window) = self.context_window else {
            return;
        };
        while self
            .projected_context_tokens_for(&turn.messages)
            .saturating_mul(100)
            >= window.saturating_mul(95)
            && turn.downgrade_largest_attachment()
        {}
    }

    pub fn last_cache_percent(&self) -> Option<u8> {
        let usage = &self.last_telemetry.as_ref()?.usage;
        let input = usage.input_tokens?;
        let cached = usage.cached_input_tokens?;
        (input > 0).then(|| cached.saturating_mul(100).saturating_div(input).min(100) as u8)
    }

    /// A tab whose turns run the core agent in this process.
    #[cfg(test)]
    pub fn new(
        backend: Arc<dyn koteli_core::chat::ChatBackend>,
        tools: impl Into<koteli_core::tool::AgentToolRuntime>,
        config: ChatConfig,
    ) -> Self {
        let tools = tools.into();
        let tool_defs = tools.iter().map(|tool| tool.def()).collect();
        Self::with_launcher(
            Arc::new(InProcessTurns::new(backend, tools)),
            tool_defs,
            config,
        )
    }

    pub(crate) fn with_launcher(
        launcher: Arc<dyn TurnLauncher>,
        tool_defs: Vec<ToolDef>,
        config: ChatConfig,
    ) -> Self {
        let (_tx, rx) = mpsc::channel(CHAT_EVENT_CHANNEL_CAPACITY);
        let (_done_tx, done_rx) = tokio::sync::oneshot::channel::<AgentTurnResult>();

        let mut chat = Self {
            input: String::new(),
            cursor: 0,
            entries: Vec::new(),
            notifications: Vec::new(),
            scroll: 0,
            auto_scroll: true,
            agent_busy: false,
            details_expanded: false,

            thinking_anim: None,
            slash_selection: 0,
            input_mentions: Vec::new(),
            mention_candidates: Vec::new(),
            mention_matches: Vec::new(),
            mention_selection: 0,
            mention_trigger: None,
            show_help: false,
            help_scroll: 0,
            show_about: false,
            show_agent_picker: false,
            current_agent: AgentType::Auto,
            agent_picker_selection: 0,
            show_theme_picker: false,
            theme_picker_selection: 0,
            theme_picker_items: Vec::new(),
            theme_picker_original: None,
            theme_picker_preview_at: None,
            show_session_picker: false,
            session_picker_split: false,
            session_picker_selection: 0,
            session_search: String::new(),
            session_rename: None,
            pending_session_delete: None,
            max_scroll: 0,
            viewport_rows: 0,
            messages: Vec::new(),
            conversation_id: None,
            estimated_context_tokens_cache: Cell::new(None),
            sent_request: None,
            turn_context_tokens: None,
            model_name: String::new(),
            project_root: std::env::current_dir().unwrap_or_default(),
            launcher,
            tool_defs,
            context_window: config.context_window,
            config,
            input_history: Vec::new(),
            kill_buffer: String::new(),
            history_search: None,
            history_index: None,
            history_saved_input: String::new(),
            last_key_time: None,
            event_rx: rx,
            result_rx: done_rx,
            pending_input: None,
            queued: std::collections::VecDeque::new(),
            steer_replies: Vec::new(),
            compacting: None,
            pending_turn: None,
            failed_turn: None,
            active_failed_turn: None,
            active_turn_had_tool: false,
            active_run: StartedRun::default(),
            thinking_started_at: None,
            retry_status: None,
            stream_attempt_entry_start: None,
            thought_started_at: None,
            interrupt_arm_at: None,
            task_handle: None,
            last_separator_date: None,
            last_separator_text: None,
            prompt_times: Vec::new(),
            pending_confirmation: None,
            interactive_call_id: None,
            interactive_buffer: String::new(),
            interactive_masked: false,
            token_usage: 0,
            last_telemetry: None,
            last_chat_manifest: None,
            auto_compact_override: None,
            model_choice: ModelChoice::default(),
            model_picker: None,
            side_panel: None,
            login_pane: None,
            unattended: None,
            unattended_next: None,
            skill_next: None,
            unhelpful_auto_compaction_reported: false,
            last_seen_token_usage: 0,
            session_synced_len: 0,
            session_synced_token_usage: 0,
            session_synced_telemetry: None,
            pending_response_footer: None,
            turn_footers: Vec::new(),
            pending_turn_footers: Vec::new(),
            turn_tool_durations_ms: BTreeMap::new(),
            pending_retry_turn: None,
            pending_retry_allowed: true,
            retry_turn_synced: true,
            remote_observation: false,
            live_observation_suppressed_until: None,
            undoable_turns: Vec::new(),
            live_observation_stopped: false,
            viewed_agent: None,
            moments: Moments::default(),
            unseen_turn: None,
        };
        chat.notify_info("koteli chat - type a message and press Enter");
        chat
    }

    pub fn blank_with_current_defaults(&self, notice: impl Into<String>) -> Self {
        let mut chat = Self::with_launcher(
            self.launcher.clone(),
            self.tool_defs.clone(),
            self.config.clone(),
        );
        chat.current_agent = self.current_agent;
        chat.model_name = self.model_name.clone();
        chat.project_root = self.project_root.clone();
        chat.details_expanded = self.details_expanded;
        chat.notifications.clear();
        chat.notify_info(notice);
        chat.mark_session_messages_synced();
        chat.mark_session_token_synced();
        chat
    }

    pub(crate) fn bind_conversation(&mut self, session_id: Option<uuid::Uuid>) {
        self.conversation_id = session_id.map(|id| id.to_string());
    }

    /// A sender into this chat's events, in place of its turn's, so a view
    /// test draws what the model made of them.
    #[cfg(test)]
    pub(crate) fn test_events(&mut self) -> mpsc::Sender<ChatEvent> {
        let (sender, receiver) = mpsc::channel(64);
        self.event_rx = receiver;
        sender
    }

    #[cfg(test)]
    pub(crate) fn bound_conversation_id(&self) -> Option<&str> {
        self.conversation_id.as_deref()
    }

    pub(crate) fn conversation_id(&self) -> Option<&str> {
        self.conversation_id.as_deref()
    }

    /// Shows agent `id` in the transcript's place, or the chat for `None`.
    /// Choosing the agent already shown keeps where it was scrolled to and
    /// the folds opened in it.
    pub fn view_agent(&mut self, id: Option<&str>) {
        match id {
            Some(id) if self.viewed_agent.as_ref().is_some_and(|view| view.id == id) => {}
            Some(id) => {
                // WHY the chat's launcher: the agent's transcript only
                // draws rows; nothing types into it, so it never launches.
                let transcript =
                    Self::with_launcher(self.launcher.clone(), Vec::new(), self.config.clone());
                self.viewed_agent = Some(AgentView::new(id, transcript));
            }
            None => self.viewed_agent = None,
        }
    }

    /// The transcript on screen: the shown agent's when `agent_shown` (the
    /// last frame drew it), else the chat's own.
    pub fn shown_transcript(&self, agent_shown: bool) -> &ChatModel {
        match &self.viewed_agent {
            Some(view) if agent_shown => &view.transcript,
            _ => self,
        }
    }

    /// [`Self::shown_transcript`], to change.
    pub fn shown_transcript_mut(&mut self, agent_shown: bool) -> &mut ChatModel {
        // WHY decided first: a borrow returned from one branch while the
        // other falls back to `self` is beyond the borrow checker.
        if !agent_shown || self.viewed_agent.is_none() {
            return self;
        }
        match self.viewed_agent.as_mut() {
            Some(view) => &mut view.transcript,
            None => unreachable!("an agent is shown"),
        }
    }

    pub fn toggle_details(&mut self, entry_idx: usize) -> bool {
        let Some(entry) = self.entries.get_mut(entry_idx) else {
            return false;
        };
        let thought =
            matches!(entry.kind, ChatEntryKind::Thought { .. }) && !entry.text.trim().is_empty();
        let expanded = if thought {
            let ChatEntryKind::Thought { expanded, .. } = &mut entry.kind else {
                unreachable!();
            };
            expanded
        } else {
            match &mut entry.action {
                Some(ToolActionState::Running {
                    output, expanded, ..
                }) => {
                    if output.is_empty() {
                        return false;
                    }
                    expanded
                }
                Some(ToolActionState::Finished {
                    output, expanded, ..
                }) => {
                    if output.is_empty() {
                        return false;
                    }
                    expanded
                }
                _ => return false,
            }
        };

        *expanded = !*expanded;
        true
    }

    pub fn toggle_all_details(&mut self) -> bool {
        let mut any_collapsed = false;
        let mut any_expanded = false;
        for entry in &self.entries {
            if let Some(expanded) = entry_details_expanded(entry) {
                any_collapsed |= !expanded;
                any_expanded |= expanded;
            }
        }
        // Keep the familiar target: expand everything if anything is folded,
        // collapse everything once it all is open. With nothing to inspect,
        // flip the stored preference so the next entry follows it.
        let expand = if any_collapsed {
            true
        } else if any_expanded {
            false
        } else {
            !self.details_expanded
        };
        let mut changed = self.details_expanded != expand;
        self.details_expanded = expand;
        for entry in &mut self.entries {
            let Some(expanded) = entry_details_expanded_mut(entry) else {
                continue;
            };
            if *expanded != expand {
                *expanded = expand;
                changed = true;
            }
        }
        changed
    }
}

/// The expand state `/details` controls for one entry, or `None` when the
/// entry has no detail state to toggle (an empty thought).
fn entry_details_expanded(entry: &ChatEntry) -> Option<bool> {
    let has_text = !entry.text.trim().is_empty();
    if let ChatEntryKind::Thought { expanded, .. } = &entry.kind {
        return has_text.then_some(*expanded);
    }
    // A running call may not have output yet; its expanded flag still has to
    // follow `/details` so the first output arrives expanded or folded.
    match &entry.action {
        Some(ToolActionState::Running { expanded, .. })
        | Some(ToolActionState::Finished { expanded, .. }) => Some(*expanded),
        _ => None,
    }
}

fn entry_details_expanded_mut(entry: &mut ChatEntry) -> Option<&mut bool> {
    let has_text = !entry.text.trim().is_empty();
    if let ChatEntryKind::Thought { expanded, .. } = &mut entry.kind {
        return has_text.then_some(expanded);
    }
    match &mut entry.action {
        Some(ToolActionState::Running { expanded, .. })
        | Some(ToolActionState::Finished { expanded, .. }) => Some(expanded),
        _ => None,
    }
}

impl Drop for ChatModel {
    fn drop(&mut self) {
        if let Some(handle) = self.task_handle.take() {
            handle.abort();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use async_trait::async_trait;
    use koteli_core::chat::ChatBackend;
    use koteli_core::chat::ChatResponse;
    use koteli_core::tool::{ChatRole, ToolCall, ToolDef};
    use std::time::Duration;

    use super::notifications::MAX_CHAT_NOTIFICATIONS;

    pub(super) struct NoopBackend;

    /// A chat with no backend behind it, for model tests.
    pub(super) fn test_chat() -> ChatModel {
        ChatModel::new(Arc::new(NoopBackend), Vec::new(), ChatConfig::default())
    }

    #[async_trait]
    impl ChatBackend for NoopBackend {
        async fn chat(
            &self,
            _messages: &[ChatMessage],
            _system_prompt: Option<&str>,
            _tools: &[ToolDef],
        ) -> Result<ChatResponse, koteli_core::chat::ChatFailure> {
            Ok(ChatResponse {
                content: "ok".into(),
                reasoning: String::new(),
                reasoning_signature: None,
                provider_state: None,
                tool_calls: Vec::new(),
                token_usage: 0,
                telemetry: None,
            })
        }
    }

    #[tokio::test]
    async fn dropping_chat_model_aborts_its_active_turn() {
        let mut chat = ChatModel::new(Arc::new(NoopBackend), Vec::new(), ChatConfig::default());
        let handle = tokio::spawn(std::future::pending::<()>());
        let abort_handle = handle.abort_handle();
        chat.task_handle = Some(handle);

        drop(chat);
        tokio::task::yield_now().await;

        assert!(abort_handle.is_finished());
    }

    #[test]
    fn agent_type_next_in_rotation_follows_picker_order() {
        assert_eq!(AgentType::Auto.next_in_rotation(), AgentType::Build);
        assert_eq!(AgentType::Build.next_in_rotation(), AgentType::Plan);
        assert_eq!(AgentType::Plan.next_in_rotation(), AgentType::Ask);
        assert_eq!(AgentType::Ask.next_in_rotation(), AgentType::Refactor);
        assert_eq!(AgentType::Refactor.next_in_rotation(), AgentType::Auto);
    }

    #[test]
    fn auto_is_the_daemons_auto_profile_and_writes_nothing_itself() {
        assert_eq!(AgentType::list()[0], AgentType::Auto);
        assert_eq!(AgentType::Auto.profile_name(), koteli_protocol::AUTO_AGENT);
        assert_eq!(
            AgentType::from_profile(koteli_protocol::AUTO_AGENT),
            Some(AgentType::Auto)
        );
        assert!(!AgentType::Auto.allows_write());
    }

    #[test]
    fn switch_agent_preserves_history_token_state_and_notifies() {
        let backend = Arc::new(NoopBackend);
        let config = ChatConfig {
            context_window: Some(123),
            system_prompt: "old".into(),
            ..Default::default()
        };
        let mut chat = ChatModel::new(backend.clone(), Vec::new(), config);
        chat.current_agent = AgentType::Plan;
        chat.messages.push(ChatMessage::user("keep me"));
        chat.input_history.push("keep me".into());
        chat.token_usage = 42;
        chat.context_window = Some(999);
        chat.mark_session_messages_synced();
        chat.mark_session_token_synced();

        chat.current_agent = AgentType::Build;
        chat.switch_agent(
            Arc::new(InProcessTurns::new(backend, Vec::new())),
            Vec::new(),
            ChatConfig {
                context_window: Some(321),
                system_prompt: "new".into(),
                ..Default::default()
            },
            "test-model".into(),
        );

        assert_eq!(chat.messages.len(), 1);
        assert_eq!(chat.messages[0].content, "keep me");
        assert_eq!(chat.input_history, vec!["keep me"]);
        assert_eq!(chat.token_usage, 42);
        assert_eq!(chat.context_window, Some(321));
        assert!(
            chat.notifications
                .last()
                .unwrap()
                .text
                .contains("Switched to Build agent")
        );
        assert!(chat.entries.iter().all(|entry| {
            matches!(
                entry.kind,
                ChatEntryKind::UserMessage
                    | ChatEntryKind::AssistantToken
                    | ChatEntryKind::Thought { .. }
                    | ChatEntryKind::ToolCall
                    | ChatEntryKind::ToolSuccess
                    | ChatEntryKind::ToolError
                    | ChatEntryKind::ResponseFooter
                    | ChatEntryKind::Separator
            )
        }));
    }

    #[test]
    fn new_session_creates_notification_without_transcript_entry() {
        let backend = Arc::new(NoopBackend);
        let mut chat = ChatModel::new(backend, Vec::new(), ChatConfig::default());
        chat.entries.push(ChatEntry {
            kind: ChatEntryKind::UserMessage,
            text: "old message".into(),
            action: None,
        });

        chat.start_new_session();

        assert!(chat.entries.is_empty());
        assert!(
            chat.notifications
                .last()
                .unwrap()
                .text
                .contains("Started a new conversation")
        );
    }

    #[test]
    fn notifications_expire_after_computed_lifetime() {
        let backend = Arc::new(NoopBackend);
        let mut chat = ChatModel::new(backend, Vec::new(), ChatConfig::default());
        chat.notifications.clear();

        let now = Instant::now();
        chat.notify_at("short", now);
        let notice = chat.notifications.first().unwrap();
        let expires_at = notice.expires_at;
        assert_eq!(
            expires_at.duration_since(now),
            ChatModel::notification_duration_for_text("short")
        );

        chat.prune_expired_notifications_at(expires_at - Duration::from_millis(1));
        assert_eq!(chat.notifications.len(), 1);
        chat.prune_expired_notifications_at(expires_at);
        assert!(chat.notifications.is_empty());
    }

    #[test]
    fn notifications_retain_latest_few_active_items() {
        let backend = Arc::new(NoopBackend);
        let mut chat = ChatModel::new(backend, Vec::new(), ChatConfig::default());
        chat.notifications.clear();
        let now = Instant::now();

        for idx in 0..(MAX_CHAT_NOTIFICATIONS + 2) {
            chat.notify_at(format!("notice {idx}"), now);
        }

        assert_eq!(chat.notifications.len(), MAX_CHAT_NOTIFICATIONS);
        let texts: Vec<_> = chat
            .notifications
            .iter()
            .map(|notice| notice.text.as_str())
            .collect();
        assert_eq!(texts, vec!["notice 2", "notice 3", "notice 4", "notice 5"]);
    }

    #[test]
    fn persisted_compaction_replaces_old_messages_without_resetting_spend() {
        let backend = Arc::new(NoopBackend);
        let mut chat = ChatModel::new(backend, Vec::new(), ChatConfig::default());
        chat.messages = vec![
            ChatMessage::user("u1"),
            ChatMessage::assistant("a1"),
            ChatMessage::user("u2"),
            ChatMessage::assistant("a2"),
            ChatMessage::user("u3"),
            ChatMessage::assistant("a3"),
        ];
        chat.token_usage = 88;

        chat.apply_persisted_compaction(
            "summary".into(),
            vec![ChatMessage::user("u3"), ChatMessage::assistant("a3")],
        );

        assert_eq!(chat.messages.len(), 3);
        assert_eq!(chat.messages[0].role, ChatRole::Assistant);
        assert_eq!(chat.messages[0].content, "summary");
        assert_eq!(chat.messages[1].content, "u3");
        assert_eq!(chat.messages[2].content, "a3");
        assert_eq!(chat.token_usage, 88);
    }

    #[test]
    fn auto_compaction_requires_a_known_window_and_honors_session_override() {
        let backend = Arc::new(NoopBackend);
        let mut chat = ChatModel::new(
            backend,
            Vec::new(),
            ChatConfig {
                context_window: Some(100),
                auto_compact_threshold: 80,
                system_prompt: "short".into(),
                ..ChatConfig::default()
            },
        );
        let turn = [ChatMessage::user("x".repeat(400))];
        assert!(chat.should_auto_compact_turn(&turn));

        chat.auto_compact_override = Some(crate::session::AutoCompactOverride {
            enabled: false,
            threshold: 80,
        });
        assert!(!chat.should_auto_compact_turn(&turn));

        chat.auto_compact_override = None;
        chat.context_window = None;
        assert!(!chat.should_auto_compact_turn(&turn));
    }

    /// A chat with `turns` whole turns of `turn_chars` characters on each
    /// side, a system prompt of `prompt_chars`, and automatic compaction at
    /// `threshold`% of `window`.
    fn chat_with_history(
        window: u64,
        threshold: u8,
        prompt_chars: usize,
        turns: usize,
        turn_chars: usize,
    ) -> ChatModel {
        let mut chat = ChatModel::new(
            Arc::new(NoopBackend),
            Vec::new(),
            ChatConfig {
                context_window: Some(window),
                auto_compact: true,
                auto_compact_threshold: threshold,
                system_prompt: "s".repeat(prompt_chars),
                ..ChatConfig::default()
            },
        );
        chat.messages = (0..turns)
            .flat_map(|turn| {
                [
                    ChatMessage::user(format!("{turn}{}", "u".repeat(turn_chars))),
                    ChatMessage::assistant(format!("{turn}{}", "a".repeat(turn_chars))),
                ]
            })
            .collect();
        chat
    }

    #[test]
    fn an_automatic_compaction_is_not_due_again_on_the_next_turn() {
        // WHY 51%: the lowest threshold sits just above the manual target of
        // half the window, the case where compaction used to repeat before
        // every turn.
        let mut chat = chat_with_history(4_000, 51, 20, 20, 200);
        let turn = [ChatMessage::user("q".repeat(200))];

        let AutoCompaction::Compact { split } = chat.auto_compaction_for(&turn) else {
            panic!("{:?}", chat.auto_compaction_for(&turn));
        };
        assert!(chat.messages[split].is_direct_user_request());

        // A summary as large as its budget, then the queued turn's answer.
        let summary_budget = koteli_application::compaction::summary_output_limit(Some(4_000));
        let kept = chat.messages[split..].to_vec();
        chat.apply_persisted_compaction("s".repeat(summary_budget as usize * 4), kept);
        chat.messages.push(turn[0].clone());
        chat.messages.push(ChatMessage::assistant("a".repeat(200)));

        let next = [ChatMessage::user("r".repeat(200))];
        assert_eq!(chat.auto_compaction_for(&next), AutoCompaction::NotDue);
    }

    /// T-513: the meter counted the prompt and tools this client knows, not
    /// those the daemon sends, and stood still while a turn ran.
    #[test]
    fn the_context_size_follows_what_the_daemon_really_sent() {
        let mut chat = chat_with_history(4_000, 51, 20, 4, 200);
        let turn = [ChatMessage::user("q")];
        let own = chat.estimated_context_tokens();
        assert_eq!(chat.auto_compaction_for(&turn), AutoCompaction::NotDue);
        let manual = chat.compaction_message_target().unwrap();

        // The request really had 1,200 more tokens of prompt and tools, and
        // the provider counts a tenth more than koteli estimates.
        let estimated = own + 1_200;
        let component = koteli_shared::context::ContextComponent {
            source_label: "system_prompt".into(),
            role: "system".into(),
            trust: koteli_shared::context::ContextTrust::SystemInstruction,
            bytes: 0,
            estimated_tokens: chat.fixed_request_tokens() + 1_200,
            digest: String::new(),
        };
        let telemetry = LlmCallTelemetry {
            manifest: ContextManifest {
                purpose: "chat".into(),
                estimated_input_tokens: estimated,
                components: vec![component],
                ..ContextManifest::default()
            },
            usage: koteli_shared::context::LlmUsage {
                status: koteli_shared::context::LlmUsageStatus::Exact,
                input_tokens: Some(estimated * 11 / 10),
                output_tokens: Some(700),
                total_tokens: Some(estimated * 11 / 10 + 700),
                ..Default::default()
            },
        };
        chat.agent_busy = true;
        let (events, event_rx) = mpsc::channel(4);
        chat.event_rx = event_rx;
        events
            .try_send(ChatEvent::LlmCallCompleted(telemetry))
            .unwrap();
        chat.poll_events();

        let near = |got: u64, want: u64| {
            assert!(got.abs_diff(want) <= 5, "{got} is not about {want}");
        };
        // The running turn's answer is not in `messages` yet.
        near(chat.estimated_context_tokens(), estimated * 11 / 10 + 700);
        chat.interrupt();
        near(chat.estimated_context_tokens(), estimated * 11 / 10);
        assert!(matches!(
            chat.auto_compaction_for(&turn),
            AutoCompaction::Compact { .. } | AutoCompaction::Unhelpful { .. }
        ));
        assert!(chat.compaction_message_target().unwrap() < manual - 1_000);

        chat.start_new_session();
        assert_eq!(chat.estimated_context_tokens(), 0);
        assert_eq!(chat.sent_request, None);
    }

    #[test]
    fn automatic_compaction_that_cannot_get_below_its_trigger_is_skipped() {
        // WHY: the fixed request (system prompt and tools) takes most of the
        // window, so cutting history never gets the next request below 51%;
        // compacting anyway would repeat before every turn.
        let chat = chat_with_history(1_000, 51, 1_600, 2, 200);
        let turn = [ChatMessage::user("q".repeat(200))];

        assert!(chat.should_auto_compact_turn(&turn));
        assert!(matches!(
            chat.auto_compaction_for(&turn),
            AutoCompaction::Unhelpful { window: 1_000, .. }
        ));
    }

    #[test]
    fn automatic_compaction_waits_until_a_whole_turn_can_be_cut() {
        let chat = chat_with_history(1_000, 51, 20, 1, 1_200);
        let turn = [ChatMessage::user("q".repeat(200))];

        assert!(chat.should_auto_compact_turn(&turn));
        assert_eq!(
            chat.auto_compaction_for(&turn),
            AutoCompaction::NothingToCut
        );
    }

    #[test]
    fn automatic_compaction_is_not_due_below_its_trigger() {
        let chat = chat_with_history(10_000, 80, 20, 2, 200);
        let turn = [ChatMessage::user("q")];

        assert_eq!(chat.auto_compaction_for(&turn), AutoCompaction::NotDue);
    }

    #[test]
    fn an_unhelpful_automatic_compaction_is_reported_once() {
        let mut chat = chat_with_history(1_000, 51, 1_600, 2, 200);

        chat.warn_unhelpful_auto_compaction(420, 1_000);
        chat.warn_unhelpful_auto_compaction(420, 1_000);

        let warnings = chat
            .notifications
            .iter()
            .filter(|notice| notice.text.contains("Automatic compaction is off"))
            .count();
        assert_eq!(warnings, 1);
    }

    #[test]
    fn blank_chat_has_no_used_context_tokens() {
        let chat = ChatModel::new(
            Arc::new(NoopBackend),
            Vec::new(),
            ChatConfig {
                system_prompt: "fixed prompt overhead".into(),
                ..ChatConfig::default()
            },
        );

        assert_eq!(chat.estimated_context_tokens(), 0);
    }

    #[test]
    fn context_token_estimate_cache_tracks_context_changes() {
        let backend = Arc::new(NoopBackend);
        let mut chat = ChatModel::new(backend.clone(), Vec::new(), ChatConfig::default());

        chat.messages.push(ChatMessage::user("short"));
        chat.invalidate_context_token_estimate();
        let first = chat.estimated_context_tokens();
        assert_eq!(chat.estimated_context_tokens_cache.get(), Some(first));

        chat.messages
            .push(ChatMessage::user("a much longer second message".repeat(20)));
        chat.invalidate_context_token_estimate();
        assert_eq!(chat.estimated_context_tokens_cache.get(), None);
        assert!(chat.estimated_context_tokens() > first);

        chat.switch_agent(
            Arc::new(InProcessTurns::new(backend, Vec::new())),
            Vec::new(),
            ChatConfig {
                system_prompt: "changed system prompt".repeat(20),
                ..ChatConfig::default()
            },
            "test-model".into(),
        );
        assert_eq!(chat.estimated_context_tokens_cache.get(), None);

        chat.start_new_session();
        assert_eq!(chat.estimated_context_tokens_cache.get(), None);
        assert_eq!(chat.estimated_context_tokens(), 0);
    }

    #[test]
    fn a_running_tool_with_live_output_can_be_expanded() {
        let backend = Arc::new(NoopBackend);
        let mut chat = ChatModel::new(backend, Vec::new(), ChatConfig::default());
        let running = |output: &str| ChatEntry {
            kind: ChatEntryKind::ToolCall,
            text: r#"[bash] {"command":"make"}"#.into(),
            action: Some(ToolActionState::Running {
                id: "call-1".into(),
                started_at: std::time::Instant::now(),
                animation: crate::model::thinking::ThinkingAnimation::new(
                    crate::model::thinking::ThinkingPattern::Spinner,
                ),
                output: output.into(),
                total_lines: 3,
                expanded: false,
                interactive: false,
                waited: std::time::Duration::ZERO,
                waiting_since: None,
            }),
        };

        chat.entries = vec![running("")];
        assert!(!chat.toggle_details(0), "nothing to expand yet");

        chat.entries = vec![running("one\ntwo\nthree\n")];
        assert!(chat.toggle_details(0));
        assert!(matches!(
            chat.entries[0].action,
            Some(ToolActionState::Running { expanded: true, .. })
        ));
        assert!(chat.toggle_all_details());
        assert!(matches!(
            chat.entries[0].action,
            Some(ToolActionState::Running {
                expanded: false,
                ..
            })
        ));
    }

    #[test]
    fn detail_toggles_cover_thoughts_and_tools() {
        let backend = Arc::new(NoopBackend);
        let mut chat = ChatModel::new(backend, Vec::new(), ChatConfig::default());
        let entry = |id: u64| ChatEntry {
            kind: ChatEntryKind::ToolCall,
            text: format!(r#"[search_files] {{"pattern":"{id}"}}"#),
            action: Some(ToolActionState::Finished {
                duration: None,
                succeeded: true,
                output: (1..=13)
                    .map(|line| format!("file-{id}-{line}"))
                    .collect::<Vec<_>>()
                    .join("\n"),
                expanded: false,
            }),
        };
        chat.entries = vec![
            entry(1),
            entry(2),
            ChatEntry {
                kind: ChatEntryKind::Thought {
                    duration: None,
                    expanded: false,
                },
                text: "checking".into(),
                action: None,
            },
        ];

        assert!(chat.toggle_details(0));
        assert!(matches!(
            chat.entries[0].action,
            Some(ToolActionState::Finished { expanded: true, .. })
        ));
        assert!(chat.toggle_all_details());
        assert!(chat.entries[..2].iter().all(|entry| matches!(
            entry.action,
            Some(ToolActionState::Finished { expanded: true, .. })
        )));
        assert!(matches!(
            chat.entries[2].kind,
            ChatEntryKind::Thought { expanded: true, .. }
        ));
        assert!(chat.toggle_all_details());
        assert!(chat.entries[..2].iter().all(|entry| matches!(
            entry.action,
            Some(ToolActionState::Finished {
                expanded: false,
                ..
            })
        )));
        assert!(matches!(
            chat.entries[2].kind,
            ChatEntryKind::Thought {
                expanded: false,
                ..
            }
        ));
    }

    #[test]
    fn details_with_no_entries_becomes_the_default_for_the_next_chat() {
        let backend = Arc::new(NoopBackend);
        let mut chat = ChatModel::new(backend, Vec::new(), ChatConfig::default());

        assert!(!chat.details_expanded);
        assert!(chat.toggle_all_details(), "the preference must still flip");
        assert!(chat.details_expanded);
        assert!(chat.toggle_all_details());
        assert!(!chat.details_expanded);

        assert!(chat.toggle_all_details());
        let blank = chat.blank_with_current_defaults("another tab");
        assert!(
            blank.details_expanded,
            "a new tab keeps the tab's verbose choice"
        );
    }

    #[test]
    fn footer_status_is_flattened_to_one_field() {
        let text = format_turn_footer(
            "Ask",
            "qwen-3",
            "2s",
            Some("error: provider said\n  {\"detail\": \"a|b\"}"),
        );
        assert_eq!(
            text,
            "Ask|qwen-3|2s|error: provider said {\"detail\": \"a/b\"}"
        );
        assert!(turn_footer_has_status(&text));
        assert_eq!(text.matches('|').count(), 3);
        assert_eq!(
            format_turn_footer("Ask", "m", "1s", Some(" \n ")),
            "Ask|m|1s"
        );
    }

    #[test]
    fn client_stops_map_to_the_canonical_interrupted_status() {
        assert_eq!(
            turn_failure_status("chat session interrupted"),
            "interrupted"
        );
        assert_eq!(
            turn_failure_status("conversation interrupted"),
            "interrupted"
        );
        assert_eq!(turn_failure_status("boom"), "error: boom");
    }

    #[test]
    fn message_tail_matches_requires_same_tool_intent() {
        use serde_json::json;

        let tool_call = |id: &str| ToolCall {
            id: id.into(),
            name: "read_file".into(),
            args: json!({"path": "src/lib.rs"}),
        };

        // Identical text but different tool calls must NOT match.
        let with_tools = ChatMessage::assistant_with_tool_calls("checking", vec![tool_call("a")]);
        let with_other_tools =
            ChatMessage::assistant_with_tool_calls("checking", vec![tool_call("b")]);
        let history = vec![with_tools];
        let prepared = vec![with_other_tools];
        assert!(!message_tail_matches(&history, &prepared));

        // Same tool_call_id on Tool-role messages is required.
        let history = vec![ChatMessage::tool("call-1", "ok")];
        let prepared = vec![ChatMessage::tool("call-2", "ok")];
        assert!(!message_tail_matches(&history, &prepared));

        // Exact intent still matches.
        let history = vec![
            ChatMessage::user("hi"),
            ChatMessage::assistant_with_tool_calls("checking", vec![tool_call("a")]),
        ];
        let prepared = vec![ChatMessage::assistant_with_tool_calls(
            "checking",
            vec![tool_call("a")],
        )];
        assert!(message_tail_matches(&history, &prepared));
    }
}
