//! Stream segment gate: drops re-sent reply chunks at the application
//! boundary (port of mobile `StreamSegmentGate.kt`, #382 / mobile #1757,
//! #1768).
//!
//! `message.delta` carries `turn_id` + `segment` (interim seals before it) +
//! `offset` (UTF-16 code units of that segment already sent). A reconnect or
//! replay that re-sends a delta is admitted only for its unseen tail; a full
//! repeat is dropped; a delta that starts past the applied end is a gap and
//! quarantines the turn until its authoritative `message.complete`.
//!
//! Unstamped frames (no `turn_id`, `segment` or `offset`) pass through
//! unchanged, so older backends keep the old path. Identity, not content,
//! decides: text the agent repeats in a later segment still passes.

use serde_json::Value;

/// Sessions retained by the gate (mobile `DEFAULT_MAX_SESSIONS`).
pub const DEFAULT_MAX_SESSIONS: usize = 50;
/// Turns retained per session (mobile `DEFAULT_MAX_TURNS_PER_SESSION`).
pub const DEFAULT_MAX_TURNS_PER_SESSION: usize = 20;

/// Wire identity of one streamed chunk: `(turn_id, segment, offset)`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SegmentStamp {
    pub turn_id: String,
    pub segment: u64,
    /// UTF-16 code units of this segment already sent before this chunk.
    /// `None` means the frame is not offset-stamped and passes through.
    pub offset: Option<u64>,
}

/// Reads the stamp from a `message.delta` / `message.token` payload.
/// `None` for older backends and non-prompt emitters.
pub fn stamp_of(payload: Option<&Value>) -> Option<SegmentStamp> {
    let turn_id = turn_id_of(payload)?;
    let segment = non_negative(payload?.get("segment"))?;
    Some(SegmentStamp {
        turn_id,
        segment,
        offset: non_negative(payload?.get("offset")),
    })
}

/// The non-empty `turn_id` of a payload, if any.
pub fn turn_id_of(payload: Option<&Value>) -> Option<String> {
    payload?
        .get("turn_id")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
}

fn non_negative(value: Option<&Value>) -> Option<u64> {
    value.and_then(Value::as_u64)
}

/// Result of admitting one stream event.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Admission<T> {
    /// Apply this (possibly trimmed) value.
    Accept(T),
    /// Already applied (duplicate / re-sent / stale); drop it.
    Drop,
    /// The chunk starts past the applied end. The turn is quarantined from
    /// further incremental appends until its completion.
    Gap {
        expected_offset: u64,
        incoming_offset: u64,
    },
}

/// Bounded LRU map: the most recently touched entry is last. Capacities are
/// small (50 sessions / 20 turns), so a linear scan is the simple choice.
#[derive(Debug)]
struct BoundedLru<V> {
    max: usize,
    entries: Vec<(String, V)>,
}

impl<V> BoundedLru<V> {
    fn new(max: usize) -> Self {
        Self {
            max,
            entries: Vec::new(),
        }
    }

    /// Get-or-insert, marking the key most recently used. Evicts the eldest.
    fn touch_or_insert_with(&mut self, key: &str, make: impl FnOnce() -> V) -> &mut V {
        if let Some(pos) = self.entries.iter().position(|(k, _)| k == key) {
            let entry = self.entries.remove(pos);
            self.entries.push(entry);
        } else {
            self.entries.push((key.to_owned(), make()));
            if self.entries.len() > self.max {
                self.entries.remove(0);
            }
        }
        &mut self.entries.last_mut().expect("entry just pushed").1
    }

    /// Get without touching recency (used by completion lookups).
    fn get_mut(&mut self, key: &str) -> Option<&mut V> {
        self.entries
            .iter_mut()
            .find(|(k, _)| k == key)
            .map(|(_, v)| v)
    }

    fn contains(&self, key: &str) -> bool {
        self.entries.iter().any(|(k, _)| k == key)
    }
}

#[derive(Debug)]
struct TurnProgress {
    turn_index: u64,
    highest_segment: u64,
    /// UTF-16 units applied in `highest_segment`.
    applied_end: u64,
    started: bool,
    quarantined: bool,
    completed: bool,
}

#[derive(Debug)]
struct SessionState {
    turn_counter: u64,
    highest_observed_turn_index: u64,
    turns: BoundedLru<TurnProgress>,
}

/// Per-scope dedupe state for streamed prompt turns.
#[derive(Debug)]
pub struct StreamSegmentGate {
    sessions: BoundedLru<SessionState>,
    max_turns: usize,
}

