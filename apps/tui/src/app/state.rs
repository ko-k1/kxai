use std::collections::HashMap;

use chrono::{DateTime, Utc};
use koteli_shared::id::TaskId;
use ratatui::{
    layout::{Position, Rect},
    text::{Line, Span},
};
use uuid::Uuid;

use crate::daemon::{DaemonHandle, SharedDaemonEndpoint};
use crate::model::{
    ManualConnectField,
    chat::{ChatTabId, ChatWorkspace},
    tasks::TaskListModel,
};
use crate::session::SessionStore;
use crate::shell::ShellSession;
use crate::supervisor::OwnedTask;

use super::config::{
    CopyPreferences, MousePreferences, RenderPreferences, TuiPreferences, UiPreferences,
};
use super::{chat, connection};

pub struct ConnectionState {
    pub connected: bool,
    pub status_message: String,
    /// What a daemon that answered and refused this client said at the
    /// last connect, in the sentence every client shows (I-101 M3); `None`
    /// after any other outcome.
    pub refused: Option<String>,
    pub daemon: DaemonHandle,
    pub chat_daemon_endpoint: SharedDaemonEndpoint,
    pub manual_port: String,
    pub manual_path: String,
    pub manual_focus: ManualConnectField,
    /// The remote daemon `--daemon` or `KOTELI_DAEMON` named (ADR-0016);
    /// the default connection and every reconnect go to it.
    pub remote: Option<String>,
    /// The `.koteli` whose `credentials.json` `/login` writes: the user's
    /// `~/.koteli`, where the daemon reads logins (I-082 S8b). WHY none
    /// under test: a test must never write the developer's logins.
    pub login_dir: Option<std::path::PathBuf>,
    pub(super) result_rx: Option<tokio::sync::oneshot::Receiver<connection::ConnectionResult>>,
    pub(super) task: Option<OwnedTask>,
    pub(super) initial: bool,
}

impl ConnectionState {
    /// The refusal kept from the last connect as a sentence to show:
    /// capitalized and ended (I-101 M3).
    pub fn refusal_sentence(&self) -> Option<String> {
        self.refused.as_deref().map(|clause| {
            let mut letters = clause.chars();
            let first: String = letters
                .next()
                .map(char::to_uppercase)
                .into_iter()
                .flatten()
                .collect();
            format!("{first}{}.", letters.as_str())
        })
    }

    pub(super) fn disconnected() -> Self {
        Self {
            connected: false,
            status_message: format!(
                "{} — {}",
                koteli_protocol::NOT_CONNECTED,
                koteli_protocol::daemon_advice(None)
            ),
            refused: None,
            daemon: DaemonHandle::disconnected(),
            chat_daemon_endpoint: SharedDaemonEndpoint::default(),
            login_dir: if cfg!(test) {
                None
            } else {
                koteli_shared::config_dir::home()
            },
            manual_port: String::new(),
            manual_path: String::new(),
            manual_focus: ManualConnectField::Port,
            remote: None,
            result_rx: None,
            task: None,
            initial: true,
        }
    }
}

pub struct TaskWorkspaceState {
    pub list: TaskListModel,
    pub token_usage: u64,
}

impl Default for TaskWorkspaceState {
    fn default() -> Self {
        Self {
            list: TaskListModel::new(),
            token_usage: 0,
        }
    }
}

