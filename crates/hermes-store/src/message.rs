//! Persisted chat message model — a column-for-column port of the mobile
//! Room entity, plus the pure ordering/locality helpers the store and the
//! future chat UI (card T8) both rely on.

use rusqlite::Row;

/// Sender/author of a message. String forms match the mobile wire/db values
/// (`ChatMessage.kt MessageRole`); unknown strings degrade to `Assistant` on
/// read exactly like the mobile mapper does.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Role {
    User,
    Assistant,
    System,
    Tool,
}

impl Role {
    pub const fn as_str(self) -> &'static str {
        match self {
            Role::User => "USER",
            Role::Assistant => "ASSISTANT",
            Role::System => "SYSTEM",
            Role::Tool => "TOOL",
        }
    }

    /// Lenient decode mirroring mobile's `toUiModel()` else-branch.
    pub fn from_str_lossy(s: &str) -> Role {
        match s {
            "USER" => Role::User,
            "SYSTEM" => Role::System,
            "TOOL" => Role::Tool,
            _ => Role::Assistant,
        }
    }
}

/// Live tool-bubble state (`ChatMessage.kt ToolStatus`). Unknown strings on
/// read become `None` (mobile mapper behaviour), never an error.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ToolStatus {
    Running,
    Completed,
    Failed,
}

impl ToolStatus {
    pub const fn as_str(self) -> &'static str {
        match self {
            ToolStatus::Running => "RUNNING",
            ToolStatus::Completed => "COMPLETED",
            ToolStatus::Failed => "FAILED",
        }
    }

    pub fn from_str_lossy(s: &str) -> Option<ToolStatus> {
        match s {
            "RUNNING" => Some(ToolStatus::Running),
            "COMPLETED" => Some(ToolStatus::Completed),
            "FAILED" => Some(ToolStatus::Failed),
            _ => None,
        }
    }
}

/// Delivery evidence for locally-created rows (`ChatMessage.kt
/// MessageProvenance` {UNKNOWN, LOCAL_PENDING}) extended with
/// `COMPRESSED_ALIAS`, which the mobile DAO writes directly (the value lives
/// in the db even though the Kotlin enum lacks it).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Provenance {
    Unknown,
    LocalPending,
    CompressedAlias,
}

impl Provenance {
    pub const fn as_str(self) -> &'static str {
        match self {
            Provenance::Unknown => "UNKNOWN",
            Provenance::LocalPending => "LOCAL_PENDING",
            Provenance::CompressedAlias => "COMPRESSED_ALIAS",
        }
    }

    /// Lenient decode mirroring mobile's provenance lookup (else UNKNOWN).
    pub fn from_str_lossy(s: &str) -> Provenance {
        match s {
            "LOCAL_PENDING" => Provenance::LocalPending,
            "COMPRESSED_ALIAS" => Provenance::CompressedAlias,
            "UNKNOWN" => Provenance::Unknown,
            _ => Provenance::Unknown,
        }
    }
}

/// Persisted chat message. Maps to a future UI model but is stored
/// independently so it survives process death (mobile `ChatMessageEntity`
/// semantics: scoped by `session_id`, `sort_order` preserves server order or
/// local insertion order, `timestamp` is display metadata only).
///
/// `sort_group`/`sort_order` are derived by the store on every upsert; their
/// values on an incoming `Message` are ignored on write and populated on read.
#[derive(Debug, Clone)]
pub struct Message {
    pub id: String,
    pub session_id: String,
    pub role: Role,
    pub content: String,
    pub reasoning_text: String,
    /// Epoch milliseconds (mobile `System.currentTimeMillis()` parity).
    pub timestamp: i64,
    pub tool_name: Option<String>,
    pub tool_call_id: String,
    pub tool_status: Option<ToolStatus>,
    pub is_streaming: bool,
    /// Backend `display_kind` (`model_switch` / `steer` / …), kept a raw
    /// string so backend-added kinds survive round trips (mobile #1336).
    pub display_kind: Option<String>,
    pub token_count: Option<i32>,
    pub tps: Option<f64>,
    pub completion_id: Option<String>,
    /// Confirmed transcript identity (`rest-<sessionId>-<rowKey>`); `id`
    /// remains the stable live/render key (mobile #859).
    pub rest_id: Option<String>,
    pub sort_group: i32,
    pub sort_order: i64,
    pub provenance: Provenance,
    /// Placement only: preceding confirmed server order. Never an identity
    /// or delivery receipt, and never written by the store on a local row
    /// once captured (mobile keeps the first transactional capture).
    pub local_anchor_order: Option<i64>,
    pub local_predecessor_id: Option<String>,
}

