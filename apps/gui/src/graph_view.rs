//! The agent graph (ADR-0012): cards on a pannable canvas with wires from
//! each agent to the ones it spawned, and a read-only pane for one card.

use gpui::prelude::FluentBuilder;
use gpui::*;
use koteli_graph::{GraphNode, GraphNodeState, GraphScope, SessionRoot, TimelineEntry};
use koteli_gui::graph::{CARD_HEIGHT, CARD_WIDTH, Drag, Point as CanvasPoint, wire};
use koteli_gui::model::{Action, Nav, ThreadStatus, session_scope, truncate};
use koteli_shared::event::{AgentControlMode, AgentMessageRole};

use crate::app::App;
use crate::theme;
use crate::views::{ButtonKind, button, status_chip, text_button};

const PANE_WIDTH: Pixels = px(380.);
/// Characters of one timeline entry the pane shows.
const ENTRY_CHARS: usize = 2_000;

impl App {
    pub(crate) fn render_graph(
        &self,
        scope: GraphScope,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let thread = match scope {
            GraphScope::Session(session) => self.model.thread(&session.to_string()),
            GraphScope::All | GraphScope::Task(_) => None,
        };
        let title = match scope {
            GraphScope::All => "Agent graph · every session".to_string(),
            GraphScope::Task(task_id) => {
                let id = task_id.to_string();
                let description = self
                    .model
                    .tasks
                    .iter()
                    .find(|task| task.id.trim_start_matches("task-") == id)
                    .map(|task| task.description.clone())
                    .unwrap_or_default();
                format!("Task {} · {description}", short(&id))
            }
            GraphScope::Session(session) => {
                let session = session.to_string();
                let name = match thread {
                    Some(thread) => thread.title.clone(),
                    None => self
                        .model
                        .graph
                        .root(&koteli_graph::session_root_id(&session))
                        .unwrap_or_default()
                        .display_title(),
                };
                format!("Session {} · {name}", short(&session))
            }
        };

        let mut actions = div().flex().flex_row().gap(px(8.));
        if let GraphScope::Task(task_id) = scope {
            actions = actions.child(
                button("graph-task", "Task", ButtonKind::Secondary).on_click(cx.listener(
                    move |this, _: &ClickEvent, window, cx| {
                        this.navigate_to(Nav::TaskDetail(task_id), window, cx);
                    },
                )),
            );
        }
        if let Some(thread) = thread {
            let id = thread.id.clone();
            actions = actions.child(
                button("graph-thread", "Thread", ButtonKind::Secondary).on_click(cx.listener(
                    move |this, _: &ClickEvent, window, cx| {
                        this.navigate_to(Nav::Chat(Some(id.clone())), window, cx);
                    },
                )),
            );
        }
        actions = actions.child(
            button("graph-relayout", "Re-layout", ButtonKind::Secondary).on_click(cx.listener(
                |this, _: &ClickEvent, _, cx| {
                    this.dispatch(Action::GraphRelayout, cx);
                },
            )),
        );

        let header = div()
            .flex()
            .flex_row()
            .items_center()
            .justify_between()
            .gap(px(12.))
            .h(px(48.))
            .flex_shrink_0()
            .px(px(20.))
            .border_b_1()
            .border_color(theme::BORDER_SUBTLE)
            .child(
                div()
                    .flex_1()
                    .min_w(px(0.))
                    .truncate()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(title),
            )
            .child(actions);

        div().flex().flex_col().size_full().child(header).child(
            div()
                .flex()
                .flex_row()
                .flex_1()
                .min_h(px(0.))
                .child(self.render_canvas(scope, cx))
                .when_some(self.model.graph_pane.clone(), |row, id| {
                    row.child(self.render_graph_pane(scope, &id, cx))
                }),
        )
    }