#[derive(Default)]
pub struct ChatWorkspaceState {
    pub workspace: Option<ChatWorkspace>,
    pub(super) pending_compactions: HashMap<ChatTabId, chat::PendingCompaction>,
    pub(super) pending_undos: HashMap<ChatTabId, chat::PendingUndo>,
    pub(super) pending_live_observations: HashMap<ChatTabId, chat::PendingLiveObservation>,
    pub(super) live_observation_checks: HashMap<ChatTabId, std::time::Instant>,
    /// The connection those checks share.
    pub(super) live_link: crate::daemon::LiveLink,
    /// Reads of the daemon's stored conversation in flight, by tab.
    pub(super) pending_stored_reads: HashMap<ChatTabId, chat::PendingStoredRead>,
    /// Tabs whose stored conversation was read: once per tab is enough to
    /// catch up with a turn that ran while no TUI watched it.
    pub(super) stored_conversation_checked: std::collections::HashSet<ChatTabId>,
    /// Tabs out of sight whose next queued message needs a compaction
    /// first, which starts only once the tab is shown.
    pub(super) queue_waits_for_view: std::collections::HashSet<ChatTabId>,
    /// When Ctrl+C last said that a second press leaves the TUI.
    pub(crate) leave_armed_at: Option<std::time::Instant>,
    /// What to tell the user once the terminal is restored after a quit.
    pub(super) quit_notice: Option<String>,
    /// The daemon's conversations as it last listed them (ADR-0015).
    pub(super) daemon_conversations: Vec<koteli_protocol::SessionSummary>,
    pub(super) pending_daemon_list: Option<chat::PendingDaemonList>,
    /// Name the daemon's running turns when its next list arrives.
    pub(super) tell_running: bool,
    pub(super) pending_daemon_open: Option<chat::PendingDaemonOpen>,
    /// A rename or delete the daemon applies before this TUI does.
    pub(super) pending_daemon_edit: Option<chat::PendingDaemonEdit>,
    /// A `/permissions` read or revoke in flight.
    pub(super) pending_permissions: Option<chat::PendingPermissions>,
    /// A `/memory` list or removal in flight (I-093 S3).
    pub(super) pending_memory: Option<chat::PendingMemory>,
    /// What `/memory` last listed, so `/memory remove <n>` removes the item
    /// the user saw.
    pub(super) memory_shown: Vec<koteli_protocol::TaughtItemSummary>,
    /// A `/skills` listing in flight (I-095 S3).
    pub(super) pending_skills: Option<chat::PendingSkills>,
    /// An `/mcp` listing in flight (I-096 S3).
    pub(super) pending_mcp: Option<chat::PendingMcp>,
    /// A `/plugins` listing in flight (I-097 S3).
    pub(super) pending_plugins: Option<chat::PendingPlugins>,
    /// A `/fork` the daemon is making (I-094 S2).
    pub(super) pending_fork: Option<chat::PendingFork>,
    /// Each tab's `/btw` the daemon is answering (I-094 S3).
    pub(super) pending_side: HashMap<ChatTabId, chat::PendingSide>,
    /// The daemon's model list for an open `/models` pane (I-082 S8).
    pub(super) pending_model_list: Option<chat::PendingModelList>,
    /// A login its provider's server is checking (I-105 S3).
    pub(super) pending_login: Option<chat::PendingLogin>,
}

pub struct SessionState {
    pub current_dir: String,
    pub terminal_dir: String,
    pub store: SessionStore,
    /// The branch checked out around `terminal_dir`, for the status bar.
    pub git_head: super::git_head::GitHead,
}

pub struct SessionCatalogView {
    pub sessions: Vec<SessionListItem>,
    pub current_id: Option<Uuid>,
}

pub struct SessionListItem {
    pub id: Uuid,
    pub title: String,
    pub updated_at: DateTime<Utc>,
    pub token_usage: u64,
    pub message_count: usize,
    pub agent: String,
    pub model: String,
    /// The prompt it waits on in the daemon, if any (ADR-0015).
    pub awaiting: Option<String>,
    /// Its turn is running in the daemon, as last listed.
    pub running: bool,
}

