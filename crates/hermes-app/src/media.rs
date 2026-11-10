//! Agent `MEDIA:<path>` directives (mobile #1696 / #724: `HostMediaExtractor`,
//! `GatewayFileClient` and `withHostMedia`). Qt-free and pure: the scanner,
//! the visible-text strip, the gateway file URL builder and the per-row
//! derivation.
//!
//! The chat reducer calls `derive` on every finished assistant text (live
//! seal and complete, replayed rows, history), so every transcript path
//! resolves identically. The engine fills URLs at snapshot time with
//! `resolve_urls`, because only it knows the connection.
//!
//! The directive matcher mirrors the mobile regex: an optional quote, then
//! `MEDIA:` (case-insensitive), optional whitespace, then either a quoted
//! path or an unquoted path starting with `~`, `/` or a drive letter.
//! Paths that do not normalise to an absolute host path are still stripped
//! from the visible text when a sibling directive resolves, matching mobile
//! `strip`. With no valid directive the text is left untouched (mobile
//! `withHostMedia` early return).

use std::ops::Range;

use hermes_proto::rest::ServerEndpoint;
use serde::Serialize;

/// Image extensions rendered inline; every other file is a tappable chip.
const IMAGE_EXTS: &[&str] = &["png", "jpg", "jpeg", "gif", "webp", "bmp", "svg"];
/// Audio/video go through `/api/files/stream` (mobile `buildMediaUrl`).
const STREAM_EXTS: &[&str] = &[
    "mp3", "wav", "ogg", "oga", "opus", "m4a", "aac", "flac", "mp4", "m4v", "webm", "mov", "mkv",
];
const DOWNLOAD_PATH: &str = "api/files/download";
const STREAM_PATH: &str = "api/files/stream";

/// One resolvable file a finished agent row points at. `url` is empty after
/// [`derive`] (pure) and set by [`resolve_urls`] (engine snapshot); rows with
/// no URL are never published (mobile drops unresolvable directives).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct MediaRef {
    pub path: String,
    pub name: String,
    pub image: bool,
    pub url: String,
}

/// Connection context for building gateway file URLs. `token` is the stored
/// dashboard token (token mode); gated/ticket profiles carry none and rely on
/// the session cookie, which the QML image loader does not send (see the
/// protocol notes).
#[derive(Debug, Clone)]
pub struct MediaAuth {
    pub endpoint: ServerEndpoint,
    pub token: Option<String>,
}

/// Result of [`derive`]: the visible text with every directive removed and
/// the (not yet URL-resolved) files it named.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Derived {
    pub text: String,
    pub media: Vec<MediaRef>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Directive {
    range: Range<usize>,
    raw: String,
}

fn is_quote(b: u8) -> bool {
    matches!(b, b'`' | b'"' | b'\'')
}

fn is_space(b: u8) -> bool {
    matches!(b, b' ' | b'\t' | b'\n' | b'\r' | 0x0b | 0x0c)
}

/// Find every directive, leftmost and non-overlapping (regex semantics).
fn scan(text: &str) -> Vec<Directive> {
    let b = text.as_bytes();
    let mut out = Vec::new();
    let mut p = 0;
    while p < b.len() {
        match match_at(text, p) {
            Some(d) => {
                p = d.range.end.max(p + 1);
                out.push(d);
            }
            None => p += 1,
        }
    }
    out
}

fn match_at(text: &str, p: usize) -> Option<Directive> {
    let b = text.as_bytes();
    let lead = usize::from(is_quote(b[p]));
    let tag = p + lead;
    if b.len() < tag + 6 || !b[tag..tag + 6].eq_ignore_ascii_case(b"MEDIA:") {
        return None;
    }
    let mut j = tag + 6;
    while j < b.len() && is_space(b[j]) {
        j += 1;
    }
    let (raw, mut end) = if j < b.len() && is_quote(b[j]) {
        // Quoted branch: the same quote closes it, at least one byte inside.
        let close = b[j + 1..].iter().position(|&c| c == b[j])? + j + 1;
        if close == j + 1 {
            return None;
        }
        (text[j + 1..close].to_owned(), close + 1)
    } else {
        let starts_ok = j < b.len()
            && (b[j] == b'~'
                || b[j] == b'/'
                || (b[j].is_ascii_alphabetic() && b.get(j + 1) == Some(&b':')));
        if !starts_ok {
            return None;
        }
        let mut k = j;
        while k < b.len() && !is_space(b[k]) && !matches!(b[k], b'`' | b'"' | b')' | b'\'') {
            k += 1;
        }
        (text[j..k].to_owned(), k)
    };
    if end < b.len() && is_quote(b[end]) {
        end += 1;
    }
    Some(Directive { range: p..end, raw })
}

