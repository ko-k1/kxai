use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use gpui::*;
use koteli_protocol::ChatConfirmationAction;
use koteli_shared::id::TaskId;
use tokio::sync::{mpsc, watch};
use tracing::error;

use crate::input::{TextInput, TextInputEvent};
use koteli_gui::gateway::{
    AGENT_EVENT_CAPACITY, ClientDaemonGateway, DaemonGateway, EVENT_FORWARD_CAPACITY, GatewayEvent,
    forward_events,
};
use koteli_gui::model::{Action, ConnectionTarget, Effect, GuiModel, Nav, ThreadId, reduce};

actions!(koteli, [NewThread, ShowTasks, FocusComposer]);

/// Register the window-wide shortcuts.
pub fn bind_keys(cx: &mut gpui::App) {
    cx.bind_keys([
        KeyBinding::new("secondary-n", NewThread, None),
        KeyBinding::new("secondary-t", ShowTasks, None),
        KeyBinding::new("secondary-l", FocusComposer, None),
    ]);
}

/// How close to the bottom the transcript must be to keep following output.
const FOLLOW_THRESHOLD: Pixels = px(96.);

pub struct App {
    pub model: GuiModel,
    gateway: Option<Arc<dyn DaemonGateway>>,
    connection_cancel: Option<watch::Sender<()>>,
    connection_generation: u64,
    pub(crate) focus_handle: FocusHandle,
    pub(crate) composer: Entity<TextInput>,
    pub(crate) task_description: Entity<TextInput>,
    pub(crate) task_targets: Entity<TextInput>,
    pub(crate) manual_port: Entity<TextInput>,
    pub(crate) manual_path: Entity<TextInput>,
    pub(crate) transcript_scroll: ScrollHandle,
    next_thread: u64,
    _subscriptions: Vec<Subscription>,
}

impl App {
    pub fn new(show_terminal: bool, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let composer =
            cx.new(|cx| TextInput::new(cx, "Ask koteli to build, fix, or explain…", true));
        let task_description =
            cx.new(|cx| TextInput::new(cx, "Describe what you want to accomplish…", true));
        let task_targets = cx.new(|cx| TextInput::new(cx, "src/lib.rs (one path per line)", true));
        let manual_port = cx.new(|cx| TextInput::new(cx, "42137", false));
        let manual_path = cx.new(|cx| TextInput::new(cx, ".koteli/daemon.json", false));

        let subscriptions = vec![
            cx.subscribe_in(
                &composer,
                window,
                |this, _, event, window, cx| match event {
                    TextInputEvent::Submit => this.send_prompt(window, cx),
                    TextInputEvent::Cancel => this.stop_turn(cx),
                    TextInputEvent::FocusNext => {}
                },
            ),
            cx.subscribe_in(
                &task_description,
                window,
                |this, _, event, window, cx| match event {
                    TextInputEvent::Submit => this.submit_task(cx),
                    TextInputEvent::Cancel => this.navigate_to(Nav::TaskList, window, cx),
                    TextInputEvent::FocusNext => this.task_targets.focus_handle(cx).focus(window),
                },
            ),
            cx.subscribe_in(
                &task_targets,
                window,
                |this, _, event, window, cx| match event {
                    TextInputEvent::Submit => this.submit_task(cx),
                    TextInputEvent::Cancel => this.navigate_to(Nav::TaskList, window, cx),
                    TextInputEvent::FocusNext => {
                        this.task_description.focus_handle(cx).focus(window)
                    }
                },
            ),
            cx.subscribe_in(
                &manual_port,
                window,
                |this, _, event, window, cx| match event {
                    TextInputEvent::Submit => this.connect_manual(cx),
                    TextInputEvent::Cancel => this.close_manual_dialog(cx),
                    TextInputEvent::FocusNext => this.manual_path.focus_handle(cx).focus(window),
                },
            ),
            cx.subscribe_in(
                &manual_path,
                window,
                |this, _, event, window, cx| match event {
                    TextInputEvent::Submit => this.connect_manual(cx),
                    TextInputEvent::Cancel => this.close_manual_dialog(cx),
                    TextInputEvent::FocusNext => this.manual_port.focus_handle(cx).focus(window),
                },
            ),
        ];

        composer.focus_handle(cx).focus(window);
        Self {
            model: GuiModel::new(show_terminal),
            gateway: None,
            connection_cancel: None,
            connection_generation: 0,
            focus_handle: cx.focus_handle(),
            composer,
            task_description,
            task_targets,
            manual_port,
            manual_path,
            transcript_scroll: ScrollHandle::new(),
            next_thread: 0,
            _subscriptions: subscriptions,
        }
    }

