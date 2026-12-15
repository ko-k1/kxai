//! The colour the terminal shows behind a cell with no background of its own,
//! asked once at startup with OSC 11 so fades on a transparent theme blend
//! with what is really there instead of a guess.

use std::time::Duration;

/// How long to wait for the replies. WHY this long: the query is fenced by a
/// device attributes request every terminal answers, so the wait ends as
/// soon as it does; only a reply slower than this could reach the event
/// reader later, where it would read as typed keys.
pub(super) const REPLY_TIMEOUT: Duration = Duration::from_secs(1);

/// The background query, then a primary device attributes request that
/// fences it: terminals answer in order, so its reply means the first one
/// came or never will.
#[cfg(unix)]
const QUERY: &[u8] = b"\x1b]11;?\x1b\\\x1b[c";

/// The background colour an OSC 11 reply in `bytes` carries, as 8-bit
/// channels: `ESC ] 11 ; rgb:RRRR/GGGG/BBBB` ended by BEL or ST, each channel
/// one to four hex digits.
pub(super) fn parse_reply(bytes: &[u8]) -> Option<(u8, u8, u8)> {
    let text = String::from_utf8_lossy(bytes);
    let start = text.find("\x1b]11;")? + "\x1b]11;".len();
    let rest = &text[start..];
    let end = rest.find(['\x07', '\x1b'])?;
    let spec = rest[..end].strip_prefix("rgb:")?;
    let mut channels = spec.split('/').map(channel);
    let color = (channels.next()??, channels.next()??, channels.next()??);
    channels.next().is_none().then_some(color)
}

/// One `rgb:` channel scaled to 8 bits: `f` and `ffff` are both full.
fn channel(hex: &str) -> Option<u8> {
    if hex.is_empty() || hex.len() > 4 {
        return None;
    }
    let value = u32::from_str_radix(hex, 16).ok()?;
    let max = (1u32 << (4 * hex.len())) - 1;
    u8::try_from((value * 255 + max / 2) / max).ok()
}

/// Whether `bytes` hold the reply to the fencing device attributes request,
/// `ESC [ ? … c`.
#[cfg(any(unix, test))]
fn fence_answered(bytes: &[u8]) -> bool {
    bytes.windows(3).enumerate().any(|(at, window)| {
        window == b"\x1b[?"
            && bytes[at + 3..]
                .iter()
                .find(|byte| !(byte.is_ascii_digit() || **byte == b';'))
                .is_some_and(|byte| *byte == b'c')
    })
}

/// Ask the terminal for its background and wait for the reply.
///
/// WHY its own read of the tty rather than crossterm's reader: crossterm
/// parses no OSC reply and would hand it on as Alt+`]` and typed characters.
/// Keys typed while the reply is awaited are read here too and dropped, as
/// they arrive before the first frame.
#[cfg(unix)]
pub(super) fn query(timeout: Duration) -> std::io::Result<Option<(u8, u8, u8)>> {
    use std::io::{ErrorKind, Read, Write};
    use std::os::unix::fs::OpenOptionsExt;
    use std::time::Instant;

    // WHY non-blocking: a blocking read on a terminal that never answers
    // would hold startup forever, and std has no read with a timeout.
    let mut tty = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .custom_flags(libc::O_NONBLOCK | libc::O_NOCTTY)
        .open("/dev/tty")?;
    tty.write_all(QUERY)?;
    tty.flush()?;
    let deadline = Instant::now() + timeout;
    let mut reply = Vec::new();
    let mut chunk = [0u8; 256];
    while !fence_answered(&reply) && Instant::now() < deadline {
        match tty.read(&mut chunk) {
            Ok(0) => break,
            Ok(read) => reply.extend_from_slice(&chunk[..read]),
            Err(error) if error.kind() == ErrorKind::WouldBlock => {
                std::thread::sleep(Duration::from_millis(2));
            }
            Err(error) if error.kind() == ErrorKind::Interrupted => {}
            Err(error) => return Err(error),
        }
    }
    Ok(parse_reply(&reply))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_reply_gives_its_colour_in_eight_bit_channels() {
        let st = b"\x1b]11;rgb:1e1e/1e1e/2e2e\x1b\\\x1b[?62;22c";
        assert_eq!(parse_reply(st), Some((0x1e, 0x1e, 0x2e)));
        let bel = b"\x1b]11;rgb:ffff/8000/0000\x07";
        assert_eq!(parse_reply(bel), Some((255, 128, 0)));
        assert_eq!(parse_reply(b"\x1b]11;rgb:f/0/8\x07"), Some((255, 0, 136)));
        assert_eq!(
            parse_reply(b"\x1b]11;rgb:12/34/56\x07"),
            Some((0x12, 0x34, 0x56))
        );
    }

    #[test]
    fn no_reply_or_a_malformed_one_gives_none() {
        assert_eq!(parse_reply(b""), None);
        assert_eq!(parse_reply(b"\x1b[?62;22c"), None, "only the fence came");
        assert_eq!(parse_reply(b"\x1b]11;rgb:1e1e/1e1e\x07"), None);
        assert_eq!(parse_reply(b"\x1b]11;rgb:1e1e/1e1e/2e2e/0\x07"), None);
        assert_eq!(parse_reply(b"\x1b]11;rgb:12345/0/0\x07"), None);
        assert_eq!(parse_reply(b"\x1b]11;rgb:zz/0/0\x07"), None);
        assert_eq!(parse_reply(b"\x1b]11;rgb:1e1e/1e1e/2e2e"), None, "cut off");
        assert_eq!(
            parse_reply(b"\x1b]10;rgb:ffff/ffff/ffff\x07"),
            None,
            "foreground"
        );
    }

    #[test]
    fn the_fence_is_answered_only_by_a_complete_device_attributes_reply() {
        assert!(fence_answered(b"\x1b]11;rgb:0/0/0\x07\x1b[?62;22c"));
        assert!(fence_answered(b"\x1b[?1;2c"));
        assert!(!fence_answered(b"\x1b]11;rgb:0/0/0\x07\x1b[?62;2"));
        assert!(!fence_answered(b"\x1b[?62;22u"), "a keyboard flags reply");
        assert!(!fence_answered(b""));
    }
}