impl Message {
    /// Convenience constructor with the entity defaults (mobile
    /// `ChatMessageEntity` field defaults).
    pub fn new(
        id: String,
        session_id: String,
        role: Role,
        content: String,
        timestamp: i64,
    ) -> Message {
        Message {
            id,
            session_id,
            role,
            content,
            reasoning_text: String::new(),
            timestamp,
            tool_name: None,
            tool_call_id: String::new(),
            tool_status: None,
            is_streaming: false,
            display_kind: None,
            token_count: None,
            tps: None,
            completion_id: None,
            rest_id: None,
            sort_group: 1,
            sort_order: 0,
            provenance: Provenance::Unknown,
            local_anchor_order: None,
            local_predecessor_id: None,
        }
    }

    /// `role == SYSTEM && (content == "Session created" || "Session
    /// branched")` — port of `ChatMessageEntity.isSessionStartMarker`.
    pub fn is_session_start_marker(&self) -> bool {
        self.role == Role::System
            && (self.content == "Session created" || self.content == "Session branched")
    }

    /// Port of mobile's `isPermanentlyLocal` (ChatTranscriptMerge.kt:799) as a
    /// pure function of the persisted columns.
    pub fn is_permanently_local(&self) -> bool {
        self.role == Role::System
            || (self.role == Role::User
                && (self.content.starts_with('/')
                    || self.display_kind.as_deref() == Some("clarify_response")))
            || (self.role == Role::Assistant
                && self.display_kind.as_deref() == Some("local_feedback"))
    }
}

/// Port of `ChatMessageEntity.canonicalMessageOrder` with
/// `ChatMessageIdentity.RestMessageId.sessionPrefix`: canonical rows are
/// `rest-<sessionId>-<nonempty-decimal>`; the decimal is the server row key.
/// Ids that are not canonical (UUID/live keys) order as local rows instead.
pub fn canonical_message_order(id: &str, session_id: &str) -> Option<i64> {
    let prefix = format!("rest-{session_id}-");
    let suffix = id.strip_prefix(&prefix)?;
    if suffix.is_empty() || !suffix.chars().all(|c| c.is_ascii_digit()) {
        return None;
    }
    // Matches Kotlin `toLongOrNull`: overflow (e.g. 19 digits beyond
    // i64::MAX) is NOT a canonical order.
    suffix.parse::<i64>().ok()
}

/// SELECT list shared by every read query (keep in sync with the schema).
pub(crate) const MESSAGE_COLUMNS: &str = "id, session_id, role, content, reasoning_text, \
     timestamp, tool_name, tool_call_id, tool_status, is_streaming, display_kind, \
     token_count, tps, completion_id, rest_id, sort_group, sort_order, \
     message_provenance, local_anchor_order, local_predecessor_id";

