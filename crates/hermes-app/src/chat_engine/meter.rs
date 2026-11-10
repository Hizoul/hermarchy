//! Session usage meter: session.usage request for the bound runtime and the non-blocking result apply (E4.6; second pass, no behaviour change).

use super::*;

impl EngineTask {
    /// E4.6: request the cumulative `session.usage` for the bound runtime
    /// session. Non-blocking: the call runs on a spawned task holding a clone
    /// of the WS handle (same socket) and posts its result back through the
    /// inbox, so the turn loop never waits on it. Failures are suppressed from
    /// the shared RPC error banner and land only in the meter.
    pub(super) fn request_usage(&self) {
        let Some(runtime_id) = self.active_runtime() else {
            return;
        };
        let inbox = self.inbox_tx.clone();
        if self.fixture {
            let usage = Some(Box::new(fixture_usage()));
            let _ = inbox.send(Inbox::Op(ChatOp::UsageFetched { runtime_id, usage }));
            return;
        }
        let Some(ws) = self.ws().cloned() else {
            return;
        };
        let params = serde_json::to_value(SessionUsageParams {
            session_id: runtime_id.clone(),
            profile: None,
        })
        .unwrap_or_else(|_| json!({}));
        tokio::spawn(async move {
            let usage = ws
                .call_with_options(SESSION_USAGE.name, params, USAGE_CALL_TIMEOUT, true)
                .await
                .ok()
                .and_then(|raw| serde_json::from_value::<SessionUsageResult>(raw).ok())
                .map(Box::new);
            let _ = inbox.send(Inbox::Op(ChatOp::UsageFetched { runtime_id, usage }));
        });
    }

    /// Apply a `session.usage` request result. A result for a binding that
    /// has since changed (session switch / runtime re-resume) is dropped.
    /// Failure keeps the last merged values and flags the meter only.
    pub(super) fn on_usage_fetched(
        &mut self,
        runtime_id: String,
        usage: Option<Box<SessionUsageResult>>,
    ) {
        if runtime_id != self.state.runtime_id {
            return;
        }
        match usage {
            Some(usage) => self.state.apply_usage(*usage),
            None => self.state.usage_unavailable = true,
        }
        self.mark_dirty();
    }
}
