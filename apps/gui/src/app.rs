use std::cell::Cell;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;

use gpui::*;
use koteli_protocol::ChatConfirmationAction;
use koteli_shared::id::{AgentId, TaskId};
use tokio::sync::{mpsc, watch};
use tracing::error;

use crate::input::{TextInput, TextInputEvent};
use koteli_gui::gateway::{
    AGENT_EVENT_CAPACITY, ClientDaemonGateway, DaemonGateway, EVENT_FORWARD_CAPACITY, GatewayEvent,
    GraphHistory, daemon_answered, forward_events,
};
use koteli_gui::model::{
    Action, CommandSuggestion, ConnectionTarget, DaemonModel, Effect, GuiModel, Nav, ThreadId,
    is_slash_input, parse_slash_command, reduce, step_command_selection,
};

actions!(
    koteli,
    [
        NewThread,
        ShowTasks,
        FocusComposer,
        PreviousConversation,
        NextConversation,
        OpenGraph,
        Refresh,
        Answer1,
        Answer2,
        Answer3,
        Answer4,
    ]
);

actions!(
    agent_graph,
    [
        NextCard,
        PreviousCard,
        OpenCard,
        CloseCard,
        MoveCardLeft,
        MoveCardRight,
        MoveCardUp,
        MoveCardDown,
        MoveCardFarLeft,
        MoveCardFarRight,
        MoveCardFarUp,
        MoveCardFarDown,
        ToggleCard,
        Interrupt,
        TakeControl,
        Release,
        Approve,
        Deny,
    ]
);

/// While the graph canvas has focus.
pub(crate) const CANVAS_CONTEXT: &str = "AgentCanvas";
/// Anywhere in the graph view, the pane's composer included.
pub(crate) const GRAPH_CONTEXT: &str = "AgentGraph";

/// Register the window-wide shortcuts.
pub fn bind_keys(cx: &mut gpui::App) {
    let canvas = Some(CANVAS_CONTEXT);
    let graph = Some(GRAPH_CONTEXT);
    cx.bind_keys([
        KeyBinding::new("secondary-n", NewThread, None),
        KeyBinding::new("secondary-t", ShowTasks, None),
        KeyBinding::new("secondary-l", FocusComposer, None),
        // WHY these keys: every view stays reachable without a mouse (I-049
        // G7); `Ctrl+G` is the TUI's graph key, and `Alt` leaves the
        // composer's own Up/Down to its command list.
        KeyBinding::new("alt-up", PreviousConversation, None),
        KeyBinding::new("alt-down", NextConversation, None),
        KeyBinding::new("secondary-g", OpenGraph, None),
        KeyBinding::new("secondary-r", Refresh, None),
        KeyBinding::new("alt-1", Answer1, None),
        KeyBinding::new("alt-2", Answer2, None),
        KeyBinding::new("alt-3", Answer3, None),
        KeyBinding::new("alt-4", Answer4, None),
        KeyBinding::new("tab", NextCard, canvas),
        KeyBinding::new("shift-tab", PreviousCard, canvas),
        KeyBinding::new("enter", OpenCard, canvas),
        KeyBinding::new("escape", CloseCard, canvas),
        KeyBinding::new("left", MoveCardLeft, canvas),
        KeyBinding::new("right", MoveCardRight, canvas),
        KeyBinding::new("up", MoveCardUp, canvas),
        KeyBinding::new("down", MoveCardDown, canvas),
        KeyBinding::new("shift-left", MoveCardFarLeft, canvas),
        KeyBinding::new("shift-right", MoveCardFarRight, canvas),
        KeyBinding::new("shift-up", MoveCardFarUp, canvas),
        KeyBinding::new("shift-down", MoveCardFarDown, canvas),
        KeyBinding::new("z", ToggleCard, canvas),
        // The TUI's steering keys; they also work while typing to a worker.
        KeyBinding::new("alt-i", Interrupt, graph),
        KeyBinding::new("alt-c", TakeControl, graph),
        KeyBinding::new("alt-r", Release, graph),
        KeyBinding::new("alt-a", Approve, graph),
        KeyBinding::new("alt-d", Deny, graph),
    ]);
}

/// How close to the bottom the transcript must be to keep following output.
const FOLLOW_THRESHOLD: Pixels = px(96.);
/// Agent histories waiting for the event relay; one pane opens at a time.
const HISTORY_REQUEST_CAPACITY: usize = 4;

