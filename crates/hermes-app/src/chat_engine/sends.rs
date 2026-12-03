//! Composer send path: op_send, prompt delivery with parked prompts, steer while streaming and interrupt (second pass, no behaviour change).

use super::*;
use hermes_proto::methods::PROMPT_SUBMIT;

impl EngineTask {
    pub(super) async fn op_send(&mut self, text: String, steer: bool) {
        // Q11: a slash line is a command, never chat text (mobile
        // handleSlashCommand runs before any prompt path).
        if text.trim_start().starts_with('/') {
            self.op_slash(text).await;
            return;
        }
        // Fixture mode has NO wired profile (canned gateway) — the profile
        // guard is for the real path only.
        if !self.fixture && self.profile.is_none() {
            self.state.error = "Connect to a dashboard first (Connect screen).".into();
            self.mark_dirty();
            return;
        }
        if text.trim().is_empty() {
            return;
        }
        // 0.5 s identical-submission suppression (mobile 3440-3443): a
        // double-tap Enter must not double-send (steer path included).
        let now = now_ms();
        if self.last_send_text == text && now.saturating_sub(self.last_send_at) < 500 {
            return;
        }
        self.last_send_text = text.clone();
        self.last_send_at = now;
        // User row first (persist-then-send parity); failed dispatch removes
        // the unconfirmed row again.
        let mut writes = Vec::new();
        let row_id = self.state.append_user_row(&mut writes, &text);
        self.run_writes(writes);
        self.mark_dirty();
        if self.fixture {
            if !steer {
                // The fixture's wire order: the pending model's config.set
                // lands before the prompt is submitted (same as the real path).
                if !self.apply_pending_model("").await {
                    self.remove_live_row(&row_id).await;
                    return;
                }
                record_fixture_call(PROMPT_SUBMIT.name, &json!({ "text": text }));
                // "hold the turn" (chat screenshot --thinking): the canned tool
                // never completes, so the indicator's running state stays on screen.
                if text.contains(FIXTURE_PIPELINE_MARKER) {
                    self.spawn_fixture_sequence(fixture_pipeline_sequence());
                } else {
                    self.spawn_fixture_turn(text.contains(FIXTURE_HOLD_MARKER));
                }
            }
            return;
        }
        if steer && self.state.streaming.is_some() {
            self.send_steer(&text, row_id).await;
        } else {
            self.deliver(text, row_id).await;
        }
    }

    /// Deliver a prompt: create the session when nothing is bound (+ park,
    /// issue #969), re-resume a stale runtime, then submit in FIFO order.
    /// Failed dispatches remove their unconfirmed user row.
    pub(super) async fn deliver(&mut self, text: String, row_id: String) {
        if self.state.runtime_id.is_empty() {
            if self.creating {
                // Park until the in-flight create resolves (#969).
                self.parked.push((row_id, text));
                self.mark_dirty();
                return;
            }
            // Fresh chat: park the prompt while create runs.
            self.parked.push((row_id, text));
            let bound = match self.create_session().await {
                Some((runtime, stored)) => {
                    self.bind_session(&stored, &runtime);
                    Some(runtime)
                }
                None => None,
            };
            // QoL: a model picked in the empty chat lands before the first submit.
            let applied = match &bound {
                Some(runtime) => self.apply_pending_model(runtime).await,
                None => false,
            };
            if !applied {
                for (parked_row, _) in std::mem::take(&mut self.parked) {
                    self.remove_live_row(&parked_row).await;
                }
                return;
            }
            for (row_id, text) in std::mem::take(&mut self.parked) {
                let outcome = self.submit_prompt(&text, row_id.clone()).await;
                self.settle_submit(&row_id, outcome).await;
            }
            return;
        }
        if self.state.runtime_stale {
            // The runtime binding was reclaimed (gateway restart): re-resume
            // the stored session first for a fresh runtime id.
            let stored = self.state.stored_id.clone();
            if !self.resume_flow(stored, self.current_gen()).await {
                self.remove_live_row(&row_id).await;
                return;
            }
        }
        // A pick that did not land yet (its write failed) is retried here,
        // before this prompt goes out on the wrong model.
        let runtime = self.state.runtime_id.clone();
        if !self.apply_pending_model(&runtime).await {
            self.remove_live_row(&row_id).await;
            return;
        }
        let outcome = self.submit_prompt(&text, row_id.clone()).await;
        self.settle_submit(&row_id, outcome).await;
    }

    /// Enter-while-streaming: `session.steer {session_id, text}` — accepted
    /// results are queued|steered (mobile 1936-1937); the turn keeps
    /// streaming. The text was already appended as a (steered) user row.
    pub(super) async fn send_steer(&mut self, text: &str, _row_id: String) {
        let Some(runtime) = self.active_runtime() else {
            self.fail_error("No active session is bound.");
            return;
        };
        let result = self
            .ws()
            .expect("profile checked")
            .call_with_timeout(
                "session.steer",
                serde_json::to_value(SessionCorrectionParams {
                    session_id: runtime,
                    text: text.to_owned(),
                })
                .unwrap_or_else(|_| json!({})),
                SUBMIT_TIMEOUT,
            )
            .await;
        match result {
            Ok(raw) => match serde_json::from_value::<wire::Correction>(raw) {
                Ok(correction)
                    if matches!(correction.status.as_deref(), Some("queued" | "steered")) => {}
                Ok(_) => {
                    self.fail_error("Steering was rejected by the gateway.");
                }
                Err(e) => {
                    self.fail_error(format!("steer decode failed: {e}"));
                }
            },
            Err(e) => {
                self.fail_error(format!("steer failed: {e}"));
            }
        }
        self.mark_dirty();
    }

    pub(super) async fn op_interrupt(&mut self) {
        // Seal the streamed partial FIRST (the interrupt is local, instant):
        // the mobile path keeps the partial as its own finalized row.
        let was_live = self.turn_open();
        let mut writes = Vec::new();
        self.state.seal_streaming(&mut writes);
        self.sending = false;
        if self.fixture {
            // REAL-gateway parity for `session.interrupt`: the model call is
            // CANCELLED — the turn's remaining canned stream events never
            // arrive. Abort the canned turn task and swallow whatever
            // residue is already buffered (until the next submit; the
            // sealed partial is persisted above). The interrupted-close
            // SYSTEM notice rides ONLY a genuinely-open turn — an idle
            // interrupt emits nothing (live-e2e fact). The notice rides the
            // SAME key/display the wire sentinel reduces to
            // (reduce_complete's is_interrupt_sentinel branch applies
            // push_notice(text, text)).
            if let Some(task) = self.fixture_turn.take() {
                task.abort();
            }
            self.fixture_drop = was_live;
            if was_live {
                self.state.reasoning.clear();
                self.state.sealed_orphans.clear();
                self.state.push_notice(
                    &mut writes,
                    "Operation interrupted.",
                    "Operation interrupted.",
                );
            }
            self.run_writes(writes);
            self.mark_dirty();
            return;
        }
        self.run_writes(writes);
        self.mark_dirty();
        if let (Some(runtime), Some(ws)) = (self.active_runtime(), self.ws()) {
            // Result ignored ("interrupted"/"not_interrupted"): the turn-side
            // sentinel → notice flow covers the transcript.
            let _ = ws
                .call_with_timeout(
                    "session.interrupt",
                    serde_json::to_value(SessionInterruptParams {
                        session_id: runtime,
                    })
                    .unwrap_or_else(|_| json!({})),
                    SUBMIT_TIMEOUT,
                )
                .await;
        }
    }
}
