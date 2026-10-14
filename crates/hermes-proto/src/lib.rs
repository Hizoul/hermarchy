//! REST + WS protocol layer for the Hermes gateway: JSON-RPC 2.0 framing,
//! typed RPC method descriptors for the MVP chat subset, and vendored
//! contract-fixture drift checks.
//!
//! Source of truth: the gateway contract snapshot in
//! `tests/fixtures/openrpc.json` (provenance in `tests/fixtures/SOURCE`),
//! refreshed by `scripts/sync-contract.sh`. Traced protocol facts live in
//! `docs/protocol-notes.md`.

/// Self-check constant asserted by the workspace smoke test.
pub const CRATE_NAME: &str = "hermes-proto";

pub mod contract;
pub mod jsonrpc2;
pub mod methods;
pub mod params;
pub mod rest;
pub mod ws;

pub use contract::{ContractError, ContractIndex, ParamsSchema};
pub use jsonrpc2::{Incoming, Request, RpcError, RpcId};
pub use methods::{
    CLIENT_CAPABILITIES, CONFIG_GET, CONFIG_SET, ContractMethodMeta, GATEWAY_PING,
    HANDLED_SERVER_REQUESTS, LEGACY_RESPOND_METHODS, PROCESS_KILL, PROCESS_LIST, PROCESS_STOP,
    PROMPT_SUBMIT, RpcMethod, SESSION_CREATE, SESSION_EVENTS_SINCE, SESSION_HISTORY,
    SESSION_INTERRUPT, SESSION_LIST, SESSION_REDIRECT, SESSION_RESUME, SESSION_STATUS,
    SESSION_STEER,
};
pub use params::DESKTOP_SESSION_SOURCE;
pub use rest::{
    AuthMode, AuthProvider, EndpointError, Gate, LogFilters, LogResponse, ProbeResult, RestClient,
    RestClientBuilder, RestError, ServerEndpoint, StatusInfo,
};
pub use ws::{
    ConnectionStatus, CredentialSource, RpcCallError, StaticTokenSource, TicketSource, WsClient,
    WsConfig, WsIncoming,
};

#[cfg(test)]
mod tests {
    #[test]
    fn crate_is_wired() {
        assert_eq!(super::CRATE_NAME, env!("CARGO_PKG_NAME"));
    }

    #[test]
    fn typed_surface_is_exportable() {
        let methods = super::methods::typed_methods();
        assert!(methods.len() >= 10);
        assert_eq!(super::CLIENT_CAPABILITIES.name, "client.capabilities");
    }
}
