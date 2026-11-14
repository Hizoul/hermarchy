//! Clarify and prompt replies (cards Q9/Q10b, t_aaa23a8e lineage): batch
//! clarify edits, canonical lock/respond and the prompt reply spawns. Moved out
//! of chat_engine.rs (card t_b6967cef); behaviour unchanged.

use super::*;

/// Debug-only frame capture for clarify/approval answers (`HERMES_CLARIFY_TRACE=1`).
/// Logs the frame's id and the shape of its result, never the answer text:
/// the answer's length and the keys only.
pub(super) fn trace_server_reply(server_id: &str, body: &Value) {
    if std::env::var_os("HERMES_CLARIFY_TRACE").is_none() {
        return;
    }
    let shape: Vec<String> = match body.as_object() {
        Some(map) => map
            .iter()
            .map(|(key, value)| match value {
                Value::String(text) => format!("{key}(len={})", text.chars().count()),
                Value::Object(inner) => format!("{key}(keys={})", inner.len()),
                other => format!("{key}({})", other.to_string().len()),
            })
            .collect(),
        None => vec!["<non-object>".to_owned()],
    };
    eprintln!(
        "[clarify-trace] server.respond id={server_id} result={{{}}}",
        shape.join(", ")
    );
}

impl EngineTask {
    /// Batch clarify (card Q10b): pick or unpick one choice of one question.
    /// Locked questions and single-question prompts are left alone.
    pub(super) fn op_clarify_toggle(&mut self, prompt_id: &str, qid: &str, choice: &str) {
        let changed = match self.state.prompts.iter_mut().find(|p| p.id == prompt_id) {
            Some(prompt) => match &mut prompt.kind {
                PromptKind::Clarify(clarify) if clarify.batch => match clarify.item_mut(qid) {
                    Some(item) if item.lock == ClarifyLock::Open => toggle_choice(item, choice),
                    _ => false,
                },
                _ => false,
            },
            None => false,
        };
        if changed {
            self.mark_dirty();
        }
    }

    /// Batch clarify (card Q10b): replace one question's typed text draft.
    pub(super) fn op_clarify_text(&mut self, prompt_id: &str, qid: &str, text: &str) {
        let changed = match self.state.prompts.iter_mut().find(|p| p.id == prompt_id) {
            Some(prompt) => match &mut prompt.kind {
                PromptKind::Clarify(clarify) if clarify.batch => match clarify.item_mut(qid) {
                    Some(item) if item.lock == ClarifyLock::Open => {
                        item.draft.text = text.to_owned();
                        true
                    }
                    _ => false,
                },
                _ => false,
            },
            None => false,
        };
        if changed {
            self.mark_dirty();
        }
    }

    /// The legacy `clarify.respond` params for one question (mobile
    /// `respondToClarifyBatch` field set; the clarify id rides when known).
    pub(super) fn legacy_clarify_params(
        &self,
        prompt: &PendingPrompt,
        qid: &str,
        answer: &str,
    ) -> Value {
        let mut params = json!({
            "session_id": self.state.runtime_id,
            "response": answer,
            "answer": answer,
            "question_id": qid,
        });
        if let Some(request_id) = &prompt.request_id {
            params["clarify_id"] = json!(request_id);
            params["request_id"] = json!(request_id);
        }
        params
    }

    /// Canonical clarify on (mobile `canonicalClarifyBatch` capability).
    /// Fixture mode models the v3.0.1 gateway unless `legacy_clarify` asks
    /// for the old shapes.
    pub(super) fn canonical_clarify(&self) -> bool {
        if self.fixture {
            return !self.cfg.legacy_clarify;
        }
        self.ws().is_some_and(|ws| ws.canonical_clarify_batch())
    }

    /// Session authority (mobile `rpcChannel.sessionAuthority`, from
    /// `gateway.ready`). Fixture mode follows [`Self::canonical_clarify`].
    pub(super) fn session_authority(&self) -> bool {
        if self.fixture {
            return !self.cfg.legacy_clarify;
        }
        self.ws().is_some_and(|ws| ws.session_authority())
    }

    /// Remove a settled prompt and close its gateway ids for good, so a
    /// replay of the same request never re-shows the card (mobile
    /// `markClarifySettled`, #1779).
    pub(super) fn close_and_remove_prompt(&mut self, prompt_id: &str) {
        if let Some(prompt) = self.state.prompt(prompt_id).cloned() {
            for id in [
                prompt.server_request_id.as_deref(),
                prompt.request_id.as_deref(),
            ]
            .into_iter()
            .flatten()
            {
                self.state.close_prompt(id);
            }
        }
        self.state.remove_prompt(prompt_id);
    }

    /// A canonical batch ended on the gateway (`clarify.lock` expired): the
    /// card closes for good and the notice says why.
    pub(super) fn on_clarify_closed(&mut self, prompt_id: String, notice: String) {
        self.clarify_inflight.remove(&prompt_id);
        self.close_and_remove_prompt(&prompt_id);
        self.prompt_notice(notice);
        self.mark_dirty();
    }

