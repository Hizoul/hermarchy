//! Engine event reducer: gateway envelopes and status to EngineState (stream admission, approval/clarify notices, replay trigger, registry reload, inline run writes); strictly serial on the engine task (second pass, no behaviour change).

use super::*;

/// Session filter for clarify server requests (mobile
/// `restoreResumeClarifyRequest`). A request whose `session_id` names another
/// session is dropped. A blank id passes, as for envelopes (`EngineState::accepts`).
/// A replayed request is only compared once the resume has bound a runtime id;
/// before that bind there is nothing to compare against (the replay arrives
/// with the resume result), so it passes. Live requests are always compared.
pub(super) fn clarify_session_admits(runtime_id: &str, params: &Value, replayed: bool) -> bool {
    if replayed && runtime_id.is_empty() {
        return true;
    }
    match params.get("session_id").and_then(Value::as_str) {
        Some(sid) if !sid.is_empty() => sid == runtime_id,
        _ => true,
    }
}

impl EngineTask {
    /// Send a same-id JSON-RPC result to a gateway server request. Fixture
    /// mode records the body on the fixture wire log and succeeds.
    pub(super) fn respond_server_request(&self, id: &str, body: Value) -> bool {
        if self.fixture {
            record_fixture_call("server.respond", &json!({"id": id, "result": body}));
            return true;
        }
        self.ws()
            .is_some_and(|ws| ws.respond_to_server_request(id.to_owned(), body))
    }

    /// A server-request `approval` or `clarify` becomes a pending prompt. A
    /// clarify whose only question the server already locked is answered
    /// straight back (mobile replays locks; there is nothing left to type),
    /// and a batch or undecodable request keeps the unsupported notice.
    pub(super) async fn on_server_request(
        &mut self,
        request_id: String,
        method: String,
        params: &Value,
        replayed: bool,
    ) {
        let prompt = match method.as_str() {
            "approval" => approval_prompt(Some(request_id.clone()), params),
            "clarify" => {
                if !clarify_session_admits(&self.state.runtime_id, params, replayed) {
                    // Another (or stale) session's prompt: no card, no state change.
                    eprintln!("[clarify-trace] dropped clarify {request_id}: session mismatch");
                    return;
                }
                let prompt = clarify_prompt_from_request(request_id.clone(), params);
                if let Some(PromptKind::Clarify(clarify)) = prompt.as_ref().map(|p| &p.kind)
                    && clarify
                        .questions
                        .iter()
                        .all(|q| matches!(q.lock, ClarifyLock::Answered(_)))
                {
                    // Every question is already locked (replay): nothing is
                    // left to type, so the locks are sent straight back.
                    let mut answers = clarify.reply_answers();
                    let body = if clarify.batch {
                        ClarifyAnswer::Batch(answers).to_result()
                    } else {
                        let text = answers.pop_first().map(|(_, text)| text);
                        ClarifyAnswer::Single(text.unwrap_or_default()).to_result()
                    };
                    self.respond_server_request(&request_id, body);
                    self.mark_dirty();
                    return;
                }
                prompt
            }
            _ => None,
        };
        let event = match prompt {
            Some(prompt) => GatewayEvent::PromptRequested {
                prompt: Box::new(prompt),
            },
            None => GatewayEvent::ServerRequestNotice {
                id: request_id,
                method,
            },
        };
        self.apply_gateway_event(None, event).await;
    }

    /// A transcript-free notice for a prompt failure. The key is unique, so
    /// repeated failures each show (the per-turn dedupe is for replays).
    pub(super) fn prompt_notice(&mut self, text: impl Into<String>) {
        let text = text.into();
        let key = format!("prompt-{}", new_row_id());
        let mut writes = Vec::new();
        self.state.push_notice(&mut writes, &key, &text);
        self.run_writes(writes);
        self.mark_dirty();
    }

