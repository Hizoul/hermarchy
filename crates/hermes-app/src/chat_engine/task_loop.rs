//! Engine task loop: the inbox run loop, per-message snapshot flush, op dispatch table and the send-gate predicates. Moved out of chat_engine.rs (second pass, no behaviour change).

use super::*;

impl EngineTask {
    pub(super) fn ws(&self) -> Option<&WsClient> {
        self.profile.as_ref().map(|p| &p.ws)
    }

    pub(super) fn active_runtime(&self) -> Option<String> {
        let runtime = &self.state.runtime_id;
        (!runtime.is_empty()).then(|| runtime.clone())
    }

    /// The newest session switch (see `ChatEngine::switch_gen`).
    pub(super) fn current_gen(&self) -> u64 {
        self.switch_gen.load(std::sync::atomic::Ordering::SeqCst)
    }

    /// A chat turn is genuinely open (the `turning` predicate — one source
    /// for the snapshot and the interrupt-sentinel guard).
    pub(super) fn turn_open(&self) -> bool {
        self.state.streaming.is_some() || self.sending || !self.parked.is_empty()
    }

    /// The inbox loop: strictly serial reduction, one snapshot per message.
    pub(super) async fn run(mut self) {
        // Fixture events ride the same inbox as everything else (a small
        // forwarder drains the canned-gateway channel); the reducer keeps
        // running strictly serially.
        if let Some(mut fixture_rx) = self.fixture_rx.take() {
            let inbox_tx = self.inbox_tx.clone();
            tokio::spawn(async move {
                while let Some(event) = fixture_rx.recv().await {
                    if inbox_tx.send(Inbox::Fixture(event)).is_err() {
                        break; // the engine task dropped
                    }
                }
            });
        }
        while let Some(msg) = self.inbox.recv().await {
            // A live interrupt closes the turn through the gateway's
            // turn-end sentinel; the queue waits for that event (fixture
            // mode has no sentinel, so it dispatches straight away).
            let mut pump = true;
            match msg {
                Inbox::Op(op) => {
                    pump = self.fixture || !matches!(op, ChatOp::Interrupt);
                    self.handle_op(op).await;
                }
                Inbox::Incoming {
                    generation,
                    incoming,
                } => {
                    if generation == self.generation {
                        self.handle_incoming(incoming).await;
                    }
                }
                Inbox::Status { generation, status } => {
                    if generation == self.generation {
                        self.handle_status(status).await;
                    }
                }
                Inbox::Lagged { generation } => {
                    if generation == self.generation {
                        self.schedule_resync("chat event stream overflowed");
                    }
                }
                Inbox::Renewed { generation, result } => {
                    self.handle_renewed(generation, result).await;
                }
                Inbox::Fixture(event) => {
                    // Canned events belong to fixture mode only (the
                    // fixture_event seed seam must never reach a live
                    // session through a real gateway) — and once a turn was
                    // interrupted the remaining canned residue is dropped:
                    // real-gateway parity, `session.interrupt` cancels the
                    // model call so nothing further streams for that turn.
                    if self.fixture && !self.fixture_drop {
                        self.apply_gateway_event(None, event).await;
                    }
                }
            }
            if pump {
                self.pump_queue().await;
            }
            self.flush();
        }
        // The engine handle dropped; no snapshot consumer left.
    }

    pub(super) fn can_submit(&self) -> bool {
        // Fixture mode IS usable (canned gateway; no profile is wired).
        self.fixture || (self.profile.is_some() && self.gateway_label == "connected")
    }

    pub(super) fn schedule_resync(&mut self, reason: &str) {
        self.state.error = format!("Transcript resync required: {reason}");
        let stored = self.state.stored_id.clone();
        if !stored.is_empty() {
            let generation = self.current_gen();
            let _ = self.inbox_tx.send(Inbox::Op(ChatOp::ResumeSession {
                session_id: stored,
                generation,
            }));
        }
        self.mark_dirty();
    }

