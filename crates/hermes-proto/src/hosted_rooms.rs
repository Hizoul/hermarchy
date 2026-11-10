//! Hosted rooms (`groups.*`) wire types and the capability gate.
//!
//! Mirrors mobile `data/ws/contract/HostedRooms.kt` (params),
//! `data/ws/HostedRoomModels.kt` (results) and `data/ws/HostedRoomsSource.kt`
//! (`REQUIRED_METHODS`, `REQUIRED_FEATURES`, the gate in `capabilities()`),
//! mobile origin/main a63a830d. Contract: fixture `groups.*` in
//! `tests/fixtures/openrpc.json`.
//!
//! Scope (card t_ebf81ef4, first slice): typed descriptors for
//! `groups.capabilities`, `groups.context`, `groups.discard`,
//! `groups.attachment.upload` and `groups.attachment.download`, plus the pure
//! gate that decides whether any hosted-room surface may show. No UI reads
//! these yet.
//!
//! Params carry an explicit optional `profile` (NOT WS-injected): mobile's
//! `WsMethods.PROFILE_SCOPED_METHODS` does not list the `groups.*` family, and
//! mobile sends `profile` itself. Same rule as `insights.get`.

use crate::methods::ContractParams;
use serde::{Deserialize, Serialize};
use serde_json::Value;

/// Protocol version the desktop understands (mobile `protocolValid`).
pub const PROTOCOL_VERSION: i64 = 2;

/// Methods that must be advertised before any hosted-room surface may show
/// (mobile `HermesHostedRoomsSource.REQUIRED_METHODS`).
pub const REQUIRED_METHODS: &[&str] = &[
    "groups.capabilities",
    "groups.list",
    "groups.state",
    "groups.send",
    "groups.log",
    "groups.stop",
    "groups.retry",
    "groups.approve",
];

/// Features that must be advertised (mobile `REQUIRED_FEATURES`).
pub const REQUIRED_FEATURES: &[&str] = &["idempotent_send", "monotonic_log", "room_identity"];

// ── Params ───────────────────────────────────────────────────────────────────

/// `groups.capabilities` params (fixture `GroupsCapabilitiesParams`).
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct GroupsCapabilitiesParams {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub profile: Option<String>,
}

impl ContractParams for GroupsCapabilitiesParams {
    fn all_fields_set() -> Self {
        Self {
            profile: Some(String::new()),
        }
    }

    fn keys() -> &'static [(&'static str, bool)] {
        &[("profile", false)]
    }
}

/// `groups.context` params (fixture `GroupsContextParams`). `routing` and
/// `lead_member_id` are omitted when `None`, so the server keeps its current
/// routing atomically (mobile `HostedContextParams`).
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct GroupsContextParams {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub profile: Option<String>,
    pub room_id: String,
    pub event_id: String,
    pub purpose: String,
    pub notes: String,
    /// Fixture enum: `everyone` | `lead`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub routing: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lead_member_id: Option<String>,
}

impl ContractParams for GroupsContextParams {
    fn all_fields_set() -> Self {
        Self {
            profile: Some(String::new()),
            room_id: String::new(),
            event_id: String::new(),
            purpose: String::new(),
            notes: String::new(),
            routing: Some(String::new()),
            lead_member_id: Some(String::new()),
        }
    }

    fn keys() -> &'static [(&'static str, bool)] {
        &[
            ("profile", false),
            ("room_id", true),
            ("event_id", true),
            ("purpose", true),
            ("notes", true),
            ("routing", false),
            ("lead_member_id", false),
        ]
    }
}

/// `groups.discard` params (fixture `GroupsDiscardParams`): withdraw one
/// member's room task at one execution generation.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct GroupsDiscardParams {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub profile: Option<String>,
    pub room_id: String,
    pub member_id: String,
    pub task_id: String,
    pub execution_generation: i64,
}

impl ContractParams for GroupsDiscardParams {
    fn all_fields_set() -> Self {
        Self {
            profile: Some(String::new()),
            room_id: String::new(),
            member_id: String::new(),
            task_id: String::new(),
            execution_generation: 0,
        }
    }

    fn keys() -> &'static [(&'static str, bool)] {
        &[
            ("profile", false),
            ("room_id", true),
            ("member_id", true),
            ("task_id", true),
            ("execution_generation", true),
        ]
    }
}