impl SessionCatalogView {
    /// The picker's catalog: the local sessions, then each conversation only
    /// the daemon has, each marked with the prompt it waits on there
    /// (ADR-0015 Decision 8). A conversation whose id is not a UUID cannot
    /// name a local session, so it is left out.
    ///
    /// WHY from borrows: it is built every frame, and merging owned sessions
    /// first cloned each one whole, its telemetry manifest included.
    pub fn build(
        local: &[crate::session::SessionInfo],
        daemon: &[koteli_protocol::SessionSummary],
        current_id: Option<Uuid>,
    ) -> Self {
        let local_ids: std::collections::HashSet<Uuid> =
            local.iter().map(|session| session.id).collect();
        let mut awaiting = HashMap::new();
        let mut running = std::collections::HashSet::new();
        let mut daemon_only = Vec::new();
        for summary in daemon {
            let Ok(id) = Uuid::parse_str(&summary.session_id) else {
                continue;
            };
            if let Some(prompt) = summary.awaiting.as_deref() {
                awaiting.insert(id, prompt);
            }
            if crate::model::chat::daemon_list::turn_runs(summary) {
                running.insert(id);
            }
            if !local_ids.contains(&id) {
                daemon_only.push((id, summary));
            }
        }
        let awaiting_on = |id: &Uuid| awaiting.get(id).map(|prompt| prompt.to_string());
        let mut sessions: Vec<SessionListItem> = local
            .iter()
            .map(|session| SessionListItem {
                id: session.id,
                title: session.title.clone(),
                updated_at: session.updated_at,
                token_usage: session.token_usage,
                message_count: session.message_count,
                agent: session.agent.clone(),
                model: session.model.clone(),
                awaiting: awaiting_on(&session.id),
                running: running.contains(&session.id),
            })
            .collect();
        sessions.extend(
            daemon_only
                .into_iter()
                .map(|(id, summary)| SessionListItem {
                    id,
                    title: summary.title.clone().unwrap_or_default(),
                    updated_at: crate::model::chat::daemon_list::summary_time(&summary.updated_at),
                    token_usage: 0,
                    message_count: usize::try_from(summary.message_count).unwrap_or(usize::MAX),
                    agent: crate::model::chat::daemon_list::DAEMON_AGENT.into(),
                    model: String::new(),
                    awaiting: awaiting_on(&id),
                    running: running.contains(&id),
                }),
        );
        Self {
            sessions,
            current_id,
        }
    }

    /// The sessions the picker lists for `search`, newest first: what it
    /// draws and what its keys move through.
    pub fn filtered(&self, search: &str) -> Vec<&SessionListItem> {
        let query = search.trim().to_ascii_lowercase();
        let mut filtered: Vec<&SessionListItem> = self
            .sessions
            .iter()
            .filter(|item| item.matches(&query))
            .collect();
        // WHY sorted up, then reversed: sessions changed at the same moment
        // list in reverse catalog order, as the picker always listed them.
        filtered.sort_by_key(|item| item.updated_at);
        filtered.reverse();
        filtered
    }

    /// The ids of [`Self::filtered`], in its order.
    pub fn filtered_ids(&self, search: &str) -> Vec<Uuid> {
        self.filtered(search)
            .into_iter()
            .map(|item| item.id)
            .collect()
    }

    pub fn find(&self, id: Uuid) -> Option<&SessionListItem> {
        self.sessions.iter().find(|item| item.id == id)
    }
}

impl SessionListItem {
    /// The title the picker shows: the session's own, or "Untitled".
    pub fn picker_title(&self) -> String {
        let title = self.title.trim();
        if title.is_empty() {
            "Untitled".to_string()
        } else {
            title.to_string()
        }
    }

    /// When the session last changed, in local time, as the picker shows it.
    pub fn updated_label(&self) -> String {
        self.updated_at
            .with_timezone(&chrono::Local)
            .format("%Y-%m-%d %H:%M")
            .to_string()
    }

    /// Whether `query`, trimmed and lower case, is in a field the picker
    /// shows.
    fn matches(&self, query: &str) -> bool {
        if query.is_empty() {
            return true;
        }
        [
            self.picker_title(),
            self.id.to_string(),
            short_session_id(self.id),
            self.agent.clone(),
            self.model.clone(),
            self.updated_label(),
        ]
        .iter()
        .any(|field| field.to_ascii_lowercase().contains(query))
    }
}

/// The first eight characters of a session id, as the picker shows it.
pub fn short_session_id(id: Uuid) -> String {
    id.to_string().chars().take(8).collect()
}

#[derive(Default)]
pub struct OverlayState {
    pub show_cache: bool,
    pub show_spend: bool,
    pub preferences_open: bool,
    pub preferences_selection: usize,
}

/// The sidebar's content and the worker that loads it.
#[derive(Default)]
pub struct SidebarState {
    pub model: crate::model::sidebar::SidebarModel,
    pub(super) service: crate::sidebar::SidebarService,
    /// Whether any chat turn ran at the last poll; a turn ending refreshes
    /// the shown lists, since it may have changed files.
    pub(super) any_turn_running: bool,
}

#[derive(Default)]
pub struct ShellWorkspaceState {
    pub sessions: HashMap<Uuid, ShellSession>,
    pub active_session: Option<Uuid>,
}