    pub(super) async fn handle_incoming(&mut self, incoming: WsIncoming) {
        match incoming {
            WsIncoming::Event { envelope, .. } => self.on_envelope(envelope).await,
            WsIncoming::ServerRequest {
                id,
                method,
                params,
                replayed,
            } => {
                self.on_server_request(id.as_str().to_owned(), method, &params, replayed)
                    .await;
            }
            WsIncoming::RpcError { error, .. } => {
                self.state.error = format!("rpc error {}: {}", error.code, error.message);
                self.mark_dirty();
            }
            WsIncoming::RpcResult { .. } | WsIncoming::Unknown { .. } => {}
        }
    }

    pub(super) async fn on_envelope(&mut self, envelope: EventEnvelope) {
        if envelope.event_type.as_deref() == Some("gateway.ready") {
            // Epoch bookkeeping: a CHANGED epoch clears the per-session
            // watermarks (mobile ReplayTracker.updateEpoch) and resyncs.
            if let Some(epoch) = envelope
                .payload
                .as_ref()
                .and_then(|p| p.get("replay_epoch"))
                .and_then(Value::as_str)
                .map(str::to_owned)
                .filter(|e| !e.is_empty())
            {
                let changed = self.state.epoch.is_some() && self.state.epoch != Some(epoch.clone());
                if changed {
                    self.state.seen_seqs.clear();
                    self.schedule_resync("gateway replay epoch changed");
                }
                self.state.epoch = Some(epoch);
                self.mark_dirty();
            }
            // The capabilities tail is the T5 client's own handshake.
            return;
        }
        if !self.state.accepts(envelope.session_id.as_deref()) {
            return;
        }
        let Some(event) = parse_gateway_event(&envelope) else {
            return; // untraced type: recorded MVP subset (ignored)
        };
        let Some(event) = self.admit_stream_event(&envelope, event) else {
            return; // re-sent chunk, or a quarantined turn's delta
        };
        let seq = envelope.seq;
        self.apply_gateway_event(seq, event).await;
    }

    /// Stream dedupe at the application boundary (mobile
    /// `StreamSegmentGate` call site): a re-sent or stale stream frame is
    /// dropped, a trimmed replay keeps only its unseen tail, and a gap
    /// quarantines the turn and resyncs the transcript. Non-stream events
    /// pass unchanged.
    pub(super) fn admit_stream_event(
        &mut self,
        envelope: &EventEnvelope,
        event: GatewayEvent,
    ) -> Option<GatewayEvent> {
        let session = envelope
            .session_id
            .clone()
            .unwrap_or_else(|| self.state.runtime_id.clone());
        let payload = envelope.payload.as_ref();
        match event {
            GatewayEvent::MessageStart => {
                let turn = turn_id_of(payload);
                match self.stream_gate.start(&session, turn.as_deref()) {
                    Admission::Accept(()) => Some(GatewayEvent::MessageStart),
                    Admission::Drop | Admission::Gap { .. } => None,
                }
            }
            GatewayEvent::Token { text } => {
                let stamp = stamp_of(payload);
                match self.stream_gate.token(&session, stamp.as_ref(), &text) {
                    Admission::Accept(tail) if tail.is_empty() && !text.is_empty() => None,
                    Admission::Accept(tail) => Some(GatewayEvent::Token { text: tail }),
                    Admission::Drop => None,
                    Admission::Gap {
                        expected_offset,
                        incoming_offset,
                    } => {
                        self.schedule_resync(&format!(
                            "streamed reply gap (expected offset {expected_offset}, got {incoming_offset})"
                        ));
                        None
                    }
                }
            }
            GatewayEvent::MessageComplete { .. } => {
                if let Some(turn) = turn_id_of(payload) {
                    self.stream_gate.complete(&session, &turn);
                }
                Some(event)
            }
            other => Some(other),
        }
    }

