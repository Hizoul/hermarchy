//! Submit and lock outcomes: prompt.submit classification, refusal/owner-unconfirmed copy, clarify.lock batches, failed-dispatch row settling (second pass, no behaviour change).

use super::*;

/// Error-surface text for the another-window refusal. The snapshot keys the
/// "New conversation" action on this exact text.
pub(super) const NOT_OWNED_ERROR_TEXT: &str = "This chat is open in another window, so this message was not sent. \
     Start a new conversation to continue; the text stays in the transcript to copy.";

pub(super) const OWNER_UNCONFIRMED_ERROR_TEXT: &str = "Delivery not confirmed: the chat owner did not answer in time, \
     so this message may already be queued. Check the transcript before sending it again.";

/// Gateway refusal codes (mobile `ChatViewModel`: 4000..=4999 are refusals).
pub(super) const REFUSAL_CODE_MIN: i64 = 4000;

pub(super) const REFUSAL_CODE_MAX: i64 = 4999;

/// Refusal reasons in `error.data.reason` (mobile `ChatSendStore.kt`).
pub(super) const REASON_SESSION_NOT_OWNED: &str = "SESSION_NOT_OWNED";

pub(super) const REASON_OWNER_UNCONFIRMED: &str = "SESSION_OWNER_UNCONFIRMED";

/// Outcome of one `prompt.submit` attempt, settled onto its user row.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum SubmitOutcome {
    Accepted,
    /// Not delivered; the row is removed (the pre-existing behaviour).
    Failed,
    /// Refused because another window owns the chat: not sent.
    Refused,
    /// The owner did not confirm: may already be queued.
    Uncertain,
}

/// The string `error.data.reason` of a gateway refusal (code 4000..=4999).
/// Only a string-valued reason is part of the contract (mobile
/// `refusalReasonOf`).
pub(super) fn refusal_reason(err: &RpcCallError) -> Option<&str> {
    match err {
        RpcCallError::Rpc(e) if (REFUSAL_CODE_MIN..=REFUSAL_CODE_MAX).contains(&e.code) => {
            e.data.as_ref()?.get("reason")?.as_str()
        }
        _ => None,
    }
}

/// Map a failed `prompt.submit` to its outcome. Timeouts, transport errors
/// and other refusals keep the old remove-row behaviour.
pub(super) fn classify_submit_error(err: &RpcCallError) -> SubmitOutcome {
    match refusal_reason(err) {
        Some(REASON_SESSION_NOT_OWNED) => SubmitOutcome::Refused,
        Some(REASON_OWNER_UNCONFIRMED) => SubmitOutcome::Uncertain,
        _ => SubmitOutcome::Failed,
    }
}

pub(super) fn submit_error_text(outcome: SubmitOutcome, err: &RpcCallError) -> String {
    match outcome {
        SubmitOutcome::Refused => NOT_OWNED_ERROR_TEXT.to_owned(),
        SubmitOutcome::Uncertain => OWNER_UNCONFIRMED_ERROR_TEXT.to_owned(),
        SubmitOutcome::Accepted | SubmitOutcome::Failed => format!("prompt submit failed: {err}"),
    }
}

/// The canned process registry (fixture mode): two running rows (one
/// `session_scoped` — the possibly-forgotten cue) + one pre-exited row.
/// Deterministic: the smoke + engine tests assert the exact derived shapes.
/// `clarify.lock` params as the wire carries them (`answer` omitted when unset).
pub(super) fn lock_params_value(
    request_id: &str,
    question_id: &str,
    answer: Option<&str>,
) -> Value {
    let params = ClarifyLockParams {
        request_id: request_id.to_owned(),
        question_id: question_id.to_owned(),
        answer: answer.map(str::to_owned),
        profile: None,
    };
    serde_json::to_value(params).unwrap_or(Value::Null)
}

/// How a canonical batch's lock sequence ended.
#[derive(Debug, PartialEq, Eq)]
pub(super) enum LockOutcome {
    /// Every lock accepted and the gateway reports nothing remaining.
    Settled,
    /// The request ended on the gateway while the locks ran.
    Expired,
    /// The gateway still lists these questions as unanswered.
    Remaining(Vec<String>),
}