impl Default for StreamSegmentGate {
    fn default() -> Self {
        Self::new(DEFAULT_MAX_SESSIONS, DEFAULT_MAX_TURNS_PER_SESSION)
    }
}

impl StreamSegmentGate {
    pub fn new(max_sessions: usize, max_turns: usize) -> Self {
        Self {
            sessions: BoundedLru::new(max_sessions),
            max_turns,
        }
    }

    /// Scope change (profile/server switch): forget every turn.
    pub fn reset(&mut self) {
        self.sessions.entries.clear();
    }

    /// Admit a `message.start`. Dropped when the turn already started or
    /// completed, or when a newer turn was already observed. A start with no
    /// `turn_id` is never gated.
    pub fn start(&mut self, session: &str, turn_id: Option<&str>) -> Admission<()> {
        let Some(turn_id) = turn_id.filter(|t| !t.is_empty()) else {
            return Admission::Accept(());
        };
        let session_state = self.session(session);
        if let Some(existing) = session_state.turns.get_mut(turn_id)
            && (existing.started
                || existing.completed
                || existing.turn_index < session_state.highest_observed_turn_index)
        {
            return Admission::Drop;
        }
        let turn = Self::turn(session_state, turn_id);
        turn.started = true;
        Admission::Accept(())
    }

    /// Admit one streamed text chunk. Unstamped chunks pass unchanged.
    pub fn token(
        &mut self,
        session: &str,
        stamp: Option<&SegmentStamp>,
        text: &str,
    ) -> Admission<String> {
        let Some(stamp) = stamp else {
            return Admission::Accept(text.to_owned());
        };
        let Some(offset) = stamp.offset else {
            return Admission::Accept(text.to_owned());
        };
        let session_state = self.session(session);
        let turn = Self::turn(session_state, &stamp.turn_id);
        let len = utf16_len(text);
        let end = offset + len;

        if turn.completed || turn.quarantined {
            return Admission::Drop;
        }
        // An empty chunk carries no text to duplicate (segment boundary marker).
        if text.is_empty() {
            return Admission::Accept(String::new());
        }
        if stamp.segment < turn.highest_segment {
            return Admission::Drop;
        }
        if stamp.segment > turn.highest_segment {
            // A new segment must start at offset 0.
            if offset > 0 {
                turn.quarantined = true;
                return Admission::Gap {
                    expected_offset: 0,
                    incoming_offset: offset,
                };
            }
            turn.highest_segment = stamp.segment;
            turn.applied_end = end;
            return Admission::Accept(text.to_owned());
        }
        // Same segment: check offset progress.
        if end <= turn.applied_end {
            return Admission::Drop;
        }
        if offset > turn.applied_end {
            turn.quarantined = true;
            return Admission::Gap {
                expected_offset: turn.applied_end,
                incoming_offset: offset,
            };
        }
        let overlap = turn.applied_end - offset;
        turn.applied_end = end;
        if overlap > 0 {
            Admission::Accept(utf16_skip(text, overlap).to_owned())
        } else {
            Admission::Accept(text.to_owned())
        }
    }

    /// Mark a turn terminally completed: later starts, deltas for it drop.
    /// Clears a quarantine; the completion text is authoritative.
    pub fn complete(&mut self, session: &str, turn_id: &str) {
        if let Some(state) = self.sessions.get_mut(session)
            && let Some(turn) = state.turns.get_mut(turn_id)
        {
            turn.completed = true;
            turn.quarantined = false;
        }
    }

    fn session(&mut self, session: &str) -> &mut SessionState {
        let max_turns = self.max_turns;
        self.sessions
            .touch_or_insert_with(session, || SessionState {
                turn_counter: 0,
                highest_observed_turn_index: 0,
                turns: BoundedLru::new(max_turns),
            })
    }

    /// Get-or-create a turn and advance the session's highest observed index
    /// (never rewound by touching an older turn).
    fn turn<'a>(session: &'a mut SessionState, turn_id: &str) -> &'a mut TurnProgress {
        if !session.turns.contains(turn_id) {
            session.turn_counter += 1;
        }
        let counter = session.turn_counter;
        let turn = session
            .turns
            .touch_or_insert_with(turn_id, || TurnProgress {
                turn_index: counter,
                highest_segment: 0,
                applied_end: 0,
                started: false,
                quarantined: false,
                completed: false,
            });
        if turn.turn_index > session.highest_observed_turn_index {
            session.highest_observed_turn_index = turn.turn_index;
        }
        turn
    }
}

