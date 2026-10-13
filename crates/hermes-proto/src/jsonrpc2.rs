//! JSON-RPC 2.0 framing for the Hermes gateway WebSocket, mirroring the
//! mobile client (`data/ws/JsonRpcModels.kt`, `RpcChannel.kt`).
//!
//! Traced facts (see docs/protocol-notes.md):
//! * Client request ids are **strings** — a monotonic integer counter rendered
//!   as a decimal string (`RpcChannel.nextId`). Serialization always writes a
//!   string; deserialization tolerates numeric ids so an id echoed as a JSON
//!   number still correlates.
//! * `params` is always an object (an empty object is fine).
//! * One envelope covers responses, gateway-originated requests and event
//!   notifications: a frame that carries both `id` and `method` is a
//!   **server→client request**; `id` absent + `method` present is a
//!   **notification** (events: `method == "event"`, the payload in `params`).
//! * The client answers a server-request frame with a same-`id` result (or
//!   error) frame carrying no `method`.

use serde::de::Deserializer;
use serde::ser::Serializer;
use serde::{Deserialize, Serialize};

/// JSON-RPC version constant sent on every request frame.
pub const JSONRPC_VERSION: &str = "2.0";

/// Notification method wrapping every gateway push event; the event type lives
/// in `params.type` (mobile `EventParser`).
pub const EVENT_NOTIFICATION_METHOD: &str = "event";

/// Request id: string on the wire (mobile sends monotonic counter strings,
/// gateway server-request ids look like `srq-*`).
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct RpcId(String);

impl RpcId {
    pub fn new(id: impl Into<String>) -> Self {
        Self(id.into())
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl From<&str> for RpcId {
    fn from(s: &str) -> Self {
        Self(s.to_owned())
    }
}

impl From<String> for RpcId {
    fn from(s: String) -> Self {
        Self(s)
    }
}

impl core::fmt::Display for RpcId {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.write_str(&self.0)
    }
}

impl Serialize for RpcId {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&self.0)
    }
}

impl<'de> Deserialize<'de> for RpcId {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct Visitor;
        impl serde::de::Visitor<'_> for Visitor {
            type Value = RpcId;

            fn expecting(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
                f.write_str("a JSON-RPC id (string or number)")
            }

            fn visit_str<E: serde::de::Error>(self, v: &str) -> Result<RpcId, E> {
                Ok(RpcId(v.to_owned()))
            }

            fn visit_u64<E: serde::de::Error>(self, v: u64) -> Result<RpcId, E> {
                Ok(RpcId(v.to_string()))
            }

            fn visit_i64<E: serde::de::Error>(self, v: i64) -> Result<RpcId, E> {
                Ok(RpcId(v.to_string()))
            }
        }
        deserializer.deserialize_any(Visitor)
    }
}

/// JSON-RPC error object (`code`, `message`, optional `data`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RpcError {
    pub code: i64,
    pub message: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub data: Option<serde_json::Value>,
}

/// A client→gateway request frame. `params` is always emitted (an empty object
/// is legal) and the id is always a string.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Request<'a> {
    #[serde(rename = "jsonrpc")]
    version: &'static str,
    id: RpcId,
    method: &'a str,
    params: &'a serde_json::Value,
}

impl<'a> Request<'a> {
    /// Build a request frame. `params` should be a params object (`Value::Object`).
    pub fn new(id: impl Into<RpcId>, method: &'a str, params: &'a serde_json::Value) -> Self {
        Self {
            version: JSONRPC_VERSION,
            id: id.into(),
            method,
            params,
        }
    }

    pub fn id(&self) -> &RpcId {
        &self.id
    }

    pub fn method(&self) -> &str {
        self.method
    }

    pub fn params(&self) -> &serde_json::Value {
        self.params
    }

