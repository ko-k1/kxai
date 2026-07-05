#[cfg(windows)]
use std::ffi::{OsStr, OsString};
use std::io::{BufWriter, Read, Write};
use std::path::Path;
#[cfg(windows)]
use std::path::{Component, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, RwLock, mpsc};
use std::thread;

use anyhow::Context;
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use portable_pty::{ChildKiller, CommandBuilder, MasterPty, PtySize, native_pty_system};
use tui_term::vt100;

const DEFAULT_COLS: u16 = 80;
const DEFAULT_ROWS: u16 = 20;
const SCROLLBACK_LINES: usize = 5_000;

type ShellParser = vt100::Parser<TerminalResponder>;

#[derive(Debug, Eq, PartialEq)]
pub enum ShellKeyAction {
    Hide,
    Send(Vec<u8>),
    Ignore,
}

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

#[cfg(not(windows))]
fn build_shell_command(_cwd: &Path) -> anyhow::Result<CommandBuilder> {
    Ok(CommandBuilder::new_default_prog())
}

#[cfg(windows)]
fn build_shell_command(_cwd: &Path) -> anyhow::Result<CommandBuilder> {
    let spec = ShellSpec::resolve()?;
    let mut cmd = CommandBuilder::new(spec.program.as_os_str());
    cmd.args(spec.args);
    Ok(cmd)
}

#[cfg(windows)]
#[derive(Debug, Eq, PartialEq)]
struct ShellSpec {
    program: PathBuf,
    args: Vec<OsString>,
}

#[cfg(windows)]
impl ShellSpec {
    fn resolve() -> anyhow::Result<Self> {
        resolve_windows_shell(&WindowsShellEnv::from_process(), &Path::is_file)
    }

    fn new(program: PathBuf) -> Self {
        let args = shell_args_for(&program);
        Self { program, args }
    }
}

#[cfg(windows)]
#[derive(Clone, Debug, Default)]
struct WindowsShellEnv {
    tui_shell: Option<OsString>,
    path: Option<OsString>,
    pathext: Option<OsString>,
    comspec: Option<OsString>,
    system_root: Option<OsString>,
}

#[cfg(windows)]
impl WindowsShellEnv {
    fn from_process() -> Self {
        Self {
            tui_shell: std::env::var_os("KXAI_TUI_SHELL"),
            path: std::env::var_os("PATH"),
            pathext: std::env::var_os("PATHEXT"),
            comspec: std::env::var_os("ComSpec"),
            system_root: std::env::var_os("SystemRoot"),
        }
    }
}

#[cfg(windows)]
fn resolve_windows_shell(
    env: &WindowsShellEnv,
    is_file: &impl Fn(&Path) -> bool,
) -> anyhow::Result<ShellSpec> {
    if let Some(program) = env.tui_shell.as_deref() {
        if let Some(program) = resolve_executable(program, env, is_file) {
            return Ok(ShellSpec::new(program));
        }

        anyhow::bail!(
            "KXAI_TUI_SHELL is set to '{}' but it could not be resolved as an executable; set it to an executable path/name, not a full command line, or unset it to use the default shell",
            program.to_string_lossy()
        );
    }

    for program in [OsStr::new("pwsh.exe"), OsStr::new("powershell.exe")] {
        if let Some(program) = resolve_executable(program, env, is_file) {
            return Ok(ShellSpec::new(program));
        }
    }

    if let Some(program) = env.comspec.as_deref()
        && let Some(program) = resolve_executable(program, env, is_file)
    {
        return Ok(ShellSpec::new(program));
    }

    if let Some(program) = resolve_executable(OsStr::new("cmd.exe"), env, is_file) {
        return Ok(ShellSpec::new(program));
    }

    anyhow::bail!(
        "failed to resolve a Windows shell; tried pwsh.exe, powershell.exe, ComSpec, and cmd.exe"
    )
}

#[cfg(windows)]
fn resolve_executable(
    program: &OsStr,
    env: &WindowsShellEnv,
    is_file: &impl Fn(&Path) -> bool,
) -> Option<PathBuf> {
    if program.is_empty() {
        return None;
    }

    let program = PathBuf::from(program);
    if is_bare_program(&program) {
        for dir in search_dirs_for(&program, env) {
            let candidate = dir.join(&program);
            if let Some(path) = first_existing_executable_variant(&candidate, env, is_file) {
                return Some(path);
            }
        }
        return None;
    }

    first_existing_executable_variant(&program, env, is_file)
}

#[cfg(windows)]
fn first_existing_executable_variant(
    program: &Path,
    env: &WindowsShellEnv,
    is_file: &impl Fn(&Path) -> bool,
) -> Option<PathBuf> {
    executable_variants(program, env)
        .into_iter()
        .find(|path| is_file(path))
}

#[cfg(windows)]
fn executable_variants(program: &Path, env: &WindowsShellEnv) -> Vec<PathBuf> {
    if program.extension().is_some() {
        return vec![program.to_path_buf()];
    }

    let mut variants = vec![program.to_path_buf()];
    variants.extend(pathexts(env).into_iter().map(|extension| {
        let mut path = program.to_path_buf();
        path.set_extension(extension);
        path
    }));
    variants
}

#[cfg(windows)]
fn pathexts(env: &WindowsShellEnv) -> Vec<OsString> {
    let raw = env
        .pathext
        .as_deref()
        .unwrap_or_else(|| OsStr::new(".COM;.EXE;.BAT;.CMD"));
    raw.to_string_lossy()
        .split(';')
        .filter_map(|extension| {
            let extension = extension.trim().trim_start_matches('.');
            (!extension.is_empty()).then(|| OsString::from(extension))
        })
        .collect()
}

