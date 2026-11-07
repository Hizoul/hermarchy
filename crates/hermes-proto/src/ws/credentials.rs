//! Credential sourcing for the WS handshake — desktop port of the mobile
//! ticket/token acquisition (`WsTransport.refreshWsTicketIfNeeded`,
//! `requestWsTicket`, `DashboardSessionTokenRefresher` seams).
//!
//! Mobile semantics kept:
//! * Before EVERY handshake the credential is (re)acquired per connection
//!   generation — the loopback dashboard token is regenerated on server
//!   restarts, so re-minting per generation avoids stuck `AUTH_EXPIRED` states
//!   on auto-reconnect.
//! * Gated mode POSTs `api/auth/ws-ticket` with an empty JSON body and decodes
//!   the reply with a real JSON parser (the ticket is base64url and can
//!   contain characters a naive regex cannot extract). Result model
//!   `{ticket, ttl_seconds?}` (`WsTicketResponse`).
//! * Failure classification (mobile `ticketResult` mapping):
//!   401/403 → terminal auth expiry; 408/429 and transport errors →
//!   transient (reconnecting); 5xx → server-not-ready (reconnecting on the
//!   short ceiling, mobile 6ef0b15b); anything else non-2xx, or an unparseable
//!   body → rejected (stop, no auto-retry loop). The automatic-retry loop is
//!   deliberately forbidden in `AuthExpired`/`Rejected` states.

use std::fmt;
use std::sync::Arc;
use std::time::Duration;

use futures_util::future::BoxFuture;
use serde::Deserialize;

use crate::ws::url::{TICKET_PATH, resolve_endpoint};

/// Auth query parameter of the WS URL (mobile `ServerEndpoint.webSocketUrl`
/// validation: only `token` and `ticket` are supported).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WsAuthParam {
    Token,
    Ticket,
}

impl WsAuthParam {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Token => "token",
            Self::Ticket => "ticket",
        }
    }
}

/// A credential ready for the handshake URL: `<auth_param>=<value>`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Credential {
    pub param: WsAuthParam,
    pub value: String,
}

/// Why a credential acquisition failed — drives the reconnect policy.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CredentialError {
    /// Terminal: wrong/expired credential (ticket mint 401/403). The client
    /// stops retrying; the app must re-authenticate and call `connect()`.
    AuthExpired(String),
    /// Transient (transport error, 408/429/5xx): auto reconnect w/ backoff.
    Transient(String),
    /// Transient, and the server answered 5xx: reachable but not ready (a
    /// restarting gateway answers 502/503 until it is up). The client retries
    /// on the short not-ready ceiling instead of doubling (mobile 6ef0b15b).
    ServerNotReady(String),
    /// Not retryable automatically (other 4xx, unparseable reply): the client
    /// sits in `Disconnected` until an explicit `connect()`.
    Rejected(String),
}

impl fmt::Display for CredentialError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::AuthExpired(m) => write!(f, "ws credentials expired: {m}"),
            Self::Transient(m) => write!(f, "ws credentials transient failure: {m}"),
            Self::ServerNotReady(m) => write!(f, "ws credentials server not ready: {m}"),
            Self::Rejected(m) => write!(f, "ws credentials rejected: {m}"),
        }
    }
}

impl std::error::Error for CredentialError {}

/// Supplies the authentication credential before each handshake attempt
/// (mobile: `refreshWsTicketIfNeeded(generation)` seam).
pub trait CredentialSource: Send + Sync + 'static {
    /// Called once per connection generation, before connecting.
    /// Implementations must not borrow `self` into the future.
    fn acquire(&self, generation: u64) -> BoxFuture<'static, Result<Credential, CredentialError>>;
}

/// Static token (test double / pre-authenticated deployments).
pub struct StaticTokenSource {
    token: String,
}

impl StaticTokenSource {
    pub fn new(token: impl Into<String>) -> Self {
        Self {
            token: token.into(),
        }
    }
}

impl CredentialSource for StaticTokenSource {
    fn acquire(&self, _generation: u64) -> BoxFuture<'static, Result<Credential, CredentialError>> {
        let token = self.token.clone();
        Box::pin(async move {
            Ok(Credential {
                param: WsAuthParam::Token,
                value: token,
            })
        })
    }
}

/// Arbitrary acquire callback — the seam the REST auth module (card T4) and
/// the app config layer plug into (mobile `DashboardSessionTokenRefresher`
/// re-mint parity: refresh per generation, never retry inside the source).
pub struct CallbackSource {
    f: Box<dyn Fn(u64) -> BoxFuture<'static, Result<Credential, CredentialError>> + Send + Sync>,
}

