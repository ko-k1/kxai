//! Ask the terminal how it measures grapheme widths (ADR-0011 spike).
//!
//! Run inside each terminal to record:
//! `cargo run -p koteli --example width_probe`
//!
//! Prints the DECRQM `?2027` (grapheme cluster mode) and XTVERSION answers,
//! then how many cells the terminal advances for graphemes that terminals
//! disagree on, measured with a cursor position report.

use std::io::{self, Read, Write};
use std::sync::mpsc::{self, Receiver};
use std::time::Duration;

use ratatui::buffer::CellWidth;

/// Graphemes terminals size differently.
const PROBES: &[(&str, &str)] = &[
    ("play VS16", "\u{25B6}\u{FE0F}"),
    ("keycap", "1\u{FE0F}\u{20E3}"),
    ("ZWJ family", "\u{1F468}\u{200D}\u{1F469}\u{200D}\u{1F467}"),
    ("skin tone", "\u{1F44D}\u{1F3FD}"),
    ("flag", "\u{1F1EF}\u{1F1F5}"),
    ("CJK", "\u{6F22}"),
];

/// Bytes the terminal sends back until it has been quiet for a while.
fn reply(input: &Receiver<u8>) -> Vec<u8> {
    let mut bytes = Vec::new();
    while let Ok(byte) = input.recv_timeout(Duration::from_millis(300)) {
        bytes.push(byte);
    }
    bytes
}

fn ask(out: &mut impl Write, input: &Receiver<u8>, query: &str) -> io::Result<Vec<u8>> {
    out.write_all(query.as_bytes())?;
    out.flush()?;
    Ok(reply(input))
}

/// The column of a cursor position report `ESC [ row ; column R`.
fn reported_column(reply: &[u8]) -> Option<u16> {
    let text = String::from_utf8_lossy(reply);
    let report = &text[text.rfind('\x1b')?..];
    let column = report.strip_suffix('R')?.rsplit(';').next()?;
    column.parse().ok()
}

fn main() -> io::Result<()> {
    let (sender, input) = mpsc::channel();
    // WHY: stdin has no read timeout; a thread forwards bytes so each query
    // can wait a bounded time for a terminal that never answers. The process
    // exits with the thread still blocked, which ends it.
    std::thread::spawn(move || {
        let mut stdin = io::stdin();
        let mut byte = [0u8; 1];
        while matches!(stdin.read(&mut byte), Ok(1)) {
            if sender.send(byte[0]).is_err() {
                break;
            }
        }
    });

    crossterm::terminal::enable_raw_mode()?;
    let mut out = io::stdout();
    let result = (|| -> io::Result<Vec<String>> {
        let mut lines = Vec::new();
        let decrqm = ask(&mut out, &input, "\x1b[?2027$p")?;
        lines.push(format!(
            "DECRQM ?2027: {:?} (1 set, 2 reset but supported, 0 or no answer unsupported)",
            String::from_utf8_lossy(&decrqm)
        ));
        let version = ask(&mut out, &input, "\x1b[>0q")?;
        lines.push(format!(
            "XTVERSION: {:?}",
            String::from_utf8_lossy(&version)
        ));
        for (name, grapheme) in PROBES {
            let ratatui_width = grapheme.cell_width();
            let report = ask(&mut out, &input, &format!("\r\x1b[2K{grapheme}\x1b[6n"))?;
            let advance = reported_column(&report).map(|column| column.saturating_sub(1));
            lines.push(match advance {
                Some(cells) => format!(
                    "{name:<11} advances {cells} cell(s); ratatui sizes it {ratatui_width}{}",
                    if cells == ratatui_width {
                        ""
                    } else {
                        "  <- disagrees"
                    }
                ),
                None => format!("{name:<11} no cursor report"),
            });
        }
        out.write_all(b"\r\x1b[2K")?;
        Ok(lines)
    })();
    crossterm::terminal::disable_raw_mode()?;
    for line in result? {
        println!("{line}");
    }
    for (key, value) in std::env::vars() {
        if matches!(
            key.as_str(),
            "TERM" | "TERM_PROGRAM" | "TERM_PROGRAM_VERSION" | "TMUX" | "STY"
        ) {
            println!("{key}={value}");
        }
    }
    Ok(())
}