    /// Q10: the desktop notice for a new approval (not a replay or a
    /// same-id upgrade). Clarify prompts do not notify (Q10 scope).
    pub(super) fn approval_notice(&self, event: &GatewayEvent) -> Option<crate::notify::Notice> {
        let GatewayEvent::PromptRequested { prompt } = event else {
            return None;
        };
        let PromptKind::Approval(approval) = &prompt.kind else {
            return None;
        };
        if self.state.has_matching_prompt(prompt) {
            return None;
        }
        Some(crate::notify::Notice::ApprovalNeeded {
            session_key: self.state.stored_id.clone(),
            command: approval.command.clone(),
        })
    }

    /// Card Q10b: a new batch clarify notifies with its question count (a
    /// single question keeps the Q10 rule: no notice). Replays do not.
    pub(super) fn clarify_notice(&self, event: &GatewayEvent) -> Option<crate::notify::Notice> {
        let GatewayEvent::PromptRequested { prompt } = event else {
            return None;
        };
        let PromptKind::Clarify(clarify) = &prompt.kind else {
            return None;
        };
        // A request closed for good (#1779) is a replay, never a new question.
        let closed = [
            prompt.server_request_id.as_deref(),
            prompt.request_id.as_deref(),
        ]
        .into_iter()
        .flatten()
        .any(|id| self.state.is_closed(id));
        if !clarify.batch || closed || self.state.has_matching_prompt(prompt) {
            return None;
        }
        Some(crate::notify::Notice::ClarifyNeeded {
            session_key: self.state.stored_id.clone(),
            count: clarify.questions.len(),
        })
    }

    pub(super) async fn apply_gateway_event(&mut self, seq: Option<i64>, event: GatewayEvent) {
        let background_complete = matches!(event, GatewayEvent::BackgroundComplete);
        // Q8: a finished or failed turn may need a desktop notice (decided
        // by the window-activity gate; read the title before the reducer).
        let notice = if self.fixture {
            None
        } else {
            desktop_notice(&event, &self.state.title, &self.state.stored_id)
        };
        // Q10: a new approval asks for a decision (read before the reducer
        // dedupes it: a replay of a pending card must not notify again).
        let approval_notice = if self.fixture {
            None
        } else {
            self.approval_notice(&event)
                .or_else(|| self.clarify_notice(&event))
        };
        // E4.6: the turn's end re-reads the cumulative usage (the mid-turn
        // pushes are ticks; message.complete is the final tally).
        let turn_complete = matches!(event, GatewayEvent::MessageComplete { .. });
        let writes = core::reduce(&mut self.state, &TimedEvent { seq, event });
        self.run_writes(writes);
        self.mark_dirty();
        if let Some(notice) = notice {
            crate::notify::notify(&notice);
        }
        if let Some(notice) = approval_notice {
            crate::notify::notify(&notice);
        }
        if turn_complete {
            self.request_usage();
        }
        if background_complete {
            // E1.3 event-driven panel trigger: a background job finished →
            // re-list (idempotent; the current session only — the envelope
            // already passed the accepts() filter). No other reaction: the
            // mobile snackbar is deliberately not ported (protocol-notes).
            self.op_refresh_processes().await;
        }
    }

    /// Start the one renewal of this connected episode (card t_30973a07).
    /// Returns false when no renewal applies: no seam, never connected in this
    /// generation (startup auth is the connect screen's job), or already spent.
    pub(super) fn start_renewal(&mut self) -> bool {
        let Some(renewer) = self.renewer.clone() else {
            return false;
        };
        if !self.reauth.connected || self.reauth.spent {
            return false;
        }
        self.reauth.spent = true;
        self.reauth.inflight = true;
        self.state.error.clear();
        self.state.error_auth_stale = false;
        self.gateway_label = "reauthenticating";
        let generation = self.generation;
        let tx = self.inbox_tx.clone();
        tokio::spawn(async move {
            let result = renewer().await;
            // A dropped engine just discards the result.
            let _ = tx.send(Inbox::Renewed { generation, result });
        });
        true
    }