    fn render_canvas(&self, scope: GraphScope, cx: &mut Context<Self>) -> impl IntoElement {
        let layout = self.model.graph_layout(scope);
        let state = self.model.canvas(scope).cloned().unwrap_or_default();
        let offset = state.offset;
        let selected = self.model.graph_pane.clone();
        let dragging = match &state.drag {
            Some(Drag::Card {
                id, moved: true, ..
            }) => Some(id.clone()),
            _ => None,
        };

        let wires: Vec<([CanvasPoint; 4], Rgba)> = layout
            .edges
            .iter()
            .filter_map(|(parent, child)| {
                let from = layout.card(parent)?;
                let to = layout.card(child)?;
                let color = self
                    .model
                    .graph
                    .node(child)
                    .map_or(theme::BORDER, node_color);
                Some((wire(from, to), color))
            })
            .collect();
        let bounds_cell = self.graph_bounds.clone();
        let wire_layer = canvas(
            move |bounds, _, _| bounds_cell.set(Some(bounds)),
            move |bounds, (), window, _| {
                let at = |(x, y): CanvasPoint| {
                    point(
                        bounds.origin.x + px(x - offset.0),
                        bounds.origin.y + px(y - offset.1),
                    )
                };
                for (points, color) in wires {
                    let mut path = PathBuilder::stroke(px(2.));
                    path.move_to(at(points[0]));
                    path.cubic_bezier_to(at(points[3]), at(points[1]), at(points[2]));
                    if let Ok(path) = path.build() {
                        window.paint_path(path, color);
                    }
                }
            },
        )
        .absolute()
        .top_0()
        .left_0()
        .size_full();

        // The selected card is drawn last, on top, as the hit test assumes.
        let mut order: Vec<_> = layout
            .cards
            .iter()
            .filter(|card| Some(&card.id) != selected.as_ref())
            .collect();
        order.extend(
            layout
                .cards
                .iter()
                .filter(|card| Some(&card.id) == selected.as_ref()),
        );
        let cards = order.into_iter().filter_map(|card| {
            let highlighted =
                selected.as_ref() == Some(&card.id) || dragging.as_ref() == Some(&card.id);
            let face = match self.model.graph.node(&card.id) {
                Some(node) => agent_face(node),
                None => self.root_face(&self.model.graph.root(&card.id)?),
            };
            Some(
                render_card(&face, highlighted)
                    .absolute()
                    .left(px(card.x - offset.0))
                    .top(px(card.y - offset.1)),
            )
        });

        let empty = layout.cards.is_empty();
        div()
            .id("graph-canvas")
            .relative()
            .flex_1()
            .min_w(px(0.))
            .h_full()
            .overflow_hidden()
            .bg(theme::BG_BASE)
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, event: &MouseDownEvent, _, cx| {
                    if let Some(at) = this.canvas_point(event.position) {
                        this.dispatch(Action::GraphPress(at), cx);
                    }
                }),
            )
            .on_mouse_move(cx.listener(move |this, event: &MouseMoveEvent, _, cx| {
                let dragging = this
                    .model
                    .canvas(scope)
                    .is_some_and(|canvas| canvas.drag.is_some());
                if dragging
                    && event.pressed_button == Some(MouseButton::Left)
                    && let Some(at) = this.canvas_point(event.position)
                {
                    this.dispatch(Action::GraphDrag(at), cx);
                }
            }))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|this, _: &MouseUpEvent, _, cx| {
                    this.dispatch(Action::GraphRelease, cx);
                }),
            )
            .on_mouse_up_out(
                MouseButton::Left,
                cx.listener(move |this, _: &MouseUpEvent, _, cx| {
                    if this
                        .model
                        .canvas(scope)
                        .is_some_and(|canvas| canvas.drag.is_some())
                    {
                        this.dispatch(Action::GraphRelease, cx);
                    }
                }),
            )
            .on_scroll_wheel(cx.listener(|this, event: &ScrollWheelEvent, window, cx| {
                let delta = event.delta.pixel_delta(window.line_height());
                this.dispatch(
                    Action::GraphScroll((f32::from(delta.x), f32::from(delta.y))),
                    cx,
                );
            }))
            .child(wire_layer)
            .children(cards)
            .when(empty, |canvas| {
                canvas.child(
                    div()
                        .absolute()
                        .top_0()
                        .left_0()
                        .size_full()
                        .flex()
                        .items_center()
                        .justify_center()
                        .text_color(theme::TEXT_SECONDARY)
                        .child(if scope.task().is_some() {
                            "No agents yet for this task."
                        } else {
                            "No agents yet. They appear when a chat delegates work."
                        }),
                )
            })
    }

    /// A session's title: its first delegated task, else the title of the
    /// thread when this window runs it.
    fn root_title(&self, root: &SessionRoot) -> String {
        match self.model.thread(&root.session) {
            Some(thread) if root.title.is_empty() => thread.title.clone(),
            _ => root.display_title(),
        }
    }

    /// What a session's chat agent is doing: its turn, when this window runs
    /// the chat, else whether the work it delegated is still open.
    fn root_face(&self, root: &SessionRoot) -> CardFace {
        let thread = self.model.thread(&root.session);
        let (state, color) = match thread.map(|thread| thread.status()) {
            Some(ThreadStatus::Running) => ("turn running", theme::ACCENT_BLUE),
            Some(ThreadStatus::NeedsApproval) => ("needs approval", theme::ACCENT_ORANGE),
            _ if root.open_tasks > 0 => ("working", theme::ACCENT_BLUE),
            _ => ("idle", theme::TEXT_MUTED),
        };
        CardFace {
            title: self.root_title(root),
            tag: "chat".into(),
            tag_color: theme::ACCENT_BLUE,
            state: state.into(),
            color,
            alert: false,
            latest: if thread.is_some() {
                "A thread in this window".into()
            } else {
                "Its chat is elsewhere".into()
            },
            counts: format!("{} tasks · {} open", root.tasks, root.open_tasks),
        }
    }

    fn render_graph_pane(&self, scope: GraphScope, id: &str, cx: &mut Context<Self>) -> Div {
        let close = text_button("graph-pane-close", "Close").on_click(cx.listener(
            |this, _: &ClickEvent, _, cx| {
                this.dispatch(Action::CloseGraphPane, cx);
            },
        ));
        let pane = div()
            .flex()
            .flex_col()
            .w(PANE_WIDTH)
            .flex_shrink_0()
            .h_full()
            .bg(theme::BG_SIDEBAR)
            .border_l_1()
            .border_color(theme::BORDER_SUBTLE);
        let heading = |label: &'static str| {
            div()
                .flex()
                .flex_row()
                .items_center()
                .justify_between()
                .px(px(16.))
                .py(px(10.))
                .border_b_1()
                .border_color(theme::BORDER_SUBTLE)
                .child(
                    div()
                        .text_size(px(11.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(theme::TEXT_MUTED)
                        .child(label.to_uppercase()),
                )
        };

        if let Some(root) = self.model.graph.root(id) {
            return pane
                .child(heading("Chat session").child(close))
                .child(self.render_root_pane(scope, &root, cx));
        }
        let Some(node) = self.model.graph.node(id) else {
            return pane.child(heading("Agent").child(close)).child(
                div()
                    .p(px(16.))
                    .text_color(theme::TEXT_SECONDARY)
                    .child("This agent left the graph."),
            );
        };
        let face = agent_face(node);
        let entries = node.timeline.iter().map(render_entry);
        pane.child(heading("Agent").child(close))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(6.))
                    .px(px(16.))
                    .py(px(12.))
                    .border_b_1()
                    .border_color(theme::BORDER_SUBTLE)
                    .child(div().font_weight(FontWeight::SEMIBOLD).child(face.title))
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap(px(8.))
                            .text_size(px(12.))
                            .child(tag(face.tag, face.tag_color))
                            .child(state_line(face.state, face.color)),
                    )
                    .when(node.steerable && !node.is_settled(), |summary| {
                        summary.child(
                            div()
                                .text_size(px(12.))
                                .text_color(theme::TEXT_SECONDARY)
                                .child(control_text(node.control)),
                        )
                    }),
            )
            .child(
                div()
                    .id(SharedString::from(format!("graph-pane-{id}")))
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_h(px(0.))
                    .gap(px(10.))
                    .px(px(16.))
                    .py(px(12.))
                    .overflow_y_scroll()
                    .when(node.timeline.is_empty(), |list| {
                        list.child(
                            div()
                                .text_size(px(12.))
                                .text_color(theme::TEXT_MUTED)
                                .child("No steps yet."),
                        )
                    })
                    .children(entries),
            )
    }

    fn render_root_pane(
        &self,
        scope: GraphScope,
        root: &SessionRoot,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let thread = self.model.thread(&root.session);
        let mut buttons = div().flex().flex_row().flex_wrap().gap(px(8.));
        if let Some(thread) = thread {
            let id = thread.id.clone();
            buttons = buttons.child(
                button("graph-root-thread", "Open thread", ButtonKind::Secondary).on_click(
                    cx.listener(move |this, _: &ClickEvent, window, cx| {
                        this.navigate_to(Nav::Chat(Some(id.clone())), window, cx);
                    }),
                ),
            );
            if thread.is_busy() {
                let id = thread.id.clone();
                buttons = buttons.child(
                    button("graph-root-stop", "Stop", ButtonKind::Danger).on_click(cx.listener(
                        move |this, _: &ClickEvent, _, cx| {
                            this.dispatch(Action::StopThreadTurn(id.clone()), cx);
                        },
                    )),
                );
            }
        }
        if scope == GraphScope::All
            && let Some(session_view) = session_scope(&root.session)
        {
            buttons = buttons.child(
                button("graph-root-session", "Session graph", ButtonKind::Secondary).on_click(
                    cx.listener(move |this, _: &ClickEvent, window, cx| {
                        this.navigate_to(Nav::Graph(session_view), window, cx);
                    }),
                ),
            );
        }
        div()
            .flex()
            .flex_col()
            .gap(px(10.))
            .px(px(16.))
            .py(px(12.))
            .child(
                div()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(self.root_title(root)),
            )
            .child(
                div()
                    .text_size(px(12.))
                    .text_color(theme::TEXT_SECONDARY)
                    .child(format!(
                        "Session {} · {} tasks, {} open",
                        short(&root.session),
                        root.tasks,
                        root.open_tasks
                    )),
            )
            .child(match thread {
                Some(thread) => status_chip(thread.status()).into_any_element(),
                None => div()
                    .text_size(px(12.))
                    .text_color(theme::TEXT_MUTED)
                    .child("This chat runs in another client.")
                    .into_any_element(),
            })
            .child(buttons)
    }
}

