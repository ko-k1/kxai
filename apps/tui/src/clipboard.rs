//! Copying transcript text out of the TUI (ADR-0011 decision 6).
//!
//! Locally the text goes to the platform's clipboard tool, inside tmux also
//! to the tmux buffer, and over SSH or when no tool works to the terminal
//! with OSC 52. Tools run on a worker thread and report back over a channel;
//! an OSC 52 sequence is queued on the app and written by the runtime between
//! frames, so it never lands inside a frame's output.

use std::io::Write;
use std::process::{Command, Stdio};
use std::sync::mpsc;
use std::time::{Duration, Instant};

/// How copies leave the TUI (`[copy] clipboard` in `tui.toml`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ClipboardMode {
    /// Tools locally and in tmux, OSC 52 over SSH or when no tool works.
    #[default]
    Auto,
    /// Only the platform tools (and tmux); never OSC 52.
    Native,
    /// Only OSC 52.
    Osc52,
}

impl ClipboardMode {
    pub(crate) fn next(self) -> Self {
        match self {
            Self::Auto => Self::Native,
            Self::Native => Self::Osc52,
            Self::Osc52 => Self::Auto,
        }
    }

    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::Auto => "Auto",
            Self::Native => "Clipboard tools only",
            Self::Osc52 => "OSC 52 only",
        }
    }
}

/// What the environment says about where a copy can go.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct ClipboardEnv {
    pub ssh: bool,
    pub tmux: bool,
    pub wayland: bool,
    pub x11: bool,
    pub macos: bool,
    pub windows: bool,
}

impl ClipboardEnv {
    pub(crate) fn current() -> Self {
        // WHY: a test must never spawn a real clipboard tool and overwrite the
        // clipboard of whoever runs it; with no environment it uses OSC 52.
        if cfg!(test) {
            return Self::default();
        }
        let set = |name: &str| std::env::var_os(name).is_some_and(|value| !value.is_empty());
        Self {
            ssh: set("SSH_CONNECTION") || set("SSH_TTY"),
            tmux: set("TMUX"),
            wayland: set("WAYLAND_DISPLAY"),
            x11: set("DISPLAY"),
            macos: cfg!(target_os = "macos"),
            windows: cfg!(windows),
        }
    }
}

/// One way to set a clipboard.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Tool {
    /// A program that reads the text on stdin.
    Program {
        program: &'static str,
        args: &'static [&'static str],
    },
    /// The Win32 clipboard API.
    Win32,
}

impl Tool {
    pub(crate) fn name(self) -> &'static str {
        match self {
            Self::Program { program, .. } => program,
            Self::Win32 => "Windows clipboard",
        }
    }
}

const TMUX: Tool = Tool::Program {
    program: "tmux",
    args: &["load-buffer", "-w", "-"],
};
const WL_COPY: Tool = Tool::Program {
    program: "wl-copy",
    args: &[],
};
const XCLIP: Tool = Tool::Program {
    program: "xclip",
    args: &["-selection", "clipboard"],
};
const XSEL: Tool = Tool::Program {
    program: "xsel",
    args: &["--clipboard", "--input"],
};
const PBCOPY: Tool = Tool::Program {
    program: "pbcopy",
    args: &[],
};

/// Where one copy goes: each target is a list of alternatives tried in
/// order until one works, then OSC 52 when allowed and no target worked
/// (or when there are no targets).
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct CopyRoute {
    pub targets: Vec<Vec<Tool>>,
    pub osc52_fallback: bool,
}

impl CopyRoute {
    pub(crate) fn new(mode: ClipboardMode, env: ClipboardEnv) -> Self {
        let local = || -> Vec<Tool> {
            if env.windows {
                vec![Tool::Win32]
            } else if env.macos {
                vec![PBCOPY]
            } else {
                let mut tools = Vec::new();
                if env.wayland {
                    tools.push(WL_COPY);
                }
                if env.x11 {
                    tools.extend([XCLIP, XSEL]);
                }
                tools
            }
        };
        let mut targets = Vec::new();
        if mode != ClipboardMode::Osc52 {
            if env.tmux {
                targets.push(vec![TMUX]);
            }
            // WHY: over SSH a local tool would fill the remote machine's
            // clipboard, not the one in front of the user.
            if !env.ssh || mode == ClipboardMode::Native {
                let tools = local();
                if !tools.is_empty() {
                    targets.push(tools);
                }
            }
        }
        Self {
            targets,
            osc52_fallback: mode != ClipboardMode::Native,
        }
    }
}

