//! Read-only worker view (card t_d9c20e3c), pure core: no Qt, no sockets.
//!
//! The viewer mirrors a kanban worker's session transcript with the SAME
//! reducer the chat engine uses ([`crate::chat::reduce`]). Its store writes are
//! dropped on the floor: the worker owns persistence, the viewer never writes.
//!
//! The viewer may only call [`WATCH_METHODS`]. Nothing that takes or answers a
//! session (`session.resume`, `prompt.submit`, `session.steer`,
//! `session.redirect`, `session.interrupt`, approval or clarify answers) is in
//! that list, and a unit test pins it.

use hermes_proto::jsonrpc2::EventEnvelope;
use hermes_proto::params::SessionEventsSinceResult;
use serde_json::{Value, json};

use crate::chat::{self, EngineState, RowView, TimedEvent};

/// The only gateway methods the read-only viewer may call.
pub const WATCH_METHODS: [&str; 3] = ["session.history", "session.events.since", "session.list"];

/// Poll cadence of `session.events.since` while the view is open.
pub const POLL_INTERVAL_MS: u64 = 1_000;

/// Mirror of one worker session. `session_id` is the id the run's
/// `owner_admitted` event carries; it is used as both stored and runtime id
/// (the event filter needs one of them to match).
#[derive(Debug)]
pub struct WorkerWatch {
    session_id: String,
    state: EngineState,
    watermark: Option<i64>,
    epoch: Option<String>,
}

impl WorkerWatch {
    pub fn new(session_id: &str) -> Self {
        WorkerWatch {
            session_id: session_id.to_owned(),
            state: fresh_state(session_id),
            watermark: None,
            epoch: None,
        }
    }

    /// Transcript rows in view order (the chat renderer's rows).
    pub fn rows(&self) -> &[RowView] {
        &self.state.rows
    }

    /// The worker has a turn open (a streaming row is in flight).
    pub fn turning(&self) -> bool {
        self.state.streaming.is_some()
    }

    /// `session.events.since` params: `last_seen` is omitted before the first
    /// batch (a full refetch), then carries the watermark.
    pub fn poll_params(&self) -> Value {
        match self.watermark {
            Some(seq) => json!({"session_id": self.session_id, "last_seen": seq}),
            None => json!({"session_id": self.session_id}),
        }
    }

    /// Replace the transcript from a `session.history` result's `messages`.
    /// Drops the turn state: a history load is a fresh picture of the store.
    pub fn load_history(&mut self, messages: &[Value]) {
        let rows = chat::build_canonical_rows(&self.session_id, messages);
        self.state = fresh_state(&self.session_id);
        self.state.rows = rows.iter().map(RowView::from_message).collect();
    }

    /// Reduce one `session.events.since` batch. Envelopes for another session
    /// and envelopes the reducer does not know are skipped. Returns how many
    /// events were reduced.
    pub fn apply_events(&mut self, events: &[Value]) -> usize {
        let mut reduced = 0;
        for raw in events {
            let Ok(envelope) = serde_json::from_value::<EventEnvelope>(raw.clone()) else {
                continue;
            };
            if envelope
                .session_id
                .as_deref()
                .is_some_and(|sid| !sid.is_empty() && sid != self.session_id)
            {
                continue;
            }
            let Some(event) = chat::parse_gateway_event(&envelope) else {
                continue;
            };
            // The writes are store persistence for the worker's own session:
            // dropped here, never executed.
            let _writes = chat::reduce(
                &mut self.state,
                &TimedEvent {
                    seq: envelope.seq,
                    event,
                },
            );
            reduced += 1;
        }
        reduced
    }

    /// Record the batch result: the new watermark and the epoch marker.
    /// Returns true when the batch says the client must refetch history
    /// (`truncated`, or the replay epoch changed).
    pub fn accept_batch(&mut self, result: &SessionEventsSinceResult) -> bool {
        let epoch_changed = match (&self.epoch, &result.epoch) {
            (Some(old), Some(new)) => old != new,
            _ => false,
        };
        if result.epoch.is_some() {
            self.epoch = result.epoch.clone();
        }
        if let Some(seq) = result.latest_seq {
            self.watermark = Some(seq);
        }
        result.truncated == Some(true) || epoch_changed
    }
}

fn fresh_state(session_id: &str) -> EngineState {
    EngineState {
        stored_id: session_id.to_owned(),
        runtime_id: session_id.to_owned(),
        ..EngineState::default()
    }
}