pub struct RenderState {
    pub preferences: RenderPreferences,
    pub preferences_generation: u64,
    pub thinking_wave_phase: f64,
    /// Fades outside any one chat pane: the screen's cross-fade and the
    /// preferences overlay.
    pub fades: super::fade::Fades,
    pub chat_workspace: ChatWorkspaceRenderState,
    pub chat_panes: HashMap<ChatTabId, ChatPaneRenderState>,
    pub last_shell_output_generation: u64,
    /// Sequences for the terminal itself (OSC 52), written after the next
    /// frame.
    pub terminal_writes: Vec<String>,
    /// A transcript `/export` hands to the pager; the runtime suspends the
    /// terminal for it between frames.
    pub pager: Option<PagerRequest>,
    pub mouse: MousePreferences,
    pub copy: CopyPreferences,
    pub ui: UiPreferences,
    /// Copies report back here from the clipboard worker, to the pane that
    /// asked.
    pub copy_reports: std::sync::mpsc::Receiver<crate::clipboard::CopyReport<ChatTabId>>,
    pub copy_sender: std::sync::mpsc::Sender<crate::clipboard::CopyReport<ChatTabId>>,
}

impl RenderState {
    pub(super) fn new(preferences: TuiPreferences) -> Self {
        let (copy_sender, copy_reports) = std::sync::mpsc::channel();
        Self {
            preferences: preferences.render,
            preferences_generation: 0,
            thinking_wave_phase: 0.0,
            fades: super::fade::Fades::default(),
            chat_workspace: ChatWorkspaceRenderState::default(),
            chat_panes: HashMap::new(),
            last_shell_output_generation: 0,
            terminal_writes: Vec::new(),
            pager: None,
            mouse: preferences.mouse,
            copy: preferences.copy,
            ui: preferences.ui,
            copy_reports,
            copy_sender,
        }
    }
}

impl Default for RenderState {
    fn default() -> Self {
        Self::new(TuiPreferences::default())
    }
}

#[derive(Default)]
pub struct ChatWorkspaceRenderState {
    pub hovered_tab: Option<ChatTabId>,
    pub tab_hit_areas: Vec<HitArea>,
    pub tab_close_hit_areas: Vec<HitArea>,
    pub pane_hit_areas: Vec<HitArea>,
    /// Everything below the tab bar: the panes, terminal pane, and sidebar
    /// share it, and separator drags resize within it.
    pub ide_area: Rect,
    /// The drawn split regions, for clicks, hover, and drags.
    pub ide_areas: crate::model::chat::IdeAreas,
    /// The region separator under the pointer, drawn highlighted.
    pub hovered_separator: Option<crate::model::chat::RegionSeparator>,
    /// The region separator held by the left button until release.
    pub dragging_separator: Option<crate::model::chat::RegionSeparator>,
    /// Sidebar tab labels as drawn, for clicks.
    pub sidebar_tabs: Vec<(crate::model::sidebar::SidebarTab, Rect)>,
    /// The sidebar's list or diff rows, and the first item they show.
    pub sidebar_list: Rect,
    pub sidebar_scroll: usize,
    /// The last left press on a sidebar row: when, and which item, so a
    /// second press on it counts as a double click.
    pub sidebar_last_press: Option<(std::time::Instant, usize)>,
}

impl ChatWorkspaceRenderState {
    pub fn clear(&mut self) {
        self.hovered_tab = None;
        self.tab_hit_areas.clear();
        self.tab_close_hit_areas.clear();
        self.pane_hit_areas.clear();
        self.ide_area = Rect::default();
        self.ide_areas = crate::model::chat::IdeAreas::default();
        self.hovered_separator = None;
        self.dragging_separator = None;
        self.sidebar_tabs.clear();
        self.sidebar_list = Rect::default();
    }

    /// The region separator at `pos`, if any.
    pub fn separator_at(&self, pos: Position) -> Option<crate::model::chat::RegionSeparator> {
        use crate::model::chat::RegionSeparator;
        if self
            .ide_areas
            .terminal_separator
            .is_some_and(|area| area.contains(pos))
        {
            Some(RegionSeparator::Terminal)
        } else if self
            .ide_areas
            .sidebar_separator
            .is_some_and(|area| area.contains(pos))
        {
            Some(RegionSeparator::Sidebar)
        } else {
            None
        }
    }