    /// Convenience: build + encode a request whose params are an empty object.
    pub fn empty_params(id: impl Into<RpcId>, method: &'a str) -> Request<'a> {
        use std::sync::LazyLock;
        static EMPTY: LazyLock<serde_json::Value> =
            LazyLock::new(|| serde_json::Value::Object(serde_json::Map::new()));
        Self::new(id, method, &EMPTY)
    }

    pub fn to_json_string(&self) -> serde_json::Result<String> {
        serde_json::to_string(self)
    }

    pub fn to_json_value(&self) -> serde_json::Result<serde_json::Value> {
        serde_json::to_value(self)
    }
}

/// Incoming frame envelope: response, gateway-originated request, or a push
/// event notification. Mirrors mobile `JsonRpcResponse` — every member is
/// optional and classification happens on the parsed struct (traced from
/// `EventParser.parse`).
///
/// Note: serde maps an explicit `"result": null` to `None` — same treatment
/// as mobile (kotlinx nullable), where a reply frame without a `result`/
/// `error` member is not classified as a response at all.
#[derive(Debug, Clone, PartialEq, Deserialize, Default)]
pub struct Incoming {
    #[serde(default)]
    pub jsonrpc: Option<String>,
    #[serde(default)]
    pub id: Option<RpcId>,
    #[serde(default)]
    pub result: Option<serde_json::Value>,
    #[serde(default)]
    pub error: Option<RpcError>,
    #[serde(default)]
    pub method: Option<String>,
    #[serde(default)]
    pub params: Option<serde_json::Value>,
}

impl Incoming {
    pub fn parse(text: &str) -> serde_json::Result<Incoming> {
        serde_json::from_str(text)
    }

    /// Frame with both `id` and `method`: a request **from** the gateway.
    pub fn is_server_request(&self) -> bool {
        self.id.is_some() && self.method.is_some()
    }

    /// `id` + (`result` or `error`) and no `method`: an RPC response.
    pub fn is_response(&self) -> bool {
        self.id.is_some()
            && self.method.is_none()
            && (self.result.is_some() || self.error.is_some())
    }

    /// Notification: no `id`, has a `method`.
    pub fn is_notification(&self) -> bool {
        self.id.is_none() && self.method.is_some()
    }

    pub fn is_error_response(&self) -> bool {
        self.is_response() && self.error.is_some()
    }

    /// The reply id of a response/server-request frame.
    pub fn reply_id(&self) -> Option<&RpcId> {
        self.id.as_ref()
    }

    /// Peek into an event notification's envelope members
    /// (`params.type`, `session_id`, `seq`, `payload`).
    pub fn event(&self) -> Option<EventNotification<'_>> {
        if !self.is_notification() {
            return None;
        }
        let p = self.params.as_ref()?;
        serde_json::from_value(p.clone())
            .ok()
            .map(|envelope| EventNotification {
                raw_params: p,
                envelope,
            })
    }

    /// Answer frame for a gateway-originated request: same id, this result.
    pub fn respond_result(id: impl Into<RpcId>, result: serde_json::Value) -> serde_json::Value {
        let id: RpcId = id.into();
        serde_json::json!({
            "jsonrpc": JSONRPC_VERSION,
            "id": id,
            "result": result,
        })
    }

    /// Standard JSON-RPC error reply for a gateway-originated request.
    pub fn respond_error(id: impl Into<RpcId>, code: i64, message: &str) -> serde_json::Value {
        let id: RpcId = id.into();
        serde_json::json!({
            "jsonrpc": JSONRPC_VERSION,
            "id": id,
            "error": {
                "code": code,
                "message": message,
            },
        })
    }
}

/// Typed peek into an event notification envelope (mobile: `EventParser` —
/// `method` is always `"event"`; `params` carries `type`, `session_id`,
/// `seq`, `payload`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub struct EventEnvelope {
    #[serde(rename = "type")]
    pub event_type: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub seq: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub payload: Option<serde_json::Value>,
}

pub struct EventNotification<'a> {
    raw_params: &'a serde_json::Value,
    envelope: EventEnvelope,
}

