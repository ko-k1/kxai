use koteli_protocol::TaskSummary;
use koteli_shared::event::AgentMessageRole;
use koteli_shared::id::{AgentId, TaskId};
use ratatui::{Terminal, backend::TestBackend, buffer::Buffer};

use super::super::tests::chat;
use super::super::{ChatPaneRenderInput, draw_chat_pane};
use super::*;
use crate::app::SessionCatalogView;
use crate::model::chat::{ChatEntry, ChatEntryKind};
use crate::model::graph::GraphData;

/// A chat whose session has a worker at work and a finished one, and an
/// answer of its own in the transcript.
struct Fixture {
    chat: ChatModel,
    graph: GraphData,
    /// The session's tasks, as the task list names them.
    tasks: Vec<TaskSummary>,
    session: uuid::Uuid,
    working: AgentId,
    finished: AgentId,
    render: ChatPaneRenderState,
}

impl Fixture {
    fn new() -> Self {
        let session = uuid::Uuid::now_v7();
        let mut chat = chat();
        chat.notifications.clear();
        chat.bind_conversation(Some(session));
        chat.entries = vec![ChatEntry {
            kind: ChatEntryKind::AssistantToken,
            text: "the chat's own reply".into(),
            action: None,
        }];
        let mut fixture = Self {
            chat,
            graph: GraphData::new(),
            tasks: Vec::new(),
            session,
            working: AgentId::new(),
            finished: AgentId::new(),
            render: ChatPaneRenderState::default(),
        };
        let (working, finished) = (fixture.working, fixture.finished);
        fixture.worker(working, "fix the parser", "reading the parser");
        let finished_task = fixture.worker(finished, "add tests", "writing tests");
        fixture.graph.settle_task(finished_task, false);
        fixture
    }

    /// Adds a worker on a task of its own in the session; returns the task.
    fn worker(&mut self, id: AgentId, task: &str, step: &str) -> TaskId {
        let task_id = TaskId::new();
        self.tasks.push(TaskSummary {
            id: format!("task-{task_id}"),
            description: task.into(),
            kind: "code".into(),
            state: "Running".into(),
            session: Some(self.session.to_string()),
            ..TaskSummary::default()
        });
        self.graph.set_tasks(&self.tasks);
        self.graph.add_node(id, None, "code", &task_id.to_string());
        self.graph
            .add_message(id, AgentMessageRole::Task, &format!("task: {task}"));
        self.graph.add_thinking_step(id, step);
        task_id
    }

    fn draw(&mut self, width: u16, height: u16, phase: f64) -> Buffer {
        let catalog = SessionCatalogView {
            sessions: Vec::new(),
            current_id: None,
        };
        let agents = self.graph.session_agents(self.chat.conversation_id());
        let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
        terminal
            .draw(|frame| {
                draw_chat_pane(
                    frame,
                    &mut self.chat,
                    &mut self.render,
                    ChatPaneRenderInput {
                        area: Rect::new(0, 0, width, height),
                        thinking_wave_phase: phase,
                        sessions: &catalog,
                        agents: &agents,
                        is_focused: true,
                        composer_focused: true,
                    },
                );
            })
            .unwrap()
            .buffer
            .clone()
    }

    fn tab(&self, agent: Option<AgentId>) -> Rect {
        let agent = agent.map(|agent| agent.to_string());
        self.render
            .agent_tabs
            .iter()
            .find(|hit| hit.agent == agent)
            .unwrap_or_else(|| panic!("no tab for {agent:?}: {:?}", self.render.agent_tabs))
            .area
    }
}

fn row(buffer: &Buffer, y: u16) -> String {
    (0..buffer.area.width)
        .map(|x| buffer[(x, y)].symbol())
        .collect()
}

fn screen(buffer: &Buffer) -> String {
    (0..buffer.area.height)
        .map(|y| row(buffer, y))
        .collect::<Vec<_>>()
        .join("\n")
}