/// UTF-16 code-unit length of `text` (the wire offset unit).
fn utf16_len(text: &str) -> u64 {
    text.encode_utf16().count() as u64
}

/// `text` with its first `units` UTF-16 code units removed. A split inside a
/// surrogate pair (never produced by a well-formed stream) keeps the pair
/// whole by skipping past it.
fn utf16_skip(text: &str, units: u64) -> &str {
    let mut seen = 0u64;
    for (idx, ch) in text.char_indices() {
        if seen >= units {
            return &text[idx..];
        }
        seen += ch.len_utf16() as u64;
    }
    ""
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn stamp(turn: &str, segment: u64, offset: Option<u64>) -> SegmentStamp {
        SegmentStamp {
            turn_id: turn.into(),
            segment,
            offset,
        }
    }

    fn accept(text: &str) -> Admission<String> {
        Admission::Accept(text.to_owned())
    }

    #[test]
    fn stamp_needs_turn_id_and_segment_and_offset_is_optional() {
        let full = json!({"turn_id": "t1", "segment": 2, "offset": 7});
        assert_eq!(stamp_of(Some(&full)), Some(stamp("t1", 2, Some(7))));
        let no_offset = json!({"turn_id": "t1", "segment": 0});
        assert_eq!(stamp_of(Some(&no_offset)), Some(stamp("t1", 0, None)));
        let no_turn = json!({"segment": 0, "offset": 0});
        assert_eq!(stamp_of(Some(&no_turn)), None);
        let empty_turn = json!({"turn_id": "", "segment": 0});
        assert_eq!(stamp_of(Some(&empty_turn)), None);
        let negative = json!({"turn_id": "t1", "segment": -1});
        assert_eq!(stamp_of(Some(&negative)), None);
        assert_eq!(stamp_of(None), None);
    }

    #[test]
    fn unstamped_chunks_pass_unchanged() {
        let mut gate = StreamSegmentGate::default();
        assert_eq!(gate.token("s", None, "hi"), accept("hi"));
        assert_eq!(
            gate.token("s", Some(&stamp("t1", 0, None)), "hi"),
            accept("hi")
        );
        // Re-sent unstamped chunk still passes: no identity to dedupe on.
        assert_eq!(
            gate.token("s", Some(&stamp("t1", 0, None)), "hi"),
            accept("hi")
        );
    }

    #[test]
    fn fresh_chunks_then_full_duplicate_is_dropped() {
        let mut gate = StreamSegmentGate::default();
        assert_eq!(
            gate.token("s", Some(&stamp("t", 0, Some(0))), "Hel"),
            accept("Hel")
        );
        assert_eq!(
            gate.token("s", Some(&stamp("t", 0, Some(3))), "lo"),
            accept("lo")
        );
        // Reconnect replays the whole first chunk.
        assert_eq!(
            gate.token("s", Some(&stamp("t", 0, Some(0))), "Hel"),
            Admission::Drop
        );
        // And the replayed second chunk.
        assert_eq!(
            gate.token("s", Some(&stamp("t", 0, Some(3))), "lo"),
            Admission::Drop
        );
    }

    #[test]
    fn overlapping_resend_admits_only_the_unseen_tail() {
        let mut gate = StreamSegmentGate::default();
        gate.token("s", Some(&stamp("t", 0, Some(0))), "Hello");
        // Replay covers 2..9 of the segment: units 2..5 are already applied,
        // so only " wor" is new.
        assert_eq!(
            gate.token("s", Some(&stamp("t", 0, Some(2))), "llo wor"),
            accept(" wor"),
        );
    }

    #[test]
    fn overlap_tail_is_measured_in_utf16_units() {
        let mut gate = StreamSegmentGate::default();
        // "😀" is 2 UTF-16 units; applied_end becomes 2 + 1 = 3.
        gate.token("s", Some(&stamp("t", 0, Some(0))), "😀a");
        assert_eq!(
            gate.token("s", Some(&stamp("t", 0, Some(2))), "ab"),
            accept("b")
        );
        assert_eq!(
            gate.token("s", Some(&stamp("t", 0, Some(0))), "😀a"),
            Admission::Drop
        );
    }

    #[test]
    fn out_of_order_ahead_chunk_is_a_gap_and_quarantines_the_turn() {
        let mut gate = StreamSegmentGate::default();
        gate.token("s", Some(&stamp("t", 0, Some(0))), "abc");
        assert_eq!(
            gate.token("s", Some(&stamp("t", 0, Some(10))), "xyz"),
            Admission::Gap {
                expected_offset: 3,
                incoming_offset: 10,
            }
        );
        // Quarantined: later deltas for the turn drop, even the in-order ones.
        assert_eq!(
            gate.token("s", Some(&stamp("t", 0, Some(3))), "def"),
            Admission::Drop
        );
        // Completion clears the quarantine and retires the turn.
        gate.complete("s", "t");
        assert_eq!(
            gate.token("s", Some(&stamp("t", 0, Some(3))), "def"),
            Admission::Drop
        );
    }

    #[test]
    fn fresh_segment_starts_at_offset_zero_and_repeats_pass() {
        let mut gate = StreamSegmentGate::default();
        gate.token("s", Some(&stamp("t", 0, Some(0))), "Let me check.");
        // Segment 1 begins at 0; text identical to segment 0 is NOT a duplicate.
        assert_eq!(
            gate.token("s", Some(&stamp("t", 1, Some(0))), "Let me check."),
            accept("Let me check.")
        );
        // Late segment-0 replay is stale.
        assert_eq!(
            gate.token("s", Some(&stamp("t", 0, Some(0))), "Let me check."),
            Admission::Drop
        );
        // A segment-1 chunk at a non-zero offset with nothing applied is a gap.
        assert_eq!(
            gate.token("s", Some(&stamp("t", 2, Some(4))), "x"),
            Admission::Gap {
                expected_offset: 0,
                incoming_offset: 4,
            }
        );
    }

    #[test]
    fn empty_chunk_passes_without_moving_the_cursor() {
        let mut gate = StreamSegmentGate::default();
        gate.token("s", Some(&stamp("t", 0, Some(0))), "ab");
        assert_eq!(
            gate.token("s", Some(&stamp("t", 0, Some(2))), ""),
            accept("")
        );
        assert_eq!(
            gate.token("s", Some(&stamp("t", 0, Some(2))), "cd"),
            accept("cd")
        );
    }

    #[test]
    fn starts_drop_duplicates_and_older_turns() {
        let mut gate = StreamSegmentGate::default();
        assert_eq!(gate.start("s", Some("t1")), Admission::Accept(()));
        // Replayed start of the same turn.
        assert_eq!(gate.start("s", Some("t1")), Admission::Drop);
        assert_eq!(gate.start("s", Some("t2")), Admission::Accept(()));
        assert_eq!(gate.start("s", Some("t1")), Admission::Drop);
        // Unstamped start always passes.
        assert_eq!(gate.start("s", None), Admission::Accept(()));
    }

    #[test]
    fn completed_turn_rejects_a_late_start() {
        let mut gate = StreamSegmentGate::default();
        gate.start("s", Some("t1"));
        gate.complete("s", "t1");
        assert_eq!(gate.start("s", Some("t1")), Admission::Drop);
    }

    #[test]
    fn sessions_are_isolated_and_reset_clears_progress() {
        let mut gate = StreamSegmentGate::default();
        gate.token("a", Some(&stamp("t", 0, Some(0))), "x");
        assert_eq!(
            gate.token("b", Some(&stamp("t", 0, Some(0))), "x"),
            accept("x")
        );
        gate.reset();
        assert_eq!(
            gate.token("a", Some(&stamp("t", 0, Some(0))), "x"),
            accept("x")
        );
    }

    #[test]
    fn bounded_retention_evicts_the_least_recent_turn() {
        let mut gate = StreamSegmentGate::new(2, 2);
        gate.token("s", Some(&stamp("t1", 0, Some(0))), "a");
        gate.token("s", Some(&stamp("t2", 0, Some(0))), "b");
        gate.token("s", Some(&stamp("t3", 0, Some(0))), "c"); // evicts t1
        // t1 forgotten: its replay is admitted as fresh (bounded by design).
        assert_eq!(
            gate.token("s", Some(&stamp("t1", 0, Some(0))), "a"),
            accept("a")
        );
    }

    #[test]
    fn utf16_skip_handles_bounds() {
        assert_eq!(utf16_skip("abc", 0), "abc");
        assert_eq!(utf16_skip("abc", 3), "");
        assert_eq!(utf16_skip("😀b", 2), "b");
        assert_eq!(utf16_len("😀"), 2);
    }
}