pub struct App {
    pub model: GuiModel,
    gateway: Option<Arc<dyn DaemonGateway>>,
    /// The remote daemon `--daemon` or `KOTELI_DAEMON` named (ADR-0016);
    /// connecting and retrying go to it instead of discovery.
    remote: Option<String>,
    /// Agents whose histories the event relay should load, in line with
    /// the events it relays.
    history_requests: Option<mpsc::Sender<AgentId>>,
    connection_cancel: Option<watch::Sender<()>>,
    connection_generation: u64,
    pub(crate) focus_handle: FocusHandle,
    pub(crate) composer: Entity<TextInput>,
    /// Command and profile rows the composer currently lists, in order.
    pub(crate) command_suggestions: Vec<CommandSuggestion>,
    /// The highlighted row in `command_suggestions`.
    pub(crate) command_selection: usize,
    pub(crate) manual_port: Entity<TextInput>,
    pub(crate) manual_path: Entity<TextInput>,
    pub(crate) transcript_scroll: ScrollHandle,
    /// Where the graph canvas was last painted, so pointer positions in the
    /// window become canvas coordinates.
    pub(crate) graph_bounds: Rc<Cell<Option<Bounds<Pixels>>>>,
    /// The graph canvas, which takes the card keys.
    pub(crate) graph_focus: FocusHandle,
    /// What the user writes to the worker whose pane is open.
    pub(crate) steer_input: Entity<TextInput>,
    _subscriptions: Vec<Subscription>,
}

impl App {
    pub fn new(show_terminal: bool, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let composer =
            cx.new(|cx| TextInput::new(cx, "Ask koteli to build, fix, or explain…", true));
        let manual_port = cx.new(|cx| TextInput::new(cx, "42137", false));
        let manual_path = cx.new(|cx| TextInput::new(cx, ".koteli/daemon.json", false));
        let steer_input = cx.new(|cx| TextInput::new(cx, "Ask this worker…", true));

        let subscriptions = vec![
            cx.subscribe_in(
                &composer,
                window,
                |this, _, event, window, cx| match event {
                    TextInputEvent::Submit => this.send_prompt(window, cx),
                    TextInputEvent::Cancel => this.cancel_composer(cx),
                    TextInputEvent::FocusNext => {}
                    TextInputEvent::ListUp => this.move_command_selection(false, cx),
                    TextInputEvent::ListDown => this.move_command_selection(true, cx),
                    TextInputEvent::AcceptCompletion => this.accept_command_completion(window, cx),
                    TextInputEvent::Changed => this.refresh_command_state(cx),
                },
            ),
            cx.subscribe_in(
                &manual_port,
                window,
                |this, _, event, window, cx| match event {
                    TextInputEvent::Submit => this.connect_manual(cx),
                    TextInputEvent::Cancel => this.close_manual_dialog(cx),
                    TextInputEvent::FocusNext => this.manual_path.focus_handle(cx).focus(window),
                    TextInputEvent::ListUp
                    | TextInputEvent::ListDown
                    | TextInputEvent::AcceptCompletion
                    | TextInputEvent::Changed => {}
                },
            ),
            cx.subscribe_in(
                &manual_path,
                window,
                |this, _, event, window, cx| match event {
                    TextInputEvent::Submit => this.connect_manual(cx),
                    TextInputEvent::Cancel => this.close_manual_dialog(cx),
                    TextInputEvent::FocusNext => this.manual_port.focus_handle(cx).focus(window),
                    TextInputEvent::ListUp
                    | TextInputEvent::ListDown
                    | TextInputEvent::AcceptCompletion
                    | TextInputEvent::Changed => {}
                },
            ),
            cx.subscribe_in(
                &steer_input,
                window,
                |this, _, event, window, cx| match event {
                    TextInputEvent::Submit => this.ask_worker(window, cx),
                    TextInputEvent::Cancel | TextInputEvent::FocusNext => {
                        this.graph_focus.focus(window)
                    }
                    TextInputEvent::ListUp
                    | TextInputEvent::ListDown
                    | TextInputEvent::AcceptCompletion
                    | TextInputEvent::Changed => {}
                },
            ),
        ];

        composer.focus_handle(cx).focus(window);
        Self {
            model: GuiModel::new(show_terminal),
            gateway: None,
            history_requests: None,
            connection_cancel: None,
            connection_generation: 0,
            focus_handle: cx.focus_handle(),
            composer,
            command_suggestions: Vec::new(),
            command_selection: 0,
            manual_port,
            manual_path,
            transcript_scroll: ScrollHandle::new(),
            graph_bounds: Rc::new(Cell::new(None)),
            graph_focus: cx.focus_handle(),
            steer_input,
            remote: None,
            _subscriptions: subscriptions,
        }
    }