/// The first `session.events.since` answer names the worker's session id
/// (or a bare empty object before any event): both shapes decode.
pub fn decode_batch(value: Value) -> SessionEventsSinceResult {
    serde_json::from_value(value).unwrap_or_default()
}

/// Canned worker run for the fixture smoke and screenshot harness: one
/// finished turn with a shell tool call, then a second turn that streams.
pub fn fixture_history(session_id: &str) -> Vec<Value> {
    vec![json!({
        "row_id": 1, "role": "user", "text": format!("worker {session_id}: run the gate")
    })]
}

/// Canned events for the fixture worker, delivered one batch per poll.
pub fn fixture_batches() -> Vec<Vec<Value>> {
    vec![
        vec![
            json!({"type": "message.start", "seq": 1}),
            json!({"type": "tool.start", "seq": 2, "payload": {
                "tool_call_id": "fx-t1", "name": "terminal",
                "context": "container/run.sh smoke"}}),
            json!({"type": "tool.progress", "seq": 3, "payload": {
                "tool_call_id": "fx-t1", "preview": "== [1/12] cargo fmt"}}),
        ],
        vec![
            json!({"type": "tool.complete", "seq": 4, "payload": {
                "tool_call_id": "fx-t1", "name": "terminal", "status": "completed",
                "result": {"stdout": "== [12/12] analytics ok\nEXIT=0", "exit_code": 0}}}),
            json!({"type": "message.token", "seq": 5, "payload": {"text": "Smoke green. "}}),
            json!({"type": "message.token", "seq": 6, "payload": {"text": "Checking the diff."}}),
        ],
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    const FORBIDDEN: [&str; 6] = [
        "session.resume",
        "prompt.submit",
        "session.steer",
        "session.redirect",
        "session.interrupt",
        "approval.respond",
    ];

    #[test]
    fn viewer_calls_only_read_methods() {
        for method in WATCH_METHODS {
            assert!(!FORBIDDEN.contains(&method), "{method} must stay out");
        }
        assert!(WATCH_METHODS.contains(&"session.events.since"));
        assert!(WATCH_METHODS.contains(&"session.history"));
        assert!(WATCH_METHODS.contains(&"session.list"));
    }

    #[test]
    fn poll_params_omit_last_seen_until_a_batch_lands() {
        let mut watch = WorkerWatch::new("w-1");
        assert_eq!(watch.poll_params(), json!({"session_id": "w-1"}));
        let refetch = watch.accept_batch(&SessionEventsSinceResult {
            latest_seq: Some(7),
            ..Default::default()
        });
        assert!(!refetch);
        assert_eq!(
            watch.poll_params(),
            json!({"session_id": "w-1", "last_seen": 7})
        );
    }

    #[test]
    fn truncation_and_epoch_change_ask_for_a_history_refetch() {
        let mut watch = WorkerWatch::new("w-1");
        watch.accept_batch(&SessionEventsSinceResult {
            epoch: Some("e1".into()),
            latest_seq: Some(3),
            ..Default::default()
        });
        assert!(watch.accept_batch(&SessionEventsSinceResult {
            epoch: Some("e2".into()),
            ..Default::default()
        }));
        assert!(watch.accept_batch(&SessionEventsSinceResult {
            truncated: Some(true),
            ..Default::default()
        }));
    }

    #[test]
    fn history_then_events_grow_the_transcript_with_tool_output() {
        let mut watch = WorkerWatch::new("w-1");
        watch.load_history(&fixture_history("w-1"));
        let before = watch.rows().len();
        assert!(before >= 1, "history renders the user row");

        let batches = fixture_batches();
        assert!(watch.apply_events(&batches[0]) > 0);
        let mid = watch.rows().len();
        assert!(mid > before, "a tool call appears while the worker runs");
        assert!(watch.apply_events(&batches[1]) > 0);

        let tool = watch
            .rows()
            .iter()
            .find(|row| row.kind == chat::KIND_TOOL)
            .expect("tool row");
        assert!(
            tool.terminal
                .as_ref()
                .is_some_and(|t| t.to_json().contains("analytics ok")),
            "full tool output reaches the viewer"
        );
    }

    #[test]
    fn events_for_another_session_are_skipped() {
        let mut watch = WorkerWatch::new("w-1");
        let n = watch.apply_events(&[json!({
            "type": "message.token", "session_id": "other", "seq": 1,
            "payload": {"text": "nope"}
        })]);
        assert_eq!(n, 0);
        assert!(watch.rows().is_empty());
    }
}