    /// The canonical `clarify.respond` params for a single owner prompt
    /// (mobile `canonicalClarifyRespondParams`): exactly
    /// `{session_id, execution_generation, prompt_id, answer}`, because the
    /// owner refuses any other key. None when the prompt is not canonical.
    pub(super) fn canonical_clarify_respond_params(
        &self,
        prompt: &PendingPrompt,
        clarify: &ClarifyPrompt,
        answer: &str,
    ) -> Option<Value> {
        let generation = clarify.execution_generation?;
        let prompt_id = prompt.request_id.as_deref()?;
        Some(json!({
            "session_id": self.state.runtime_id,
            "execution_generation": generation,
            "prompt_id": prompt_id,
            "answer": answer,
        }))
    }

    /// Canonical batch: lock each answer in order on a spawned task, then post
    /// the outcome back through the inbox (success settles the card; an
    /// expired request closes it; anything else keeps it open with a notice).
    pub(super) fn spawn_clarify_locks(
        &self,
        prompt_id: String,
        request_id: String,
        locks: Vec<(String, Option<String>)>,
        record: String,
    ) {
        let inbox = self.inbox_tx.clone();
        if self.fixture {
            for (question_id, answer) in &locks {
                record_fixture_call(
                    CLARIFY_LOCK.name,
                    &lock_params_value(&request_id, question_id, answer.as_deref()),
                );
            }
            let _ = inbox.send(Inbox::Op(ChatOp::PromptSettled {
                prompt_id,
                record,
                error: None,
            }));
            return;
        }
        let Some(ws) = self.ws().cloned() else {
            let _ = inbox.send(Inbox::Op(ChatOp::PromptSettled {
                prompt_id,
                record,
                error: Some("not connected to the gateway".to_owned()),
            }));
            return;
        };
        tokio::spawn(async move {
            let op = match lock_batch(&ws, &request_id, &locks).await {
                Ok(LockOutcome::Settled) => ChatOp::PromptSettled {
                    prompt_id,
                    record,
                    error: None,
                },
                Ok(LockOutcome::Expired) => ChatOp::ClarifyClosed {
                    prompt_id,
                    notice: "Clarify request expired.".to_owned(),
                },
                Ok(LockOutcome::Remaining(rest)) => ChatOp::PromptSettled {
                    prompt_id,
                    record: String::new(),
                    error: Some(format!("questions still remaining: {}", rest.join(", "))),
                },
                Err(message) => ChatOp::PromptSettled {
                    prompt_id,
                    record: String::new(),
                    error: Some(message),
                },
            };
            let _ = inbox.send(Inbox::Op(op));
        });
    }

    /// Legacy prompt replies off the turn loop: one call per entry, in order,
    /// on a cloned WS handle; the first failure stops the rest and is
    /// reported. Posts `PromptSettled` back through the inbox. Fixture mode
    /// records the calls and settles at once.
    pub(super) fn spawn_prompt_replies(
        &self,
        prompt_id: String,
        calls: Vec<(&'static str, Value)>,
        record: String,
    ) {
        let inbox = self.inbox_tx.clone();
        if self.fixture {
            for (method, params) in &calls {
                record_fixture_call(method, params);
            }
            let _ = inbox.send(Inbox::Op(ChatOp::PromptSettled {
                prompt_id,
                record,
                error: None,
            }));
            return;
        }
        let Some(ws) = self.ws().cloned() else {
            let _ = inbox.send(Inbox::Op(ChatOp::PromptSettled {
                prompt_id,
                record,
                error: Some("not connected to the gateway".to_owned()),
            }));
            return;
        };
        tokio::spawn(async move {
            let mut error = None;
            for (method, params) in calls {
                if let Err(e) = ws.call_with_timeout(method, params, SUBMIT_TIMEOUT).await {
                    error = Some(e.to_string());
                    break;
                }
            }
            let _ = inbox.send(Inbox::Op(ChatOp::PromptSettled {
                prompt_id,
                record,
                error,
            }));
        });
    }

    /// Answer a gateway server request and settle the prompt on the ack: the
    /// `Answered` row is recorded only once the same-id result frame has been
    /// written to the socket (`PromptSettled { error: None }`). A failed write
    /// settles with the error, which keeps the prompt open. Fixture mode
    /// records the frame and settles at once.
    pub(super) fn spawn_server_reply(
        &self,
        prompt_id: String,
        server_id: String,
        body: Value,
        record: String,
    ) {
        let inbox = self.inbox_tx.clone();
        trace_server_reply(&server_id, &body);
        if self.fixture {
            record_fixture_call("server.respond", &json!({"id": server_id, "result": body}));
            let _ = inbox.send(Inbox::Op(ChatOp::PromptSettled {
                prompt_id,
                record,
                error: None,
            }));
            return;
        }
        let Some(ws) = self.ws().cloned() else {
            let _ = inbox.send(Inbox::Op(ChatOp::PromptSettled {
                prompt_id,
                record: String::new(),
                error: Some("not connected to the gateway".to_owned()),
            }));
            return;
        };
        tokio::spawn(async move {
            let op = match ws.respond_to_server_request_acked(server_id, body).await {
                Ok(()) => ChatOp::PromptSettled {
                    prompt_id,
                    record,
                    error: None,
                },
                Err(message) => ChatOp::PromptSettled {
                    prompt_id,
                    record: String::new(),
                    error: Some(message),
                },
            };
            let _ = inbox.send(Inbox::Op(op));
        });
    }

    /// Legacy single prompt reply (approvals and single clarify).
    pub(super) fn spawn_prompt_reply(
        &self,
        prompt_id: String,
        method: &'static str,
        params: Value,
        record: String,
    ) {
        self.spawn_prompt_replies(prompt_id, vec![(method, params)], record);
    }
}