    /// Send every connection to the remote daemon `name`.
    pub fn use_remote(&mut self, name: Option<String>) {
        self.remote = name;
    }

    /// Connect to the remote daemon [`Self::use_remote`] named, or discover
    /// one from the working directory.
    pub fn connect(&mut self, cx: &mut Context<Self>) {
        let target = match self.remote.clone() {
            Some(name) => ConnectionTarget::Remote(name),
            None => ConnectionTarget::DiscoverFrom(
                std::env::current_dir().unwrap_or_else(|_| PathBuf::from(".")),
            ),
        };
        self.dispatch(Action::RequestConnect(target), cx);
    }

    pub fn open_manual_dialog(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.dispatch(Action::OpenManualDialog, cx);
        self.manual_port.focus_handle(cx).focus(window);
    }

    pub fn close_manual_dialog(&mut self, cx: &mut Context<Self>) {
        self.dispatch(Action::CloseManualDialog, cx);
    }

    pub fn connect_manual(&mut self, cx: &mut Context<Self>) {
        let port = self.manual_port.read(cx).text().to_string();
        let path = self.manual_path.read(cx).text().to_string();
        self.dispatch(Action::RequestManualConnect { port, path }, cx);
    }

    pub fn cancel_task(&mut self, task_id: TaskId, cx: &mut Context<Self>) {
        self.dispatch(Action::RequestCancel(task_id), cx);
    }

    pub fn retry_task(&mut self, task_id: TaskId, cx: &mut Context<Self>) {
        self.dispatch(Action::RequestRetry(task_id), cx);
    }

    pub fn refresh_tasks(&mut self, cx: &mut Context<Self>) {
        self.dispatch(Action::RequestRefresh, cx);
    }

    pub fn navigate_to(&mut self, target: Nav, window: &mut Window, cx: &mut Context<Self>) {
        let focus = match &target {
            Nav::Chat(_) => Some(self.composer.focus_handle(cx)),
            Nav::Graph(_) => Some(self.graph_focus.clone()),
            Nav::TaskList | Nav::TaskDetail(_) => None,
        };
        let entering_thread = matches!(&target, Nav::Chat(_)) && target != self.model.nav;
        self.dispatch(Action::Navigate(target), cx);
        if entering_thread {
            self.transcript_scroll.scroll_to_bottom();
        }
        match focus {
            Some(handle) => handle.focus(window),
            None => self.focus_handle.focus(window),
        }
    }

    pub fn send_prompt(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let text = self.composer.read(cx).text().to_string();
        if text.trim().is_empty() {
            return;
        }
        if parse_slash_command(&text).is_some() {
            let previous = self.model.nav.clone();
            self.dispatch(Action::RunCommand { input: text }, cx);
            self.composer.update(cx, |composer, cx| composer.clear(cx));
            self.refresh_command_state(cx);
            if self.model.nav != previous {
                if matches!(self.model.nav, Nav::Chat(_)) {
                    self.transcript_scroll.scroll_to_bottom();
                }
                self.focus_current_view(window, cx);
            } else {
                self.composer.focus_handle(cx).focus(window);
            }
            return;
        }
        let new_thread_id = self.fresh_thread_id();
        if self.dispatch(
            Action::SendPrompt {
                text,
                new_thread_id,
            },
            cx,
        ) {
            self.composer.update(cx, |composer, cx| composer.clear(cx));
            self.refresh_command_state(cx);
            self.transcript_scroll.scroll_to_bottom();
        }
        self.composer.focus_handle(cx).focus(window);
    }

    /// Put a suggested command in the composer and keep typing there.
    pub(crate) fn complete_command(
        &mut self,
        input: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.composer
            .update(cx, |composer, cx| composer.set_text(input, cx));
        self.refresh_command_state(cx);
        self.composer.focus_handle(cx).focus(window);
    }

    /// Rebuild the composer's suggestion list and point it at the first row.
    fn refresh_command_state(&mut self, cx: &mut Context<Self>) {
        let suggestions = self
            .model
            .command_suggestions(self.composer.read(cx).text());
        let list_active = !suggestions.is_empty();
        self.command_suggestions = suggestions;
        self.command_selection = 0;
        self.composer.update(cx, |composer, cx| {
            composer.set_list_navigation(list_active, cx)
        });
        cx.notify();
    }

    /// Move the highlighted command row, wrapping at both ends.
    fn move_command_selection(&mut self, forward: bool, cx: &mut Context<Self>) {
        if self.command_suggestions.is_empty() {
            return;
        }
        self.command_selection = step_command_selection(
            self.command_selection,
            self.command_suggestions.len(),
            forward,
        );
        cx.notify();
    }

