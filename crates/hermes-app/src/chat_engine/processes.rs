//! Processes panel (E1.3): process.list refresh, single kill and the /stop parity sweep, loop-owned rows (second pass, no behaviour change).

use super::*;

impl EngineTask {
    /// `process.list` for the ACTIVE session (mobile
    /// `ChatProcessesDelegate.refresh(sessionId)` parity: the target derives
    /// from the live binding — the serial loop makes the in-flight
    /// session-switch guard unreachable). Failures keep the last list.
    pub(super) async fn op_refresh_processes(&mut self) {
        let Some(runtime) = self.active_runtime() else {
            return; // nothing bound — nothing to list
        };
        let params = serde_json::to_value(ProcessListParams {
            session_id: runtime,
        })
        .unwrap_or_else(|_| json!({}));
        if self.fixture {
            // The canned gateway answers through the SAME decode→apply path
            // (the wire-shape proof logs the exact params first).
            record_fixture_call(PROCESS_LIST.name, &params);
            let result = serde_json::to_value(ProcessListResult {
                processes: Some(self.fixture_processes.clone().unwrap_or_default()),
            })
            .unwrap_or_else(|_| json!({}));
            self.apply_process_list(result);
            return;
        }
        let Some(ws) = self.ws() else {
            return;
        };
        let result = ws
            .call_with_options(
                PROCESS_LIST.name,
                params,
                PROCESS_CALL_TIMEOUT,
                true, // suppressErrorEvent parity: failures keep the list
            )
            .await;
        if let Ok(raw) = result {
            self.apply_process_list(raw);
        } // failure parity: keep the last list
    }

    /// Tolerant `process.list` apply (E1.3 rule: the contract requires
    /// nothing — absent `processes` decodes to an EMPTY list, never an
    /// error; mobile `parseProcessList` parity).
    pub(super) fn apply_process_list(&mut self, raw: Value) {
        let decoded: ProcessListResult = serde_json::from_value(raw).unwrap_or_default();
        self.processes = core::process_views(decoded.processes.as_deref().unwrap_or(&[]));
        self.mark_dirty();
    }

    /// Kill ONE process (`process.kill {session_id, process_id}` — the
    /// process_id IS the row's stable session_id, mobile ProcessInfo doc).
    /// The result fields don't drive the UI (statuses/errors surface
    /// through the tail refresh; the result shape is drift-tested in
    /// E1.1). Mobile parity: single kill, then the finally-refresh.
    pub(super) async fn op_kill_process(&mut self, process_id: String) {
        let Some(runtime) = self.active_runtime() else {
            return; // mobile kill() bails without a runtime session too
        };
        let params = serde_json::to_value(ProcessKillParams {
            session_id: runtime,
            process_id: process_id.clone(),
        })
        .unwrap_or_else(|_| json!({}));
        if self.fixture {
            record_fixture_call(PROCESS_KILL.name, &params);
            let _ = self.canned_kill_result(&process_id);
        } else if let Some(ws) = self.ws() {
            // Both outcomes ride nothing directly: the tail refresh is the
            // only action (suppression + keep-last-list parity).
            let result = ws
                .call_with_options(PROCESS_KILL.name, params, PROCESS_CALL_TIMEOUT, true)
                .await;
            let _ = result;
        }
        // The "finally" tail: always re-sync after the kill attempt.
        self.op_refresh_processes().await;
    }

    /// `/stop` parity (mobile `stopSessionAndProcesses`): interrupt the live
    /// turn through the composer-Stop path, then the GLOBAL
    /// `process.stop {}` (session_id OMITTED — ProcessStop.kt: "the backend
    /// call is global"); the outcome lands as a system notice with the
    /// mobile copy, and the tail refresh re-syncs the panel.
    pub(super) async fn op_stop_all(&mut self) {
        self.op_interrupt().await;
        let notice = if self.fixture {
            record_fixture_call(PROCESS_STOP.name, &json!({}));
            core::stop_notice_text(self.canned_stop())
        } else if let Some(ws) = self.ws() {
            let result = ws
                .call_with_options(
                    PROCESS_STOP.name,
                    json!({}),
                    PROCESS_STOP_TIMEOUT,
                    true, // suppressErrorEvent parity
                )
                .await;
            match result {
                Ok(raw) => match serde_json::from_value::<ProcessStopResult>(raw) {
                    // mobile `killed ?: 0`
                    Ok(stop) => core::stop_notice_text(stop.killed.unwrap_or(0)),
                    Err(e) => format!("Could not stop background processes: {e}"),
                },
                Err(e) => format!("Could not stop background processes: {e}"),
            }
        } else {
            "Could not stop background processes: not connected.".to_owned()
        };
        // mobile addSystemMessage parity (desktop persist delta recorded in
        // protocol-notes): one notice per stop.
        self.stop_seq += 1;
        let mut writes = Vec::new();
        self.state.push_notice(
            &mut writes,
            &format!("process-stop-{}", self.stop_seq),
            &notice,
        );
        self.run_writes(writes);
        self.mark_dirty();
        self.op_refresh_processes().await;
    }
}
