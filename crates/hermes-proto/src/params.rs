//! Typed params/results for the traced MVP chat-method subset (mobile
//! `data/ws/contract/` classes), plus the `ContractParams` metadata trait the
//! fixture drift test reads.
//!
//! Conventions traced from mobile:
//! * Params: client→server; optional members are `Option` and **omitted when
//!   None** (kotlinx `encodeDefaults = false`); schema-required members are
//!   non-`Option`.
//! * Results: tolerant readers — every field `Option` with sane defaults, only
//!   fields callers actually read (mobile `SessionEventsSince.kt` comment).

use crate::methods::ContractParams;
use serde::{Deserialize, Serialize};

/// `session.create` params (mobile `SessionPrompt.kt`): the subset mobile
/// sends. Omitted-but-contract-legal members are unknown to us, so callers
/// can never send accidentally-invalid keys (see drift test).
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct SessionCreateParams {
    /// Declared surface — desktop clients send `"desktop"` on BOTH create and
    /// resume (`DESKTOP_SESSION_SOURCE`); an omitted source resolves from the
    /// host environment (`tui` on headless backends) and loses the
    /// `desktop_ui` toolset on resume (mobile issue #1450).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub source: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub profile: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub hidden: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cwd: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cwd_explicit: Option<bool>,
}

impl ContractParams for SessionCreateParams {
    fn all_fields_set() -> Self {
        Self {
            source: Some(String::new()),
            profile: Some(String::new()),
            title: Some(String::new()),
            hidden: Some(true),
            cwd: Some(String::new()),
            cwd_explicit: Some(true),
        }
    }

    fn keys() -> &'static [(&'static str, bool)] {
        &[
            ("source", false),
            ("profile", false),
            ("title", false),
            ("hidden", false),
            ("cwd", false),
            ("cwd_explicit", false),
        ]
    }
}

/// Declared surface for sessions this client mints or resumes: a constant so
/// the create and resume call sites cannot drift apart (mobile parity).
pub const DESKTOP_SESSION_SOURCE: &str = "desktop";

/// `session.resume` params (mobile `SessionPrompt.kt`).
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct SessionResumeParams {
    pub session_id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub source: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub omit_messages: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub profile: Option<String>,
}

impl ContractParams for SessionResumeParams {
    fn all_fields_set() -> Self {
        Self {
            session_id: String::new(),
            source: Some(DESKTOP_SESSION_SOURCE.to_owned()),
            omit_messages: Some(true),
            profile: Some(String::new()),
        }
    }

    fn keys() -> &'static [(&'static str, bool)] {
        &[
            ("session_id", true),
            ("source", false),
            ("omit_messages", false),
            ("profile", false),
        ]
    }
}

/// `prompt.submit` params (mobile `PromptSubmitParams` + `WsTransport.sendMessage`:
/// `queued` is sent only when true).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PromptSubmitParams {
    pub session_id: String,
    /// Non-Option like mobile (always sent, may be empty when only attachments).
    #[serde(default)]
    pub text: String,
    /// Queue flag: serialized ONLY when true (mobile `WsTransport.sendMessage`
    /// does `queued.takeIf { it }` — an explicit `false` never hits the wire).
    #[serde(skip_serializing_if = "queue_hidden")]
    pub queued: Option<bool>,
}

/// skip predicate for `prompt.submit.queued` (mobile parity above).
fn queue_hidden(queued: &Option<bool>) -> bool {
    !matches!(queued, Some(true))
}

impl ContractParams for PromptSubmitParams {
    fn all_fields_set() -> Self {
        Self {
            session_id: String::new(),
            text: String::new(),
            queued: Some(true),
        }
    }

    fn keys() -> &'static [(&'static str, bool)] {
        &[("session_id", true), ("text", false), ("queued", false)]
    }
}

/// `session.interrupt` params (mobile `SessionControl.kt`).
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct SessionInterruptParams {
    pub session_id: String,
}

impl ContractParams for SessionInterruptParams {
    fn all_fields_set() -> Self {
        Self {
            session_id: String::new(),
        }
    }

    fn keys() -> &'static [(&'static str, bool)] {
        &[("session_id", true)]
    }
}

/// Shared params for `session.steer` / `session.redirect`
/// (mobile `SessionCorrectionParams`).
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct SessionCorrectionParams {
    pub session_id: String,
    pub text: String,
}