pub(crate) fn message_from_row(row: &Row<'_>) -> rusqlite::Result<Message> {
    let is_streaming: i64 = row.get("is_streaming")?;
    Ok(Message {
        id: row.get("id")?,
        session_id: row.get("session_id")?,
        role: Role::from_str_lossy(row.get::<_, String>("role")?.as_str()),
        content: row.get("content")?,
        reasoning_text: row.get("reasoning_text")?,
        timestamp: row.get("timestamp")?,
        tool_name: row.get("tool_name")?,
        tool_call_id: row.get("tool_call_id")?,
        tool_status: ToolStatus::from_str_lossy(
            &row.get::<_, Option<String>>("tool_status")?
                .unwrap_or_default(),
        ),
        is_streaming: is_streaming != 0,
        display_kind: row.get("display_kind")?,
        token_count: row.get("token_count")?,
        tps: row.get("tps")?,
        completion_id: row.get("completion_id")?,
        rest_id: row.get("rest_id")?,
        sort_group: row.get("sort_group")?,
        sort_order: row.get("sort_order")?,
        provenance: Provenance::from_str_lossy(&row.get::<_, String>("message_provenance")?),
        local_anchor_order: row.get("local_anchor_order")?,
        local_predecessor_id: row.get("local_predecessor_id")?,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn message(id: &str, role: Role, content: &str) -> Message {
        Message::new(
            id.into(),
            "s".into(),
            role,
            content.into(),
            1_700_000_000_000,
        )
    }

    #[test]
    fn canonical_order_matches_mobile_format() {
        assert_eq!(canonical_message_order("rest-s1-42", "s1"), Some(42));
        assert_eq!(canonical_message_order("rest-s1-0", "s1"), Some(0));
        // Wrong session, missing prefix, non-digit and empty suffixes.
        assert_eq!(canonical_message_order("rest-s2-42", "s1"), None);
        assert_eq!(canonical_message_order("uuid-abc", "s1"), None);
        assert_eq!(canonical_message_order("rest-s1-", "s1"), None);
        assert_eq!(canonical_message_order("rest-s1-4x2", "s1"), None);
        assert_eq!(canonical_message_order("rest-s1-+4", "s1"), None);
        // Overflow beyond i64::MAX is not a canonical order (Kotlin
        // toLongOrNull parity — the 19-digit guard from migration 8_9).
        assert_eq!(
            canonical_message_order("rest-s1-99999999999999999999", "s1"),
            None
        );
        assert_eq!(
            canonical_message_order("rest-s1-9223372036854775807", "s1"),
            Some(i64::MAX)
        );
    }

    #[test]
    fn session_start_marker_is_exact() {
        assert!(message("m", Role::System, "Session created").is_session_start_marker());
        assert!(message("m", Role::System, "Session branched").is_session_start_marker());
        assert!(!message("m", Role::System, "Session created extra").is_session_start_marker());
        assert!(!message("m", Role::User, "Session created").is_session_start_marker());
    }

    #[test]
    fn permanently_local_follows_transcript_merge_rule() {
        // SYSTEM rows are local.
        assert!(message("m", Role::System, "Session created").is_permanently_local());
        // USER slash-command and clarify-response rows are local.
        assert!(message("m", Role::User, "/compact").is_permanently_local());
        let mut clarify = message("m", Role::User, "the answer");
        clarify.display_kind = Some("clarify_response".into());
        assert!(clarify.is_permanently_local());
        // ASSISTANT local_feedback is local.
        let mut feedback = message("m", Role::Assistant, "denied locally");
        feedback.display_kind = Some("local_feedback".into());
        assert!(feedback.is_permanently_local());
        // Plain user, assistant, tool and marker-kind rows are not.
        assert!(!message("m", Role::User, "hello").is_permanently_local());
        assert!(!message("m", Role::Assistant, "hi").is_permanently_local());
        let mut steer = message("m", Role::User, "steer text");
        steer.display_kind = Some("steer".into());
        assert!(!steer.is_permanently_local());
        let mut tool = message("m", Role::Tool, "output");
        tool.tool_status = Some(ToolStatus::Completed);
        assert!(!tool.is_permanently_local());
    }

    #[test]
    fn enum_string_forms_match_mobile_values() {
        for (r, s) in [
            (Role::User, "USER"),
            (Role::Assistant, "ASSISTANT"),
            (Role::System, "SYSTEM"),
            (Role::Tool, "TOOL"),
        ] {
            assert_eq!(r.as_str(), s);
            assert_eq!(Role::from_str_lossy(s), r);
        }
        for (t, s) in [
            (ToolStatus::Running, "RUNNING"),
            (ToolStatus::Completed, "COMPLETED"),
            (ToolStatus::Failed, "FAILED"),
        ] {
            assert_eq!(t.as_str(), s);
            assert_eq!(ToolStatus::from_str_lossy(s), Some(t));
        }
        for (p, s) in [
            (Provenance::Unknown, "UNKNOWN"),
            (Provenance::LocalPending, "LOCAL_PENDING"),
            (Provenance::CompressedAlias, "COMPRESSED_ALIAS"),
        ] {
            assert_eq!(p.as_str(), s);
            assert_eq!(Provenance::from_str_lossy(s), p);
        }
    }
}
