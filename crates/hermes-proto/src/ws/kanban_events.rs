//! Kanban live-events WS frame types (E2.1) — port of the mobile
//! `data/ws/KanbanEventsClient.kt` frame decode (`KanbanEvent`,
//! `KanbanEventsEnvelope`, `StringOrLongSerializer`, `parseKanbanEventsFrame`).
//! TYPES + tolerant parse only: the events CLIENT itself (the scoped
//! `/api/plugins/kanban/events` socket) is card E2.4.
//!
//! Contract (traced in `docs/protocol-notes.md` §"Kanban events WS frame
//! TYPES"): rows of the backend's `task_events` table arrive as
//! `{"events": [...], "cursor": N}`; payloads are PARTIAL updates — never
//! applied directly, consumers re-fetch the board over REST on any batch.
//! A frame that is not a valid envelope (heartbeats, partial writes,
//! unrelated payloads) decodes to None and is ignored, exactly mobile's
//! catch-SerializationException contract.

use serde::{Deserialize, Deserializer, Serialize};
use serde_json::Value;

/// `run_id` toleration (mobile `StringOrLongSerializer`, lines 53-75): every
/// JSON PRIMITIVE renders its content — long `7` → `"7"`, string passthrough,
/// bool → `"true"` — while objects/arrays decode to null (mobile returns
/// `null` for any non-primitive). Strings are what the desktop wants:
/// run ids may be numeric Longs on the wire.
pub(crate) fn string_or_long<'de, D>(deserializer: D) -> Result<Option<String>, D::Error>
where
    D: Deserializer<'de>,
{
    match Option::<Value>::deserialize(deserializer)? {
        Some(Value::String(s)) => Ok(Some(s)),
        Some(Value::Number(n)) => Ok(Some(n.to_string())),
        // kotlinx JsonPrimitive.content: every primitive renders to a string,
        // bool included. Mirrored for wire parity, not because it is useful.
        Some(Value::Bool(b)) => Ok(Some(b.to_string())),
        _ => Ok(None),
    }
}

/// `payload` must be a JSON OBJECT or absent (mobile `payload: JsonObject?` —
/// kotlinx raises a SerializationException for any other shape, which rejects
/// the WHOLE frame). Enforced parity: a non-object non-null payload makes the
/// envelope parse fail so the caller ignores the frame.
pub(crate) fn payload_object<'de, D>(
    deserializer: D,
) -> Result<Option<serde_json::Map<String, Value>>, D::Error>
where
    D: Deserializer<'de>,
{
    match Option::<Value>::deserialize(deserializer)? {
        None | Some(Value::Null) => Ok(None),
        Some(Value::Object(map)) => Ok(Some(map)),
        Some(_) => Err(serde::de::Error::custom("payload must be a JSON object")),
    }
}

/// One task-events row (mobile `KanbanEvent`, lines 78-88): `id` + `kind`
/// required (missing keys reject the frame — mobile parity via the strict
/// decode), everything else optional with the documented tolerances.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct KanbanEvent {
    /// Event-sequence id (the `task_events` row id; doubles as the events-tail
    /// cursor source). Required: a frame without it is not an envelope.
    pub id: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub task_id: Option<String>,
    /// StringOrLong toleration (see [`string_or_long`]).
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "string_or_long"
    )]
    pub run_id: Option<String>,
    /// Event kind (mobile formats via `KanbanEventFormatter`).
    pub kind: String,
    /// Partial update, e.g. `{"status": "done"}` — NEVER applied directly.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "payload_object"
    )]
    pub payload: Option<serde_json::Map<String, Value>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub created_at: Option<i64>,
}

/// Server frame: `{"events": [...], "cursor": N}` (mobile
/// `KanbanEventsEnvelope`, lines 90-95). `events` missing → empty (mobile
/// Kotlin default); `events: null` is invalid (decode fails → ignore);
/// `cursor` may be absent or null (both → None).
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct KanbanEventsEnvelope {
    #[serde(default)]
    pub events: Vec<KanbanEvent>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cursor: Option<i64>,
}