/// `groups.attachment.upload` params (fixture `GroupsAttachmentUploadParams`).
/// `data_base64` carries the file bytes; the struct has a redacting `Debug`.
#[derive(Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct GroupsAttachmentUploadParams {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub profile: Option<String>,
    pub room_id: String,
    pub upload_id: String,
    pub kind: String,
    pub name: String,
    pub mime: String,
    pub data_base64: String,
}

impl std::fmt::Debug for GroupsAttachmentUploadParams {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("GroupsAttachmentUploadParams")
            .field("profile", &self.profile)
            .field("room_id", &self.room_id)
            .field("upload_id", &self.upload_id)
            .field("kind", &self.kind)
            .field("name", &self.name)
            .field("mime", &self.mime)
            .field(
                "data_base64",
                &format_args!("<{} bytes>", self.data_base64.len()),
            )
            .finish()
    }
}

impl ContractParams for GroupsAttachmentUploadParams {
    fn all_fields_set() -> Self {
        Self {
            profile: Some(String::new()),
            room_id: String::new(),
            upload_id: String::new(),
            kind: String::new(),
            name: String::new(),
            mime: String::new(),
            data_base64: String::new(),
        }
    }

    fn keys() -> &'static [(&'static str, bool)] {
        &[
            ("profile", false),
            ("room_id", true),
            ("upload_id", true),
            ("kind", true),
            ("name", true),
            ("mime", true),
            ("data_base64", true),
        ]
    }
}

/// `groups.attachment.download` params (fixture `GroupsAttachmentDownloadParams`).
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct GroupsAttachmentDownloadParams {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub profile: Option<String>,
    pub room_id: String,
    pub event_id: String,
    pub attachment_id: String,
}

impl ContractParams for GroupsAttachmentDownloadParams {
    fn all_fields_set() -> Self {
        Self {
            profile: Some(String::new()),
            room_id: String::new(),
            event_id: String::new(),
            attachment_id: String::new(),
        }
    }

    fn keys() -> &'static [(&'static str, bool)] {
        &[
            ("profile", false),
            ("room_id", true),
            ("event_id", true),
            ("attachment_id", true),
        ]
    }
}

// ── Results ──────────────────────────────────────────────────────────────────

/// `groups.capabilities` result (fixture `GroupsCapabilitiesResult`). Tolerant
/// reader: every member defaults, so a partial reply decodes and the gate
/// (not serde) decides it is unsupported.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct GroupsCapabilitiesResult {
    #[serde(default)]
    pub protocol_version: Option<i64>,
    #[serde(default)]
    pub driver: bool,
    #[serde(default)]
    pub persistent_process: bool,
    #[serde(default)]
    pub authority_gateway_id: Option<String>,
    /// `RoomLinkStatus` (`enabled` + `profile`/`catalog`/`endpoint` or
    /// `reason`). Not consumed by the gate, so kept as a passthrough.
    #[serde(default)]
    pub room_link: Option<Value>,
    #[serde(default)]
    pub features: Vec<String>,
    #[serde(default)]
    pub methods: Vec<String>,
    #[serde(default)]
    pub max_log_limit: i64,
    #[serde(default)]
    pub seatable_profiles: Option<Vec<String>>,
}

/// `RoomContext`: purpose and shared notes every member's turn prompt carries.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RoomContext {
    pub purpose: String,
    pub notes: String,
    #[serde(default = "default_routing")]
    pub routing: String,
    #[serde(default)]
    pub lead_member_id: String,
}

fn default_routing() -> String {
    "everyone".to_owned()
}

/// `groups.context` result (fixture `GroupsContextResult`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct GroupsContextResult {
    pub context: RoomContext,
    pub event: RoomEvent,
}

/// `RoomEvent`: one monotonic entry in a room log.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RoomEvent {
    pub room_id: String,
    pub seq: i64,
    pub event_id: String,
    pub kind: String,
    pub actor: Value,
    #[serde(default)]
    pub authority_epoch: Option<i64>,
    pub payload: Value,
    pub created_at: f64,
    #[serde(default)]
    pub idempotent: bool,
}

/// `RoomTaskReceipt`: the task row a discard acted on.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RoomTaskReceipt {
    pub room_id: String,
    pub task_id: String,
    pub thread_id: String,
    pub turn_id: String,
    pub status: String,
    pub execution_generation: i64,
    pub cancel_generation: i64,
}

/// `groups.discard` result (fixture `GroupsDiscardResult`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GroupsDiscardResult {
    #[serde(default = "default_true")]
    pub discarded: bool,
    pub task: RoomTaskReceipt,
}

