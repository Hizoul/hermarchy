//! Approval and clarify answers: answer, batch clarify submit and dismiss, settle legacy prompt replies (card Q9/Q10b; second pass, no behaviour change).

use super::*;

impl EngineTask {
    /// Answer a pending approval. A server-request prompt answers its own
    /// JSON-RPC id (synchronous; a failed send keeps the prompt). A legacy
    /// prompt goes through `approval.respond` and settles asynchronously.
    pub(super) async fn op_answer_approval(&mut self, prompt_id: String, choice: String) {
        let Some(prompt) = self.state.prompt(&prompt_id).cloned() else {
            self.prompt_notice("That approval is no longer pending.");
            return;
        };
        let PromptKind::Approval(approval) = &prompt.kind else {
            return;
        };
        if !approval.choices.iter().any(|offered| offered == &choice) {
            self.prompt_notice(format!("“{choice}” is not offered for this approval."));
            return;
        }
        if let Some(server_id) = prompt.server_request_id.as_deref() {
            let body =
                serde_json::to_value(ApprovalAnswer::choice(&choice)).unwrap_or_else(|_| json!({}));
            if self.respond_server_request(server_id, body) {
                self.state.remove_prompt(&prompt_id);
                self.prompt_notice(approval_record(&choice, approval));
                self.mark_dirty();
            } else {
                self.prompt_notice(
                    "Could not send the approval answer. It stays open; check the connection and try again.",
                );
            }
            return;
        }
        let params = ApprovalRespondParams {
            session_id: self.state.runtime_id.clone(),
            choice: Some(choice.clone()),
            all: Some(false),
            request_id: prompt.request_id.clone(),
        };
        let record = approval_record(&choice, approval);
        if let Ok(params) = serde_json::to_value(params) {
            self.spawn_prompt_reply(prompt_id, APPROVAL_RESPOND.name, params, record);
        }
    }

    /// Answer a pending clarify question with free text (or a choice's text).
    /// Single-question shape only (Q9); a batch answers through submit.
    pub(super) async fn op_answer_clarify(&mut self, prompt_id: String, text: String) {
        let Some(prompt) = self.state.prompt(&prompt_id).cloned() else {
            self.prompt_notice("That question is no longer pending.");
            return;
        };
        let PromptKind::Clarify(clarify) = &prompt.kind else {
            return;
        };
        if clarify.batch {
            self.prompt_notice("Answer each question, then press Submit all.");
            return;
        }
        let question = clarify.questions[0].question.clone();
        let answer = text.trim().to_owned();
        if answer.is_empty() {
            self.prompt_notice("Type an answer before sending.");
            return;
        }
        if let Some(server_id) = prompt.server_request_id.as_deref() {
            let body = ClarifyAnswer::Single(answer.clone()).to_result();
            if self.respond_server_request(server_id, body) {
                self.close_and_remove_prompt(&prompt_id);
                self.prompt_notice(clarify_record(&question, &answer));
                self.mark_dirty();
            } else {
                self.prompt_notice(
                    "Could not send the answer. It stays open; check the connection and try again.",
                );
            }
            return;
        }
        // Canonical owner prompt (`clarify.request` with an execution
        // generation): clarify.respond echoes the fence and nothing else.
        if let Some(params) = self.canonical_clarify_respond_params(&prompt, clarify, &answer) {
            self.spawn_prompt_replies(
                prompt_id,
                vec![("clarify.respond", params)],
                clarify_record(&question, &answer),
            );
            return;
        }
        // Legacy clarify (no server request id): clarify.respond, untyped
        // (LEGACY_RESPOND_METHODS). Field set mirrors mobile respondToClarifyBatch.
        let params = self.legacy_clarify_params(&prompt, &clarify.questions[0].qid, &answer);
        self.spawn_prompt_replies(
            prompt_id,
            vec![("clarify.respond", params)],
            clarify_record(&question, &answer),
        );
    }

