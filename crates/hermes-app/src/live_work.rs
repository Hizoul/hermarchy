//! Live subagent / background roster (`subagent.roster`, mobile #387).
//!
//! Pure core, Qt-free: the decoder port of mobile `SubagentRosterDecoder`,
//! the per-conversation counts, and the badge copy. The sessions engine owns
//! the state and the RPC calls ([`crate::sessions`]).

use std::collections::HashMap;

use hermes_proto::ws::RpcCallError;
use serde_json::Value;

/// JSON-RPC "method not found": a gateway older than v0.22.6 has no
/// `subagent.roster` (mobile `SessionLiveStatusSource.METHOD_NOT_FOUND`).
pub const METHOD_NOT_FOUND: i64 = -32601;

/// Live work one stored conversation still owns.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct LiveWorkCounts {
    pub subagents: i64,
    pub background: i64,
}

impl LiveWorkCounts {
    /// Mobile `LiveWorkCounts.isEmpty`: no badge is drawn for zero counts.
    pub fn is_empty(&self) -> bool {
        self.subagents <= 0 && self.background <= 0
    }
}

/// Outcome of one `subagent.roster` read, classified for the engine.
#[derive(Debug, Clone, PartialEq)]
pub enum RosterFetch {
    /// The raw `result` payload.
    Ok(Value),
    /// The gateway lacks the method (-32601): stop asking on this connection.
    Unsupported,
    /// Timeout, disconnect or any other failure: counts are unknown, not zero.
    Failed,
}

/// Classify a raw RPC outcome (mobile `SessionLiveStatusSource.fetchLiveWorkRoster`).
pub fn classify_roster(result: Result<Value, RpcCallError>) -> RosterFetch {
    match result {
        Ok(raw) => RosterFetch::Ok(raw),
        Err(RpcCallError::Rpc(e)) if e.code == METHOD_NOT_FOUND => RosterFetch::Unsupported,
        Err(_) => RosterFetch::Failed,
    }
}

/// Decode a `subagent.roster` result (`{sessions: [{session_id, subagents,
/// background}]}`) into counts keyed by STORED session id. Rows without an
/// id or without live work are dropped. `None` when the reply has no
/// `sessions` array, so a malformed reply never reads as "no live work".
pub fn decode_roster(raw: &Value) -> Option<HashMap<String, LiveWorkCounts>> {
    let rows = raw.get("sessions")?.as_array()?;
    let mut counts = HashMap::new();
    for row in rows {
        let Some(id) = row
            .get("session_id")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
        else {
            continue;
        };
        let entry = LiveWorkCounts {
            subagents: count_field(row, "subagents"),
            background: count_field(row, "background"),
        };
        if !entry.is_empty() {
            counts.insert(id.to_owned(), entry);
        }
    }
    Some(counts)
}

/// A missing / non-numeric count is zero; negatives clamp to zero (mobile
/// `JsonObject.count`: `intOrNull ?: 0`, `coerceAtLeast(0)`).
fn count_field(row: &Value, key: &str) -> i64 {
    let value = match row.get(key) {
        Some(Value::Number(n)) => n.as_i64(),
        Some(Value::String(s)) => s.trim().parse::<i64>().ok(),
        _ => None,
    };
    value.unwrap_or(0).max(0)
}

/// Subagent badge copy (mobile `sessions_live_work_subagents_desc`).
/// Empty for a zero count — the QML hides an empty badge.
pub fn subagent_badge(count: i64) -> String {
    match count {
        c if c <= 0 => String::new(),
        1 => "1 subagent running".to_owned(),
        c => format!("{c} subagents running"),
    }
}

