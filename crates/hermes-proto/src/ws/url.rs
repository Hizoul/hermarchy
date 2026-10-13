//! Gateway URL construction — desktop port of mobile `ServerEndpoint`:
//! http(s) base URL → ws(s) WebSocket URL with the auth query parameter
//! (`token=` or `ticket=`), preserving any reverse-proxy path prefix.

use std::fmt;

use url::Url;

pub use crate::ws::credentials::WsAuthParam;

/// Default gateway WS endpoint path (mobile `ServerEndpoint.webSocketUrl`).
pub const DEFAULT_WS_PATH: &str = "api/ws";
/// Ticket mint endpoint, resolved against the base URL the same way
/// (mobile `WsTransport.requestWsTicket`: `endpointForBuild().resolve("api/auth/ws-ticket")`).
pub const TICKET_PATH: &str = "api/auth/ws-ticket";

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UrlBuildError {
    Parse(url::ParseError),
    Scheme,
    Path,
}

impl fmt::Display for UrlBuildError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Parse(e) => return fmt::Display::fmt(e, f),
            Self::Scheme => "base URL must be http(s):// — no scheme conversion to ws(s) possible",
            Self::Path => "path must be simple `a/b/c` segments (no `..`, `.` or empty)",
        })
    }
}

impl std::error::Error for UrlBuildError {}

impl From<url::ParseError> for UrlBuildError {
    fn from(value: url::ParseError) -> Self {
        Self::Parse(value)
    }
}

/// Resolve a relative path against the base URL the way mobile
/// `ServerEndpoint.resolve` does: path segments are APPENDED to the base
/// path (preserving a reverse-proxy prefix); `.`/`..` segments are rejected.
pub(crate) fn resolve_endpoint(base_url: &str, relative_path: &str) -> Result<Url, UrlBuildError> {
    let mut base = Url::parse(base_url)?;
    let path = relative_path.trim().trim_matches('/');
    if path.is_empty() || !path.split('/').all(is_valid_segment) {
        return Err(UrlBuildError::Path);
    }
    let mut base_path = base.path().trim_end_matches('/').to_owned();
    for segment in path.split('/') {
        base_path.push('/');
        base_path.push_str(segment);
    }
    if base_path.is_empty() {
        base_path.push('/');
    }
    base.set_path(&base_path);
    Ok(base)
}

fn is_valid_segment(segment: &str) -> bool {
    !segment.is_empty()
        && segment != "."
        && segment != ".."
        && segment
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
}

/// Build the WebSocket URL (mobile `ServerEndpoint.webSocketUrl`):
/// `<ws|wss>://<host><base path>/<path>?token=<credential>` — http(s) converted
/// to ws(s), the auth query parameter is one of `token`/`ticket`, and the
/// credential is percent-encoded. An existing base query is preserved.
pub fn build_ws_url(
    base_url: &str,
    ws_path: &str,
    auth_param: WsAuthParam,
    credential: &str,
) -> Result<String, UrlBuildError> {
    let http_url = resolve_endpoint(base_url, ws_path)?.to_string();
    let replaced = if http_url.starts_with("https://") {
        http_url.replacen("https://", "wss://", 1)
    } else if http_url.starts_with("http://") {
        http_url.replacen("http://", "ws://", 1)
    } else {
        return Err(UrlBuildError::Scheme);
    };
    let ws_url = Url::parse(&replaced)?;

    // OkHttp addQueryParameter parity: form-encode with %20 (the url crate's
    // append_pair would emit '+' for spaces, which some servers in the wild
    // decode as space inside the credential — base64url tickets never contain
    // either, but tokens may). Everything outside the unreserved set becomes
    // %XX uppercase hex.
    let encoded = {
        let mut out = String::with_capacity(credential.len());
        for byte in credential.bytes() {
            match byte {
                b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                    out.push(byte as char)
                }
                other => out.push_str(&format!("%{other:02X}")),
            }
        }
        out
    };
    let separator = if ws_url.query().is_some() { "&" } else { "?" };
    let final_url = format!("{ws_url}{separator}{}={encoded}", auth_param.as_str());
    Ok(final_url)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plain_base_gets_api_ws() {
        let url = build_ws_url(
            "http://10.0.0.7:8080",
            DEFAULT_WS_PATH,
            WsAuthParam::Token,
            "t0",
        )
        .unwrap();
        assert_eq!(url, "ws://10.0.0.7:8080/api/ws?token=t0");
    }

    #[test]
    fn proxy_prefix_is_preserved() {
        let url = build_ws_url(
            "http://host/prefix/",
            DEFAULT_WS_PATH,
            WsAuthParam::Ticket,
            "x",
        )
        .unwrap();
        assert_eq!(url, "ws://host/prefix/api/ws?ticket=x");
    }

    #[test]
    fn https_converts_to_wss() {
        let url = build_ws_url(
            "https://gw.example.org",
            DEFAULT_WS_PATH,
            WsAuthParam::Token,
            "k",
        )
        .unwrap();
        assert_eq!(url, "wss://gw.example.org/api/ws?token=k");
    }

    #[test]
    fn credential_is_percent_encoded() {
        let url =
            build_ws_url("http://h", DEFAULT_WS_PATH, WsAuthParam::Ticket, "a b&c=d").unwrap();
        assert_eq!(url, "ws://h/api/ws?ticket=a%20b%26c%3Dd");
    }

    #[test]
    fn ticket_endpoint_resolves_next_to_base() {
        let url = resolve_endpoint("http://host:8080/base", TICKET_PATH).unwrap();
        assert_eq!(url.as_str(), "http://host:8080/base/api/auth/ws-ticket");
    }

    #[test]
    fn dot_escape_paths_are_rejected() {
        assert_eq!(
            resolve_endpoint("http://h", "../../etc/passwd").unwrap_err(),
            UrlBuildError::Path
        );
        assert_eq!(
            resolve_endpoint("http://h", "").unwrap_err(),
            UrlBuildError::Path
        );
        assert_eq!(
            resolve_endpoint("http://h", "a/b//c").unwrap_err(),
            UrlBuildError::Path
        );
    }

    #[test]
    fn non_http_base_is_rejected() {
        assert!(build_ws_url("ftp://host", DEFAULT_WS_PATH, WsAuthParam::Token, "t").is_err());
    }
}