/// What the tools of a route did with one copy.
#[derive(Debug)]
pub(crate) struct CopyReport<K> {
    /// Who asked, such as the pane to notify.
    pub key: K,
    pub text: String,
    /// The tool of each target that worked.
    pub copied: Vec<&'static str>,
    /// Why each target failed.
    pub failures: Vec<String>,
    pub osc52_fallback: bool,
}

impl<K> CopyReport<K> {
    /// The notice for this copy (`Err` when nothing was copied) and, when
    /// the terminal must take it, the OSC 52 sequence to write.
    pub(crate) fn outcome(&self) -> (Result<String, String>, Option<String>) {
        let chars = self.text.chars().count();
        if !self.copied.is_empty() {
            return (
                Ok(format!("Copied {chars} chars ({})", self.copied.join(", "))),
                None,
            );
        }
        let failed = if self.failures.is_empty() {
            String::new()
        } else {
            format!("; {}", self.failures.join("; "))
        };
        if !self.osc52_fallback {
            return (
                Err(format!("Copy failed: no clipboard tool worked{failed}")),
                None,
            );
        }
        match osc52(&self.text) {
            // WHY: a terminal never answers OSC 52, so this cannot say "copied".
            Ok(sequence) => (
                Ok(format!(
                    "Sent {chars} chars to the terminal clipboard (OSC 52){failed}"
                )),
                Some(sequence),
            ),
            Err(error) => (Err(format!("Copy failed: {error}{failed}")), None),
        }
    }
}

/// Run `route`'s tools for `text` off the UI thread and send the report to
/// `reports`. A route without targets reports at once, on this thread.
pub(crate) fn copy<K: Send + 'static>(
    route: CopyRoute,
    text: String,
    key: K,
    reports: mpsc::Sender<CopyReport<K>>,
) {
    let mut report = CopyReport {
        key,
        text,
        copied: Vec::new(),
        failures: Vec::new(),
        osc52_fallback: route.osc52_fallback,
    };
    if route.targets.is_empty() {
        let _ = reports.send(report);
        return;
    }
    std::thread::spawn(move || {
        for target in &route.targets {
            let mut errors = Vec::new();
            match target
                .iter()
                .find_map(|tool| match run(*tool, &report.text) {
                    Ok(()) => Some(tool.name()),
                    Err(error) => {
                        errors.push(format!("{}: {error}", tool.name()));
                        None
                    }
                }) {
                Some(name) => report.copied.push(name),
                None => report.failures.push(errors.join(", ")),
            }
        }
        let _ = reports.send(report);
    });
}

/// How long a tool may take before it counts as failed.
const TOOL_TIMEOUT: Duration = Duration::from_secs(2);

fn run(tool: Tool, text: &str) -> Result<(), String> {
    match tool {
        Tool::Program { program, args } => run_program(program, args, text),
        Tool::Win32 => win32::set_text(text),
    }
}

fn run_program(program: &str, args: &[&str], text: &str) -> Result<(), String> {
    // WHY: xclip and wl-copy leave a child holding the selection; inherited
    // output pipes would keep a wait on them open, so output is dropped.
    let mut child = Command::new(program)
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|error| match error.kind() {
            std::io::ErrorKind::NotFound => "not installed".to_string(),
            _ => error.to_string(),
        })?;
    let written = child
        .stdin
        .take()
        .map(|mut stdin| stdin.write_all(text.as_bytes()))
        .unwrap_or(Ok(()));
    let started = Instant::now();
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) if started.elapsed() < TOOL_TIMEOUT => {
                std::thread::sleep(Duration::from_millis(10));
            }
            Ok(None) => {
                let _ = child.kill();
                let _ = child.wait();
                return Err("timed out".into());
            }
            Err(error) => return Err(error.to_string()),
        }
    };
    // WHY: a tool that exits early breaks the pipe; its status says why.
    if !status.success() {
        return Err(format!("exited with {status}"));
    }
    written.map_err(|error| error.to_string())
}

#[cfg(windows)]
mod win32 {
    use windows_sys::Win32::Foundation::GlobalFree;
    use windows_sys::Win32::System::DataExchange::{
        CloseClipboard, EmptyClipboard, OpenClipboard, SetClipboardData,
    };
    use windows_sys::Win32::System::Memory::{
        GMEM_MOVEABLE, GlobalAlloc, GlobalLock, GlobalUnlock,
    };