    /// Batch clarify (card Q10b): send one reply with the locked answers and
    /// the new draft answers. Refused until every open question has one.
    pub(super) async fn op_clarify_submit(&mut self, prompt_id: String) {
        let Some(prompt) = self.state.prompt(&prompt_id).cloned() else {
            self.prompt_notice("That question is no longer pending.");
            return;
        };
        let PromptKind::Clarify(clarify) = &prompt.kind else {
            return;
        };
        if !clarify.batch {
            self.prompt_notice("Answer the question with its own answer box.");
            return;
        }
        if !clarify.is_complete() {
            self.prompt_notice("Answer every question before submitting.");
            return;
        }
        let answers = clarify.reply_answers();
        let records: Vec<String> = clarify
            .questions
            .iter()
            .filter_map(|q| answers.get(&q.qid).map(|a| clarify_record(&q.question, a)))
            .collect();
        match prompt.server_request_id.as_deref() {
            Some(server_id) if self.canonical_clarify() => {
                // Canonical batch (mobile ChatClarifyDelegate): one
                // `clarify.lock` per open question, then the card settles.
                if !self.clarify_inflight.insert(prompt_id.clone()) {
                    return;
                }
                let mut locks: Vec<(String, Option<String>)> = clarify
                    .questions
                    .iter()
                    .filter(|q| q.lock == ClarifyLock::Open)
                    .filter_map(|q| {
                        answers
                            .get(&q.qid)
                            .map(|a| (q.qid.clone(), Some(a.clone())))
                    })
                    .collect();
                if locks.is_empty() {
                    // Everything is locked already: confirm with the server
                    // rather than infer completion (mobile probe).
                    if let Some(first) = clarify.questions.first() {
                        let locked = match &first.lock {
                            ClarifyLock::Answered(text) => Some(text.clone()),
                            _ => None,
                        };
                        locks.push((first.qid.clone(), locked));
                    }
                }
                self.spawn_clarify_locks(
                    prompt_id,
                    server_id.to_owned(),
                    locks,
                    records.join("\n"),
                );
            }
            Some(server_id) => {
                let body = ClarifyAnswer::Batch(answers).to_result();
                if self.respond_server_request(server_id, body) {
                    self.close_and_remove_prompt(&prompt_id);
                    for record in records {
                        self.prompt_notice(record);
                    }
                    self.mark_dirty();
                } else {
                    self.prompt_notice(
                        "Could not send the answers. They stay open; check the connection and try again.",
                    );
                }
            }
            None => {
                // Legacy batch: one clarify.respond per open question, as
                // mobile respondToClarifyBatch does.
                let mut calls = Vec::new();
                for q in clarify
                    .questions
                    .iter()
                    .filter(|q| q.lock == ClarifyLock::Open)
                {
                    if let Some(answer) = answers.get(&q.qid) {
                        let params = self.legacy_clarify_params(&prompt, &q.qid, answer);
                        calls.push(("clarify.respond", params));
                    }
                }
                self.spawn_prompt_replies(prompt_id, calls, records.join("\n"));
            }
        }
    }

    /// Batch clarify (card Q10b) or single: dismiss with the empty body
    /// (`{}`), mobile `dismissClarify`. A legacy request gets an empty
    /// `clarify.respond` per question instead.
    pub(super) async fn op_clarify_dismiss(&mut self, prompt_id: String) {
        let Some(prompt) = self.state.prompt(&prompt_id).cloned() else {
            self.prompt_notice("That question is no longer pending.");
            return;
        };
        let PromptKind::Clarify(clarify) = &prompt.kind else {
            return;
        };
        const DISMISSED: &str = "Clarify dismissed — no answer sent.";
        match prompt.server_request_id.as_deref() {
            Some(server_id) => {
                if self.respond_server_request(server_id, ClarifyAnswer::Dismiss.to_result()) {
                    self.close_and_remove_prompt(&prompt_id);
                    self.prompt_notice(DISMISSED);
                    self.mark_dirty();
                } else {
                    self.prompt_notice(
                        "Could not send the dismissal. It stays open; check the connection and try again.",
                    );
                }
            }
            None => {
                let calls = clarify
                    .questions
                    .iter()
                    .map(|q| {
                        (
                            "clarify.respond",
                            self.legacy_clarify_params(&prompt, &q.qid, ""),
                        )
                    })
                    .collect();
                self.spawn_prompt_replies(prompt_id, calls, DISMISSED.to_owned());
            }
        }
    }

    /// Settle a legacy reply. Success removes the card and, after an
    /// approval, re-reads the queue for the next parked one (mobile
    /// `respondToApproval` → `replayPendingApproval`). Failure keeps the card.
    pub(super) async fn on_prompt_settled(
        &mut self,
        prompt_id: String,
        record: String,
        error: Option<String>,
    ) {
        // Settled either way: a failed batch may be submitted again.
        self.clarify_inflight.remove(&prompt_id);
        match error {
            None => {
                let was_approval = matches!(
                    self.state.prompt(&prompt_id).map(|p| &p.kind),
                    Some(PromptKind::Approval(_))
                );
                self.close_and_remove_prompt(&prompt_id);
                if !record.is_empty() {
                    self.prompt_notice(record);
                }
                self.mark_dirty();
                let runtime = self.state.runtime_id.clone();
                if was_approval && !runtime.is_empty() {
                    self.replay_pending_prompts(&runtime, &Value::Null).await;
                }
            }
            Some(message) => self.prompt_notice(format!(
                "Could not send the answer ({message}). The prompt stays open."
            )),
        }
    }
}
