//! WebSocket client core for the Hermes gateway (card T5) — tokio +
//! tungstenite port of the mobile WS stack: `HermesWsClient` +
//! `WsTransport` + `RpcChannel` + `ReconnectPolicy` + the ticket/token
//! credential path. Traced facts live in `docs/protocol-notes.md`.
//!
//! What is here (mobile parity):
//! * connect with `token=`/`ticket=` auth param on the ws(s) URL
//!   (`api/ws` path, reverse-proxy prefix preserved);
//! * ticket mint `POST api/auth/ws-ticket` with the mobile HTTP-code
//!   classification (401/403 terminal, 408/429/5xx+transport transient,
//!   other non-2xx + unparseable rejected);
//! * typed/untyped calls with monotonic string ids, 120 s default timeouts,
//!   `suppressErrorEvent`, server-request answers, `open_requests` replay;
//! * event listener sink with per-session seq dedupe + replay-epoch reset
//!   and the `gateway.ready` → `client.capabilities` handshake tail;
//! * reconnect with jittered backoff (1s ×2 → 30s, floor 300ms) and the
//!   terminal-auth stop (close codes 4401/4403, `unauthorized`/`auth:`
//!   reasons, mint 401/403): NO automatic auth retry loops.
//!
//! Deliberately NOT here (land with the chat cards): ConnectionHealth
//! liveness probes, the `session.events.since` backfill orchestration and
//! replay-hold buffers (T8 needs them and extends on the shipped
//! `DedupeGate`), and Android lifecycle concerns (foreground leases,
//! network monitor).

pub mod channel;
pub mod client;
pub mod config;
pub mod credentials;
pub mod incoming;
pub mod kanban_events;
pub mod reconnect;
pub mod replay;
pub mod url;

pub use channel::{PROFILE_SCOPED_METHODS, decorate_profile};
pub use client::{ClientStream, EVENT_LISTENER_BUFFER, WsClient};
pub use config::{
    ConnectionStatus, MAX_OUTBOUND_MESSAGE_BYTES, REQUEST_TIMEOUT_MS, ReconnectConfig, WsConfig,
};
pub use credentials::{
    CallbackSource, Credential, CredentialError, CredentialSource, StaticTokenSource, TicketSource,
    WsAuthParam,
};
pub use incoming::{CONNECTION_LOST_MESSAGE, RpcCallError, WsIncoming};
pub use kanban_events::{KanbanEvent, KanbanEventsEnvelope, parse_kanban_events_frame};
pub use replay::DedupeGate;
pub use url::{
    DEFAULT_WS_PATH, TICKET_PATH, UrlBuildError, build_ws_url, build_ws_url_with_params,
    ws_query_encode,
};

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn public_surface_is_complete() {
        // Config + status
        let cfg = WsConfig::new("http://gw:8080");
        assert_eq!(cfg.ws_path, DEFAULT_WS_PATH);
        assert_eq!(TICKET_PATH, "api/auth/ws-ticket");
        assert_ne!(ConnectionStatus::Connected, ConnectionStatus::Reconnecting);

        // Credentials + errors
        let source: Box<dyn CredentialSource> = Box::new(StaticTokenSource::new("t"));
        assert!(!matches!(
            CredentialError::Rejected("x".into()),
            CredentialError::AuthExpired(_)
                | CredentialError::Transient(_)
                | CredentialError::ServerNotReady(_)
        ));
        let _ = CONNECTION_LOST_MESSAGE;
        let _ = source;

        // Incoming + call errors
        let event = WsIncoming::Unknown { raw: "raw".into() };
        assert!(matches!(event, WsIncoming::Unknown { .. }));
        assert_eq!(
            RpcCallError::Disconnected(CONNECTION_LOST_MESSAGE.to_owned()).to_string(),
            CONNECTION_LOST_MESSAGE
        );
    }

    #[test]
    fn ws_url_helper_reexports_work() {
        let url = build_ws_url("http://h:1", DEFAULT_WS_PATH, WsAuthParam::Token, "t").unwrap();
        assert!(url.starts_with("ws://h:1"));
        assert!(url.ends_with("token=t"));
        let _ = json!({});
    }
}