    /// Put the highlighted command row in the composer.
    fn accept_command_completion(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(suggestion) = self
            .command_suggestions
            .get(self.command_selection)
            .cloned()
        else {
            return;
        };
        self.complete_command(suggestion.input, window, cx);
    }

    /// Escape trims a slash command first, as in the TUI; otherwise it stops
    /// the running turn.
    fn cancel_composer(&mut self, cx: &mut Context<Self>) {
        let text = self.composer.read(cx).text().to_string();
        if !is_slash_input(&text) {
            self.stop_turn(cx);
            return;
        }
        if text.trim().len() > 1 {
            self.composer
                .update(cx, |composer, cx| composer.set_text("/", cx));
        } else {
            self.composer.update(cx, |composer, cx| composer.clear(cx));
        }
        self.refresh_command_state(cx);
    }

    /// Focus the view the current navigation shows.
    fn focus_current_view(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match &self.model.nav {
            Nav::Chat(_) => self.composer.focus_handle(cx).focus(window),
            Nav::Graph(_) => self.graph_focus.focus(window),
            Nav::TaskList | Nav::TaskDetail(_) => self.focus_handle.focus(window),
        }
    }

    pub fn stop_turn(&mut self, cx: &mut Context<Self>) {
        self.dispatch(Action::StopTurn, cx);
    }

    pub fn retry_turn(&mut self, cx: &mut Context<Self>) {
        self.dispatch(Action::RetryTurn, cx);
    }

    pub fn answer_confirmation(
        &mut self,
        confirmation_id: String,
        action: ChatConfirmationAction,
        cx: &mut Context<Self>,
    ) {
        self.dispatch(
            Action::AnswerConfirm {
                confirmation_id,
                action,
            },
            cx,
        );
    }

    pub fn toggle_item(&mut self, index: usize, cx: &mut Context<Self>) {
        self.dispatch(Action::ToggleItem(index), cx);
    }

    pub fn copy_text(&mut self, text: String, cx: &mut Context<Self>) {
        cx.write_to_clipboard(ClipboardItem::new_string(text));
    }

    pub(crate) fn on_new_thread(
        &mut self,
        _: &NewThread,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.navigate_to(Nav::Chat(None), window, cx);
    }

    pub(crate) fn on_show_tasks(
        &mut self,
        _: &ShowTasks,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.navigate_to(Nav::TaskList, window, cx);
    }

    pub(crate) fn on_previous_conversation(
        &mut self,
        _: &PreviousConversation,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(id) = self.model.adjacent_conversation(-1) {
            self.navigate_to(Nav::Chat(Some(id)), window, cx);
        }
    }

    pub(crate) fn on_next_conversation(
        &mut self,
        _: &NextConversation,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(id) = self.model.adjacent_conversation(1) {
            self.navigate_to(Nav::Chat(Some(id)), window, cx);
        }
    }

    pub(crate) fn on_open_graph(
        &mut self,
        _: &OpenGraph,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let target = self.model.graph_target();
        self.navigate_to(target, window, cx);
    }

    pub(crate) fn on_refresh(&mut self, _: &Refresh, _: &mut Window, cx: &mut Context<Self>) {
        self.refresh_tasks(cx);
    }

    fn answer_prompt(&mut self, index: usize, cx: &mut Context<Self>) {
        if let Some(action) = self.model.prompt_answer_action(index) {
            self.dispatch(action, cx);
        }
    }

    pub(crate) fn on_answer1(&mut self, _: &Answer1, _: &mut Window, cx: &mut Context<Self>) {
        self.answer_prompt(0, cx);
    }

    pub(crate) fn on_answer2(&mut self, _: &Answer2, _: &mut Window, cx: &mut Context<Self>) {
        self.answer_prompt(1, cx);
    }

    pub(crate) fn on_answer3(&mut self, _: &Answer3, _: &mut Window, cx: &mut Context<Self>) {
        self.answer_prompt(2, cx);
    }

    pub(crate) fn on_answer4(&mut self, _: &Answer4, _: &mut Window, cx: &mut Context<Self>) {
        self.answer_prompt(3, cx);
    }

    pub(crate) fn on_focus_composer(
        &mut self,
        _: &FocusComposer,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !matches!(self.model.nav, Nav::Chat(_)) {
            let target = self.model.composer_target();
            self.navigate_to(target, window, cx);
        } else {
            self.composer.focus_handle(cx).focus(window);
        }
    }

