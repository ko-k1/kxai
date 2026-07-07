use std::io::{BufWriter, Read, Write};
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, RwLock, mpsc};
use std::thread;

use anyhow::Context;
use portable_pty::{ChildKiller, MasterPty, PtySize, native_pty_system};
use tui_term::vt100;

use super::command::build_shell_command;

const DEFAULT_COLS: u16 = 80;
const DEFAULT_ROWS: u16 = 20;
const SCROLLBACK_LINES: usize = 5_000;

type ShellParser = vt100::Parser<TerminalResponder>;
pub struct ShellSession {
    parser: Arc<RwLock<ShellParser>>,
    input_tx: mpsc::Sender<Vec<u8>>,
    master: Box<dyn MasterPty>,
    process_killer: Box<dyn ChildKiller + Send + Sync>,
    output_received: Arc<AtomicBool>,
    exited: Arc<AtomicBool>,
    cols: u16,
    rows: u16,
}

impl ShellSession {
    pub fn new(cwd: &Path) -> anyhow::Result<Self> {
        let cols = DEFAULT_COLS;
        let rows = DEFAULT_ROWS;
        let pty_system = native_pty_system();
        let pair = pty_system
            .openpty(PtySize {
                rows,
                cols,
                pixel_width: 0,
                pixel_height: 0,
            })
            .context("failed to create shell PTY")?;

        let mut cmd = build_shell_command(cwd).context("failed to resolve shell command")?;
        cmd.cwd(cwd);
        cmd.env("TERM", "xterm-256color");

        let mut child = pair
            .slave
            .spawn_command(cmd)
            .context("failed to spawn shell process")?;
        let process_killer = child.clone_killer();
        drop(pair.slave);

        let (input_tx, input_rx) = mpsc::channel::<Vec<u8>>();
        let parser = Arc::new(RwLock::new(vt100::Parser::new_with_callbacks(
            rows,
            cols,
            SCROLLBACK_LINES,
            TerminalResponder::new(input_tx.clone()),
        )));
        let output_received = Arc::new(AtomicBool::new(false));
        let exited = Arc::new(AtomicBool::new(false));

        let mut reader = pair
            .master
            .try_clone_reader()
            .context("failed to clone shell PTY reader")?;
        let reader_parser = parser.clone();
        let reader_output_received = output_received.clone();
        thread::spawn(move || {
            let mut buf = [0u8; 8192];
            loop {
                match reader.read(&mut buf) {
                    Ok(0) => break,
                    Ok(n) => {
                        reader_output_received.store(true, Ordering::Relaxed);
                        if let Ok(mut parser) = reader_parser.write() {
                            parser.process(&buf[..n]);
                        }
                    }
                    Err(_) => break,
                }
            }
        });

        let mut writer = BufWriter::new(
            pair.master
                .take_writer()
                .context("failed to take shell PTY writer")?,
        );
        thread::spawn(move || {
            for bytes in input_rx {
                if writer.write_all(&bytes).is_err() || writer.flush().is_err() {
                    break;
                }
            }
        });

        let wait_exited = exited.clone();
        thread::spawn(move || {
            let _ = child.wait();
            wait_exited.store(true, Ordering::Relaxed);
        });

        Ok(Self {
            parser,
            input_tx,
            master: pair.master,
            process_killer,
            output_received,
            exited,
            cols,
            rows,
        })
    }

    pub fn is_alive(&self) -> bool {
        !self.exited.load(Ordering::Relaxed)
    }

    pub fn has_output(&self) -> bool {
        self.output_received.load(Ordering::Relaxed)
    }

    pub fn send(&self, bytes: Vec<u8>) {
        let _ = self.input_tx.send(bytes);
    }

    pub fn screen_snapshot(&self) -> Option<vt100::Screen> {
        let parser = self.parser.read().ok()?;
        Some(parser.screen().clone())
    }

