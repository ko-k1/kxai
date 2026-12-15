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
                        setup_hint: None,
                        frame: 0,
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

/// Whether every cell of the tab's title (after its leading space, `len`
/// columns) is underlined in the accent.
fn underlined_in_accent(buffer: &Buffer, area: Rect, len: u16) -> bool {
    (area.x + 1..area.x + 1 + len).all(|x| {
        let cell = &buffer[(x, area.y)];
        cell.modifier.contains(Modifier::UNDERLINED) && cell.underline_color == theme().accent
    })
}

/// Whether the tab at `area` is underlined at all, in any colour.
fn underlined(buffer: &Buffer, area: Rect) -> bool {
    (area.x..area.right()).any(|x| buffer[(x, area.y)].modifier.contains(Modifier::UNDERLINED))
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
            text.ends_with(" main  fix the parser  add tests ✓  "),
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
fn a_working_tab_runs_the_thinking_shimmer_over_the_accent_only_while_shown() {
    let mut fixture = Fixture::new();
    // At phase 0 the band sits off the title's left end; at half a sweep
    // it lights the title's middle.
    // `main` is shown: the working agent's tab looks like the chat's own
    // thinking, muted lit to the text colour, with no accent.
    let before = fixture.draw(80, 24, 0.0);
    let after = fixture.draw(80, 24, std::f64::consts::PI);
    let working = fixture.tab(Some(fixture.working));
    let title = Rect::new(working.x + 1, working.y, "fix the parser".len() as u16, 1);
    let rest = colors(&before, title);
    assert!(rest.iter().all(|&color| color == theme().muted), "{rest:?}");
    let lit = colors(&after, title);
    assert_eq!(
        lit[7],
        theme().text,
        "the text colour at the band's centre: {lit:?}"
    );
    assert!(!lit.contains(&theme().accent), "{lit:?}");

    // Shown, it runs over the accent with the same white band.
    fixture.chat.view_agent(Some(&fixture.working.to_string()));
    let before = fixture.draw(80, 24, 0.0);
    let after = fixture.draw(80, 24, std::f64::consts::PI);
    let working = fixture.tab(Some(fixture.working));
    let title = Rect::new(working.x + 1, working.y, "fix the parser".len() as u16, 1);
    let rest = colors(&before, title);
    assert!(
        rest.iter().all(|&color| color == theme().accent),
        "{rest:?}"
    );
    let lit = colors(&after, title);
    assert_eq!(lit[7], theme().text, "white at the band's centre: {lit:?}");
    assert_eq!(lit[0], theme().accent, "{lit:?}");

    let finished = fixture.tab(Some(fixture.finished));
    assert_eq!(colors(&before, finished), colors(&after, finished));
    assert!(!colors(&after, finished).contains(&theme().accent));
}

#[test]
fn the_main_tab_shimmers_while_its_turn_runs() {
    let mut fixture = Fixture::new();
    let idle = (
        fixture.draw(80, 24, 0.0),
        fixture.draw(80, 24, std::f64::consts::PI),
    );
    let main = fixture.tab(None);
    assert_eq!(colors(&idle.0, main), colors(&idle.1, main));

    fixture.chat.agent_busy = true;
    let before = fixture.draw(80, 24, 0.0);
    let after = fixture.draw(80, 24, std::f64::consts::PI);
    let main = fixture.tab(None);
    assert_ne!(colors(&before, main), colors(&after, main));
    assert_eq!(before[(main.x + 1, main.y)].fg, theme().accent);

    // With an agent shown, `main` thinks in the chat's own colours.
    fixture.chat.view_agent(Some(&fixture.finished.to_string()));
    let buffer = fixture.draw(80, 24, 0.0);
    let main = fixture.tab(None);
    assert_eq!(buffer[(main.x + 1, main.y)].fg, theme().muted);
}

#[test]
fn tabs_have_no_background_of_their_own() {
    let mut fixture = Fixture::new();
    fixture.chat.view_agent(Some(&fixture.finished.to_string()));
    fixture.draw(80, 24, 0.0);
    let finished = fixture.tab(Some(fixture.finished));
    fixture.render.hovered_position = Some(Position::new(finished.x + 1, finished.y));
    let buffer = fixture.draw(80, 24, std::f64::consts::PI);

    for hit in &fixture.render.agent_tabs {
        for x in hit.area.x..hit.area.right() {
            assert_eq!(
                buffer[(x, hit.area.y)].bg,
                theme().user_bg,
                "the composer's colour at ({x}, {}) of {:?}",
                hit.area.y,
                hit.agent
            );
        }
    }
}

#[test]
fn a_hovered_tab_brightens_its_text() {
    let mut fixture = Fixture::new();
    let rest = fixture.draw(80, 24, 0.0);
    let finished = fixture.tab(Some(fixture.finished));
    let main = fixture.tab(None);
    assert_eq!(rest[(finished.x + 1, finished.y)].fg, theme().muted_light);

    fixture.render.hovered_position = Some(Position::new(finished.x + 2, finished.y));
    let hovered = fixture.draw(80, 24, 0.0);
    assert_eq!(
        hovered[(finished.x + 1, finished.y)].fg,
        mix_colors(theme().muted_light, theme().text, 50),
        "halfway to the text colour, as a hovered fold row"
    );
    assert_eq!(colors(&rest, main), colors(&hovered, main), "others stay");
}

#[test]
fn a_chosen_agent_takes_the_transcripts_place() {
    let mut fixture = Fixture::new();
    fixture.chat.view_agent(Some(&fixture.working.to_string()));
    let buffer = fixture.draw(80, 24, 0.0);
    let text = screen(&buffer);

    assert!(text.contains("> task: fix the parser"), "{text}");
    assert!(text.contains("▶  Thought"), "{text}");
    assert!(!text.contains("the chat's own reply"), "{text}");
    // The transcript's clicks land on the agent's rows.
    let view = fixture.render.agent_view_area.expect("the agent is drawn");
    let transcript = fixture.render.transcript.area;
    assert!(!transcript.is_empty() && transcript.intersection(view) == transcript);
    assert!(underlined_in_accent(
        &buffer,
        fixture.tab(Some(fixture.working)),
        "fix the parser".len() as u16
    ));
    assert!(!underlined(&buffer, fixture.tab(None)));
    assert!(!underlined(&buffer, fixture.tab(Some(fixture.finished))));
    // Where the band turns the working title to the text colour, the
    // underline stays in the accent.
    let buffer = fixture.draw(80, 24, std::f64::consts::PI);
    let working = fixture.tab(Some(fixture.working));
    assert_eq!(buffer[(working.x + 8, working.y)].fg, theme().text);
    assert!(underlined_in_accent(
        &buffer,
        working,
        "fix the parser".len() as u16
    ));

    fixture.chat.view_agent(None);
    let buffer = fixture.draw(80, 24, 0.0);
    let text = screen(&buffer);
    assert!(text.contains("the chat's own reply"), "{text}");
    assert!(!text.contains("> task: fix the parser"), "{text}");
    assert_eq!(fixture.render.agent_view_area, None);
    assert!(
        underlined_in_accent(&buffer, fixture.tab(None), "main".len() as u16),
        "`main` is shown"
    );
    assert!(!underlined(&buffer, fixture.tab(Some(fixture.working))));
}

/// The `len` title cells of the tab at `area`, after its leading space.
fn title_of(area: Rect, len: usize) -> Rect {
    Rect::new(area.x + 1, area.y, len as u16, 1)
}

/// Whether every cell of `area` is drawn in the accent.
fn all_accent(buffer: &Buffer, area: Rect) -> bool {
    colors(buffer, area)
        .iter()
        .all(|&color| color == theme().accent)
}

#[test]
fn the_tab_shown_is_all_accent_whatever_its_state() {
    let mut fixture = Fixture::new();
    // `main` between turns.
    let buffer = fixture.draw(80, 24, 0.0);
    let main = title_of(fixture.tab(None), "main".len());
    assert!(all_accent(&buffer, main), "{:?}", colors(&buffer, main));

    // A finished agent: its title in the accent, its mark still says done.
    fixture.chat.view_agent(Some(&fixture.finished.to_string()));
    let buffer = fixture.draw(80, 24, 0.0);
    let finished = title_of(fixture.tab(Some(fixture.finished)), "add tests".len());
    assert!(
        all_accent(&buffer, finished),
        "{:?}",
        colors(&buffer, finished)
    );
    assert_eq!(
        buffer[(finished.right() + 1, finished.y)].fg,
        theme().success
    );
    let main = title_of(fixture.tab(None), "main".len());
    assert_eq!(colors(&buffer, main), [theme().muted_light; 4], "not shown");

    // `main` waiting for an answer: in the warning colour unless shown.
    let (response_tx, _rx) = tokio::sync::oneshot::channel();
    fixture.chat.pending_confirmation = Some(crate::model::chat::PendingConfirmation {
        id: "call-1".into(),
        details: String::new(),
        name: "run_coding_task".into(),
        response_tx,
        selection: 0,
        ask_text: String::new(),
        ask_mode: false,
    });
    let buffer = fixture.draw(80, 24, 0.0);
    let main = title_of(fixture.tab(None), "main".len());
    assert_eq!(colors(&buffer, main), [theme().warn; 4]);
    fixture.chat.view_agent(None);
    let buffer = fixture.draw(80, 24, 0.0);
    let main = title_of(fixture.tab(None), "main".len());
    assert!(all_accent(&buffer, main), "{:?}", colors(&buffer, main));
    assert_eq!(
        buffer[(main.right() + 1, main.y)].fg,
        theme().warn,
        "its `!`"
    );
}

#[test]
fn an_agent_no_longer_in_the_session_shows_the_chat() {
    let mut fixture = Fixture::new();
    fixture.chat.view_agent(Some(&AgentId::new().to_string()));
    let buffer = fixture.draw(80, 24, 0.0);

    assert!(screen(&buffer).contains("the chat's own reply"));
    assert_eq!(fixture.render.agent_view_area, None);
    assert!(underlined_in_accent(&buffer, fixture.tab(None), 4));
}

/// Gives the working agent a tool call and a markdown reply.
fn with_work(fixture: &mut Fixture) {
    let graph = &mut fixture.graph;
    graph.add_tool_call(
        fixture.working,
        "read_file",
        r#"{"path":"src/parser.rs"}"#,
        "fn parse() {}",
    );
    graph.add_message(
        fixture.working,
        AgentMessageRole::Assistant,
        "The parser is **fixed**:\n\n```rust\nfn parse() -> Ast {}\n```",
    );
}

#[test]
fn a_shown_agent_reads_as_the_chat_does() {
    let mut fixture = Fixture::new();
    with_work(&mut fixture);
    fixture.chat.view_agent(Some(&fixture.working.to_string()));
    for (width, height) in [(80, 24), (140, 40)] {
        let buffer = fixture.draw(width, height, 0.0);
        let text = screen(&buffer);
        // Its task as a prompt, its reasoning folded, its tool call as a
        // tool row, and its reply in markdown with a copyable code block.
        for row in [
            "> task: fix the parser",
            "▶  Thought",
            "Read src/parser.rs",
            "The parser is fixed:",
            "fn parse() -> Ast {}",
            "copy",
        ] {
            assert!(text.contains(row), "{width}x{height}: no {row:?}\n{text}");
        }
        assert!(!text.contains("**"), "{text}");
        let fixed = cell_of(&buffer, "fixed:");
        assert!(buffer[fixed].modifier.contains(Modifier::BOLD));
        assert!(!text.contains("the chat's own reply"), "{text}");

        // Its folds and rows answer the mouse where they are drawn.
        let view = fixture.render.agent_view_area.expect("the agent is drawn");
        let toggles = &fixture.render.detail_toggle_areas;
        assert!(!toggles.is_empty());
        assert!(
            toggles
                .iter()
                .all(|hit| view.contains(hit.area.as_position()))
        );
        assert_eq!(
            fixture.render.transcript.area.intersection(view),
            fixture.render.transcript.area
        );
    }
}

#[test]
fn a_shown_agent_opens_on_its_newest_row() {
    let mut fixture = Fixture::new();
    for part in 0..6 {
        let text = (0..12)
            .map(|line| format!("part {part} line {line}"))
            .collect::<Vec<_>>()
            .join("\n");
        fixture
            .graph
            .add_message(fixture.working, AgentMessageRole::Task, &text);
    }
    fixture.chat.view_agent(Some(&fixture.working.to_string()));
    let text = screen(&fixture.draw(80, 24, 0.0));
    let transcript = &fixture.chat.viewed_agent.as_ref().unwrap().transcript;
    assert_eq!(transcript.scroll, transcript.max_scroll, "{text}");
    assert!(text.contains("part 5 line 11"), "{text}");
}

#[test]
fn switching_transcripts_keeps_each_layout_and_drops_the_others_marks() {
    let mut fixture = Fixture::new();
    with_work(&mut fixture);
    fixture.draw(80, 24, 0.0);
    assert_eq!(fixture.render.entry_caches_of, None);
    assert_eq!(fixture.render.entry_caches.len(), 1, "the chat's one reply");
    // A mark only the laid-out rows carry, which a fresh layout would lack.
    fixture.render.entry_caches[0]
        .lines
        .push(Line::from("laid out before"));

    // A cursor on the chat's rows names nothing in the agent's.
    fixture.render.transcript_mode = Some(crate::app::TranscriptMode::default());
    let working = fixture.working.to_string();
    fixture.chat.view_agent(Some(&working));
    fixture.draw(80, 24, 0.0);
    assert_eq!(
        fixture.render.entry_caches_of.as_deref(),
        Some(working.as_str())
    );
    let agent_rows = fixture
        .chat
        .viewed_agent
        .as_ref()
        .unwrap()
        .transcript
        .entries
        .len();
    assert_eq!(fixture.render.entry_caches.len(), agent_rows);
    assert_eq!(fixture.render.stashed_entry_caches.1.len(), 1);
    assert_eq!(fixture.render.transcript_mode, None);

    // Back on the chat, its laid-out rows come back from the stash.
    fixture.chat.view_agent(None);
    fixture.draw(80, 24, 0.0);
    assert_eq!(fixture.render.entry_caches_of, None);
    assert_eq!(fixture.render.entry_caches.len(), 1);
    assert!(
        fixture.render.entry_caches[0]
            .lines
            .iter()
            .any(|line| line.to_string() == "laid out before"),
        "the chat's rows were not laid out again"
    );
    assert_eq!(fixture.render.stashed_entry_caches.1.len(), agent_rows);
    assert!(screen(&fixture.draw(80, 24, 0.0)).contains("the chat's own reply"));
}

/// Where `needle` starts on the screen.
fn cell_of(buffer: &Buffer, needle: &str) -> Position {
    (0..buffer.area.height)
        .find_map(|y| {
            let line = row(buffer, y);
            line.find(needle)
                .map(|at| Position::new(line[..at].chars().count() as u16, y))
        })
        .unwrap_or_else(|| panic!("no {needle:?} on the screen"))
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

    // 77 columns: `main`, the chosen worker, and the two newest fit.
    assert!(text.contains(" +5 "), "{text:?}");
    for shown in [
        "main",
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