fn default_true() -> bool {
    true
}

/// `RoomAttachment` (fixture): metadata of one stored attachment.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RoomAttachment {
    pub attachment_id: String,
    pub kind: String,
    pub name: String,
    pub size: i64,
    pub mime: String,
    pub sha256: String,
    pub state: String,
    pub created_at: f64,
    pub idempotent: bool,
    #[serde(default)]
    pub event_id: Option<String>,
}

/// `RoomAttachmentBytes` (fixture): attachment metadata plus the file bytes.
/// `Debug` is redacted so bytes never reach logs.
#[derive(Clone, PartialEq, Serialize, Deserialize)]
pub struct RoomAttachmentBytes {
    pub attachment_id: String,
    pub kind: String,
    pub name: String,
    pub size: i64,
    pub mime: String,
    pub sha256: String,
    pub state: String,
    pub created_at: f64,
    pub idempotent: bool,
    #[serde(default)]
    pub event_id: Option<String>,
    pub data_base64: String,
}

impl std::fmt::Debug for RoomAttachmentBytes {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RoomAttachmentBytes")
            .field("attachment_id", &self.attachment_id)
            .field("name", &self.name)
            .field("size", &self.size)
            .field("mime", &self.mime)
            .field(
                "data_base64",
                &format_args!("<{} bytes>", self.data_base64.len()),
            )
            .finish()
    }
}

// ── Capability gate ──────────────────────────────────────────────────────────

/// What the gateway's `groups.capabilities` reply allows the desktop to do.
///
/// Every flag is `false` unless [`supported`](Self::supported) is `true`, so a
/// caller can check sub-flags without re-checking the gate. A `-32601`
/// (method not found) probe reply means "no hosted rooms": use
/// [`HostedRoomsCapabilities::UNSUPPORTED`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HostedRoomsCapabilities {
    pub supported: bool,
    pub driver: bool,
    pub max_log_limit: i64,
    pub context: bool,
    pub discard: bool,
    pub attachment_upload: bool,
    pub attachment_download: bool,
}

impl HostedRoomsCapabilities {
    pub const UNSUPPORTED: Self = Self {
        supported: false,
        driver: false,
        max_log_limit: 0,
        context: false,
        discard: false,
        attachment_upload: false,
        attachment_download: false,
    };
}