    pub(super) async fn handle_op(&mut self, op: ChatOp) {
        match op {
            ChatOp::Activate { profile_id } => self.activate(profile_id).await,
            ChatOp::Send { text, steer } => self.op_send(text, steer).await,
            ChatOp::Queue { text } => self.op_queue(text).await,
            ChatOp::Interrupt => self.op_interrupt().await,
            ChatOp::NewSession => self.reset_for_new_session(),
            ChatOp::ResumeSession {
                session_id,
                generation,
            } => {
                // A newer switch was clicked while this one waited in the
                // inbox: its history must never load (the newer one owns
                // the transcript).
                if generation != self.current_gen() {
                    return;
                }
                // Same drop-on-switch rule (the switch intent, before the
                // flow — mobile's poll refreshes into the new session but
                // the desktop has no cadence).
                self.processes.clear();
                let _ = self.resume_flow(session_id, generation).await;
                self.mark_dirty();
            }
            ChatOp::ReloadSessions => self.reload_registry().await,
            ChatOp::StartFixture => self.start_fixture(),
            ChatOp::RefreshProcesses => self.op_refresh_processes().await,
            ChatOp::KillProcess { process_id } => self.op_kill_process(process_id).await,
            ChatOp::StopAllProcesses => self.op_stop_all().await,
            ChatOp::UsageFetched { runtime_id, usage } => self.on_usage_fetched(runtime_id, usage),
            ChatOp::ExportSession => self.request_export(),
            ChatOp::ExportFetched { result } => self.on_export_fetched(result),
            ChatOp::AnswerApproval { prompt_id, choice } => {
                self.op_answer_approval(prompt_id, choice).await
            }
            ChatOp::AnswerClarify { prompt_id, text } => {
                self.op_answer_clarify(prompt_id, text).await
            }
            ChatOp::PromptSettled {
                prompt_id,
                record,
                error,
            } => self.on_prompt_settled(prompt_id, record, error).await,
            ChatOp::ClarifyClosed { prompt_id, notice } => {
                self.on_clarify_closed(prompt_id, notice)
            }
            ChatOp::ClarifyToggle {
                prompt_id,
                qid,
                choice,
            } => self.op_clarify_toggle(&prompt_id, &qid, &choice),
            ChatOp::ClarifyText {
                prompt_id,
                qid,
                text,
            } => self.op_clarify_text(&prompt_id, &qid, &text),
            ChatOp::ClarifySubmit { prompt_id } => self.op_clarify_submit(prompt_id).await,
            ChatOp::ClarifyDismiss { prompt_id } => self.op_clarify_dismiss(prompt_id).await,
            ChatOp::FixturePrompts => self.emit_fixture_prompts().await,
            ChatOp::FixtureStatus(status) => {
                if self.fixture {
                    self.handle_status(status).await;
                }
            }
            ChatOp::FixtureAuthStale => self.emit_fixture_auth_stale(),
            ChatOp::SetSessionModel {
                spec,
                label,
                notify,
            } => self.op_set_session_model(spec, label, notify),
            ChatOp::SessionModelSet {
                runtime_id,
                label,
                notify,
                result,
            } => self.on_session_model_set(runtime_id, label, notify, result),
            ChatOp::SetReasoning {
                value,
                scope,
                enforce,
                notify,
            } => self.op_set_reasoning(value, scope, enforce, notify),
            ChatOp::ReasoningSet {
                runtime_id,
                value,
                notify,
                result,
            } => self.on_reasoning_set(runtime_id, value, notify, result),
            ChatOp::ReasoningRead {
                runtime_id,
                notify,
                result,
            } => self.on_reasoning_read(runtime_id, notify, result),
            ChatOp::RefreshModels => self.refresh_models(),
            ChatOp::ModelsLoaded => self.mark_dirty(),
        }
    }
}