    /// A conversation id no other client uses.
    ///
    /// WHY a UUID: the daemon names a delegated task's session by its
    /// conversation id, and a graph view names a session by UUID.
    fn fresh_thread_id(&mut self) -> ThreadId {
        uuid::Uuid::now_v7().to_string()
    }

    /// A window position in graph canvas coordinates.
    pub(crate) fn canvas_point(&self, position: Point<Pixels>) -> Option<(f32, f32)> {
        let bounds = self.graph_bounds.get()?;
        Some((
            f32::from(position.x - bounds.origin.x),
            f32::from(position.y - bounds.origin.y),
        ))
    }

    /// Whether the transcript shows its newest output.
    fn following_transcript(&self) -> bool {
        let offset = self.transcript_scroll.offset().y;
        let max = self.transcript_scroll.max_offset().height;
        max + offset < FOLLOW_THRESHOLD
    }

    /// Reduce `action` and run its effects; `true` when it produced any.
    pub(crate) fn dispatch(&mut self, action: Action, cx: &mut Context<Self>) -> bool {
        let disconnected = matches!(
            action,
            Action::ConnectionFailed { .. } | Action::EventStreamClosed(_)
        );
        let follow = match &action {
            Action::AgentEvent { thread_id, .. } | Action::TurnFinished { thread_id, .. } => {
                self.model.nav == Nav::Chat(Some(thread_id.clone())) && self.following_transcript()
            }
            _ => false,
        };
        let pane = self.model.graph_pane.clone();
        let profiles_changed = matches!(&action, Action::Connected { .. });
        let effects = reduce(&mut self.model, action);
        // WHY: a draft is for the worker it was written to.
        if self.model.graph_pane != pane {
            self.steer_input.update(cx, |input, cx| input.clear(cx));
        }
        if disconnected {
            self.gateway = None;
            self.history_requests = None;
            self.connection_cancel = None;
        }
        if follow {
            self.transcript_scroll.scroll_to_bottom();
        }
        let produced = !effects.is_empty();
        for effect in effects {
            self.execute(effect, cx);
        }
        // A newly connected daemon can name profiles the composer suggests.
        if profiles_changed {
            self.refresh_command_state(cx);
        }
        cx.notify();
        produced
    }