/// What a card shows.
struct CardFace {
    title: String,
    tag: String,
    tag_color: Rgba,
    state: String,
    color: Rgba,
    /// Waiting for a human: a heavy border in the state's color.
    alert: bool,
    latest: String,
    counts: String,
}

fn agent_face(node: &GraphNode) -> CardFace {
    let plural = |count: usize, one: &str, many: &str| {
        format!("{count} {}", if count == 1 { one } else { many })
    };
    let settled = node.is_settled();
    let mut state = state_text(node).to_string();
    if node.steerable && !settled && node.control != AgentControlMode::Running {
        state = format!("{state} · {}", node.control.as_str());
    }
    CardFace {
        title: node.title(),
        tag: node.label.clone(),
        tag_color: theme::ACCENT_GREEN,
        state,
        color: node_color(node),
        alert: node.waits_for_human(),
        latest: node
            .latest_line()
            .map(|line| line.replace(['\n', '\r', '\t'], " "))
            .unwrap_or_else(|| {
                if settled {
                    "No steps recorded.".into()
                } else {
                    "Starting…".into()
                }
            }),
        counts: format!(
            "{} · {}",
            plural(node.thinking_steps.len(), "step", "steps"),
            plural(node.tool_calls.len(), "tool", "tools")
        ),
    }
}