impl ContractParams for SessionCorrectionParams {
    fn all_fields_set() -> Self {
        Self {
            session_id: String::new(),
            text: String::new(),
        }
    }

    fn keys() -> &'static [(&'static str, bool)] {
        &[("session_id", true), ("text", true)]
    }
}

/// `session.events.since` params (mobile `SessionEventsSince.kt`). NO profile
/// field: profile is injected by the WS layer only.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct SessionEventsSinceParams {
    pub session_id: String,
    /// Per-session event seq watermark; omit (None) for a full refetch.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_seen: Option<i64>,
}

impl ContractParams for SessionEventsSinceParams {
    fn all_fields_set() -> Self {
        Self {
            session_id: String::new(),
            last_seen: Some(0),
        }
    }

    fn keys() -> &'static [(&'static str, bool)] {
        &[("session_id", true), ("last_seen", false)]
    }
}

/// `config.get` params (mobile `ConfigModel.kt`).
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct ConfigGetParams {
    pub key: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub session_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cwd: Option<String>,
}

impl ContractParams for ConfigGetParams {
    fn all_fields_set() -> Self {
        Self {
            key: String::new(),
            session_id: Some(String::new()),
            cwd: Some(String::new()),
        }
    }

    fn keys() -> &'static [(&'static str, bool)] {
        &[("key", true), ("session_id", false), ("cwd", false)]
    }
}

/// `config.set` params (mobile `ConfigModel.kt`): `key`/`value` always
/// encoded, the rest omitted when None. `profile` injected by the WS layer
/// only — not a field.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct ConfigSetParams {
    pub key: String,
    pub value: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub session_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub scope: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub confirm_expensive_model: Option<bool>,
}

impl ContractParams for ConfigSetParams {
    fn all_fields_set() -> Self {
        Self {
            key: String::new(),
            value: String::new(),
            session_id: Some(String::new()),
            scope: Some(String::new()),
            confirm_expensive_model: Some(true),
        }
    }

    fn keys() -> &'static [(&'static str, bool)] {
        &[
            ("key", true),
            ("value", true),
            ("session_id", false),
            ("scope", false),
            ("confirm_expensive_model", false),
        ]
    }
}

/// `client.capabilities` params (mobile `ConfigModel.kt`): sent right after
/// `gateway.ready`; the result's `declines_not_shown` is parsed separately.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct ClientCapabilitiesParams {
    pub server_requests: bool,
}

impl ContractParams for ClientCapabilitiesParams {
    fn all_fields_set() -> Self {
        Self {
            server_requests: true,
        }
    }

    fn keys() -> &'static [(&'static str, bool)] {
        &[("server_requests", true)]
    }
}

// ── Results (tolerant readers) ──────────────────────────────────────────────

/// `session.create` result (mobile `SessionPrompt.kt`).
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct SessionCreateResult {
    /// Runtime session id — the id every subsequent RPC/event references.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session_id: Option<String>,
    /// Persisted (stored) session id — the restart-surviving identity.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stored_session_id: Option<String>,
}

/// `session.resume` result.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct SessionResumeResult {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session_id: Option<String>,
}

/// `prompt.submit` result.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct PromptSubmitResult {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub status: Option<String>,
}

/// `session.interrupt` result.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct SessionInterruptResult {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub status: Option<String>,
}

/// `session.steer` / `session.redirect` result.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct SessionCorrectionResult {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub status: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
}

