//! The rows `koteli-cli chat` opens with: the koteli mark on the left and,
//! beside it, what the chat runs on.

use std::io::{self, IsTerminal, Write};
use std::path::{Path, PathBuf};

use koteli_protocol::{AUTO_AGENT, DaemonStatusResult};

/// The mark, as the TUI's compact logo draws it (`MINI_LOGO` in
/// `apps/tui/src/view/chat/new_session.rs`).
const LOGO: [&str; 3] = [
    "█          █   ▄▄▄  █  ▄",
    "█ ▄▀▀▀█▀▀▄▀█▀ █▄▄▄▀ █  ▄",
    "█▀ ▀▄ █▄▄█ ▀▄▄▀▄▄▄▄▄▀▄▄█",
];
/// The mark's columns.
const LOGO_WIDTH: usize = 24;
/// Where the mark's gradient starts and ends: the TUI default theme's
/// `accent_alt` and `accent`, as its logo does.
const LOGO_START: (u8, u8, u8) = (0x81, 0x9d, 0xd6);
const LOGO_END: (u8, u8, u8) = (0x9c, 0x73, 0xd9);
/// Columns between the mark and the status rows.
const GAP: usize = 3;
/// Narrower than the mark, the gap, and this, the mark is left out.
const MIN_STATUS_WIDTH: usize = 30;
/// Said for a model the runtime does not report beside its provider.
const UNKNOWN: &str = "unknown";
/// Said, in place of the provider and model, by a runtime with none.
const NO_MODEL: &str = "no model set up";

const BOLD: &str = "\x1b[1m";
const DIM: &str = "\x1b[2m";
const RESET: &str = "\x1b[0m";

/// What the banner says about the chat.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct BannerInfo {
    /// The provider and model; `None` when no model is set up.
    model: Option<(String, String)>,
    /// `agent` and the agent new turns start with, or `session` and the
    /// session a resumed chat joins.
    subject: (&'static str, String),
    root: String,
}

impl BannerInfo {
    /// A new chat: its turns start with the runtime's default agent.
    pub(super) fn new_chat(status: &DaemonStatusResult, root: &str) -> Self {
        let agent = status
            .default_agent
            .clone()
            .unwrap_or_else(|| AUTO_AGENT.to_owned());
        Self::from_status(status, ("agent", agent), root)
    }

    /// A chat resumed on a session the daemon keeps.
    pub(super) fn resumed(status: &DaemonStatusResult, session_id: &str, root: &str) -> Self {
        Self::from_status(status, ("session", session_id.to_owned()), root)
    }