/// Remove the surrounding quotes/backticks, expand `~`, and require an
/// absolute host path (`/…` or `X:\…` / `X:/…`). `None` when not absolute.
pub fn normalize_path(raw: &str) -> Option<String> {
    let mut trimmed = raw.trim();
    for q in ['`', '"', '\''] {
        if let Some(inner) = trimmed.strip_prefix(q).and_then(|s| s.strip_suffix(q)) {
            trimmed = inner;
            break;
        }
    }
    let expanded = if let Some(rest) = trimmed.strip_prefix('~') {
        let home = std::env::var("HOME").ok()?;
        format!("{home}{rest}")
    } else {
        trimmed.to_owned()
    };
    let b = expanded.as_bytes();
    let windows =
        b.len() >= 3 && b[0].is_ascii_alphabetic() && b[1] == b':' && matches!(b[2], b'/' | b'\\');
    (expanded.starts_with('/') || windows).then_some(expanded)
}

/// Every valid absolute host path named by a directive in `text`.
pub fn extract(text: &str) -> Vec<String> {
    scan(text)
        .iter()
        .filter_map(|d| normalize_path(&d.raw))
        .collect()
}

/// `text` without any directive, with the mobile whitespace collapse
/// (`[ \t]+` → one space, 3+ newlines → 2, trimmed). Untouched when none.
pub fn strip(text: &str) -> String {
    let found = scan(text);
    if found.is_empty() {
        return text.to_owned();
    }
    let mut kept = String::with_capacity(text.len());
    let mut cursor = 0;
    for d in &found {
        kept.push_str(&text[cursor..d.range.start]);
        cursor = d.range.end;
    }
    kept.push_str(&text[cursor..]);
    collapse(&kept).trim().to_owned()
}

fn collapse(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut spaces = false;
    let mut newlines = 0usize;
    for ch in text.chars() {
        match ch {
            ' ' | '\t' => {
                if !spaces {
                    out.push(' ');
                }
                spaces = true;
                newlines = 0;
            }
            '\n' => {
                spaces = false;
                newlines += 1;
                if newlines <= 2 {
                    out.push('\n');
                }
            }
            other => {
                spaces = false;
                newlines = 0;
                out.push(other);
            }
        }
    }
    out
}

/// Derive the visible text and files of a FINISHED assistant text. `None`
/// when it names no valid absolute path (the row keeps its text verbatim).
pub fn derive(raw: &str) -> Option<Derived> {
    if !raw.to_ascii_lowercase().contains("media:") {
        return None;
    }
    let paths = extract(raw);
    if paths.is_empty() {
        return None;
    }
    let media = paths.iter().map(|p| media_ref(p)).collect();
    Some(Derived {
        text: strip(raw),
        media,
    })
}

fn media_ref(path: &str) -> MediaRef {
    let name = path
        .rsplit(['/', '\\'])
        .next()
        .filter(|s| !s.is_empty())
        .unwrap_or(path)
        .to_owned();
    MediaRef {
        path: path.to_owned(),
        name,
        image: has_ext(path, IMAGE_EXTS),
        url: String::new(),
    }
}

fn has_ext(path: &str, exts: &[&str]) -> bool {
    path.rsplit_once('.')
        .is_some_and(|(_, e)| exts.contains(&e.to_ascii_lowercase().as_str()))
}

/// Authenticated gateway URL for a host path (mobile `GatewayFileClient`):
/// `api/files/stream` for audio/video, `api/files/download` otherwise, with
/// `path` and (when present) `token` query parameters.
pub fn download_url(auth: &MediaAuth, path: &str) -> Option<String> {
    let norm = normalize_path(path)?;
    let endpoint = if has_ext(&norm, STREAM_EXTS) {
        STREAM_PATH
    } else {
        DOWNLOAD_PATH
    };
    let mut url = auth.endpoint.resolve(endpoint).ok()?;
    {
        let mut q = url.query_pairs_mut();
        q.append_pair("path", &norm);
        if let Some(token) = auth.token.as_deref().filter(|t| !t.trim().is_empty()) {
            q.append_pair("token", token);
        }
    }
    Some(url.to_string())
}