    pub fn tab_at(&self, pos: Position) -> Option<ChatTabId> {
        self.tab_hit_areas
            .iter()
            .find(|hit| hit.area.contains(pos))
            .map(|hit| hit.id)
    }

    pub fn pane_at(&self, pos: Position) -> Option<ChatTabId> {
        self.pane_hit_areas
            .iter()
            .find(|hit| hit.area.contains(pos))
            .map(|hit| hit.id)
    }

    pub fn focused_pane_rect(&self, tab_id: ChatTabId) -> Option<Rect> {
        self.pane_hit_areas
            .iter()
            .find(|hit| hit.id == tab_id)
            .map(|hit| hit.area)
    }

    pub fn close_tab_at(&self, workspace: &ChatWorkspace, pos: Position) -> Option<ChatTabId> {
        let tab_id = self
            .tab_close_hit_areas
            .iter()
            .find(|hit| hit.area.contains(pos))
            .map(|hit| hit.id)?;
        let tab = workspace.tab(tab_id)?;
        (tab.session_id.is_some()
            && !tab.chat.agent_busy
            && tab.chat.pending_confirmation.is_none())
        .then_some(tab_id)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HitArea {
    pub id: ChatTabId,
    pub area: Rect,
}

/// Where a scrollbar's thumb is drawn, in half rows from the top of its
/// track. WHY half rows: the thumb moves twice as finely, drawn with a half
/// block where it starts or ends inside a row.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ScrollbarThumb {
    /// Half rows from the track's top to the thumb's top.
    pub top: u32,
    /// The thumb's length in half rows; 0 while none is drawn.
    pub len: u32,
}

pub struct ChatPaneRenderState {
    pub input_width: usize,
    pub entry_caches: Vec<ChatEntryRenderCache>,
    pub help_area: Rect,
    /// The new-session page's version label, which opens the About pane.
    pub version_area: Option<Rect>,
    pub agent_picker_area: Rect,
    pub session_picker_area: Rect,
    pub scrollbar_area: Rect,
    /// Where the scrollbar's thumb was last drawn in `scrollbar_area`; empty
    /// while there is nothing to scroll.
    pub scrollbar_thumb: ScrollbarThumb,
    /// A left press landed on the scrollbar and is still held: how many half
    /// rows the pressed row's top lies below the thumb's top (-1 when the
    /// thumb starts in that row's lower half), kept while the drag follows
    /// the pointer's row wherever its column goes.
    pub scrollbar_grab: Option<i64>,
    pub detail_toggle_areas: Vec<DetailToggleHitArea>,
    pub pending_detail_viewport_adjustment: Option<usize>,
    /// WHY: When the most recent user message is scrolled fully out of view,
    /// its first line is pinned as a sticky header at the top of the transcript.
    /// These fields store the clickable hit area and the scroll target so the
    /// update layer can jump back to the message on click.
    pub sticky_user_msg_area: Option<Rect>,
    pub sticky_user_msg_scroll_target: Option<usize>,
    /// Where the last frame drew the jump-to-latest button, which shows on
    /// the transcript's bottom row while it is scrolled back from its end; a
    /// click there jumps to the end.
    pub jump_latest_area: Option<Rect>,
    /// Last known mouse position, so a hovered toggle row can be underlined.
    pub hovered_position: Option<ratatui::layout::Position>,
    /// Where the last frame's viewport sat, so heights changing above it
    /// (estimates rendered, a resize) leave the visible rows in place.
    pub scroll_anchor: Option<ScrollAnchor>,
    /// An entry in view still shows code plain past a frame's highlight
    /// budget, or the search is still building texts; the runtime keeps
    /// drawing frames until it is complete.
    pub highlight_pending: bool,
    /// Where the last frame drew the transcript, for mouse hit tests.
    pub transcript: TranscriptGeometry,
    pub selection: Option<TranscriptSelection>,
    /// The last left press in the transcript: when, where, and how many
    /// presses in a row (2 selects a word, 3 a line).
    pub last_press: Option<(std::time::Instant, ratatui::layout::Position, u8)>,
    /// The open search bar, if any (ADR-0011 decision 7).
    pub search: Option<TranscriptSearch>,
    /// The keyboard transcript mode (`Ctrl+O`), if open.
    pub transcript_mode: Option<TranscriptMode>,
    /// The one-shot motions playing over the transcript and its bars.
    pub motion: super::PaneMotion,
    /// The pane's surfaces fading in as they open and out as they close.
    pub fades: super::fade::PaneFades,
    /// The agent tabs the last frame drew on the composer's top row.
    pub agent_tabs: Vec<AgentTabHitArea>,
    /// Where the last frame drew an agent's transcript in the chat's place;
    /// `None` while the chat's own shows.
    pub agent_view_area: Option<Rect>,
    /// Whose rows `entry_caches` holds: `None` for the chat's own
    /// transcript, else the shown agent's id.
    pub entry_caches_of: Option<String>,
    /// The caches of the transcript last swapped out, and whose they are,
    /// so switching back to it does not lay its rows out again.
    pub stashed_entry_caches: (Option<String>, Vec<ChatEntryRenderCache>),
}

impl ChatPaneRenderState {
    /// Points the render state kept per transcript at the transcript
    /// `shown` (`None` for the chat's own, else an agent's id): its row
    /// caches come back from the stash, and the other's marks and anchors
    /// go, since they name rows of the transcript they were made on.
    pub fn show_transcript_of(&mut self, shown: Option<&str>) {
        if self.entry_caches_of.as_deref() == shown {
            return;
        }
        let current = (
            self.entry_caches_of.take(),
            std::mem::take(&mut self.entry_caches),
        );
        let (owner, caches) = std::mem::replace(&mut self.stashed_entry_caches, current);
        self.entry_caches = if owner.as_deref() == shown {
            caches
        } else {
            Vec::new()
        };
        self.entry_caches_of = shown.map(str::to_string);
        self.scroll_anchor = None;
        self.selection = None;
        self.search = None;
        self.transcript_mode = None;
        self.motion = super::PaneMotion::default();
        self.pending_detail_viewport_adjustment = None;
        self.detail_toggle_areas.clear();
    }
}

/// A transcript row: an entry and a row of its layout.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
pub struct TranscriptRow {
    pub entry: usize,
    pub line: usize,
}

/// The keyboard transcript mode: a row cursor the viewport follows, and the
/// row `v` started a selection on.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct TranscriptMode {
    pub cursor: TranscriptRow,
    pub mark: Option<TranscriptRow>,
    /// The cursor moved: the next frame scrolls it into view.
    pub reveal: bool,
}