/// The foreground colour of each cell of `area`.
fn colors(buffer: &Buffer, area: Rect) -> Vec<Color> {
    (area.x..area.right())
        .map(|x| buffer[(x, area.y)].fg)
        .collect()
}

#[test]
fn tabs_sit_right_aligned_on_the_composers_top_row() {
    for (width, height) in [(80, 24), (140, 40)] {
        let mut fixture = Fixture::new();
        let buffer = fixture.draw(width, height, 0.0);

        let tabs = &fixture.render.agent_tabs;
        let agents: Vec<Option<String>> = tabs.iter().map(|hit| hit.agent.clone()).collect();
        assert_eq!(
            agents,
            [
                None,
                Some(fixture.working.to_string()),
                Some(fixture.finished.to_string())
            ],
            "the chat's own tab, then its agents in spawn order"
        );
        let y = tabs[0].area.y;
        let text = row(&buffer, y);
        assert!(
            text.ends_with(" Chat  fix the parser  add tests ✓  "),
            "{width}x{height}: {text:?}"
        );
        assert_eq!(tabs[2].area.right(), width - 1, "one column of margin");
        // The composer's panel starts on the tabs' row: they sit on its
        // blank top row, above the draft.
        assert_eq!(buffer[(0, y)].bg, theme().user_bg);
        assert_ne!(buffer[(0, y - 1)].bg, theme().user_bg);
    }
}

#[test]
fn a_chat_whose_session_has_no_agents_draws_no_tabs() {
    let mut fixture = Fixture::new();
    fixture.draw(80, 24, 0.0);
    let composer_top = fixture.tab(None).y;
    fixture.graph = GraphData::new();
    let buffer = fixture.draw(80, 24, 0.0);
    assert!(fixture.render.agent_tabs.is_empty());
    assert_eq!(row(&buffer, composer_top).trim(), "", "a blank top row");

    // A chat that has not started a conversation has no session at all.
    let mut fixture = Fixture::new();
    fixture.chat.bind_conversation(None);
    fixture.draw(80, 24, 0.0);
    assert!(fixture.render.agent_tabs.is_empty());
}

#[test]
fn a_working_agents_tab_shimmers_and_a_finished_ones_does_not() {
    let mut fixture = Fixture::new();
    // At phase 0 the band sits off the title's left end; at half a sweep
    // it lights the title's middle.
    let before = fixture.draw(80, 24, 0.0);
    let after = fixture.draw(80, 24, std::f64::consts::PI);
    let working = fixture.tab(Some(fixture.working));
    let finished = fixture.tab(Some(fixture.finished));

    assert_ne!(colors(&before, working), colors(&after, working));
    let lit = colors(&after, working);
    assert!(lit.contains(&theme().accent), "{lit:?}");
    assert_eq!(colors(&before, finished), colors(&after, finished));
    assert!(!colors(&after, finished).contains(&theme().accent));
}

#[test]
fn the_chats_own_tab_shimmers_while_its_turn_runs() {
    let mut fixture = Fixture::new();
    let idle = (
        fixture.draw(80, 24, 0.0),
        fixture.draw(80, 24, std::f64::consts::PI),
    );
    let chat_tab = fixture.tab(None);
    assert_eq!(colors(&idle.0, chat_tab), colors(&idle.1, chat_tab));

    fixture.chat.agent_busy = true;
    let before = fixture.draw(80, 24, 0.0);
    let after = fixture.draw(80, 24, std::f64::consts::PI);
    let chat_tab = fixture.tab(None);
    assert_ne!(colors(&before, chat_tab), colors(&after, chat_tab));
}

