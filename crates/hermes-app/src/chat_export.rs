//! Chat export (mobile parity, upstream `334ebb92` feat(#1656)).
//!
//! The chat menu's "Export" calls `session.export` with `format: "md"` and
//! `redact: true` (mobile `ChatScreen.kt`, `chat_menu_export_chat`) and takes
//! the returned `content` verbatim. Mobile shares it through a share sheet;
//! desktop writes it to a file the user picks. The format is whatever the
//! gateway renders, so the desktop never rewrites the text.
//!
//! Pure helpers only: the RPC call and the dialog live in the engine and in
//! `ChatScreen.qml`.

use std::path::{Path, PathBuf};

use serde_json::{Value, json};

/// Gateway method (mobile `WsMethods.SESSION_EXPORT`).
pub const EXPORT_METHOD: &str = "session.export";
/// Export format sent to the gateway (mobile sends `"md"`).
pub const EXPORT_FORMAT: &str = "md";
/// Save name when the gateway returns no usable `filename`.
pub const FALLBACK_FILENAME: &str = "hermes-chat-export.md";

/// A rendered export, ready to be written to disk.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExportFile {
    /// Suggested save name (basename only, never a path).
    pub filename: String,
    /// The exported text, written byte-for-byte.
    pub content: String,
}

/// `session.export` params (mobile `SessionExportParams`, redact on).
/// `profile` is injected by the WS layer (`PROFILE_SCOPED_METHODS`).
pub fn export_params(session_id: &str) -> Value {
    json!({
        "session_id": session_id,
        "format": EXPORT_FORMAT,
        "redact": true,
    })
}

/// Read a `session.export` result. `content` is required: the desktop cannot
/// open the server-side `file` path mobile falls back to, so a result without
/// content is an error, not a silent empty file.
pub fn parse_export(raw: &Value) -> Result<ExportFile, String> {
    let content = raw
        .get("content")
        .and_then(Value::as_str)
        .filter(|text| !text.is_empty())
        .ok_or_else(|| "The chat export returned no content.".to_owned())?;
    let filename = raw
        .get("filename")
        .and_then(Value::as_str)
        .map(safe_filename)
        .filter(|name| !name.is_empty())
        .unwrap_or_else(|| FALLBACK_FILENAME.to_owned());
    Ok(ExportFile {
        filename,
        content: content.to_owned(),
    })
}

/// Reduce a server-suggested name to a plain basename. Path separators and
/// control characters are dropped, and `.`/`..` are refused, so a hostile
/// name cannot point the save outside the chosen folder.
pub fn safe_filename(raw: &str) -> String {
    let base = raw.rsplit(['/', '\\']).next().unwrap_or("").trim();
    let cleaned: String = base.chars().filter(|c| !c.is_control()).collect();
    let cleaned = cleaned.trim();
    if cleaned.is_empty() || cleaned == "." || cleaned == ".." {
        String::new()
    } else {
        cleaned.to_owned()
    }
}

/// Default folder for the save dialog: `~/Downloads` when it exists, else `~`.
pub fn default_export_dir(home: Option<&Path>) -> PathBuf {
    let Some(home) = home else {
        return PathBuf::from("/");
    };
    let downloads = home.join("Downloads");
    if downloads.is_dir() {
        downloads
    } else {
        home.to_path_buf()
    }
}

/// `file://` URL for a local path, percent-encoding everything outside the
/// RFC 3986 unreserved set and `/`.
pub fn path_to_file_url(path: &Path) -> String {
    let mut url = String::from("file://");
    for byte in path.to_string_lossy().as_bytes() {
        match *byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' | b'/' => {
                url.push(char::from(*byte));
            }
            other => url.push_str(&format!("%{other:02X}")),
        }
    }
    url
}

