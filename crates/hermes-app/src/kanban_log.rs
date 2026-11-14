//! t_4379e8a5: the pure core of the maximized live worker log.
//!
//! The log is the raw worker log from `GET api/plugins/kanban/tasks/{id}/log`
//! (the `tail` query parameter). This module holds the Qt-free pieces the
//! engine and the smoke rely on: the tail sizes, ANSI colour stripping, the
//! human size label, the gateway truncation note, and the content digest the
//! engine compares so the view re-renders only when the text changed.
//!
//! Tail sizes: the default tail is 16 KiB (the expander's tail). The "Load
//! full log" action asks for 1 MiB. That 1 MiB is PROVISIONAL (owner decision,
//! t_4379e8a5): the server's maximum tail has not been probed yet; see
//! docs/protocol-notes.md.

use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};

/// The default tail the live view asks for (bytes).
pub const LOG_TAIL_DEFAULT: i64 = 16_384;
/// The "Load full log" tail (bytes). Provisional, see the module docs.
pub const LOG_TAIL_FULL: i64 = 1_048_576;

/// Strip ANSI escape sequences from a worker log so it displays as plain text.
///
/// Removes CSI sequences (`ESC [ params intermediates final`), OSC sequences
/// (`ESC ] ... BEL` or `ESC ] ... ESC \`), other two-byte escapes (`ESC x`), and
/// carriage returns. An unterminated sequence at the end of the input is
/// dropped whole, so a tail cut mid-sequence never shows stray bytes.
pub fn strip_ansi(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out: Vec<u8> = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        let b = bytes[i];
        if b == b'\r' {
            i += 1;
            continue;
        }
        if b != 0x1b {
            out.push(b);
            i += 1;
            continue;
        }
        // ESC at the very end: drop it.
        let Some(&next) = bytes.get(i + 1) else {
            break;
        };
        match next {
            b'[' => {
                // CSI: parameter bytes 0x30–0x3F, intermediates 0x20–0x2F, one
                // final byte 0x40–0x7E. Unterminated → drop to the end.
                let mut j = i + 2;
                while j < bytes.len() && !(0x40..=0x7e).contains(&bytes[j]) {
                    j += 1;
                }
                if j >= bytes.len() {
                    break;
                }
                i = j + 1;
            }
            b']' => {
                // OSC: ends at BEL or at ESC \ (string terminator).
                let mut j = i + 2;
                let mut end = None;
                while j < bytes.len() {
                    if bytes[j] == 0x07 {
                        end = Some(j + 1);
                        break;
                    }
                    if bytes[j] == 0x1b && bytes.get(j + 1) == Some(&b'\\') {
                        end = Some(j + 2);
                        break;
                    }
                    j += 1;
                }
                match end {
                    Some(next_i) => i = next_i,
                    None => break,
                }
            }
            // Charset designators (ESC ( B, ESC ) 0): skip the designator byte too.
            b'(' | b')' => i += 3,
            // Any other two-byte escape (ESC 7, ESC =, ESC c ...).
            _ => i += 2,
        }
    }
    // Only ASCII was removed, so the bytes stay valid UTF-8 unless the input
    // cut a multi-byte char at a sequence boundary; lossy keeps it displayable.
    String::from_utf8_lossy(&out).into_owned()
}

/// A short human size: `512 B`, `1.5 KiB`, `1.0 MiB`.
pub fn size_label(bytes: i64) -> String {
    let bytes = bytes.max(0) as f64;
    if bytes < 1024.0 {
        format!("{} B", bytes as i64)
    } else if bytes < 1024.0 * 1024.0 {
        format!("{:.1} KiB", bytes / 1024.0)
    } else {
        format!("{:.1} MiB", bytes / (1024.0 * 1024.0))
    }
}

/// The meta line under the header: the size and the window the view shows.
pub fn meta_line(exists: bool, size_bytes: i64, truncated: bool, tail: i64) -> String {
    if !exists {
        return "No worker log yet".to_owned();
    }
    let window = if truncated {
        format!("last {} (truncated)", size_label(tail))
    } else {
        "whole log".to_owned()
    };
    format!("Log size {} · {window}", size_label(size_bytes))
}

/// The truncation note the gateway's flag earns (empty when none applies).
pub fn truncation_note(exists: bool, truncated: bool, tail: i64) -> String {
    if !exists {
        "The worker has not written a log for this task.".to_owned()
    } else if truncated {
        format!(
            "Showing the last {} of the log; older output is not loaded.",
            size_label(tail)
        )
    } else {
        String::new()
    }
}

/// A content digest for the change check (length alone can miss a same-length
/// rewrite of the tail).
pub fn content_digest(text: &str) -> u64 {
    let mut hasher = DefaultHasher::new();
    text.len().hash(&mut hasher);
    text.hash(&mut hasher);
    hasher.finish()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strips_colour_codes_and_keeps_the_text() {
        let raw = "\x1b[1;32mspawn\x1b[0m: worker starts\r\n\x1b[31merror\x1b[39m";
        assert_eq!(strip_ansi(raw), "spawn: worker starts\nerror");
    }

    #[test]
    fn strips_osc_titles_and_charset_designators() {
        assert_eq!(strip_ansi("a\x1b]0;title\x07b"), "ab");
        assert_eq!(strip_ansi("a\x1b]8;;url\x1b\\link\x1b]8;;\x1b\\"), "alink");
        assert_eq!(strip_ansi("x\x1b(By"), "xy");
    }

    #[test]
    fn drops_a_sequence_cut_at_the_end_of_the_tail() {
        assert_eq!(strip_ansi("ok\x1b[3"), "ok");
        assert_eq!(strip_ansi("ok\x1b"), "ok");
        assert_eq!(strip_ansi("plain ünïcode"), "plain ünïcode");
    }

    #[test]
    fn size_labels_scale_by_unit() {
        assert_eq!(size_label(0), "0 B");
        assert_eq!(size_label(512), "512 B");
        assert_eq!(size_label(16_384), "16.0 KiB");
        assert_eq!(size_label(LOG_TAIL_FULL), "1.0 MiB");
    }

    #[test]
    fn meta_and_note_name_the_truncation() {
        assert_eq!(
            meta_line(false, 0, false, LOG_TAIL_DEFAULT),
            "No worker log yet"
        );
        assert_eq!(
            meta_line(true, 512, true, LOG_TAIL_DEFAULT),
            "Log size 512 B · last 16.0 KiB (truncated)"
        );
        assert_eq!(meta_line(true, 512, false, 0), "Log size 512 B · whole log");
        assert!(truncation_note(true, true, LOG_TAIL_DEFAULT).contains("16.0 KiB"));
        assert_eq!(truncation_note(true, false, 0), "");
    }

    #[test]
    fn digest_changes_when_the_text_changes() {
        assert_eq!(content_digest("abc"), content_digest("abc"));
        assert_ne!(content_digest("abc"), content_digest("abd"));
        assert_ne!(content_digest("ab"), content_digest("abc"));
    }
}