impl CallbackSource {
    pub fn new(
        f: impl Fn(u64) -> BoxFuture<'static, Result<Credential, CredentialError>>
        + Send
        + Sync
        + 'static,
    ) -> Self {
        Self { f: Box::new(f) }
    }
}

impl CredentialSource for CallbackSource {
    fn acquire(&self, generation: u64) -> BoxFuture<'static, Result<Credential, CredentialError>> {
        (self.f)(generation)
    }
}

/// Gated-mode ticket mint: POST `<base>/api/auth/ws-ticket` → `{ticket, ttl_seconds?}`
/// (mobile `WsTransport.requestWsTicket`).
pub struct TicketSource {
    base_url: String,
    client: Arc<reqwest::Client>,
}

#[derive(Debug, Deserialize)]
struct WsTicketResponse {
    ticket: String,
    /// Kept on the model for wire-shape parity (mobile `WsTicketResponse`);
    /// ticket mint re-runs per generation, so the TTL is not consumed here.
    #[allow(dead_code)]
    #[serde(default)]
    ttl_seconds: Option<i64>,
}

impl TicketSource {
    pub fn new(base_url: impl Into<String>) -> Self {
        let client = reqwest::Client::builder()
            .timeout(Duration::from_secs(15))
            .build()
            .unwrap_or_else(|_| reqwest::Client::new());
        Self {
            base_url: base_url.into(),
            client: Arc::new(client),
        }
    }

    async fn mint(&self) -> Result<Credential, CredentialError> {
        let url = resolve_endpoint(&self.base_url, TICKET_PATH).map_err(|e| {
            CredentialError::Rejected(format!("ticket endpoint construction failed: {e}"))
        })?;
        let response = match self
            .client
            .post(url)
            .header(reqwest::header::CONTENT_TYPE, "application/json")
            .body("{}")
            .send()
            .await
        {
            Ok(response) => response,
            Err(error) => {
                // Class-only description: reqwest's Display embeds the URL.
                return Err(CredentialError::Transient(describe_reqwest_error(&error)));
            }
        };
        let status = response.status().as_u16();
        if !(200..300).contains(&status) {
            return Err(match status {
                // Mobile: 401/403 → AUTH_EXPIRED; 408/429/5xx → RECONNECTING;
                // everything else → DISCONNECTED (no auto retry).
                401 | 403 => CredentialError::AuthExpired(format!("ws ticket mint HTTP {status}")),
                408 | 429 => CredentialError::Transient(format!("ws ticket mint HTTP {status}")),
                s if s >= 500 => {
                    CredentialError::ServerNotReady(format!("ws ticket mint HTTP {s}"))
                }
                s => CredentialError::Rejected(format!("ws ticket mint HTTP {s}")),
            });
        }
        let body = match response.text().await {
            Ok(body) => body,
            Err(error) => {
                return Err(CredentialError::Rejected(format!(
                    "ws ticket body read failed: {error}"
                )));
            }
        };
        let parsed: WsTicketResponse = match serde_json::from_str(&body) {
            Ok(parsed) => parsed,
            Err(_) => {
                // 2xx but unparseable (mobile: "unparseable ticket response"
                // → DISCONNECTED, never retried automatically).
                return Err(CredentialError::Rejected(
                    "unparseable ticket response".to_owned(),
                ));
            }
        };
        if parsed.ticket.trim().is_empty() {
            return Err(CredentialError::Rejected("blank ticket".to_owned()));
        }
        Ok(Credential {
            param: WsAuthParam::Ticket,
            value: parsed.ticket,
        })
    }
}

fn describe_reqwest_error(error: &reqwest::Error) -> String {
    if error.is_connect() {
        "connect error during ws ticket mint".to_owned()
    } else if error.is_timeout() {
        "timeout during ws ticket mint".to_owned()
    } else if error.is_body() {
        "response body error during ws ticket mint".to_owned()
    } else {
        "request error during ws ticket mint".to_owned()
    }
}

impl CredentialSource for TicketSource {
    fn acquire(&self, _generation: u64) -> BoxFuture<'static, Result<Credential, CredentialError>> {
        // Clone the cheap handles — the future must be 'static and the mint is
        // re-executed for every generation (mobile refreshWsTicketIfNeeded).
        let this = TicketSource {
            base_url: self.base_url.clone(),
            client: self.client.clone(),
        };
        Box::pin(async move { this.mint().await })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::net::TcpListener as TokioTcpListener;
    use wiremock::matchers::method;
    use wiremock::{Mock, MockServer, ResponseTemplate};