/// Send `clarify.lock` for each question in order (mobile
/// `ChatClarifyDelegate`): `expired` stops the sequence at once; the last
/// `ok` decides whether anything remains.
pub(super) async fn lock_batch(
    ws: &WsClient,
    request_id: &str,
    locks: &[(String, Option<String>)],
) -> Result<LockOutcome, String> {
    let mut remaining: Option<Vec<String>> = None;
    for (question_id, answer) in locks {
        let params = lock_params_value(request_id, question_id, answer.as_deref());
        let raw = ws
            .call_with_timeout(CLARIFY_LOCK.name, params, SUBMIT_TIMEOUT)
            .await
            .map_err(|e| e.to_string())?;
        let result: ClarifyLockResult =
            serde_json::from_value(raw).map_err(|e| format!("clarify.lock decode failed: {e}"))?;
        match result.status.as_str() {
            "ok" => remaining = result.remaining,
            "expired" => return Ok(LockOutcome::Expired),
            other => return Err(format!("unexpected clarify.lock status: {other}")),
        }
    }
    Ok(match remaining {
        Some(rest) if !rest.is_empty() => LockOutcome::Remaining(rest),
        _ => LockOutcome::Settled,
    })
}

impl EngineTask {
    /// prompt.submit (30 s): ok → user-row binding; failure → classified by
    /// [`classify_submit_error`] and settled by the caller via
    /// [`ChatEngine::settle_submit`].
    pub(super) async fn submit_prompt(&mut self, text: &str, row_id: String) -> SubmitOutcome {
        let Some(runtime) = self.active_runtime() else {
            self.fail_error("No active session is bound.");
            return SubmitOutcome::Failed;
        };
        self.sending = true;
        self.mark_dirty();
        let mut params = json!({"session_id": runtime, "text": text});
        // Canonical batch clarify is opted into only on a session-authority
        // gateway that advertised it (mobile `WsTransport.sendMessage`, #1769).
        if self.canonical_clarify() && self.session_authority() {
            params["clarify_batch"] = json!(true);
        }
        let result = self
            .ws()
            .expect("profile checked")
            .call_with_timeout("prompt.submit", params, SUBMIT_TIMEOUT)
            .await;
        self.sending = false;
        match result {
            Ok(raw) => match serde_json::from_value::<wire::SubmittedPrompt>(raw) {
                Ok(submitted) => {
                    if let Some(row_key) = submitted.user_row_id {
                        self.bind_user_row(row_id, row_key).await;
                    }
                    SubmitOutcome::Accepted
                }
                Err(e) => {
                    self.fail_error(format!("prompt.submit decode failed: {e}"));
                    SubmitOutcome::Failed
                }
            },
            Err(e) => {
                let outcome = classify_submit_error(&e);
                self.fail_error(submit_error_text(outcome, &e));
                outcome
            }
        }
    }

    /// Apply a failed dispatch to its unconfirmed user row (mobile
    /// `markPendingSend` + `removeUnconfirmedBubble`, minimal form):
    /// - `Failed`: the row is removed, as before.
    /// - `Refused`: not sent. The row stays marked `rejected` for this view
    ///   (its text stays copyable); the unconfirmed store row is dropped.
    /// - `Uncertain`: may already be queued. The row stays marked `uncertain`
    ///   and the store row is kept.
    pub(super) async fn settle_submit(&mut self, row_id: &str, outcome: SubmitOutcome) {
        match outcome {
            SubmitOutcome::Accepted | SubmitOutcome::Uncertain => {
                if outcome == SubmitOutcome::Uncertain {
                    self.set_row_status(row_id, core::STATUS_UNCERTAIN);
                }
            }
            SubmitOutcome::Failed => self.remove_live_row(row_id).await,
            SubmitOutcome::Refused => {
                self.set_row_status(row_id, core::STATUS_REJECTED);
                self.drop_unconfirmed_store_row(row_id).await;
            }
        }
    }

    pub(super) fn set_row_status(&mut self, id: &str, status: &'static str) {
        if let Some(row) = self.state.rows.iter_mut().find(|r| r.id == id) {
            row.status = status;
        }
        self.mark_dirty();
    }

    pub(super) async fn drop_unconfirmed_store_row(&self, id: &str) {
        if let Some(store) = self.store.clone() {
            let oid = id.to_owned();
            let _ =
                tokio::task::spawn_blocking(move || store.delete_unconfirmed_message(oid)).await;
        }
    }
}