/// Local path behind a `file://` URL (the dialog's `selectedFile`). Accepts
/// percent-encoded input and a bare path; invalid escapes pass through as-is.
pub fn path_from_file_url(url: &str) -> PathBuf {
    let raw = url.strip_prefix("file://").unwrap_or(url);
    let bytes = raw.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            let hex = std::str::from_utf8(&bytes[i + 1..i + 3]).ok();
            if let Some(byte) = hex.and_then(|h| u8::from_str_radix(h, 16).ok()) {
                out.push(byte);
                i += 3;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    PathBuf::from(String::from_utf8_lossy(&out).into_owned())
}

/// Write the export text. The file is replaced, not appended.
pub fn write_export(path: &Path, content: &str) -> std::io::Result<()> {
    std::fs::write(path, content)
}

/// Canned export for `--chatsmoke` fixture mode (no gateway).
pub fn fixture_export() -> ExportFile {
    ExportFile {
        filename: "fixture-chat-export.md".to_owned(),
        content: "# Fixture chat\n\n**user:** hello\n\n**assistant:** hi there\n".to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn params_match_mobile_export_request() {
        assert_eq!(
            export_params("s-1"),
            json!({"session_id": "s-1", "format": "md", "redact": true})
        );
        assert_eq!(EXPORT_METHOD, "session.export");
    }

    #[test]
    fn parse_takes_content_verbatim_and_filename() {
        let raw = json!({"content": "# T\n\nbody\n", "filename": "chat-2026.md", "format": "md"});
        let file = parse_export(&raw).expect("parses");
        assert_eq!(file.content, "# T\n\nbody\n");
        assert_eq!(file.filename, "chat-2026.md");
    }

    #[test]
    fn parse_refuses_missing_or_empty_content() {
        assert!(parse_export(&json!({"file": "/srv/x.md"})).is_err());
        assert!(parse_export(&json!({"content": ""})).is_err());
    }

    #[test]
    fn parse_falls_back_to_a_default_name() {
        let file = parse_export(&json!({"content": "x"})).expect("parses");
        assert_eq!(file.filename, FALLBACK_FILENAME);
        let hostile = parse_export(&json!({"content": "x", "filename": "../.."})).expect("parses");
        assert_eq!(hostile.filename, FALLBACK_FILENAME);
    }

    #[test]
    fn safe_filename_keeps_only_a_basename() {
        assert_eq!(safe_filename("a/b/c.md"), "c.md");
        assert_eq!(safe_filename("..\\evil.md"), "evil.md");
        assert_eq!(safe_filename("x\u{0007}y.md"), "xy.md");
        assert_eq!(safe_filename("   "), "");
        assert_eq!(safe_filename(".."), "");
    }

    #[test]
    fn file_url_round_trips_spaces_and_unicode() {
        let path = PathBuf::from("/home/u/My Chats/näch #1.md");
        let url = path_to_file_url(&path);
        assert_eq!(url, "file:///home/u/My%20Chats/n%C3%A4ch%20%231.md");
        assert_eq!(path_from_file_url(&url), path);
    }

    #[test]
    fn path_from_file_url_accepts_bare_paths_and_bad_escapes() {
        assert_eq!(path_from_file_url("/tmp/a.md"), PathBuf::from("/tmp/a.md"));
        assert_eq!(
            path_from_file_url("file:///tmp/100%.md"),
            PathBuf::from("/tmp/100%.md")
        );
    }

    #[test]
    fn default_dir_prefers_downloads_when_present() {
        let root = std::env::temp_dir().join(format!("export-dir-{}", std::process::id()));
        std::fs::create_dir_all(&root).expect("home");
        assert_eq!(default_export_dir(Some(&root)), root);
        std::fs::create_dir_all(root.join("Downloads")).expect("downloads");
        assert_eq!(default_export_dir(Some(&root)), root.join("Downloads"));
        assert_eq!(default_export_dir(None), PathBuf::from("/"));
        std::fs::remove_dir_all(&root).ok();
    }

    #[test]
    fn write_replaces_the_file_contents() {
        let path = std::env::temp_dir().join(format!("export-write-{}.md", std::process::id()));
        write_export(&path, "first version that is longer").expect("write");
        write_export(&path, "second").expect("rewrite");
        assert_eq!(std::fs::read_to_string(&path).expect("read"), "second");
        std::fs::remove_file(&path).ok();
    }
}