#[test]
fn a_chosen_agent_takes_the_transcripts_place() {
    let mut fixture = Fixture::new();
    fixture.chat.view_agent(Some(&fixture.working.to_string()));
    let buffer = fixture.draw(80, 24, 0.0);
    let text = screen(&buffer);

    assert!(text.contains("fix the parser"), "{text}");
    assert!(text.contains("reading the parser"), "{text}");
    assert!(!text.contains("the chat's own reply"), "{text}");
    assert!(fixture.render.agent_view_area.is_some());
    // The transcript's clicks stop where the agent covers it.
    assert_eq!(fixture.render.transcript.area, Rect::default());
    let tab = fixture.tab(Some(fixture.working));
    assert_eq!(buffer[(tab.x, tab.y)].bg, chosen_bg());
    let chat_tab = fixture.tab(None);
    assert_ne!(buffer[(chat_tab.x, chat_tab.y)].bg, chosen_bg());

    fixture.chat.view_agent(None);
    let buffer = fixture.draw(80, 24, 0.0);
    let text = screen(&buffer);
    assert!(text.contains("the chat's own reply"), "{text}");
    assert!(!text.contains("reading the parser"), "{text}");
    assert_eq!(fixture.render.agent_view_area, None);
    let chat_tab = fixture.tab(None);
    assert_eq!(buffer[(chat_tab.x, chat_tab.y)].bg, chosen_bg());
}

#[test]
fn an_agent_no_longer_in_the_session_shows_the_chat() {
    let mut fixture = Fixture::new();
    fixture.chat.view_agent(Some(&AgentId::new().to_string()));
    let buffer = fixture.draw(80, 24, 0.0);

    assert!(screen(&buffer).contains("the chat's own reply"));
    assert_eq!(fixture.render.agent_view_area, None);
    let chat_tab = fixture.tab(None);
    assert_eq!(buffer[(chat_tab.x, chat_tab.y)].bg, chosen_bg());
}

#[test]
fn an_agents_view_scrolls_back_no_further_than_its_first_row() {
    let mut fixture = Fixture::new();
    for step in 0..40 {
        fixture
            .graph
            .add_thinking_step(fixture.working, &format!("step number {step}"));
    }
    fixture.chat.view_agent(Some(&fixture.working.to_string()));

    let newest = screen(&fixture.draw(80, 24, 0.0));
    assert!(newest.contains("step number 39"), "{newest}");
    assert!(!newest.contains("step number 0 "), "{newest}");

    fixture.chat.viewed_agent.as_mut().unwrap().scroll_back = 100_000;
    let oldest = screen(&fixture.draw(80, 24, 0.0));
    assert!(oldest.contains("Task prompt"), "{oldest}");
    assert!(!oldest.contains("step number 39"), "{oldest}");
    let clamped = fixture.chat.viewed_agent.as_ref().unwrap().scroll_back;
    assert!(clamped < 100_000 && clamped > 0, "{clamped}");
}

#[test]
fn tabs_that_do_not_fit_are_counted_and_the_chosen_one_stays() {
    let mut fixture = Fixture::new();
    fixture.graph = GraphData::new();
    fixture.tasks.clear();
    let workers: Vec<AgentId> = (0..8).map(|_| AgentId::new()).collect();
    for (number, &worker) in workers.iter().enumerate() {
        fixture.worker(worker, &format!("worker number {number}"), "working");
    }
    fixture.chat.view_agent(Some(&workers[0].to_string()));

    let buffer = fixture.draw(80, 24, 0.0);
    let text = row(&buffer, fixture.tab(None).y);

    // 77 columns: `Chat`, the chosen worker, and the two newest fit.
    assert!(text.contains(" +5 "), "{text:?}");
    for shown in [
        "Chat",
        "worker number 0",
        "worker number 6",
        "worker number 7",
    ] {
        assert!(text.contains(shown), "{shown}: {text:?}");
    }
    assert!(!text.contains("worker number 3"), "{text:?}");
    assert_eq!(fixture.render.agent_tabs.len(), 4);

    // Wide enough for all of them, nothing is counted.
    fixture.draw(200, 24, 0.0);
    assert_eq!(fixture.render.agent_tabs.len(), 9);
}