/// Decide the gate from a decoded `groups.capabilities` reply (mobile
/// `HermesHostedRoomsSource.capabilities`): protocol 2, every required method
/// and feature advertised, and a positive `max_log_limit`.
pub fn gate(wire: &GroupsCapabilitiesResult) -> HostedRoomsCapabilities {
    let has_method = |name: &str| wire.methods.iter().any(|m| m == name);
    let supported = wire.protocol_version == Some(PROTOCOL_VERSION)
        && REQUIRED_METHODS.iter().all(|m| has_method(m))
        && REQUIRED_FEATURES
            .iter()
            .all(|f| wire.features.iter().any(|x| x == f))
        && wire.max_log_limit > 0;
    if !supported {
        return HostedRoomsCapabilities::UNSUPPORTED;
    }
    HostedRoomsCapabilities {
        supported,
        driver: wire.driver,
        max_log_limit: wire.max_log_limit,
        context: has_method("groups.context"),
        discard: has_method("groups.discard"),
        attachment_upload: has_method("groups.attachment.upload"),
        attachment_download: has_method("groups.attachment.download"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn advertised() -> GroupsCapabilitiesResult {
        GroupsCapabilitiesResult {
            protocol_version: Some(2),
            driver: true,
            persistent_process: true,
            authority_gateway_id: Some("gw".into()),
            room_link: None,
            features: REQUIRED_FEATURES.iter().map(|s| s.to_string()).collect(),
            methods: REQUIRED_METHODS.iter().map(|s| s.to_string()).collect(),
            max_log_limit: 100,
            seatable_profiles: None,
        }
    }

    #[test]
    fn full_advertisement_opens_the_gate() {
        let caps = gate(&advertised());
        assert!(caps.supported);
        assert!(caps.driver);
        assert_eq!(caps.max_log_limit, 100);
        // Optional groups methods are not in the advertisement yet.
        assert!(!caps.context && !caps.discard);
        assert!(!caps.attachment_upload && !caps.attachment_download);
    }

    #[test]
    fn optional_methods_flip_only_their_own_flag() {
        let mut wire = advertised();
        wire.methods.push("groups.context".into());
        wire.methods.push("groups.attachment.download".into());
        let caps = gate(&wire);
        assert!(caps.supported);
        assert!(caps.context);
        assert!(caps.attachment_download);
        assert!(!caps.attachment_upload);
        assert!(!caps.discard);
    }

    #[test]
    fn wrong_or_missing_protocol_closes_the_gate() {
        for version in [None, Some(1), Some(3)] {
            let mut wire = advertised();
            wire.protocol_version = version;
            assert_eq!(
                gate(&wire),
                HostedRoomsCapabilities::UNSUPPORTED,
                "{version:?}"
            );
        }
    }

    #[test]
    fn each_required_method_is_needed() {
        for method in REQUIRED_METHODS {
            let mut wire = advertised();
            wire.methods.retain(|m| m != method);
            assert!(!gate(&wire).supported, "gate open without {method}");
        }
    }

    #[test]
    fn each_required_feature_is_needed() {
        for feature in REQUIRED_FEATURES {
            let mut wire = advertised();
            wire.features.retain(|f| f != feature);
            assert!(!gate(&wire).supported, "gate open without {feature}");
        }
    }

    #[test]
    fn zero_log_limit_closes_the_gate() {
        let mut wire = advertised();
        wire.max_log_limit = 0;
        assert_eq!(gate(&wire), HostedRoomsCapabilities::UNSUPPORTED);
    }

    #[test]
    fn sub_flags_stay_false_when_the_gate_is_closed() {
        let mut wire = advertised();
        wire.protocol_version = Some(1);
        wire.methods.push("groups.context".into());
        wire.methods.push("groups.discard".into());
        let caps = gate(&wire);
        assert!(!caps.supported && !caps.context && !caps.discard && !caps.driver);
    }

    #[test]
    fn partial_reply_decodes_and_stays_closed() {
        let wire: GroupsCapabilitiesResult =
            serde_json::from_value(json!({"driver": true})).expect("tolerant reader");
        assert_eq!(gate(&wire), HostedRoomsCapabilities::UNSUPPORTED);
    }

    #[test]
    fn context_receipt_decodes_with_contract_defaults() {
        let raw = json!({
            "context": {"purpose": "p", "notes": "n"},
            "event": {
                "room_id": "r", "seq": 3, "event_id": "e", "kind": "context.set",
                "actor": {"kind": "user"}, "payload": {}, "created_at": 1.5
            }
        });
        let got: GroupsContextResult = serde_json::from_value(raw).unwrap();
        assert_eq!(got.context.routing, "everyone");
        assert_eq!(got.context.lead_member_id, "");
        assert_eq!(got.event.seq, 3);
        assert!(!got.event.idempotent);
    }

    #[test]
    fn context_params_omit_unset_routing() {
        let params = GroupsContextParams {
            room_id: "r".into(),
            event_id: "e".into(),
            purpose: "p".into(),
            notes: "n".into(),
            ..Default::default()
        };
        let v = serde_json::to_value(&params).unwrap();
        assert_eq!(
            v,
            json!({"room_id": "r", "event_id": "e", "purpose": "p", "notes": "n"}),
            "null routing fields must be omitted so the server keeps its routing"
        );
    }

    #[test]
    fn discard_result_defaults_discarded_to_true() {
        let raw = json!({"task": {
            "room_id": "r", "task_id": "t", "thread_id": "th", "turn_id": "tu",
            "status": "stopping", "execution_generation": 2, "cancel_generation": 1
        }});
        let got: GroupsDiscardResult = serde_json::from_value(raw).unwrap();
        assert!(got.discarded);
        assert_eq!(got.task.cancel_generation, 1);
    }

    #[test]
    fn attachment_bytes_debug_never_prints_the_payload() {
        let bytes = RoomAttachmentBytes {
            attachment_id: "a1".into(),
            kind: "image".into(),
            name: "x.png".into(),
            size: 4,
            mime: "image/png".into(),
            sha256: "00".into(),
            state: "ready".into(),
            created_at: 1.0,
            idempotent: false,
            event_id: None,
            data_base64: "c2VjcmV0LWJ5dGVz".into(),
        };
        let shown = format!("{bytes:?}");
        assert!(
            !shown.contains("c2VjcmV0"),
            "payload leaked into Debug: {shown}"
        );
        assert!(shown.contains("bytes>"));
        let upload = GroupsAttachmentUploadParams {
            data_base64: "c2VjcmV0".into(),
            ..Default::default()
        };
        assert!(!format!("{upload:?}").contains("c2VjcmV0"));
    }
}