    /// The renewal settled. Success: one reconnect (the client re-acquires the
    /// credential). Failure: the existing auth-expired state and message.
    pub(super) async fn handle_renewed(&mut self, generation: u64, result: Result<(), String>) {
        if generation != self.generation || !self.reauth.inflight {
            return;
        }
        match result {
            Ok(()) => {
                if let Some(ws) = self.ws() {
                    ws.connect();
                }
                self.mark_dirty();
            }
            Err(_) => {
                self.reauth.inflight = false;
                self.handle_status(ConnectionStatus::AuthExpired).await;
            }
        }
    }

    pub(super) async fn handle_status(&mut self, status: ConnectionStatus) {
        // Card t_30973a07: a mid-session auth failure gets ONE silent renewal
        // before the auth-expired state. While it runs, the transitions of the
        // reconnect do not move the indicator off "reauthenticating".
        match status {
            ConnectionStatus::Connected => {
                self.reauth = Reauth {
                    connected: true,
                    spent: false,
                    inflight: false,
                };
            }
            ConnectionStatus::AuthExpired if self.start_renewal() => {
                self.mark_dirty();
                return;
            }
            ConnectionStatus::AuthExpired => self.reauth.inflight = false,
            _ if self.reauth.inflight => {
                self.mark_dirty();
                return;
            }
            _ => {}
        }
        self.gateway_label = match status {
            ConnectionStatus::Disconnected => "disconnected",
            ConnectionStatus::Connecting => "connecting",
            ConnectionStatus::Connected => "connected",
            ConnectionStatus::Reconnecting => "reconnecting",
            ConnectionStatus::AuthExpired => "auth_expired",
        };
        if status == ConnectionStatus::AuthExpired {
            // T4's typed stale message; the connect screen owns re-auth.
            self.state.error = AUTH_STALE_MESSAGE.into();
            self.state.error_auth_stale = true;
        }
        if status == ConnectionStatus::Connected {
            // Q11: the command catalog is fetched per connection (mobile
            // fetches after connect); the menu falls back to the locals until
            // it answers.
            if let Some(ws) = self.ws().cloned() {
                self.fetch_catalog(ws.clone());
                // Q23: the model catalog feeds the picker and the reasoning rule.
                self.fetch_models(ws, false);
            }
            if self.pending_restore {
                // Restart parity: the first connect after activate restores
                // the most recent registry session.
                self.pending_restore = false;
                self.restore_last().await;
            } else {
                // Parked clarify/approval prompts re-attach through the
                // resume reply; the event backfill then runs as before.
                self.reattach_open_requests().await;
                self.trigger_replay().await;
            }
        }
        self.mark_dirty();
    }

    /// Backfill: replay via the SAME reducer; resync on truncation/epoch/
    /// failure. Replayed events are seq-checked against the watermark that
    /// armed the replay.
    pub(super) async fn trigger_replay(&mut self) {
        if self.replay_busy {
            return;
        }
        let runtime = self.state.runtime_id.clone();
        if runtime.is_empty() {
            return;
        }
        let stored = self.state.stored_id.clone();
        let Some(last) = self.state.seen_seqs.get(&stored).copied() else {
            return; // no watermark for the session → nothing to replay
        };
        let ws = self.profile.as_ref().map(|p| p.ws.clone());
        let Some(ws) = ws else {
            return;
        };
        self.replay_busy = true;
        // (last_seen in the params — plain JSON; the T3 typed params carry
        // the same keys, and the tolerant decode lives in wire.)
        let raw = ws
            .call_with_timeout(
                "session.events.since",
                json!({"session_id": runtime, "last_seen": last}),
                REPLAY_TIMEOUT,
            )
            .await;
        self.replay_busy = false;
        match raw {
            Ok(result) => {
                let Ok(decoded) = serde_json::from_value::<wire::EventsSince>(result) else {
                    self.schedule_resync("events replay decode failed");
                    return;
                };
                let epoch_changed = decoded.epoch.as_deref().is_some_and(|fresh| {
                    self.state
                        .epoch
                        .as_deref()
                        .is_some_and(|known| known != fresh)
                });
                if decoded.truncated == Some(true) || epoch_changed {
                    self.schedule_resync("replay buffer could not cover the gap");
                    return;
                }
                for value in decoded.events.unwrap_or_default() {
                    let Ok(envelope) = serde_json::from_value::<EventEnvelope>(value) else {
                        continue;
                    };
                    if !self.state.accepts(envelope.session_id.as_deref()) {
                        continue;
                    }
                    let seq = envelope.seq;
                    if seq.is_some_and(|s| s <= last) {
                        continue; // mobile replay watermark check
                    }
                    if let Some(event) = parse_gateway_event(&envelope)
                        && let Some(event) = self.admit_stream_event(&envelope, event)
                    {
                        let writes = core::reduce(&mut self.state, &TimedEvent { seq, event });
                        self.run_writes(writes);
                    }
                }
                if let Some(latest) = decoded.latest_seq {
                    let entry = self.state.seen_seqs.entry(stored).or_insert(last);
                    if *entry < latest {
                        *entry = latest;
                    }
                }
                self.mark_dirty();
            }
            Err(_) => {
                self.schedule_resync("events replay failed");
            }
        }
    }