    async fn server_with(status: u16, body: &str) -> MockServer {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .respond_with(ResponseTemplate::new(status).set_body_string(body.to_owned()))
            .mount(&server)
            .await;
        server
    }

    fn source(uri: &str) -> TicketSource {
        TicketSource::new(uri.to_owned())
    }

    #[tokio::test]
    async fn ticket_ok_parses_real_json_shape() {
        // Mobile testGatedMode_parsesEscapedTicketFromRealJsonShape parity:
        // base64url may contain characters a naive regex cannot survive.
        let server = server_with(200, r#"{"ticket":"a_b-cD9_=","ttl_seconds":60}"#).await;
        let credential = source(&server.uri()).mint().await.unwrap();
        assert_eq!(credential.param, WsAuthParam::Ticket);
        assert_eq!(credential.value, "a_b-cD9_=");
    }

    #[tokio::test]
    async fn auth_status_codes_are_terminal() {
        for status in [401u16, 403] {
            let server = server_with(status, r#"{"error":"stale"}"#).await;
            let error = source(&server.uri()).mint().await.unwrap_err();
            assert!(
                matches!(error, CredentialError::AuthExpired(_)),
                "HTTP {status} must be AuthExpired, got {error:?}"
            );
        }
    }

    #[tokio::test]
    async fn retryable_status_codes_are_transient() {
        for status in [408u16, 429] {
            let server = server_with(status, "{}").await;
            let error = source(&server.uri()).mint().await.unwrap_err();
            assert!(
                matches!(error, CredentialError::Transient(_)),
                "HTTP {status} must be Transient, got {error:?}"
            );
        }
    }

    #[tokio::test]
    async fn server_errors_are_server_not_ready() {
        for status in [500u16, 502, 503] {
            let server = server_with(status, "{}").await;
            let error = source(&server.uri()).mint().await.unwrap_err();
            assert!(
                matches!(error, CredentialError::ServerNotReady(_)),
                "HTTP {status} must be ServerNotReady, got {error:?}"
            );
        }
    }

    #[tokio::test]
    async fn other_client_errors_are_rejected_without_retry() {
        let server = server_with(404, "{}").await;
        let error = source(&server.uri()).mint().await.unwrap_err();
        assert!(matches!(error, CredentialError::Rejected(_)), "{error:?}");
    }

    #[tokio::test]
    async fn unparseable_2xx_body_is_rejected() {
        let server = server_with(200, "not json at all").await;
        let error = source(&server.uri()).mint().await.unwrap_err();
        assert!(matches!(error, CredentialError::Rejected(_)), "{error:?}");
    }

    #[tokio::test]
    async fn blank_ticket_is_rejected() {
        let server = server_with(200, r#"{"ticket":"   "}"#).await;
        let error = source(&server.uri()).mint().await.unwrap_err();
        assert!(matches!(error, CredentialError::Rejected(_)), "{error:?}");
    }

    #[tokio::test]
    async fn dead_endpoint_is_transient() {
        // Grab a free port, then close the listener: connects now fail at the
        // transport layer → Transient (mobile: any exception during mint →
        // RECONNECTING). A dropped wiremock would linger a moment and answer.
        let listener = TokioTcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        drop(listener);
        let error = TicketSource::new(format!("http://127.0.0.1:{port}"))
            .mint()
            .await
            .unwrap_err();
        assert!(matches!(error, CredentialError::Transient(_)), "{error:?}");
    }

    #[tokio::test]
    async fn static_token_source_roundtrip() {
        let token = StaticTokenSource::new("tok-1").acquire(7).await.unwrap();
        assert_eq!(token.param, WsAuthParam::Token);
        assert_eq!(token.value, "tok-1");
    }

    #[tokio::test]
    async fn callback_source_is_generation_aware() {
        let seen = std::sync::Arc::new(std::sync::atomic::AtomicU64::new(0));
        let s = seen.clone();
        let source = CallbackSource::new(move |generation: u64| {
            let seen = seen.clone();
            Box::pin(async move {
                seen.store(generation, std::sync::atomic::Ordering::SeqCst);
                Ok(Credential {
                    param: WsAuthParam::Token,
                    value: format!("gen-{generation}"),
                })
            }) as BoxFuture<'static, Result<Credential, CredentialError>>
        });
        let first = source.acquire(3).await.unwrap();
        assert_eq!(first.value, "gen-3");
        assert_eq!(s.load(std::sync::atomic::Ordering::SeqCst), 3);
    }
}