    fn execute(&mut self, effect: Effect, cx: &mut Context<Self>) {
        if let Effect::Connect(target) = effect {
            self.start_connection(target, cx);
            return;
        }
        let Some(gateway) = self.gateway.clone() else {
            self.dispatch(lost_connection(effect), cx);
            return;
        };
        match effect {
            Effect::Connect(_) => {}
            Effect::RefreshTasks => {
                cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
                    let result = gateway
                        .list_tasks()
                        .await
                        .map_err(|error| error.to_string());
                    let _ = this.update(cx, |this, cx| {
                        this.dispatch(Action::TasksLoaded(result), cx);
                    });
                })
                .detach();
            }
            Effect::CancelTask(task_id) => {
                cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
                    let result = gateway
                        .cancel_task(&task_id)
                        .await
                        .map_err(|error| error.to_string());
                    let _ = this.update(cx, |this, cx| {
                        this.dispatch(Action::CancelFinished(result), cx);
                    });
                })
                .detach();
            }
            Effect::RetryTask(task_id) => {
                cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
                    let result = gateway
                        .retry_task(&task_id)
                        .await
                        .map_err(|error| error.to_string());
                    let _ = this.update(cx, |this, cx| {
                        this.dispatch(Action::RetryFinished(result), cx);
                    });
                })
                .detach();
            }
            Effect::StartAgentTurn { thread_id, params } => {
                cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
                    run_agent_turn(gateway, thread_id, TurnStart::Import(*params), this, cx).await;
                })
                .detach();
            }
            Effect::SendToConversation { thread_id, params } => {
                cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
                    run_agent_turn(gateway, thread_id, TurnStart::Send(*params), this, cx).await;
                })
                .detach();
            }
            Effect::FollowTurn {
                thread_id,
                session_id,
            } => {
                cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
                    // WHY from 0: the turn opens with who sent it.
                    let start = TurnStart::Follow {
                        session_id,
                        cursor: 0,
                    };
                    run_agent_turn(gateway, thread_id, start, this, cx).await;
                })
                .detach();
            }
            Effect::FollowLatest(thread_id) => {
                cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
                    let start = TurnStart::FollowLatest(thread_id.clone());
                    run_agent_turn(gateway, thread_id, start, this, cx).await;
                })
                .detach();
            }
            Effect::LoadConversations => {
                cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
                    let result = gateway
                        .list_conversations()
                        .await
                        .map_err(|error| error.to_string());
                    let _ = this.update(cx, |this, cx| {
                        this.dispatch(Action::ConversationsLoaded(result), cx);
                    });
                })
                .detach();
            }
            Effect::LoadModels => {
                cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
                    let result = gateway
                        .list_models()
                        .await
                        .map_err(|error| error.to_string());
                    let _ = this.update(cx, |this, cx| {
                        this.dispatch(Action::ModelsLoaded(result), cx);
                    });
                })
                .detach();
            }
            Effect::LoadConversation(thread_id) => {
                cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
                    let result = gateway
                        .read_conversation(&thread_id)
                        .await
                        .map(Box::new)
                        .map_err(|error| error.to_string());
                    let _ = this.update(cx, |this, cx| {
                        this.dispatch(Action::ConversationLoaded { thread_id, result }, cx);
                    });
                })
                .detach();
            }
            Effect::AnswerConfirm {
                thread_id,
                session_id,
                confirmation_id,
                action,
            } => {
                cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
                    let result = gateway
                        .answer_confirmation(&session_id, &confirmation_id, action)
                        .await
                        .map_err(|error| error.to_string());
                    let _ = this.update(cx, |this, cx| {
                        this.dispatch(
                            Action::ConfirmFinished {
                                thread_id,
                                confirmation_id,
                                result,
                            },
                            cx,
                        );
                    });
                })
                .detach();
            }
            Effect::CancelTurn { conversation_id } => {
                cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
                    let result = gateway
                        .cancel_conversation(&conversation_id)
                        .await
                        .map_err(|error| error.to_string());
                    let _ = this.update(cx, |this, cx| {
                        this.dispatch(Action::CancelTurnFinished(result), cx);
                    });
                })
                .detach();
            }
            Effect::LoadAgentHistory(agent_id) => {
                // WHY a full queue is fine: a pane opened again asks again.
                let queued = self
                    .history_requests
                    .as_ref()
                    .is_some_and(|requests| requests.try_send(agent_id).is_ok());
                if !queued {
                    self.dispatch(lost_connection(Effect::LoadAgentHistory(agent_id)), cx);
                }
            }
            Effect::SteerAgent { agent_id, steer } => {
                cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
                    let result = gateway
                        .steer_agent(&agent_id, steer)
                        .await
                        .map_err(|error| error.to_string());
                    let _ = this.update(cx, |this, cx| {
                        this.dispatch(Action::SteerFinished(result), cx);
                    });
                })
                .detach();
            }
        }
    }

    fn start_connection(&mut self, target: ConnectionTarget, cx: &mut Context<Self>) {
        if let Some(cancel) = self.connection_cancel.take() {
            let _ = cancel.send(());
        }
        self.gateway = None;
        self.history_requests = None;
        self.connection_generation = self.connection_generation.wrapping_add(1);
        let generation = self.connection_generation;
        let (cancel_tx, cancel_rx) = watch::channel(());
        self.connection_cancel = Some(cancel_tx);
        let remote = match &target {
            ConnectionTarget::Remote(name) => Some(name.clone()),
            _ => None,
        };

        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            let gateway = match ClientDaemonGateway::connect(&target).await {
                Ok(gateway) => gateway,
                Err(error) => {
                    error!("GUI daemon connect failed: {error}");
                    // WHY the shared sentence: it names the remote and says
                    // what to check, or that the daemon refused this client,
                    // as `koteli-cli` and the TUI do (I-101 M3).
                    let failed = Action::ConnectionFailed {
                        reason: error.connect_failure(remote.as_deref()),
                        answered: daemon_answered(&error),
                    };
                    let _ = this.update(cx, |this, cx| {
                        if this.connection_generation == generation {
                            this.dispatch(failed, cx);
                        }
                    });
                    return;
                }
            };
            let graph = match gateway.graph_snapshot().await {
                Ok(graph) => graph,
                Err(error) => {
                    error!("GUI graph snapshot failed: {error}");
                    let _ = this.update(cx, |this, cx| {
                        if this.connection_generation == generation {
                            this.dispatch(
                                Action::ConnectionFailed {
                                    reason: error.to_string(),
                                    answered: true,
                                },
                                cx,
                            );
                        }
                    });
                    return;
                }
            };
            // The events after the daemon's graph, or all it keeps to
            // rebuild the graph from.
            let from = graph.as_ref().map_or(0, |graph| graph.next_cursor);
            let stream = match gateway.subscribe_events(from).await {
                Ok(stream) => stream,
                Err(error) => {
                    error!("GUI event subscription failed: {error}");
                    let _ = this.update(cx, |this, cx| {
                        if this.connection_generation == generation {
                            this.dispatch(
                                Action::ConnectionFailed {
                                    reason: error.to_string(),
                                    answered: true,
                                },
                                cx,
                            );
                        }
                    });
                    return;
                }
            };
            let tasks = match gateway.list_tasks().await {
                Ok(tasks) => tasks,
                Err(error) => {
                    error!("GUI initial task refresh failed: {error}");
                    let _ = this.update(cx, |this, cx| {
                        if this.connection_generation == generation {
                            this.dispatch(
                                Action::ConnectionFailed {
                                    reason: error.to_string(),
                                    answered: true,
                                },
                                cx,
                            );
                        }
                    });
                    return;
                }
            };
            // WHY not fatal: chat still works with the default profile when a
            // daemon cannot name its profiles.
            let profiles = gateway.agent_profiles().await.map_err(|error| {
                error!("GUI agent profile refresh failed: {error}");
                error.to_string()
            });
            // WHY not fatal: without it new conversations keep the daemon's
            // own provider, as before, and the model goes unnamed.
            let status = gateway.status().await.ok().flatten();
            let default_agent = status
                .as_ref()
                .and_then(|status| status.default_agent.clone());
            let daemon_model = status
                .as_ref()
                .map_or(DaemonModel::Unknown, DaemonModel::from_status);

            let endpoint = gateway.endpoint().clone();
            let (event_tx, mut event_rx) = mpsc::channel(EVENT_FORWARD_CAPACITY);
            let (history_tx, requests) = mpsc::channel(HISTORY_REQUEST_CAPACITY);
            let history = GraphHistory {
                gateway: gateway.clone(),
                requests,
                from,
            };
            tokio::spawn(forward_events(stream, event_tx, cancel_rx, history));

            let connected = this.update(cx, |this, cx| {
                if this.connection_generation != generation {
                    return false;
                }
                this.gateway = Some(gateway);
                this.history_requests = Some(history_tx);
                let graph = graph.map(Box::new);
                this.dispatch(
                    Action::Connected {
                        endpoint,
                        tasks,
                        graph,
                        profiles,
                    },
                    cx,
                );
                this.dispatch(Action::DefaultAgentLoaded(default_agent), cx);
                this.dispatch(Action::DaemonModelLoaded(daemon_model), cx);
                true
            });
            if !matches!(connected, Ok(true)) {
                return;
            }

            while let Some(event) = event_rx.recv().await {
                let keep_running = this.update(cx, |this, cx| {
                    if this.connection_generation != generation {
                        return false;
                    }
                    match event {
                        GatewayEvent::Frame(frame) => {
                            this.dispatch(Action::EventReceived(*frame), cx);
                            true
                        }
                        GatewayEvent::AgentHistory(detail) => {
                            this.dispatch(Action::AgentHistoryLoaded(detail), cx);
                            true
                        }
                        GatewayEvent::Closed(error) => {
                            this.dispatch(Action::EventStreamClosed(error), cx);
                            false
                        }
                    }
                });
                if !matches!(keep_running, Ok(true)) {
                    break;
                }
            }
        })
        .detach();
    }
}