    pub fn connect(&mut self, cx: &mut Context<Self>) {
        let start_dir = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
        self.dispatch(
            Action::RequestConnect(ConnectionTarget::DiscoverFrom(start_dir)),
            cx,
        );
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

    pub fn submit_task(&mut self, cx: &mut Context<Self>) {
        let description = self.task_description.read(cx).text().to_string();
        let targets = self.task_targets.read(cx).text().to_string();
        self.dispatch(
            Action::RequestSubmit {
                description,
                targets,
            },
            cx,
        );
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
            Nav::SubmitTask => Some(self.task_description.focus_handle(cx)),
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
        let new_thread_id = self.fresh_thread_id();
        if self.dispatch(
            Action::SendPrompt {
                text,
                new_thread_id,
            },
            cx,
        ) {
            self.composer.update(cx, |composer, cx| composer.clear(cx));
            self.transcript_scroll.scroll_to_bottom();
        }
        self.composer.focus_handle(cx).focus(window);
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

    pub(crate) fn on_focus_composer(
        &mut self,
        _: &FocusComposer,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !matches!(self.model.nav, Nav::Chat(_)) {
            self.navigate_to(Nav::Chat(None), window, cx);
        } else {
            self.composer.focus_handle(cx).focus(window);
        }
    }

    /// A conversation id unique to this process and unlikely to collide with
    /// another client's.
    fn fresh_thread_id(&mut self) -> ThreadId {
        self.next_thread += 1;
        let millis = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|elapsed| elapsed.as_millis())
            .unwrap_or_default();
        format!("gui-{millis}-{}-{}", std::process::id(), self.next_thread)
    }

    /// Whether the transcript shows its newest output.
    fn following_transcript(&self) -> bool {
        let offset = self.transcript_scroll.offset().y;
        let max = self.transcript_scroll.max_offset().height;
        max + offset < FOLLOW_THRESHOLD
    }

    /// Reduce `action` and run its effects; `true` when it produced any.
    fn dispatch(&mut self, action: Action, cx: &mut Context<Self>) -> bool {
        let disconnected = matches!(
            action,
            Action::ConnectionFailed(_) | Action::EventStreamClosed(_)
        );
        let follow = match &action {
            Action::AgentEvent { thread_id, .. } | Action::TurnFinished { thread_id, .. } => {
                self.model.nav == Nav::Chat(Some(thread_id.clone())) && self.following_transcript()
            }
            _ => false,
        };
        let effects = reduce(&mut self.model, action);
        if disconnected {
            self.gateway = None;
            self.connection_cancel = None;
        }
        if follow {
            self.transcript_scroll.scroll_to_bottom();
        }
        let produced = !effects.is_empty();
        for effect in effects {
            self.execute(effect, cx);
        }
        cx.notify();
        produced
    }

    fn execute(&mut self, effect: Effect, cx: &mut Context<Self>) {
        if let Effect::Connect(target) = effect {
            self.start_connection(target, cx);
            return;
        }
        if let Effect::ScheduleSubmitNoticeClear = effect {
            cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
                tokio::time::sleep(Duration::from_secs(3)).await;
                let _ = this.update(cx, |this, cx| {
                    this.dispatch(Action::ClearSubmitNotice, cx);
                });
            })
            .detach();
            return;
        }
        let Some(gateway) = self.gateway.clone() else {
            self.dispatch(lost_connection(effect), cx);
            return;
        };
        match effect {
            Effect::Connect(_) | Effect::ScheduleSubmitNoticeClear => {}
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
            Effect::SubmitTask {
                description,
                targets,
            } => {
                cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
                    let result = gateway
                        .submit_task(&description, &targets)
                        .await
                        .map_err(|error| error.to_string());
                    let _ = this.update(cx, |this, cx| {
                        if result.is_ok() {
                            this.task_description
                                .update(cx, |input, cx| input.clear(cx));
                            this.task_targets.update(cx, |input, cx| input.clear(cx));
                        }
                        this.dispatch(Action::SubmitFinished(result), cx);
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
                    run_agent_turn(gateway, thread_id, *params, this, cx).await;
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
        }
    }

    fn start_connection(&mut self, target: ConnectionTarget, cx: &mut Context<Self>) {
        if let Some(cancel) = self.connection_cancel.take() {
            let _ = cancel.send(());
        }
        self.gateway = None;
        self.connection_generation = self.connection_generation.wrapping_add(1);
        let generation = self.connection_generation;
        let (cancel_tx, cancel_rx) = watch::channel(());
        self.connection_cancel = Some(cancel_tx);

        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            let gateway = match ClientDaemonGateway::connect(&target).await {
                Ok(gateway) => gateway,
                Err(error) => {
                    error!("GUI daemon connect failed: {error}");
                    let _ = this.update(cx, |this, cx| {
                        if this.connection_generation == generation {
                            this.dispatch(Action::ConnectionFailed(error.to_string()), cx);
                        }
                    });
                    return;
                }
            };
            let stream = match gateway.subscribe_events().await {
                Ok(stream) => stream,
                Err(error) => {
                    error!("GUI event subscription failed: {error}");
                    let _ = this.update(cx, |this, cx| {
                        if this.connection_generation == generation {
                            this.dispatch(Action::ConnectionFailed(error.to_string()), cx);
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
                            this.dispatch(Action::ConnectionFailed(error.to_string()), cx);
                        }
                    });
                    return;
                }
            };

            let endpoint = gateway.endpoint().clone();
            let (event_tx, mut event_rx) = mpsc::channel(EVENT_FORWARD_CAPACITY);
            tokio::spawn(forward_events(stream, event_tx, cancel_rx));

            let connected = this.update(cx, |this, cx| {
                if this.connection_generation != generation {
                    return false;
                }
                this.gateway = Some(gateway);
                this.dispatch(Action::Connected { endpoint, tasks }, cx);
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
        Effect::SubmitTask { .. } => Action::SubmitFinished(Err(LOST.into())),
        Effect::CancelTask(_) => Action::CancelFinished(Err(LOST.into())),
        Effect::RetryTask(_) => Action::RetryFinished(Err(LOST.into())),
        Effect::StartAgentTurn { thread_id, .. } => Action::TurnFinished {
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
        Effect::RefreshTasks | Effect::Connect(_) | Effect::ScheduleSubmitNoticeClear => {
            Action::EventStreamClosed("Active daemon connection was lost.".into())
        }
    }
}

/// Start one agent turn and relay its steps into the model until it ends.
///
/// INVARIANT: always ends with exactly one `TurnFinished` for `thread_id`, so
/// the thread never stays busy after its turn is gone.
async fn run_agent_turn(
    gateway: Arc<dyn DaemonGateway>,
    thread_id: ThreadId,
    params: koteli_protocol::ChatAgentStartParams,
    this: WeakEntity<App>,
    cx: &mut AsyncApp,
) {
    let started = match gateway.start_agent_turn(params).await {
        Ok(started) => started,
        Err(error) => {
            let _ = this.update(cx, |this, cx| {
                this.dispatch(
                    Action::TurnFinished {
                        thread_id,
                        result: Err(error.to_string()),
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
