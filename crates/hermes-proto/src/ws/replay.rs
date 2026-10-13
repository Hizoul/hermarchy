//! Sequence watermarking + replay epoch — the dedupe half of mobile's
//! `ReplayTracker` used by the live event gate (`RpcChannel.handleIncomingFrame`
//! → `acceptLiveEvent`).
//!
//! Not ported here (deliberately, they belong to the chat backfill card T8):
//! the `session.events.since` fetch-on-reconnect orchestration and the
//! replay-hold buffers. T5 ships the watermark bookkeeping so the backfill can
//! plug in without re-deriving the gate semantics:
//! * duplicates are events whose `seq <= watermark` for their session;
//! * a non-empty `replay_epoch` that CHANGES resets all watermarks (mobile
//!   `ReplayTracker.updateEpoch`, fed from the `gateway.ready` payload).

use std::collections::HashMap;

#[derive(Debug, Default)]
pub struct DedupeGate {
    watermarks: HashMap<String, i64>,
    epoch: Option<String>,
}

impl DedupeGate {
    /// True when `seq <= watermark` for `session_id` (unknown session → 0).
    pub fn is_duplicate(&self, session_id: &str, seq: i64) -> bool {
        let previous = self.watermarks.get(session_id).copied().unwrap_or(0);
        seq <= previous
    }

    /// Advance + emit contract of mobile `acceptLiveEvent` (the non-replay
    /// path): false → drop the event, true → watermark advanced, emit safely.
    pub fn accept(&mut self, session_id: &str, seq: i64) -> bool {
        if self.is_duplicate(session_id, seq) {
            return false;
        }
        self.watermarks.insert(session_id.to_owned(), seq);
        true
    }

    /// Feed the epoch from the `gateway.ready` payload. A non-empty epoch that
    /// differs from the previous non-empty one RESETS the watermarks.
    pub fn update_epoch(&mut self, epoch: Option<&str>) {
        let Some(epoch) = epoch.filter(|e| !e.is_empty()) else {
            return;
        };
        let changed = self.epoch.as_ref().is_some_and(|current| current != epoch);
        if changed {
            self.watermarks.clear();
        }
        self.epoch = Some(epoch.to_owned());
    }

    /// Copy of the per-session watermarks (observability / tests).
    pub fn watermarks(&self) -> HashMap<String, i64> {
        self.watermarks.clone()
    }

    /// Full teardown (mobile `replayTracker.clear()` on disconnect-with-clear).
    pub fn clear(&mut self) {
        self.watermarks.clear();
        self.epoch = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn duplicates_are_strictly_lower_or_equal() {
        let mut gate = DedupeGate::default();
        assert!(gate.accept("s1", 1));
        assert!(gate.accept("s1", 2));
        assert!(!gate.accept("s1", 2));
        assert!(!gate.accept("s1", 1));
        assert!(gate.accept("s1", 3));
        // sessions are independent
        assert!(gate.accept("s2", 2));
        assert_eq!(gate.watermarks()["s1"], 3);
    }

    #[test]
    fn epoch_change_resets_watermarks() {
        let mut gate = DedupeGate::default();
        gate.accept("s1", 5);
        gate.update_epoch(Some("e1"));
        assert_eq!(gate.watermarks()["s1"], 5);
        gate.update_epoch(Some("e1"));
        assert_eq!(gate.watermarks()["s1"], 5, "same epoch: no reset");
        gate.update_epoch(Some("e2"));
        assert_eq!(
            gate.watermarks().get("s1"),
            None,
            "epoch change clears watermarks"
        );
        assert!(gate.accept("s1", 2));
    }

    #[test]
    fn empty_or_first_epoch_never_resets() {
        let mut gate = DedupeGate::default();
        gate.accept("s1", 4);
        gate.update_epoch(Some("e1"));
        assert_eq!(gate.watermarks()["s1"], 4, "first epoch: no reset");
        gate.update_epoch(Some(""));
        assert_eq!(gate.watermarks()["s1"], 4, "empty epoch ignored");
        gate.update_epoch(None);
        assert_eq!(gate.watermarks()["s1"], 4, "missing epoch ignored");
    }

    #[test]
    fn clear_wipes_everything() {
        let mut gate = DedupeGate::default();
        gate.accept("s1", 1);
        gate.update_epoch(Some("e1"));
        gate.clear();
        assert!(gate.watermarks().is_empty());
        assert!(gate.accept("s1", 1));
    }
}
