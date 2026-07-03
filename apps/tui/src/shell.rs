use std::io::{BufWriter, Read, Write};
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, RwLock, mpsc};
use std::thread;

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use portable_pty::{CommandBuilder, MasterPty, PtySize, native_pty_system};
use tui_term::vt100;

const DEFAULT_COLS: u16 = 80;
const DEFAULT_ROWS: u16 = 20;
const SCROLLBACK_LINES: usize = 5_000;

#[derive(Debug, Eq, PartialEq)]
pub enum ShellKeyAction {
    Hide,
    Send(Vec<u8>),
    Ignore,
}

pub struct ShellSession {
    parser: Arc<RwLock<vt100::Parser>>,
    input_tx: mpsc::Sender<Vec<u8>>,
    master: Box<dyn MasterPty>,
    exited: Arc<AtomicBool>,
    cols: u16,
    rows: u16,
}

impl ShellSession {
    pub fn new(cwd: &Path) -> anyhow::Result<Self> {
        let cols = DEFAULT_COLS;
        let rows = DEFAULT_ROWS;
        let pty_system = native_pty_system();
        let pair = pty_system.openpty(PtySize {
            rows,
            cols,
            pixel_width: 0,
            pixel_height: 0,
        })?;

        let mut cmd = CommandBuilder::new_default_prog();
        cmd.cwd(cwd);
        cmd.env("TERM", "xterm-256color");

        let mut child = pair.slave.spawn_command(cmd)?;
        drop(pair.slave);

        let parser = Arc::new(RwLock::new(vt100::Parser::new(
            rows,
            cols,
            SCROLLBACK_LINES,
        )));
        let exited = Arc::new(AtomicBool::new(false));

        let mut reader = pair.master.try_clone_reader()?;
        let reader_parser = parser.clone();
        thread::spawn(move || {
            let mut buf = [0u8; 8192];
            loop {
                match reader.read(&mut buf) {
                    Ok(0) => break,
                    Ok(n) => {
                        if let Ok(mut parser) = reader_parser.write() {
                            parser.process(&buf[..n]);
                        }
                    }
                    Err(_) => break,
                }
            }
        });

        let (input_tx, input_rx) = mpsc::channel::<Vec<u8>>();
        let mut writer = BufWriter::new(pair.master.take_writer()?);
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
            exited,
            cols,
            rows,
        })
    }

    pub fn is_alive(&self) -> bool {
        !self.exited.load(Ordering::Relaxed)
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

pub fn key_event_to_shell_action(key: &KeyEvent) -> ShellKeyAction {
    if matches!(key.code, KeyCode::Char('x' | 'X')) && key.modifiers.contains(KeyModifiers::CONTROL)
    {
        return ShellKeyAction::Hide;
    }

    let bytes = match key.code {
        KeyCode::Char(ch) => char_key_bytes(ch, key.modifiers),
        #[cfg(unix)]
        KeyCode::Enter => vec![b'\n'],
        #[cfg(windows)]
        KeyCode::Enter => vec![b'\r', b'\n'],
        KeyCode::Backspace => vec![8],
        KeyCode::Left => vec![27, 91, 68],
        KeyCode::Right => vec![27, 91, 67],
        KeyCode::Up => vec![27, 91, 65],
        KeyCode::Down => vec![27, 91, 66],
        KeyCode::Tab => vec![9],
        KeyCode::BackTab => vec![27, 91, 90],
        KeyCode::Home => vec![27, 91, 72],
        KeyCode::End => vec![27, 91, 70],
        KeyCode::PageUp => vec![27, 91, 53, 126],
        KeyCode::PageDown => vec![27, 91, 54, 126],
        KeyCode::Delete => vec![27, 91, 51, 126],
        KeyCode::Insert => vec![27, 91, 50, 126],
        KeyCode::Esc => vec![27],
        _ => return ShellKeyAction::Ignore,
    };

    ShellKeyAction::Send(bytes)
}

fn char_key_bytes(ch: char, modifiers: KeyModifiers) -> Vec<u8> {
    if modifiers.contains(KeyModifiers::CONTROL) {
        if let Some(byte) = control_byte_for(ch) {
            return vec![byte];
        }
    }

    let mut bytes = Vec::new();
    if modifiers.contains(KeyModifiers::ALT) {
        bytes.push(27);
    }
    let mut encoded = [0u8; 4];
    bytes.extend_from_slice(ch.encode_utf8(&mut encoded).as_bytes());
    bytes
}

fn control_byte_for(ch: char) -> Option<u8> {
    let upper = ch.to_ascii_uppercase();
    match upper {
        '2' | '@' | ' ' => Some(0),
        '3' | '[' => Some(27),
        '4' | '\\' => Some(28),
        '5' | ']' => Some(29),
        '6' | '^' => Some(30),
        '7' | '-' | '_' => Some(31),
        'A'..='Z' => Some(upper as u8 - b'@'),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ctrl_x_hides_shell() {
        let key = KeyEvent::new(KeyCode::Char('x'), KeyModifiers::CONTROL);
        assert_eq!(key_event_to_shell_action(&key), ShellKeyAction::Hide);
    }

    #[test]
    fn encodes_common_shell_keys() {
        assert_eq!(
            key_event_to_shell_action(&KeyEvent::new(KeyCode::Char('c'), KeyModifiers::CONTROL)),
            ShellKeyAction::Send(vec![3])
        );
        assert_eq!(
            key_event_to_shell_action(&KeyEvent::new(KeyCode::Left, KeyModifiers::NONE)),
            ShellKeyAction::Send(vec![27, 91, 68])
        );
        assert_eq!(
            key_event_to_shell_action(&KeyEvent::new(KeyCode::Char('$'), KeyModifiers::SHIFT)),
            ShellKeyAction::Send(b"$".to_vec())
        );
    }
}