    fn from_status(
        status: &DaemonStatusResult,
        subject: (&'static str, String),
        root: &str,
    ) -> Self {
        Self {
            // WHY no provider means no model: a runtime with a model always
            // reports its provider; one with none set up reports none
            // (I-088 S1).
            model: status.llm_provider.clone().map(|provider| {
                let model = status
                    .llm_model
                    .clone()
                    .unwrap_or_else(|| UNKNOWN.to_owned());
                (provider, model)
            }),
            subject,
            root: root.to_owned(),
        }
    }
}

/// Print the banner: the mark and the status rows on a terminal wide enough
/// for both, the status rows alone and unstyled when stdout is not one.
pub(super) fn print_banner(info: &BannerInfo) -> io::Result<()> {
    let styled = std::io::stdout().is_terminal();
    let width = crossterm::terminal::size()
        .ok()
        .map(|(columns, _)| usize::from(columns));
    let home = std::env::var_os("HOME")
        .or_else(|| std::env::var_os("USERPROFILE"))
        .map(PathBuf::from);
    let rows = banner_lines(info, width, styled, home.as_deref());
    write_rows(&mut io::stdout(), &rows)
}

/// Write the rows as one piece.
///
/// WHY one write: a chat that runs in its own process logs to stdout from
/// other threads, and stdout is locked for each write alone, so a log line
/// could land between two rows.
fn write_rows(out: &mut impl Write, rows: &[String]) -> io::Result<()> {
    let mut text = rows.join("\n");
    text.push('\n');
    out.write_all(text.as_bytes())
}

/// The banner's lines for a terminal `width` columns wide, if known.
fn banner_lines(
    info: &BannerInfo,
    width: Option<usize>,
    styled: bool,
    home: Option<&Path>,
) -> Vec<String> {
    let with_logo =
        styled && width.is_some_and(|width| width >= LOGO_WIDTH + GAP + MIN_STATUS_WIDTH);
    status_rows(info, home)
        .iter()
        .enumerate()
        .map(|(index, parts)| {
            let mut line = String::new();
            if with_logo {
                line.push_str(&logo_row(LOGO[index]));
                line.push_str(&" ".repeat(GAP));
            }
            for (text, style) in parts {
                line.push_str(&paint(text, *style, styled));
            }
            line
        })
        .collect()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Style {
    Title,
    Label,
    Value,
}

/// The status column: name and version; provider and model; agent or
/// session, and where the chat works.
fn status_rows(info: &BannerInfo, home: Option<&Path>) -> [Vec<(String, Style)>; 3] {
    let (subject, name) = &info.subject;
    [
        vec![
            ("koteli cli".to_owned(), Style::Title),
            (format!(" v{}", env!("CARGO_PKG_VERSION")), Style::Label),
        ],
        match &info.model {
            Some((provider, model)) => vec![
                ("provider ".to_owned(), Style::Label),
                (provider.clone(), Style::Value),
                (" · model ".to_owned(), Style::Label),
                (model.clone(), Style::Value),
            ],
            None => vec![(NO_MODEL.to_owned(), Style::Value)],
        },
        vec![
            (format!("{subject} "), Style::Label),
            (name.clone(), Style::Value),
            (
                format!(" · {}", display_root(&info.root, home)),
                Style::Label,
            ),
        ],
    ]
}

fn paint(text: &str, style: Style, styled: bool) -> String {
    match (style, styled) {
        (_, false) | (Style::Value, true) => text.to_owned(),
        (Style::Title, true) => format!("{BOLD}{text}{RESET}"),
        (Style::Label, true) => format!("{DIM}{text}{RESET}"),
    }
}

/// One row of the mark in its gradient, padded to the mark's width.
fn logo_row(row: &str) -> String {
    let mut line = String::new();
    let mut columns = 0;
    for (column, character) in row.chars().enumerate() {
        columns += 1;
        if character == ' ' {
            line.push(' ');
            continue;
        }
        let (red, green, blue) = blend(column, LOGO_WIDTH - 1);
        line.push_str(&format!("\x1b[1;38;2;{red};{green};{blue}m{character}"));
    }
    line.push_str(RESET);
    line.push_str(&" ".repeat(LOGO_WIDTH.saturating_sub(columns)));
    line
}

/// The gradient's colour `step` of `steps` along.
fn blend(step: usize, steps: usize) -> (u8, u8, u8) {
    let channel = |start: u8, end: u8| {
        let (start, end) = (i64::from(start), i64::from(end));
        let step = i64::try_from(step.min(steps)).unwrap_or(0);
        let steps = i64::try_from(steps.max(1)).unwrap_or(1);
        // INVARIANT: between `start` and `end`, so it fits a `u8`.
        u8::try_from(start + (end - start) * step / steps).unwrap_or(0)
    };
    (
        channel(LOGO_START.0, LOGO_END.0),
        channel(LOGO_START.1, LOGO_END.1),
        channel(LOGO_START.2, LOGO_END.2),
    )
}

/// `root` with the home directory written as `~`.
fn display_root(root: &str, home: Option<&Path>) -> String {
    // WHY a home with a parent: a home of `/` would turn every path into `~`.
    let rest = home
        .filter(|home| home.parent().is_some())
        .and_then(|home| Path::new(root).strip_prefix(home).ok());
    match rest {
        Some(rest) if rest.as_os_str().is_empty() => "~".to_owned(),
        Some(rest) => format!("~{}{}", std::path::MAIN_SEPARATOR, rest.display()),
        None => root.to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A status with only the fields the wire requires.
    fn bare_status() -> DaemonStatusResult {
        serde_json::from_value(serde_json::json!({
            "running_tasks": 0,
            "queued_tasks": 0,
            "total_events": 0,
            "uptime_secs": 0
        }))
        .unwrap()
    }

    fn status() -> DaemonStatusResult {
        DaemonStatusResult {
            llm_provider: Some("mock".into()),
            llm_model: Some("mock-backend".into()),
            default_agent: Some("build".into()),
            ..bare_status()
        }
    }

    fn version() -> String {
        format!("v{}", env!("CARGO_PKG_VERSION"))
    }

    /// `text` without its escape sequences.
    fn visible(text: &str) -> String {
        let mut kept = String::new();
        let mut characters = text.chars();
        while let Some(character) = characters.next() {
            if character == '\x1b' {
                for next in characters.by_ref() {
                    if next.is_ascii_alphabetic() {
                        break;
                    }
                }
            } else {
                kept.push(character);
            }
        }
        kept
    }

    /// Keeps each write apart, as each takes stdout's lock anew.
    #[derive(Default)]
    struct Writes(Vec<String>);

    impl Write for Writes {
        fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
            self.0.push(String::from_utf8_lossy(bytes).into_owned());
            Ok(bytes.len())
        }

        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    #[test]
    fn the_rows_are_one_write_so_no_log_line_lands_between_them() {
        let info = BannerInfo::new_chat(&status(), "/srv/project");
        let mut out = Writes::default();

        write_rows(&mut out, &banner_lines(&info, None, false, None)).unwrap();

        assert_eq!(
            out.0,
            [format!(
                "koteli cli {}\nprovider mock · model mock-backend\nagent build · /srv/project\n",
                version()
            )]
        );
    }

    #[test]
    fn a_banner_that_cannot_be_written_is_an_error() {
        // A full output: it takes no byte.
        let mut full: &mut [u8] = &mut [];

        let error = write_rows(&mut full, &["koteli cli".to_owned()]).unwrap_err();

        assert_eq!(error.kind(), io::ErrorKind::WriteZero);
    }

    #[test]
    fn piped_banner_is_three_plain_status_rows() {
        let home = Path::new("/home/someone");
        let info = BannerInfo::new_chat(&status(), "/home/someone/project");

        let lines = banner_lines(&info, Some(200), false, Some(home));

        assert_eq!(
            lines,
            [
                format!("koteli cli {}", version()),
                "provider mock · model mock-backend".to_owned(),
                "agent build · ~/project".to_owned(),
            ]
        );
    }

    #[test]
    fn a_wide_terminal_shows_the_mark_left_of_the_status() {
        let info = BannerInfo::new_chat(&status(), "/srv/project");

        let lines = banner_lines(&info, Some(80), true, None);

        assert_eq!(lines.len(), 3);
        for (line, logo) in lines.iter().zip(LOGO) {
            let shown = visible(line);
            assert!(shown.starts_with(logo), "{shown:?}");
            assert_eq!(shown.chars().nth(LOGO_WIDTH + GAP - 1), Some(' '));
        }
        assert!(visible(&lines[0]).ends_with(&format!("koteli cli {}", version())));
        assert!(
            lines[0].contains("\x1b[1;38;2;129;157;214m█"),
            "{:?}",
            lines[0]
        );
        assert!(visible(&lines[2]).ends_with("agent build · /srv/project"));
    }

    #[test]
    fn a_narrow_or_unknown_width_leaves_the_mark_out() {
        let info = BannerInfo::new_chat(&status(), "/srv/project");

        for width in [Some(LOGO_WIDTH + GAP + MIN_STATUS_WIDTH - 1), None] {
            let lines = banner_lines(&info, width, true, None);
            assert!(visible(&lines[0]).starts_with("koteli cli"), "{lines:?}");
            assert!(lines[0].starts_with(BOLD), "{lines:?}");
        }
    }

    /// I-088 S2: a runtime with no model set up reports no provider; the
    /// banner says so, where it showed `mock`.
    #[test]
    fn no_provider_says_no_model_is_set_up_and_no_agent_says_auto() {
        let info = BannerInfo::new_chat(&bare_status(), "/srv/project");

        let lines = banner_lines(&info, None, false, None);

        assert_eq!(lines[1], "no model set up");
        assert_eq!(lines[2], "agent auto · /srv/project");
    }

    #[test]
    fn a_provider_without_its_model_says_the_model_is_unknown() {
        let status = DaemonStatusResult {
            llm_provider: Some("lm-studio".into()),
            ..bare_status()
        };

        let lines = banner_lines(&BannerInfo::new_chat(&status, "/srv"), None, false, None);

        assert_eq!(lines[1], "provider lm-studio · model unknown");
    }

    #[test]
    fn a_resumed_chat_names_its_session() {
        let info = BannerInfo::resumed(&status(), "conv-42", "/srv/project");

        let lines = banner_lines(&info, None, false, None);

        assert_eq!(lines[2], "session conv-42 · /srv/project");
    }

    #[test]
    fn the_root_is_shortened_only_under_home() {
        let home = Path::new("/home/someone");
        assert_eq!(display_root("/home/someone", Some(home)), "~");
        assert_eq!(
            display_root("/home/someone/a/b", Some(home)),
            format!("~{0}a{0}b", std::path::MAIN_SEPARATOR)
        );
        assert_eq!(
            display_root("/home/someone2/a", Some(home)),
            "/home/someone2/a"
        );
        assert_eq!(display_root("/srv/a", Some(Path::new("/"))), "/srv/a");
        assert_eq!(display_root("/srv/a", None), "/srv/a");
    }

    #[test]
    fn the_mark_is_as_wide_as_declared_and_its_gradient_spans_the_accents() {
        assert_eq!(
            LOGO.iter().map(|row| row.chars().count()).max(),
            Some(LOGO_WIDTH)
        );
        assert_eq!(blend(0, LOGO_WIDTH - 1), LOGO_START);
        assert_eq!(blend(LOGO_WIDTH - 1, LOGO_WIDTH - 1), LOGO_END);
        for row in LOGO {
            assert_eq!(visible(&logo_row(row)).chars().count(), LOGO_WIDTH);
        }
    }
}