impl EventNotification<'_> {
    pub fn envelope(&self) -> &EventEnvelope {
        &self.envelope
    }

    pub fn raw_params(&self) -> &serde_json::Value {
        self.raw_params
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn request_encode_shape() {
        let params = json!({"session_id": "s1", "text": "hi"});
        let req = Request::new(RpcId::new("1"), "prompt.submit", &params);
        let encoded = req.to_json_string().unwrap();
        assert_eq!(
            encoded,
            r#"{"jsonrpc":"2.0","id":"1","method":"prompt.submit","params":{"session_id":"s1","text":"hi"}}"#
        );
    }

    #[test]
    fn empty_params_is_emitted() {
        let req = Request::empty_params(RpcId::new("7"), "session.list");
        assert!(req.to_json_string().unwrap().contains(r#""params":"#));
        assert_eq!(
            req.to_json_string().unwrap(),
            r#"{"jsonrpc":"2.0","id":"7","method":"session.list","params":{}}"#
        );
    }

    #[test]
    fn rpc_id_serializes_as_string_and_tolerates_numbers() {
        assert_eq!(serde_json::to_value(RpcId::new("12")).unwrap(), json!("12"));
        let from_num: RpcId = serde_json::from_value(json!(42)).unwrap();
        assert_eq!(from_num.as_str(), "42");
        let from_str: RpcId = serde_json::from_value(json!("srq-1")).unwrap();
        assert_eq!(from_str.as_str(), "srq-1");
    }

    #[test]
    fn classify_response_result() {
        let inc =
            Incoming::parse(r#"{"jsonrpc":"2.0","id":"3","result":{"session_id":"a"}}"#).unwrap();
        assert!(inc.is_response());
        assert!(!inc.is_server_request());
        assert!(!inc.is_notification());
        assert!(!inc.is_error_response());
        assert_eq!(inc.reply_id().unwrap().as_str(), "3");
    }

    #[test]
    fn explicit_null_result_is_absent_mobile_parity() {
        // serde maps `"result": null` to None (kotlinx parity): the frame is
        // then neither a response nor a notification — the caller's Unknown
        // fallback, exactly like mobile's EventParser.
        let inc = Incoming::parse(r#"{"jsonrpc":"2.0","id":"3","result":null}"#).unwrap();
        assert_eq!(inc.result, None);
        assert!(!inc.is_response());
        assert!(!inc.is_server_request());
        assert!(!inc.is_notification());
    }

    #[test]
    fn classify_response_error() {
        let inc = Incoming::parse(
            r#"{"jsonrpc":"2.0","id":"4","error":{"code":4000,"message":"unknown key"}}"#,
        )
        .unwrap();
        assert!(inc.is_response() && inc.is_error_response());
        inc.error.expect("error");
    }

    #[test]
    fn error_with_data() {
        let inc = Incoming::parse(
            r#"{"jsonrpc":"2.0","id":"5","error":{"code":-1,"message":"boom","data":{"x":1}}}"#,
        )
        .unwrap();
        let error = inc.error.expect("error");
        assert_eq!(error.code, -1);
        assert_eq!(error.data, Some(json!({"x": 1})));
        assert_eq!(
            serde_json::to_value(&error).unwrap(),
            json!({"code": -1, "message": "boom", "data": {"x": 1}})
        );
    }

    #[test]
    fn classify_server_request() {
        // id + method together = gateway-originated request, never a response.
        let inc = Incoming::parse(
            r#"{"jsonrpc":"2.0","id":"srq-7","method":"clarify","params":{"questions":[]}}"#,
        )
        .unwrap();
        assert!(inc.is_server_request());
        assert!(!inc.is_response());
        assert!(!inc.is_notification());
    }

    #[test]
    fn classify_event_notification() {
        let inc = Incoming::parse(
            r#"{"jsonrpc":"2.0","method":"event","params":{"type":"message.token","session_id":"s1","seq":9,"payload":{"text":"hello"}}}"#,
        )
        .unwrap();
        assert!(inc.is_notification());
        let ev = inc.event().expect("event envelope");
        let envelope = ev.envelope();
        assert_eq!(envelope.event_type.as_deref(), Some("message.token"));
        assert_eq!(envelope.session_id.as_deref(), Some("s1"));
        assert_eq!(envelope.seq, Some(9));
        assert_eq!(envelope.payload.as_ref(), Some(&json!({"text": "hello"})));
    }

    #[test]
    fn event_peek_ignores_non_notifications() {
        let inc = Incoming::parse(r#"{"jsonrpc":"2.0","id":"1","result":{}}"#).unwrap();
        assert!(inc.event().is_none());
    }

    #[test]
    fn respond_frames_shape() {
        let result_frame = Incoming::respond_result("srq-7", json!({"ok": true}));
        assert_eq!(
            result_frame,
            json!({"jsonrpc":"2.0","id":"srq-7","result":{"ok":true}})
        );
        let error_frame = Incoming::respond_error("srq-8", -32601, "Method not found");
        assert_eq!(
            error_frame,
            json!({"jsonrpc":"2.0","id":"srq-8","error":{"code": -32601, "message": "Method not found"}})
        );
        let parsed = Incoming::parse(&serde_json::to_string(&error_frame).unwrap()).unwrap();
        assert!(parsed.is_response() && parsed.is_error_response());
    }

    #[test]
    fn tolerant_parse_missing_jsonrpc_and_extra_members() {
        let inc = Incoming::parse(r#"{"id":"a","result":1,"surprise":true}"#).unwrap();
        assert!(inc.is_response());
        assert!(inc.jsonrpc.is_none());
    }

    #[test]
    fn parse_garbage_is_error() {
        assert!(Incoming::parse("not json at all").is_err());
    }
}