/// The failure an effect reports when no daemon connection is left to run it.
fn lost_connection(effect: Effect) -> Action {
    const LOST: &str = "active daemon connection was lost";
    match effect {
        Effect::CancelTask(_) => Action::CancelFinished(Err(LOST.into())),
        Effect::RetryTask(_) => Action::RetryFinished(Err(LOST.into())),
        Effect::LoadConversations => Action::ConversationsLoaded(Err(LOST.into())),
        Effect::LoadModels => Action::ModelsLoaded(Err(LOST.into())),
        Effect::LoadConversation(thread_id) => Action::ConversationLoaded {
            thread_id,
            result: Err(LOST.into()),
        },
        Effect::SendToConversation { thread_id, .. }
        | Effect::FollowTurn { thread_id, .. }
        | Effect::FollowLatest(thread_id)
        | Effect::StartAgentTurn { thread_id, .. } => Action::TurnFinished {
            thread_id,
            result: Err(LOST.into()),
        },
        Effect::AnswerConfirm {
            thread_id,
            confirmation_id,
            ..
        } => Action::ConfirmFinished {
            thread_id,
            confirmation_id,
            result: Err(LOST.into()),
        },
        Effect::CancelTurn { .. } => Action::CancelTurnFinished(Err(LOST.into())),
        Effect::SteerAgent { .. } => Action::SteerFinished(Err(LOST.into())),
        Effect::LoadAgentHistory(_) => Action::AgentHistoryLoaded(Err(LOST.into())),
        Effect::RefreshTasks | Effect::Connect(_) => {
            Action::EventStreamClosed("Active daemon connection was lost.".into())
        }
    }
}