fn render_card(face: &CardFace, highlighted: bool) -> Div {
    let (border, width) = if face.alert {
        (face.color, px(2.))
    } else if highlighted {
        (theme::TEXT_PRIMARY, px(2.))
    } else if face.color == theme::ACCENT_RED {
        (face.color, px(1.))
    } else {
        (theme::BORDER, px(1.))
    };
    div()
        .flex()
        .flex_col()
        .gap(px(4.))
        .w(px(CARD_WIDTH))
        .h(px(CARD_HEIGHT))
        .px(px(12.))
        .py(px(10.))
        .overflow_hidden()
        .rounded(px(10.))
        .bg(if highlighted {
            theme::BG_HOVER
        } else {
            theme::BG_SURFACE
        })
        .border(width)
        .border_color(border)
        .child(
            div()
                .flex()
                .flex_row()
                .items_center()
                .gap(px(8.))
                .child(
                    div()
                        .flex_1()
                        .min_w(px(0.))
                        .truncate()
                        .text_size(px(13.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(face.title.clone()),
                )
                .child(tag(face.tag.clone(), face.tag_color)),
        )
        .child(state_line(face.state.clone(), face.color))
        .child(
            // WHY no shrink: a truncated line has no minimum height, so the
            // column would squash it first.
            div()
                .flex_shrink_0()
                .truncate()
                .text_size(px(12.))
                .text_color(theme::TEXT_SECONDARY)
                .child(face.latest.clone()),
        )
        .child(
            div()
                .text_size(px(11.))
                .text_color(theme::TEXT_MUTED)
                .child(face.counts.clone()),
        )
}

fn tag(label: String, color: Rgba) -> impl IntoElement {
    div()
        .flex_shrink_0()
        .px(px(6.))
        .rounded(px(4.))
        .bg(theme::BG_ACTIVE)
        .text_size(px(11.))
        .text_color(color)
        .child(label)
}

fn state_line(state: String, color: Rgba) -> impl IntoElement {
    div()
        .flex()
        .flex_row()
        .items_center()
        .gap(px(6.))
        .text_size(px(12.))
        .text_color(color)
        .child(div().size(px(7.)).rounded_full().bg(color))
        .child(state)
}

fn render_entry(entry: &TimelineEntry) -> AnyElement {
    let (label, color, body): (String, Rgba, String) = match entry {
        TimelineEntry::Thinking(text) => ("Thinking".into(), theme::TEXT_MUTED, text.clone()),
        TimelineEntry::Tool(call) => {
            let mut body = format!("{}({})", call.tool, call.args);
            if !call.result.is_empty() {
                body.push_str("\n→ ");
                body.push_str(&call.result);
            }
            ("Tool".into(), theme::ACCENT_BLUE, body)
        }
        TimelineEntry::Output(text) => ("Output".into(), theme::ACCENT_GREEN, text.clone()),
        TimelineEntry::Message { role, text } => {
            let label = match role {
                AgentMessageRole::Task => "Task",
                AgentMessageRole::Assistant => "Agent",
                AgentMessageRole::Human => "You",
            };
            (label.into(), theme::TEXT_SECONDARY, text.clone())
        }
        TimelineEntry::Control(mode) => (
            "Steering".into(),
            theme::ACCENT_ORANGE,
            control_text(*mode).into(),
        ),
        TimelineEntry::Approval {
            tool, args, state, ..
        } => (
            format!("Approval {}", state.as_str()),
            theme::ACCENT_ORANGE,
            format!("{tool}({args})"),
        ),
        TimelineEntry::Settled { failed } => {
            if *failed {
                ("Task failed".into(), theme::ACCENT_RED, String::new())
            } else {
                ("Task finished".into(), theme::ACCENT_GREEN, String::new())
            }
        }
    };
    let mono = matches!(
        entry,
        TimelineEntry::Tool(_) | TimelineEntry::Approval { .. }
    );
    div()
        .flex()
        .flex_col()
        .gap(px(2.))
        .child(
            div()
                .text_size(px(11.))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(color)
                .child(label),
        )
        .when(!body.is_empty(), |entry| {
            entry.child(
                div()
                    .text_size(px(12.))
                    .text_color(theme::TEXT_PRIMARY)
                    .when(mono, |text| text.font_family(theme::MONO_FONT))
                    .child(truncate(&body, ENTRY_CHARS)),
            )
        })
        .into_any_element()
}

fn node_color(node: &GraphNode) -> Rgba {
    if node.waits_for_human() {
        return theme::ACCENT_ORANGE;
    }
    match node.state {
        GraphNodeState::Thinking | GraphNodeState::ToolCalling => theme::ACCENT_BLUE,
        GraphNodeState::Completed => theme::ACCENT_GREEN,
        GraphNodeState::Failed => theme::ACCENT_RED,
    }
}

fn state_text(node: &GraphNode) -> &'static str {
    if node.waits_for_human() {
        "needs you"
    } else {
        node.state.label()
    }
}

fn control_text(mode: AgentControlMode) -> &'static str {
    match mode {
        AgentControlMode::Running => "Working on its own",
        AgentControlMode::Interrupting => "Stopping at its next step…",
        AgentControlMode::Paused => "Paused — waiting for you",
        AgentControlMode::Controlled => "You are in control",
        AgentControlMode::Awaiting => "Waiting for your decision or instruction",
    }
}

fn short(id: &str) -> &str {
    id.get(..8).unwrap_or(id)
}
