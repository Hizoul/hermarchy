//! Client configuration and connection status (mobile `ConnectionStatus`,
//! `HermesWsClient` constants).

use std::time::Duration;

/// Default per-request timeout (mobile `HermesWsClient.REQUEST_TIMEOUT_MS`).
/// A timed-out call fails locally with the synthetic error
/// `{code: -1, message: "Request timed out: <method>"}`.
pub const REQUEST_TIMEOUT_MS: u64 = 120_000;

/// Outbound retryable frame cap (mobile `MAX_OUTBOUND_MESSAGE_BYTES`, 16 MiB).
/// Queued-while-disconnected frames larger than this are dropped, never
/// replayed (mobile `isRetryableMessage`).
pub const MAX_OUTBOUND_MESSAGE_BYTES: usize = 16 * 1024 * 1024;

/// Connection status for the WebSocket client (mobile `ConnectionStatus`).
///
/// Desktop delta documented in `docs/protocol-notes.md`: `NO_NETWORK` is
/// collapsed into `RECONNECTING` — the desktop sidecar has no Android network
/// monitor, a connect attempt against a dead host simply lands in
/// `RECONNECTING` with the backoff schedule.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConnectionStatus {
    /// Not connected; sends are queued (unless the client was intentionally
    /// disconnected with `clear_pending_messages`).
    Disconnected,
    /// Credential acquisition + WS handshake in flight.
    Connecting,
    /// Connected; frames flow.
    Connected,
    /// Auto reconnect armed/underway (backoff).
    Reconnecting,
    /// Terminal auth failure: ticket mint answered 401/403 or the gateway
    /// closed with a terminal auth close (4401/4403, `unauthorized`, `auth:`).
    /// Automatic retry loops are deliberately disabled in this state — the
    /// app must re-authenticate (card T4/T7) and call `connect()` again.
    AuthExpired,
}

/// Backoff schedule knobs (mobile `ReconnectPolicy` companion constants).
#[derive(Debug, Clone)]
pub struct ReconnectConfig {
    /// Ceiling on the very first retry delay: 1 000 ms on mobile.
    pub initial_ms: u64,
    /// Lower bound of the jittered delay: 300 ms on mobile.
    pub base_ms: u64,
    /// Hard ceiling: 30 000 ms on mobile.
    pub max_ms: u64,
    /// Ceiling growth per failed connection: 2.0 on mobile.
    pub multiplier: f64,
}

impl Default for ReconnectConfig {
    fn default() -> Self {
        Self {
            initial_ms: 1_000,
            base_ms: 300,
            max_ms: 30_000,
            multiplier: 2.0,
        }
    }
}

/// How the client reaches the gateway.
#[derive(Debug, Clone)]
pub struct WsConfig {
    /// Base HTTP(S) URL of the dashboard, e.g. `http://10.0.0.7:8080` —
    /// optionally carrying a reverse-proxy path prefix (`http://host/base`).
    /// The WS path is appended segment-wise (mobile `ServerEndpoint.resolve`).
    pub base_url: String,
    /// WS endpooint path appended to the base URL
    /// (mobile `ServerEndpoint.webSocketUrl` default: `api/ws`).
    pub ws_path: String,
    /// Client-side RPC timeout; see [`REQUEST_TIMEOUT_MS`].
    pub request_timeout: Duration,
    /// Outbound frames larger than this are never queued for replay.
    pub max_outbound_message_bytes: usize,
    /// Reconnect/backoff schedule.
    pub reconnect: ReconnectConfig,
    /// Automatically answer every `gateway.ready` push with a fire-and-forget
    /// `client.capabilities {server_requests: true}` (mobile
    /// `HermesWsClient.init`) and track the `declines_not_shown` reply.
    pub send_client_capabilities: bool,
}

impl WsConfig {
    pub fn new(base_url: impl Into<String>) -> Self {
        Self {
            base_url: base_url.into(),
            ws_path: crate::ws::url::DEFAULT_WS_PATH.to_owned(),
            request_timeout: Duration::from_millis(REQUEST_TIMEOUT_MS),
            max_outbound_message_bytes: MAX_OUTBOUND_MESSAGE_BYTES,
            reconnect: ReconnectConfig::default(),
            send_client_capabilities: true,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_match_mobile_constants() {
        let cfg = WsConfig::new("http://gw:8080");
        assert_eq!(
            cfg.request_timeout,
            Duration::from_millis(REQUEST_TIMEOUT_MS)
        );
        assert_eq!(cfg.max_outbound_message_bytes, 16 * 1024 * 1024);
        assert_eq!(cfg.ws_path, "api/ws");
        assert_eq!(cfg.reconnect.initial_ms, 1_000);
        assert_eq!(cfg.reconnect.base_ms, 300);
        assert_eq!(cfg.reconnect.max_ms, 30_000);
        assert_eq!(cfg.reconnect.multiplier, 2.0);
        assert!(cfg.send_client_capabilities);
    }
}