    /// Run reducer writes in order, each on the store's owner thread. With
    /// no store (fixture mode) the writes drop — the transcript stays
    /// memory-only; persistence is verified by the engine tests on temp dbs.
    /// Fire-and-forget: the store actor serializes (and spawn_blocking
    /// submissions run in queue order), so a detached handle is safe here.
    #[allow(clippy::let_underscore_future)]
    pub(super) fn run_writes(&mut self, writes: Vec<WriteAction>) {
        let Some(store) = self.store.clone() else {
            return;
        };
        for action in writes {
            let _ = tokio::task::spawn_blocking({
                let store = store.clone();
                move || match action {
                    WriteAction::Persist(message) => store.upsert_message(*message),
                    WriteAction::UpsertSession(record) => store.upsert_session(record),
                    WriteAction::Rekey { id, to_session } => {
                        store.rekey_message(id, to_session).map(|_moved| ())
                    }
                }
            });
        }
    }

    pub(super) async fn remove_live_row(&mut self, id: &str) {
        self.state.rows.retain(|r| r.id != id);
        if let Some(store) = self.store.clone() {
            let oid = id.to_owned();
            let _ =
                tokio::task::spawn_blocking(move || store.delete_unconfirmed_message(oid)).await;
        }
        self.mark_dirty();
    }

    pub(super) fn fail_error(&mut self, message: impl Into<String>) {
        self.state.error = message.into();
        self.mark_dirty();
    }
}

#[cfg(test)]
mod clarify_session_tests {
    use super::clarify_session_admits;
    use serde_json::json;

    #[test]
    fn live_clarify_must_match_the_bound_runtime() {
        let mismatch = json!({"session_id": "other", "questions": []});
        let matching = json!({"session_id": "rt-1", "questions": []});
        assert!(!clarify_session_admits("rt-1", &mismatch, false));
        assert!(clarify_session_admits("rt-1", &matching, false));
        // Live before any bind: a named session has nothing to match.
        assert!(!clarify_session_admits("", &matching, false));
    }

    #[test]
    fn replayed_clarify_is_filtered_only_after_the_bind() {
        let mismatch = json!({"session_id": "stale"});
        assert!(clarify_session_admits("", &mismatch, true));
        assert!(!clarify_session_admits("rt-1", &mismatch, true));
        assert!(clarify_session_admits(
            "rt-1",
            &json!({"session_id": "rt-1"}),
            true
        ));
    }

    #[test]
    fn blank_session_id_passes() {
        assert!(clarify_session_admits(
            "rt-1",
            &json!({"questions": []}),
            false
        ));
        assert!(clarify_session_admits(
            "rt-1",
            &json!({"session_id": ""}),
            true
        ));
    }
}
