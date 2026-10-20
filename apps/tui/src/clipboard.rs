//! Copying transcript text out of the TUI (ADR-0011 decision 6).
//!
//! OSC 52 asks the terminal to set its clipboard. The sequence is queued on
//! the app and written by the runtime between frames, so it never lands
//! inside a frame's output.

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
    fn osc52_wraps_the_payload_and_refuses_oversized_text() {
        assert_eq!(osc52("hi").unwrap(), "\x1b]52;c;aGk=\x07");
        let large = "x".repeat(OSC52_MAX_ENCODED);
        assert!(osc52(&large).unwrap_err().contains("too large"));
    }
}