#[cfg(windows)]
fn search_dirs_for(program: &Path, env: &WindowsShellEnv) -> Vec<PathBuf> {
    let mut dirs: Vec<PathBuf> = env
        .path
        .as_deref()
        .map(std::env::split_paths)
        .into_iter()
        .flatten()
        .collect();

    if is_builtin_windows_shell(program)
        && let Some(system_root) = env.system_root.as_deref()
        && !system_root.is_empty()
    {
        dirs.push(PathBuf::from(system_root).join("System32"));
    }

    dirs
}

#[cfg(windows)]
fn is_bare_program(program: &Path) -> bool {
    program
        .components()
        .all(|component| matches!(component, Component::Normal(_)))
        && program.components().count() == 1
}

#[cfg(windows)]
fn is_builtin_windows_shell(program: &Path) -> bool {
    let Some(name) = program.file_name() else {
        return false;
    };
    let name = name.to_string_lossy();
    name.eq_ignore_ascii_case("cmd")
        || name.eq_ignore_ascii_case("cmd.exe")
        || name.eq_ignore_ascii_case("powershell")
        || name.eq_ignore_ascii_case("powershell.exe")
}

#[cfg(windows)]
fn shell_args_for(program: &Path) -> Vec<OsString> {
    let Some(name) = program.file_name() else {
        return Vec::new();
    };
    let name = name.to_string_lossy();
    if name.eq_ignore_ascii_case("pwsh")
        || name.eq_ignore_ascii_case("pwsh.exe")
        || name.eq_ignore_ascii_case("powershell")
        || name.eq_ignore_ascii_case("powershell.exe")
    {
        vec![OsString::from("-NoLogo")]
    } else {
        Vec::new()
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
    if modifiers.contains(KeyModifiers::CONTROL)
        && let Some(byte) = control_byte_for(ch)
    {
        return vec![byte];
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
    #[cfg(windows)]
    use std::collections::HashSet;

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

    #[cfg(windows)]
    fn env_for_test() -> WindowsShellEnv {
        WindowsShellEnv {
            path: Some(OsString::from(r"C:\bin;C:\Windows\System32")),
            pathext: Some(OsString::from(".EXE;.CMD")),
            system_root: Some(OsString::from(r"C:\Windows")),
            ..Default::default()
        }
    }

    #[cfg(windows)]
    fn existing(paths: &[&str]) -> impl Fn(&Path) -> bool {
        let paths: HashSet<PathBuf> = paths.iter().map(PathBuf::from).collect();
        move |path| paths.contains(path)
    }

    #[cfg(windows)]
    #[test]
    fn kxai_tui_shell_wins_when_valid() {
        let mut env = env_for_test();
        env.tui_shell = Some(OsString::from("custom.exe"));
        let spec =
            resolve_windows_shell(&env, &existing(&[r"C:\bin\custom.exe", r"C:\bin\pwsh.exe"]))
                .unwrap();

        assert_eq!(spec.program, PathBuf::from(r"C:\bin\custom.exe"));
        assert!(spec.args.is_empty());
    }

    #[cfg(windows)]
    #[test]
    fn invalid_kxai_tui_shell_returns_error() {
        let mut env = env_for_test();
        env.tui_shell = Some(OsString::from("pwsh.exe -NoLogo"));
        let err = resolve_windows_shell(&env, &existing(&[r"C:\bin\pwsh.exe"]))
            .expect_err("invalid override should not fall back");

        assert!(err.to_string().contains("KXAI_TUI_SHELL"));
    }

    #[cfg(windows)]
    #[test]
    fn windows_fallback_prefers_pwsh_then_powershell() {
        let env = env_for_test();
        let spec = resolve_windows_shell(
            &env,
            &existing(&[
                r"C:\bin\pwsh.exe",
                r"C:\bin\powershell.exe",
                r"C:\Windows\System32\cmd.exe",
            ]),
        )
        .unwrap();

        assert_eq!(spec.program, PathBuf::from(r"C:\bin\pwsh.exe"));
        assert_eq!(spec.args, vec![OsString::from("-NoLogo")]);

        let spec = resolve_windows_shell(
            &env,
            &existing(&[r"C:\bin\powershell.exe", r"C:\Windows\System32\cmd.exe"]),
        )
        .unwrap();

        assert_eq!(spec.program, PathBuf::from(r"C:\bin\powershell.exe"));
        assert_eq!(spec.args, vec![OsString::from("-NoLogo")]);
    }

    #[cfg(windows)]
    #[test]
    fn windows_fallback_uses_comspec_then_cmd() {
        let mut env = env_for_test();
        env.comspec = Some(OsString::from(r"C:\tools\cmd.exe"));
        let spec = resolve_windows_shell(
            &env,
            &existing(&[r"C:\tools\cmd.exe", r"C:\Windows\System32\cmd.exe"]),
        )
        .unwrap();

        assert_eq!(spec.program, PathBuf::from(r"C:\tools\cmd.exe"));
        assert!(spec.args.is_empty());

        env.comspec = Some(OsString::from(r"C:\missing\cmd.exe"));
        let spec =
            resolve_windows_shell(&env, &existing(&[r"C:\Windows\System32\cmd.exe"])).unwrap();

        assert_eq!(spec.program, PathBuf::from(r"C:\Windows\System32\cmd.exe"));
        assert!(spec.args.is_empty());
    }

    #[cfg(windows)]
    #[test]
    fn pathext_is_used_for_extensionless_candidates() {
        let mut env = env_for_test();
        env.tui_shell = Some(OsString::from("custom"));
        let spec = resolve_windows_shell(&env, &existing(&[r"C:\bin\custom.EXE"])).unwrap();

        assert_eq!(spec.program, PathBuf::from(r"C:\bin\custom.EXE"));
        assert!(spec.args.is_empty());
    }
}
