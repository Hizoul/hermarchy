//! Canonical dashboard endpoint: base URL parsing + request path resolution.
//!
//! Port of mobile `ServerEndpoint.kt` (`data/remote/`): the base URL always
//! has an HTTP(S) scheme and a trailing slash; every REST/WS/cookie URL is
//! derived from it so a reverse-proxy path prefix cannot be dropped by an
//! individual caller. Cleartext HTTP on a trusted LAN is intentional per
//! `docs/ARCHITECTURE.md` — no deny policy here, unlike the mobile build.

use std::fmt;

/// Every rejection `ServerEndpoint::parse`/`resolve` can produce.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EndpointError {
    /// Empty, malformed, or a non-http(s) scheme.
    Malformed,
    /// Base URL carries user credentials (`user:pass@`).
    HasCredentials,
    /// Base URL carries a query string.
    HasQuery,
    /// Base URL carries a fragment.
    HasFragment,
    /// Resolved relative path is blank.
    BlankPath,
    /// Resolved path tries to escape the configured base path (`..`).
    PathEscape,
}

impl fmt::Display for EndpointError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let msg = match self {
            Self::Malformed => "base URL must be a well-formed http(s) URL",
            Self::HasCredentials => "base URL must not contain credentials",
            Self::HasQuery => "base URL must not contain a query",
            Self::HasFragment => "base URL must not contain a fragment",
            Self::BlankPath => "endpoint path must not be blank",
            Self::PathEscape => "endpoint path must not escape the configured base path",
        };
        f.write_str(msg)
    }
}

impl std::error::Error for EndpointError {}

/// Canonical representation of a Hermes dashboard endpoint (mobile
/// `ServerEndpoint`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ServerEndpoint {
    base: url::Url,
}

impl ServerEndpoint {
    /// Parse and normalize a base URL: http(s) scheme required, no
    /// userinfo/query/fragment, trailing slash ensured.
    pub fn parse(raw: &str) -> Result<Self, EndpointError> {
        let raw = raw.trim();
        let lowered = raw.to_ascii_lowercase();
        if !(lowered.starts_with("http://") || lowered.starts_with("https://")) {
            return Err(EndpointError::Malformed);
        }
        let parsed = url::Url::parse(raw).map_err(|_| EndpointError::Malformed)?;
        if !matches!(parsed.scheme(), "http" | "https") {
            return Err(EndpointError::Malformed);
        }
        if !parsed.username().is_empty() || parsed.password().is_some() {
            return Err(EndpointError::HasCredentials);
        }
        if parsed.query().is_some() {
            return Err(EndpointError::HasQuery);
        }
        if parsed.fragment().is_some() {
            return Err(EndpointError::HasFragment);
        }
        // Normalize to a trailing slash so `resolve` appends path segments
        // underneath the configured prefix (mobile: addPathSegment("")).
        let mut out = parsed;
        if !out.path().ends_with('/') {
            let with_slash = format!("{}/", out.path());
            out.set_path(&with_slash);
        }
        Ok(Self { base: out })
    }

    pub fn base_url(&self) -> &url::Url {
        &self.base
    }

    /// Absolute URL for a request path relative to the configured base path
    /// (which may be a reverse-proxy prefix). Percent-encoded segments stay
    /// intact — session ids may contain `/` (mobile issue #468).
    pub fn resolve(&self, relative: &str) -> Result<url::Url, EndpointError> {
        let path = relative.trim().trim_start_matches('/');
        if path.is_empty() {
            return Err(EndpointError::BlankPath);
        }
        if path.split('/').any(|seg| seg == "..") {
            return Err(EndpointError::PathEscape);
        }
        self.base.join(path).map_err(|_| EndpointError::Malformed)
    }

    pub fn host(&self) -> &str {
        self.base.host_str().unwrap_or_default()
    }

    pub fn is_https(&self) -> bool {
        self.base.scheme() == "https"
    }
}

impl fmt::Display for ServerEndpoint {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.base.as_str())
    }
}

#[cfg(test)]
mod tests {
    use super::EndpointError as E;
    use super::ServerEndpoint;

    #[test]
    fn parse_normalizes_trailing_slash() {
        let ep = ServerEndpoint::parse("https://127.0.0.1:9119").expect("parse");
        assert_eq!(ep.base_url().as_str(), "https://127.0.0.1:9119/");
        assert!(ep.is_https());
        assert_eq!(ep.host(), "127.0.0.1");
        let ep2 = ServerEndpoint::parse("http://192.168.1.8:9119/").expect("parse");
        assert!(!ep2.is_https());
    }

    #[test]
    fn parse_keeps_reverse_proxy_prefix() {
        let ep = ServerEndpoint::parse("http://host/app/path").expect("parse");
        let url = ep.resolve("api/status").expect("resolve");
        assert_eq!(url.as_str(), "http://host/app/path/api/status");
    }

    #[test]
    fn parse_rejects_non_http_and_decorated_base_urls() {
        assert_eq!(ServerEndpoint::parse("ftp://h/"), Err(E::Malformed));
        assert_eq!(ServerEndpoint::parse(""), Err(E::Malformed));
        assert_eq!(ServerEndpoint::parse("   "), Err(E::Malformed));
        assert_eq!(ServerEndpoint::parse("not a url"), Err(E::Malformed));
        assert_eq!(
            ServerEndpoint::parse("http://user:pass@h:9119/"),
            Err(E::HasCredentials)
        );
        assert_eq!(ServerEndpoint::parse("http://h/?x=1"), Err(E::HasQuery));
        assert_eq!(ServerEndpoint::parse("http://h/#frag"), Err(E::HasFragment));
    }

    #[test]
    fn resolve_rejects_blank_and_escape_paths() {
        let ep = ServerEndpoint::parse("http://h:9119/").unwrap();
        assert_eq!(ep.resolve(" / "), Err(E::BlankPath));
        assert_eq!(ep.resolve(""), Err(E::BlankPath));
        assert_eq!(ep.resolve("../etc/passwd"), Err(E::PathEscape));
        assert_eq!(ep.resolve("api/../sessions"), Err(E::PathEscape));
        assert_eq!(
            ep.resolve("/api/sessions").unwrap().as_str(),
            "http://h:9119/api/sessions"
        );
    }

    #[test]
    fn resolve_keeps_encoded_session_ids() {
        let ep = ServerEndpoint::parse("http://h:9119/").unwrap();
        // Backend session ids may contain '/' (mobile issue #468).
        let url = ep
            .resolve("api/sessions/a/b%2Fc/messages")
            .expect("resolve");
        assert_eq!(url.as_str(), "http://h:9119/api/sessions/a/b%2Fc/messages");
    }
}