/// Text for the pager, and the pane told how it went.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PagerRequest {
    pub tab: ChatTabId,
    pub text: String,
}

/// A pane's transcript search: the bar's query and the matches it finds in
/// every entry's projection, laid out or not.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TranscriptSearch {
    pub query: String,
    /// Cursor position in `query`, in bytes.
    pub cursor: usize,
    /// Matches in transcript order.
    pub matches: Vec<SearchMatch>,
    /// Index into `matches` of the current match.
    pub current: Option<usize>,
    /// The current match moved: the next frame expands its block if it is
    /// collapsed and scrolls it into view.
    pub reveal: bool,
    /// The query `matches` were found for; a different `query` re-runs them.
    pub matched_query: Option<String>,
    /// Every entry has its text; until then matches grow over frames.
    pub complete: bool,
    /// The bar was closed in transcript mode: matches stay highlighted for
    /// `n`/`N`, and keys go to the mode.
    pub parked: bool,
    /// Per entry: the search key and width its text was built for, and the
    /// text (the entry's projection with every collapsible part expanded).
    pub texts: Vec<Option<(u64, usize, String)>>,
}

/// One match: an entry and the bytes of its search text.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SearchMatch {
    pub entry: usize,
    pub range: std::ops::Range<usize>,
}

/// The transcript rows of the last frame: its area, the first row shown,
/// each entry's first row, and the widths entries were laid out at.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TranscriptGeometry {
    pub area: Rect,
    pub scroll: usize,
    pub entry_starts: Vec<usize>,
    pub avail: usize,
    pub width: u16,
}

/// A transcript selection in projection text (ADR-0011).
///
/// The selected text runs from the earlier start to the later end of the
/// two ends, so a drag in either direction covers both graphemes (or words
/// or lines) under its ends.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TranscriptSelection {
    /// Where the press was.
    pub anchor: SelectionEnd,
    /// Where the pointer is.
    pub head: SelectionEnd,
    /// The press is held.
    pub dragging: bool,
    /// The pointer moved since the press, or the press picked a word or line.
    pub extended: bool,
    /// Render keys of the anchor and head entries when they were set; the
    /// selection is dropped when either entry changes under it.
    pub keys: [Option<u64>; 2],
}