/// Background badge copy (mobile `sessions_live_work_background_desc`).
pub fn background_badge(count: i64) -> String {
    match count {
        c if c <= 0 => String::new(),
        1 => "1 background process running".to_owned(),
        c => format!("{c} background processes running"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use hermes_proto::jsonrpc2::RpcError;
    use serde_json::json;

    #[test]
    fn decodes_counts_keyed_by_stored_id() {
        let raw = json!({"sessions": [
            {"session_id": "stored-a", "subagents": 2, "background": 1},
            {"session_id": "stored-b", "subagents": 0, "background": 3},
        ]});
        let map = decode_roster(&raw).expect("sessions array present");
        assert_eq!(
            map.get("stored-a"),
            Some(&LiveWorkCounts {
                subagents: 2,
                background: 1
            })
        );
        assert_eq!(
            map.get("stored-b"),
            Some(&LiveWorkCounts {
                subagents: 0,
                background: 3
            })
        );
        assert_eq!(map.len(), 2);
    }

    #[test]
    fn drops_rows_without_id_or_live_work() {
        let raw = json!({"sessions": [
            {"subagents": 4, "background": 0},
            {"session_id": "   ", "subagents": 1},
            {"session_id": "idle", "subagents": 0, "background": 0},
            {"session_id": "  padded  ", "subagents": 1},
            {"session_id": 42, "subagents": 1},
        ]});
        let map = decode_roster(&raw).unwrap();
        assert_eq!(map.len(), 1, "only the padded live row survives: {map:?}");
        assert_eq!(map["padded"].subagents, 1);
    }

    #[test]
    fn partial_rows_default_missing_and_bad_counts_to_zero() {
        let raw = json!({"sessions": [
            {"session_id": "a", "subagents": "3"},
            {"session_id": "b", "background": "nope", "subagents": -5, "background_x": 9},
            {"session_id": "c", "background": 2.0},
        ]});
        let map = decode_roster(&raw).unwrap();
        assert_eq!(
            map["a"],
            LiveWorkCounts {
                subagents: 3,
                background: 0
            }
        );
        assert!(!map.contains_key("b"), "negative and junk counts are zero");
        assert!(
            !map.contains_key("c"),
            "a float is not an integer count: it reads as zero, so the row has no live work"
        );
    }

    #[test]
    fn missing_sessions_array_is_unknown_not_empty() {
        assert_eq!(decode_roster(&json!({})), None);
        assert_eq!(decode_roster(&json!({"sessions": "nope"})), None);
        assert_eq!(decode_roster(&json!(null)), None);
    }

    #[test]
    fn empty_sessions_array_clears_everything() {
        let map = decode_roster(&json!({"sessions": []})).expect("a valid, empty roster");
        assert!(map.is_empty());
    }

    #[test]
    fn classify_maps_method_not_found_to_unsupported() {
        let err = RpcCallError::Rpc(RpcError {
            code: METHOD_NOT_FOUND,
            message: "method not found".into(),
            data: None,
        });
        assert_eq!(classify_roster(Err(err)), RosterFetch::Unsupported);
    }

    #[test]
    fn classify_maps_other_failures_to_failed() {
        let timeout = RpcCallError::Rpc(RpcError {
            code: -1,
            message: "Request timed out: subagent.roster".into(),
            data: None,
        });
        assert_eq!(classify_roster(Err(timeout)), RosterFetch::Failed);
        assert_eq!(
            classify_roster(Err(RpcCallError::Disconnected("gone".into()))),
            RosterFetch::Failed
        );
    }

    #[test]
    fn classify_passes_the_result_through() {
        let raw = json!({"sessions": []});
        assert_eq!(classify_roster(Ok(raw.clone())), RosterFetch::Ok(raw));
    }

    #[test]
    fn badge_copy_is_plural_aware_and_hides_zero() {
        assert_eq!(subagent_badge(0), "");
        assert_eq!(subagent_badge(-1), "");
        assert_eq!(subagent_badge(1), "1 subagent running");
        assert_eq!(subagent_badge(3), "3 subagents running");
        assert_eq!(background_badge(0), "");
        assert_eq!(background_badge(1), "1 background process running");
        assert_eq!(background_badge(2), "2 background processes running");
    }

    #[test]
    fn is_empty_matches_mobile_rule() {
        assert!(LiveWorkCounts::default().is_empty());
        assert!(
            !LiveWorkCounts {
                subagents: 1,
                background: 0
            }
            .is_empty()
        );
        assert!(
            !LiveWorkCounts {
                subagents: 0,
                background: 1
            }
            .is_empty()
        );
    }
}