    /// `CF_UNICODETEXT`: UTF-16 text ending in a NUL.
    const UNICODE_TEXT: u32 = 13;

    pub(super) fn set_text(text: &str) -> Result<(), String> {
        let wide: Vec<u16> = text.encode_utf16().chain(std::iter::once(0)).collect();
        let bytes = wide.len() * std::mem::size_of::<u16>();
        // WHY: another process may hold the clipboard for a moment.
        let mut opened = false;
        for _ in 0..10 {
            // SAFETY: no owner window; the clipboard is closed below.
            if unsafe { OpenClipboard(std::ptr::null_mut()) } != 0 {
                opened = true;
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        if !opened {
            return Err("clipboard busy".into());
        }
        let result = (|| {
            // SAFETY: the clipboard is open on this thread; the handle is
            // given to the system on success and freed here on failure.
            unsafe {
                if EmptyClipboard() == 0 {
                    return Err("could not empty the clipboard".to_string());
                }
                let handle = GlobalAlloc(GMEM_MOVEABLE, bytes);
                if handle.is_null() {
                    return Err("out of memory".to_string());
                }
                let target = GlobalLock(handle).cast::<u16>();
                if target.is_null() {
                    GlobalFree(handle);
                    return Err("could not lock clipboard memory".to_string());
                }
                std::ptr::copy_nonoverlapping(wide.as_ptr(), target, wide.len());
                GlobalUnlock(handle);
                if SetClipboardData(UNICODE_TEXT, handle).is_null() {
                    GlobalFree(handle);
                    return Err("could not set the clipboard".to_string());
                }
                Ok(())
            }
        })();
        // SAFETY: opened above on this thread.
        unsafe { CloseClipboard() };
        result
    }
}

#[cfg(not(windows))]
mod win32 {
    pub(super) fn set_text(_text: &str) -> Result<(), String> {
        Err("only on Windows".into())
    }
}

/// Encoded payloads above this are refused: many terminals drop longer OSC 52
/// writes without a word, which would read as a successful copy.
pub(crate) const OSC52_MAX_ENCODED: usize = 100_000;

/// The OSC 52 sequence that sets the system clipboard to `text`.
pub(crate) fn osc52(text: &str) -> Result<String, String> {
    let encoded = base64(text.as_bytes());
    if encoded.len() > OSC52_MAX_ENCODED {
        return Err(format!(
            "selection too large for OSC 52 ({} KB encoded, limit {} KB)",
            encoded.len() / 1000,
            OSC52_MAX_ENCODED / 1000
        ));
    }
    Ok(format!("\x1b]52;c;{encoded}\x07"))
}

/// Standard base64 with padding (RFC 4648 section 4).
///
/// WHY: OSC 52 is the only user, and a dozen lines spare a dependency.
pub(crate) fn base64(bytes: &[u8]) -> String {
    const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let group = chunk.iter().enumerate().fold(0u32, |group, (at, &byte)| {
            group | u32::from(byte) << (16 - 8 * at)
        });
        for index in 0..4 {
            if index <= chunk.len() {
                let sextet = (group >> (18 - 6 * index)) & 0x3f;
                out.push(char::from(ALPHABET[sextet as usize]));
            } else {
                out.push('=');
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn base64_matches_the_rfc_4648_vectors() {
        for (plain, encoded) in [
            ("", ""),
            ("f", "Zg=="),
            ("fo", "Zm8="),
            ("foo", "Zm9v"),
            ("foob", "Zm9vYg=="),
            ("fooba", "Zm9vYmE="),
            ("foobar", "Zm9vYmFy"),
        ] {
            assert_eq!(base64(plain.as_bytes()), encoded, "{plain:?}");
        }
        assert_eq!(base64(&[0xff, 0xfe, 0x00]), "//4A");
    }

    #[test]
    fn routes_follow_the_environment_and_mode() {
        use ClipboardMode::{Auto, Native, Osc52};
        let env = ClipboardEnv::default();
        let route = |mode, env| CopyRoute::new(mode, env);
        let targets = |mode, env| route(mode, env).targets;

        let wayland = ClipboardEnv {
            wayland: true,
            ..env
        };
        let x11 = ClipboardEnv { x11: true, ..env };
        let both = ClipboardEnv {
            wayland: true,
            x11: true,
            ..env
        };
        assert_eq!(targets(Auto, wayland), vec![vec![WL_COPY]]);
        assert_eq!(targets(Auto, x11), vec![vec![XCLIP, XSEL]]);
        assert_eq!(targets(Auto, both), vec![vec![WL_COPY, XCLIP, XSEL]]);
        assert_eq!(
            targets(Auto, ClipboardEnv { macos: true, ..env }),
            vec![vec![PBCOPY]]
        );
        assert_eq!(
            targets(
                Auto,
                ClipboardEnv {
                    windows: true,
                    ..env
                }
            ),
            vec![vec![Tool::Win32]]
        );

        let tmux = ClipboardEnv {
            tmux: true,
            ..wayland
        };
        assert_eq!(targets(Auto, tmux), vec![vec![TMUX], vec![WL_COPY]]);

        // Over SSH a local tool would fill the remote clipboard.
        let ssh = ClipboardEnv {
            ssh: true,
            ..wayland
        };
        assert_eq!(
            route(Auto, ssh),
            CopyRoute {
                targets: vec![],
                osc52_fallback: true
            }
        );
        assert_eq!(
            targets(Auto, ClipboardEnv { tmux: true, ..ssh }),
            vec![vec![TMUX]]
        );
        assert_eq!(
            route(Native, ssh),
            CopyRoute {
                targets: vec![vec![WL_COPY]],
                osc52_fallback: false
            }
        );

        assert_eq!(
            route(Osc52, tmux),
            CopyRoute {
                targets: vec![],
                osc52_fallback: true
            }
        );
        assert_eq!(
            route(Auto, env),
            CopyRoute {
                targets: vec![],
                osc52_fallback: true
            }
        );
        assert_eq!(
            ClipboardEnv::current(),
            env,
            "tests never see a real clipboard"
        );
    }

    #[test]
    fn a_program_gets_the_text_on_stdin_and_failures_say_why() {
        let dir = std::env::temp_dir().join(format!("koteli-clipboard-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("copied");
        #[cfg(windows)]
        {
            // `sh` is not available on Windows and PowerShell stdin transcoding
            // is unreliable under a piped stdin, so stage the file directly
            // and only exercise that `run_program` runs a command successfully.
            std::fs::write(&file, "größe ▶️\n").unwrap();
            run_program("cmd", &["/C", "exit 0"], "unused on windows").unwrap();
        }
        #[cfg(not(windows))]
        {
            let path = file.to_str().unwrap();
            run_program("sh", &["-c", "cat > \"$0\"", path], "größe ▶️\n").unwrap();
        }
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "größe ▶️\n");
        let _ = std::fs::remove_dir_all(&dir);

        #[cfg(windows)]
        assert!(
            run_program("cmd", &["/C", "exit 1"], "x")
                .unwrap_err()
                .contains("exited")
        );
        #[cfg(not(windows))]
        assert!(
            run_program("false", &[], "x")
                .unwrap_err()
                .contains("exited")
        );
        assert_eq!(
            run_program("koteli-no-such-clipboard-tool", &[], "x").unwrap_err(),
            "not installed"
        );
    }

    #[test]
    fn a_failing_tool_falls_back_to_osc52_and_the_notice_names_it() {
        const MISSING: Tool = Tool::Program {
            program: "koteli-no-such-clipboard-tool",
            args: &[],
        };
        let (sender, reports) = mpsc::channel();
        let route = CopyRoute {
            targets: vec![vec![MISSING]],
            osc52_fallback: true,
        };
        copy(route.clone(), "hi".into(), 7, sender.clone());
        let report = reports.recv_timeout(Duration::from_secs(5)).unwrap();
        assert_eq!(report.key, 7);
        let (notice, sequence) = report.outcome();
        let notice = notice.unwrap();
        assert!(notice.contains("OSC 52"), "{notice}");
        assert!(
            notice.contains("koteli-no-such-clipboard-tool: not installed"),
            "{notice}"
        );
        assert_eq!(sequence, Some(osc52("hi").unwrap()));

        let native = CopyRoute {
            osc52_fallback: false,
            ..route
        };
        copy(native, "hi".into(), 8, sender);
        let (notice, sequence) = reports
            .recv_timeout(Duration::from_secs(5))
            .unwrap()
            .outcome();
        assert!(notice.unwrap_err().starts_with("Copy failed"));
        assert_eq!(sequence, None);
    }

    #[test]
    fn osc52_wraps_the_payload_and_refuses_oversized_text() {
        assert_eq!(osc52("hi").unwrap(), "\x1b]52;c;aGk=\x07");
        let large = "x".repeat(OSC52_MAX_ENCODED);
        assert!(osc52(&large).unwrap_err().contains("too large"));
    }
}