/// `session.events.since` result: the same event-envelope objects the gateway
/// pushes as notifications, plus replay telemetry (mobile `SessionEventsSince.kt`).
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct SessionEventsSinceResult {
    /// Raw event objects (`{type, session_id, seq, payload}`) — pass through
    /// to the shared event parser.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub events: Option<Vec<serde_json::Value>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub latest_seq: Option<i64>,
    /// True when the replay buffer could not cover the gap — the client must
    /// refetch history (mobile `ReplayTracker` → transcript resync).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub truncated: Option<bool>,
    /// Replay-epoch marker; an epoch change also forces a full resync.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub epoch: Option<String>,
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn wire<T: Serialize>(v: &T) -> serde_json::Value {
        serde_json::to_value(v).expect("serialize")
    }

    #[test]
    fn session_create_omits_unset() {
        let v = wire(&SessionCreateParams {
            source: Some(DESKTOP_SESSION_SOURCE.to_owned()),
            ..Default::default()
        });
        assert_eq!(v, json!({"source": "desktop"}));
    }

    #[test]
    fn resume_required_session_id() {
        let ok: SessionResumeParams =
            serde_json::from_value(json!({"session_id": "abc"})).expect("missing optionals ok");
        assert_eq!(ok.source, None);
        assert!(serde_json::from_value::<SessionResumeParams>(json!({})).is_err());
        let raw = serde_json::to_string(&SessionResumeParams {
            session_id: "abc".into(),
            ..Default::default()
        })
        .unwrap();
        assert_eq!(raw, r#"{"session_id":"abc"}"#);
    }

    #[test]
    fn prompt_submit_text_always_sent() {
        let p = PromptSubmitParams {
            session_id: "s".into(),
            text: "hi".into(),
            queued: None,
        };
        assert_eq!(wire(&p), json!({"session_id": "s", "text": "hi"}));
        let blank_serializes = PromptSubmitParams {
            session_id: "s".into(),
            text: String::new(),
            queued: None,
        };
        assert_eq!(
            wire(&blank_serializes),
            json!({"session_id": "s", "text": ""})
        );
        let queued_flag_only_when_true = PromptSubmitParams {
            session_id: "s".into(),
            text: "x".into(),
            queued: Some(true),
        };
        assert_eq!(
            wire(&queued_flag_only_when_true),
            json!({"session_id": "s", "text": "x", "queued": true})
        );
        // Mobile parity: `queued.takeIf { it }` — an explicit false never goes out.
        let no_false_when_false = PromptSubmitParams {
            session_id: "s".into(),
            text: "x".into(),
            queued: Some(false),
        };
        assert_eq!(
            wire(&no_false_when_false),
            json!({"session_id": "s", "text": "x"})
        );
    }

    #[test]
    fn events_since_roundtrip() {
        let p = SessionEventsSinceParams {
            session_id: "s".into(),
            last_seen: Some(41),
        };
        assert_eq!(wire(&p), json!({"session_id": "s", "last_seen": 41}));

        let r: SessionEventsSinceResult = serde_json::from_value(json!({
            "events": [{"type": "message.start"}, {"type": "message.token", "payload": {"text": "a"}}],
            "latest_seq": 42, "truncated": false, "epoch": "e1"
        }))
        .unwrap();
        assert_eq!(r.latest_seq, Some(42));
        assert_eq!(r.epoch.as_deref(), Some("e1"));
        assert_eq!(r.events.as_ref().map(Vec::len), Some(2));

        let bare: SessionEventsSinceResult = serde_json::from_value(json!({})).unwrap();
        assert_eq!(bare, SessionEventsSinceResult::default());
    }

    #[test]
    fn config_get_missing_key_fails() {
        assert!(serde_json::from_value::<ConfigGetParams>(json!({"k": "reasoning"})).is_err());
        let ok: ConfigGetParams = serde_json::from_value(json!({"key": "reasoning"})).unwrap();
        assert_eq!(ok.key, "reasoning");
    }

    #[test]
    fn config_set_value_required_rust_side() {
        let p = ConfigSetParams {
            key: "reasoning".into(),
            value: "high".into(),
            session_id: Some("s".into()),
            scope: Some("session".into()),
            confirm_expensive_model: None,
        };
        let v = wire(&p);
        assert_eq!(
            v,
            json!({"key":"reasoning","value":"high","session_id":"s","scope":"session"})
        );
        let back: ConfigSetParams = serde_json::from_value(v).unwrap();
        assert_eq!(back, p);
    }

    #[test]
    fn client_capabilities_shape() {
        assert_eq!(
            wire(&ClientCapabilitiesParams {
                server_requests: true
            }),
            json!({"server_requests": true})
        );
    }

    #[test]
    fn create_result_reads_both_ids() {
        let r: SessionCreateResult = serde_json::from_value(json!({
            "session_id": "runtime-1", "stored_session_id": "stored-1", "extra": true
        }))
        .unwrap();
        assert_eq!(r.session_id.as_deref(), Some("runtime-1"));
        assert_eq!(r.stored_session_id.as_deref(), Some("stored-1"));
    }
}
