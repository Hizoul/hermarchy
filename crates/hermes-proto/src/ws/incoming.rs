//! Error/result surface of the WS client: incoming-frame payloads for the
//! event sink, and RPC call errors (mobile `WsEvent` classification +
//! `HermesRpcException` semantics).

use std::fmt;

use crate::jsonrpc2::{EventEnvelope, RpcError, RpcId};

/// One frame, classified the way mobile's `EventParser.parse` does:
/// responses and server→client requests apart from push events.
#[derive(Debug, Clone, PartialEq)]
pub enum WsIncoming {
    /// Successful response to a client-initiated request.
    RpcResult {
        id: RpcId,
        result: serde_json::Value,
    },
    /// Error response to a client-initiated request.
    RpcError { id: RpcId, error: RpcError },
    /// Gateway-originated request awaiting a same-id answer frame
    /// (approval, clarify, sudo, ...). `replayed` marks entries re-delivered
    /// from `open_requests` in a `session.resume`/`session.events.since` reply.
    ServerRequest {
        id: RpcId,
        method: String,
        params: serde_json::Value,
        replayed: bool,
    },
    /// Push event notification (`method == "event"`); typed envelope plus the
    /// raw params for tolerant readers.
    Event {
        envelope: EventEnvelope,
        raw_params: serde_json::Value,
    },
    /// Frame that matched no known shape (unparseable JSON, unknown
    /// notification method, `result: null` replies) — never silently dropped
    /// (mobile `WsEvent.Unknown`).
    Unknown { raw: String },
}

/// Why a typed/untyped RPC call failed (mobile `HermesRpcException`).
#[derive(Debug)]
pub enum RpcCallError {
    /// The gateway returned an error frame, or the call timed out client-side
    /// (synthetic error `{code: -1, message: "Request timed out: <method>"}`).
    Rpc(RpcError),
    /// Connection lost / intentionally disconnected while awaiting.
    Disconnected(String),
    /// Typed params/results failed to (de)serialize.
    Codec(serde_json::Error),
}

impl fmt::Display for RpcCallError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Rpc(e) => write!(f, "rpc error {}: {}", e.code, e.message),
            Self::Disconnected(m) => f.write_str(m),
            Self::Codec(e) => write!(f, "codec error: {e}"),
        }
    }
}

impl std::error::Error for RpcCallError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Codec(e) => Some(e),
            _ => None,
        }
    }
}

impl From<serde_json::Error> for RpcCallError {
    fn from(value: serde_json::Error) -> Self {
        Self::Codec(value)
    }
}

/// Error attached to every pending call when a connection drops or the client
/// disconnects (mobile `rejectAllPending("Connection lost — request cancelled")`).
pub const CONNECTION_LOST_MESSAGE: &str = "Connection lost — request cancelled";

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn connection_lost_message_is_stable() {
        assert_eq!(
            CONNECTION_LOST_MESSAGE,
            "Connection lost — request cancelled"
        );
    }

    #[test]
    fn rpc_error_display() {
        let e = RpcCallError::Rpc(RpcError {
            code: 4000,
            message: "unknown key".to_owned(),
            data: None,
        });
        assert_eq!(e.to_string(), "rpc error 4000: unknown key");
    }

    #[test]
    fn codec_from_conversion() {
        let result: Result<RpcError, _> =
            serde_json::from_value(serde_json::json!({"code": "x", "message": 1}));
        let error: RpcCallError = result.err().unwrap().into();
        assert!(matches!(error, RpcCallError::Codec(_)));
    }
}