    pub fn resize(&mut self, cols: u16, rows: u16) {
        let cols = cols.max(1);
        let rows = rows.max(1);
        if self.cols == cols && self.rows == rows {
            return;
        }

        if let Ok(mut parser) = self.parser.write() {
            parser.screen_mut().set_size(rows, cols);
        }
        let _ = self.master.resize(PtySize {
            rows,
            cols,
            pixel_width: 0,
            pixel_height: 0,
        });
        self.cols = cols;
        self.rows = rows;
    }
}

impl Drop for ShellSession {
    fn drop(&mut self) {
        if self.is_alive() {
            let _ = self.process_killer.kill();
        }
    }
}
#[derive(Clone)]
struct TerminalResponder {
    input_tx: mpsc::Sender<Vec<u8>>,
}

impl TerminalResponder {
    fn new(input_tx: mpsc::Sender<Vec<u8>>) -> Self {
        Self { input_tx }
    }

    fn respond(&self, response: impl Into<Vec<u8>>) {
        let _ = self.input_tx.send(response.into());
    }
}

impl vt100::Callbacks for TerminalResponder {
    fn unhandled_csi(
        &mut self,
        screen: &mut vt100::Screen,
        i1: Option<u8>,
        _i2: Option<u8>,
        params: &[&[u16]],
        c: char,
    ) {
        match (i1, c, first_csi_param(params, 0)) {
            (None, 'c', 0) => self.respond(b"\x1b[?1;2c".to_vec()),
            (Some(b'>'), 'c', 0) => self.respond(b"\x1b[>0;0;0c".to_vec()),
            (None, 'n', 5) => self.respond(b"\x1b[0n".to_vec()),
            (None, 'n', 6) => {
                let (row, col) = screen.cursor_position();
                self.respond(format!("\x1b[{};{}R", row + 1, col + 1).into_bytes());
            }
            (Some(b'?'), 'n', 6) => {
                let (row, col) = screen.cursor_position();
                self.respond(format!("\x1b[?{};{}R", row + 1, col + 1).into_bytes());
            }
            (None, 't', 11) => self.respond(b"\x1b[1t".to_vec()),
            (None, 't', 14) => self.respond(b"\x1b[4;0;0t".to_vec()),
            (None, 't', 16) => self.respond(b"\x1b[6;0;0t".to_vec()),
            (None, 't', 18) => {
                let (rows, cols) = screen.size();
                self.respond(format!("\x1b[8;{rows};{cols}t").into_bytes());
            }
            _ => {}
        }
    }
}

fn first_csi_param(params: &[&[u16]], default: u16) -> u16 {
    params
        .first()
        .and_then(|param| param.first())
        .copied()
        .unwrap_or(default)
}

#[cfg(test)]
mod tests {
    use super::*;
    fn parser_responses_for(stream: &[u8]) -> Vec<Vec<u8>> {
        let (tx, rx) = mpsc::channel();
        let mut parser = vt100::Parser::new_with_callbacks(20, 80, 0, TerminalResponder::new(tx));
        parser.process(stream);
        rx.try_iter().collect()
    }

    #[test]
    fn terminal_responder_answers_cursor_position_report() {
        assert_eq!(
            parser_responses_for(b"\x1b[6n"),
            vec![b"\x1b[1;1R".to_vec()]
        );
    }

    #[test]
    fn terminal_responder_answers_device_attributes() {
        assert_eq!(
            parser_responses_for(b"\x1b[c"),
            vec![b"\x1b[?1;2c".to_vec()]
        );
        assert_eq!(
            parser_responses_for(b"\x1b[>c"),
            vec![b"\x1b[>0;0;0c".to_vec()]
        );
    }

    #[test]
    fn terminal_responder_answers_window_size_report() {
        assert_eq!(
            parser_responses_for(b"\x1b[18t"),
            vec![b"\x1b[8;20;80t".to_vec()]
        );
    }
}