/// Parse a kanban events WS frame (mobile `parseKanbanEventsFrame`,
/// lines 97-109): returns None when the frame is not a valid envelope so the
/// caller can ignore it safely. Invalid payloads (non-object) fail the parse
/// the same way (see [`KanbanEvent::payload`]).
pub fn parse_kanban_events_frame(text: &str) -> Option<KanbanEventsEnvelope> {
    serde_json::from_str(text).ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn full_envelope_decodes_every_field() {
        let frame = parse_kanban_events_frame(
            r#"{"events": [{"id": 7, "task_id": "t_1", "run_id": 42, "kind": "task.updated",
                             "payload": {"status": "done"}, "created_at": 1718000100}],
                   "cursor": 7}"#,
        )
        .expect("valid envelope");
        assert_eq!(frame.events.len(), 1);
        let event = &frame.events[0];
        assert_eq!(event.id, 7);
        assert_eq!(event.task_id.as_deref(), Some("t_1"));
        assert_eq!(
            event.run_id.as_deref(),
            Some("42"),
            "long run_id renders as string"
        );
        assert_eq!(event.kind, "task.updated");
        assert_eq!(
            event
                .payload
                .as_ref()
                .and_then(|p| p.get("status"))
                .and_then(Value::as_str),
            Some("done")
        );
        assert_eq!(event.created_at, Some(1_718_000_100));
        assert_eq!(frame.cursor, Some(7));
    }

    #[test]
    fn string_run_id_and_bool_run_id_pass_through_like_mobile() {
        let f1 = parse_kanban_events_frame(r#"{"events":[{"id":1,"run_id":"r9","kind":"k"}]}"#)
            .expect("valid");
        assert_eq!(f1.events[0].run_id.as_deref(), Some("r9"));

        // Mobile StringOrLongSerializer renders bool content too ("true") —
        // mirrored wire parity.
        let f2 = parse_kanban_events_frame(r#"{"events":[{"id":1,"run_id":true,"kind":"k"}]}"#)
            .expect("valid");
        assert_eq!(f2.events[0].run_id.as_deref(), Some("true"));
    }

    #[test]
    fn missing_optional_keys_and_null_cursor_decode() {
        let frame =
            parse_kanban_events_frame(r#"{"events": [{"id": 1, "kind": "k"}], "cursor": null}"#)
                .expect("null cursor is legal");
        assert_eq!(frame.events.len(), 1);
        let event = &frame.events[0];
        assert_eq!(event.task_id, None);
        assert_eq!(event.run_id, None);
        assert_eq!(event.payload, None);
        assert_eq!(frame.cursor, None);

        // `events` omitted → empty vector (mobile default), never an error.
        let bare = parse_kanban_events_frame(r#"{"cursor": 3}"#).expect("bare frame");
        assert!(bare.events.is_empty());
        assert_eq!(bare.cursor, Some(3));
    }

    #[test]
    fn invalid_frames_decode_to_none() {
        // Not JSON at all / garbage frames: ignored.
        assert_eq!(parse_kanban_events_frame("garbage"), None);
        assert_eq!(parse_kanban_events_frame(r#"[1,2,3]"#), None);
        assert_eq!(parse_kanban_events_frame(r#"null"#), None);

        // Missing required `id` or `kind` inside a row → whole frame rejected
        // (mobile strict decode → catch → null).
        assert_eq!(
            parse_kanban_events_frame(r#"{"events":[{"kind":"k"}]}"#),
            None
        );
        assert_eq!(parse_kanban_events_frame(r#"{"events":[{"id":1}]}"#), None);

        // `events: null` is invalid (mobile: non-nullable with default).
        assert_eq!(parse_kanban_events_frame(r#"{"events": null}"#), None);

        // A non-object payload rejects the whole frame (mobile JsonObject?).
        assert_eq!(
            parse_kanban_events_frame(r#"{"events":[{"id":1,"kind":"k","payload":[1]}]}"#),
            None
        );
        // A non-primitive run_id tolerates to null (mobile StringOrLong).
        let frame =
            parse_kanban_events_frame(r#"{"events":[{"id":1,"kind":"k","run_id":{"v":2}}]}"#)
                .unwrap();
        assert_eq!(frame.events[0].run_id, None);
    }

    #[test]
    fn envelope_round_trips_serialize() {
        let envelope = KanbanEventsEnvelope {
            events: vec![KanbanEvent {
                id: 1,
                task_id: Some("t_2".into()),
                kind: "task.updated".into(),
                ..Default::default()
            }],
            cursor: Some(1),
        };
        let text = serde_json::to_string(&envelope).expect("serialize");
        let back: KanbanEventsEnvelope = serde_json::from_str(&text).expect("deserialize");
        assert_eq!(back, envelope);
        // Unset fields never serialize as null keys.
        assert_eq!(
            serde_json::to_value(&envelope.events[0]).unwrap(),
            json!({"id": 1, "task_id": "t_2", "kind": "task.updated"})
        );
    }
}