/// How a thread's turn begins.
enum TurnStart {
    /// A new turn carrying the whole history (a thread the daemon does not
    /// keep yet).
    Import(koteli_protocol::ChatAgentStartParams),
    /// A new turn on a conversation the daemon keeps, with only its new
    /// messages (ADR-0015).
    Send(koteli_protocol::SessionSendParams),
    /// Another client's turn, already running.
    Follow { session_id: String, cursor: u64 },
    /// The conversation's newest turn, running when it was read.
    FollowLatest(ThreadId),
}

/// The session a turn runs in and where to follow it from.
async fn begin_turn(
    gateway: &Arc<dyn DaemonGateway>,
    start: TurnStart,
) -> Result<Option<(String, u64)>, String> {
    let started = match start {
        TurnStart::Import(params) => gateway
            .start_agent_turn(params)
            .await
            .map(|started| Some((started.session_id, started.next_cursor))),
        TurnStart::Send(params) => gateway
            .send_to_conversation(params)
            .await
            .map(|started| Some((started.session_id, started.next_cursor))),
        TurnStart::Follow { session_id, cursor } => return Ok(Some((session_id, cursor))),
        TurnStart::FollowLatest(conversation_id) => gateway.latest_turn(&conversation_id).await,
    };
    started.map_err(|error| error.to_string())
}

/// Start or join one agent turn and relay its steps into the model until it
/// ends.
///
/// INVARIANT: always ends with exactly one `TurnFinished` for `thread_id`, so
/// the thread never stays busy after its turn is gone.
async fn run_agent_turn(
    gateway: Arc<dyn DaemonGateway>,
    thread_id: ThreadId,
    start: TurnStart,
    this: WeakEntity<App>,
    cx: &mut AsyncApp,
) {
    let started = match begin_turn(&gateway, start).await {
        Ok(Some((session_id, next_cursor))) => koteli_protocol::ChatSessionStartResult {
            session_id,
            next_cursor,
            status: koteli_protocol::ChatSessionStatus::Running,
            joined_task: None,
        },
        // Nothing left to follow: the turn ended before it was asked for.
        Ok(None) => {
            let _ = this.update(cx, |this, cx| {
                this.dispatch(
                    Action::TurnFinished {
                        thread_id,
                        result: Ok(()),
                    },
                    cx,
                );
            });
            return;
        }
        Err(error) => {
            let _ = this.update(cx, |this, cx| {
                this.dispatch(
                    Action::TurnFinished {
                        thread_id,
                        result: Err(error),
                    },
                    cx,
                );
            });
            return;
        }
    };
    let session_id = started.session_id.clone();
    if this
        .update(cx, |this, cx| {
            this.dispatch(
                Action::TurnStarted {
                    thread_id: thread_id.clone(),
                    session_id,
                },
                cx,
            );
        })
        .is_err()
    {
        // The window is gone; the daemon finishes the turn on its own.
        return;
    }

    let (event_tx, event_rx) = mpsc::channel(AGENT_EVENT_CAPACITY);
    let follow = gateway.follow_agent_turn(started.session_id, started.next_cursor, event_tx);
    // WHY the relay owns the receiver: leaving the loop must drop it, which is
    // how the follower learns nobody listens and stops relaying.
    let relay = {
        let this = &this;
        let cx = &mut *cx;
        let thread_id = &thread_id;
        async move {
            let mut event_rx = event_rx;
            relay_events(&mut event_rx, this, thread_id, cx).await;
        }
    };
    let (result, ()) = tokio::join!(follow, relay);
    let _ = this.update(cx, |this, cx| {
        this.dispatch(
            Action::TurnFinished {
                thread_id,
                result: result.map_err(|error| error.to_string()),
            },
            cx,
        );
    });
}

async fn relay_events(
    event_rx: &mut mpsc::Receiver<koteli_protocol::ChatAgentEvent>,
    this: &WeakEntity<App>,
    thread_id: &ThreadId,
    cx: &mut AsyncApp,
) {
    while let Some(event) = event_rx.recv().await {
        let delivered = this.update(cx, |this, cx| {
            this.dispatch(
                Action::AgentEvent {
                    thread_id: thread_id.clone(),
                    event: Box::new(event),
                },
                cx,
            );
        });
        if delivered.is_err() {
            break;
        }
    }
}