/// One end of a selection: the projection bytes under it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SelectionEnd {
    pub start: crate::render::Anchor,
    pub end: crate::render::Anchor,
}

impl TranscriptSelection {
    /// The selected text, in order: `(from, to)`.
    pub fn range(&self) -> (crate::render::Anchor, crate::render::Anchor) {
        (
            self.anchor.start.min(self.head.start),
            self.anchor.end.max(self.head.end),
        )
    }
}

/// A viewport pinned to an entry: the entry's first row sits `entry_row`
/// rows below the viewport top (negative when scrolled into it).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ScrollAnchor {
    pub entry_idx: usize,
    pub entry_row: isize,
    /// `ChatModel::scroll` when the anchor was taken; a different scroll
    /// means the user moved and the anchor no longer applies.
    pub scroll: usize,
}

impl Default for ChatPaneRenderState {
    fn default() -> Self {
        Self {
            input_width: 80,
            entry_caches: Vec::new(),
            help_area: Rect::default(),
            version_area: None,
            agent_picker_area: Rect::default(),
            session_picker_area: Rect::default(),
            scrollbar_area: Rect::default(),
            scrollbar_thumb: ScrollbarThumb::default(),
            scrollbar_grab: None,
            detail_toggle_areas: Vec::new(),
            pending_detail_viewport_adjustment: None,
            sticky_user_msg_area: None,
            sticky_user_msg_scroll_target: None,
            jump_latest_area: None,
            hovered_position: None,
            scroll_anchor: None,
            highlight_pending: false,
            transcript: TranscriptGeometry::default(),
            selection: None,
            last_press: None,
            search: None,
            transcript_mode: None,
            motion: super::PaneMotion::default(),
            fades: super::fade::PaneFades::default(),
            agent_tabs: Vec::new(),
            agent_view_area: None,
            entry_caches_of: None,
            stashed_entry_caches: (None, Vec::new()),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DetailToggleHitArea {
    pub entry_idx: usize,
    pub area: Rect,
}

/// An agent tab where the last frame drew it: the agent's node id, or
/// `None` for the chat's own tab.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AgentTabHitArea {
    pub agent: Option<String>,
    pub area: Rect,
}

#[derive(Default)]
pub struct ChatEntryRenderCache {
    pub key: Option<u64>,
    pub lines: Vec<Line<'static>>,
    pub width: u16,
    pub tool_heading: Option<ToolHeadingRenderCache>,
    /// Rows of a streaming answer's top-level blocks, reused across frames.
    /// Layouts of a streaming answer's top-level parts (ADR-0011 spike).
    pub render_parts: crate::render::MarkdownLayoutCache,
    /// Text map and style-only fill of each line in `lines` (ADR-0011).
    pub meta: Vec<crate::render::LineMeta>,
    /// The entry's Text Projection, which `meta` segments point into.
    pub projection: String,
    /// Estimated rows of an unrendered answer: its render key, width, rows.
    pub estimate: Option<(u64, u16, usize)>,
    /// Rendered past the frame's highlight budget, so some code shows plain.
    pub highlight_pending: bool,
    /// Blank rows above the entry's own first row, which set it apart from
    /// the entry before; the heading sits right below them.
    pub lead_rows: usize,
    /// Columns every row is indented by, which set a run of adjacent tool
    /// calls in from lone entries.
    pub indent: usize,
}

pub struct ToolHeadingRenderCache {
    pub content: Vec<Span<'static>>,
    /// Drawn at the heading's right edge, such as `3 matches`.
    pub status: Option<String>,
    pub line_count: usize,
}

pub fn current_task_id(mode: crate::model::Mode, tasks: &TaskListModel) -> Option<TaskId> {
    match mode {
        crate::model::Mode::TaskDetail(id) => Some(id),
        crate::model::Mode::Graph(scope) => scope.task(),
        crate::model::Mode::TaskList => tasks.selected_task().and_then(|task| task.id.parse().ok()),
        crate::model::Mode::Chat | crate::model::Mode::ManualConnect => None,
    }
}