/// Fill each file's URL for the given connection; files that cannot be
/// resolved (no connection) are dropped, matching mobile.
pub fn resolve_urls(media: &[MediaRef], auth: Option<&MediaAuth>) -> Vec<MediaRef> {
    media
        .iter()
        .filter_map(|m| {
            let url = auth.and_then(|a| download_url(a, &m.path))?;
            Some(MediaRef { url, ..m.clone() })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn auth(token: Option<&str>) -> MediaAuth {
        MediaAuth {
            endpoint: ServerEndpoint::parse("http://gw.local:9119/").unwrap(),
            token: token.map(str::to_owned),
        }
    }

    #[test]
    fn extracts_bare_quoted_and_backticked_absolute_paths() {
        assert_eq!(extract("here MEDIA: /tmp/a.png done"), vec!["/tmp/a.png"]);
        assert_eq!(
            extract("MEDIA:\"/tmp/my file.pdf\""),
            vec!["/tmp/my file.pdf"]
        );
        assert_eq!(extract("`MEDIA: '/x/y.csv'`"), vec!["/x/y.csv"]);
        assert_eq!(extract("media:`/a/b.gif`"), vec!["/a/b.gif"]);
        assert_eq!(
            extract("MEDIA: C:\\out\\chart.webp"),
            vec!["C:\\out\\chart.webp"]
        );
    }

    #[test]
    fn relative_and_empty_directives_are_not_paths() {
        assert!(extract("MEDIA: relative/x.png").is_empty());
        assert!(extract("MEDIA:\"relative.png\"").is_empty());
        assert!(extract("MEDIA: ").is_empty());
        assert!(extract("no directive /tmp/a.png").is_empty());
    }

    #[test]
    fn strip_removes_every_directive_and_collapses_whitespace() {
        assert_eq!(
            strip("Look:\n\nMEDIA: /a/b.png\n\n\n\nDone"),
            "Look:\n\nDone"
        );
        // A bare relative path is not a directive at all (mobile regex).
        assert_eq!(
            strip("a  MEDIA: relative.png  b"),
            "a  MEDIA: relative.png  b"
        );
        // A quoted relative path matches, so it is stripped even though it
        // does not resolve (mobile `strip`).
        assert_eq!(strip("a  MEDIA:\"relative.png\"  b"), "a b");
        assert_eq!(strip("plain  text"), "plain  text");
    }

    #[test]
    fn derive_keeps_text_when_nothing_resolves() {
        assert_eq!(derive("MEDIA: rel.png"), None);
        assert_eq!(derive("no media here"), None);
        let d = derive("Chart ready.\nMEDIA: /srv/out/chart.png").unwrap();
        assert_eq!(d.text, "Chart ready.");
        assert_eq!(d.media.len(), 1);
        assert_eq!(d.media[0].name, "chart.png");
        assert!(d.media[0].image);
        assert_eq!(d.media[0].url, "");
    }

    #[test]
    fn non_image_files_are_chips_not_images() {
        let d = derive("MEDIA: /srv/report.pdf").unwrap();
        assert!(!d.media[0].image);
        assert_eq!(d.media[0].name, "report.pdf");
    }

    #[test]
    fn download_url_uses_stream_for_media_and_download_otherwise() {
        let img = download_url(&auth(Some("tok")), "/srv/a b.png").unwrap();
        assert!(
            img.starts_with("http://gw.local:9119/api/files/download?path="),
            "{img}"
        );
        assert!(
            img.contains("path=%2Fsrv%2Fa+b.png") || img.contains("path=%2Fsrv%2Fa%20b.png"),
            "{img}"
        );
        assert!(img.ends_with("&token=tok"), "{img}");
        let vid = download_url(&auth(Some("tok")), "/srv/clip.mp4").unwrap();
        assert!(vid.contains("/api/files/stream?"), "{vid}");
    }

    #[test]
    fn download_url_omits_blank_token() {
        let url = download_url(&auth(Some("  ")), "/srv/a.png").unwrap();
        assert!(!url.contains("token="), "{url}");
        let url = download_url(&auth(None), "/srv/a.png").unwrap();
        assert!(!url.contains("token="), "{url}");
    }

    #[test]
    fn resolve_urls_drops_everything_without_a_connection() {
        let d = derive("MEDIA: /srv/a.png").unwrap();
        assert!(resolve_urls(&d.media, None).is_empty());
        let resolved = resolve_urls(&d.media, Some(&auth(Some("t"))));
        assert_eq!(resolved.len(), 1);
        assert!(resolved[0].url.contains("token=t"));
    }

    #[test]
    fn derive_is_idempotent_on_stripped_text() {
        let once = derive("Done\nMEDIA: /a/b.png").unwrap();
        assert_eq!(derive(&once.text), None);
    }
}
