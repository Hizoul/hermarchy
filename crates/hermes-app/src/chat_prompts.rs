//! Pending gateway prompts (card Q9, moved out of `chat.rs` by card Q10).
//!
//! Approvals and clarify questions the gateway parks until the user answers
//! (mobile `ApprovalInfo` / `ClarifyUi`; protocol-notes § Approvals + clarify).
//! The model, the mobile dedupe rules and the presentation helpers live here;
//! the engine (`chat_engine.rs`) answers them and the bridge exposes them.
//! Pure logic: no Qt, no sockets.

use hermes_proto::params::{ApprovalRequestParams, ClarifyQuestion, ClarifyRequestParams};
use serde_json::Value;

use crate::chat::{EngineState, new_row_id, payload_str};

// ── Pending prompts (card Q9: approvals + clarify) ──────────────────────────

/// A gateway prompt waiting for the user (mobile `ApprovalInfo` / `ClarifyUi`;
/// protocol-notes § Approvals + clarify). `id` is the local key the bridge
/// answers by. The gateway ids are the dedupe keys: an incoming prompt matches
/// an existing one when `server_request_id` OR `request_id` matches.
#[derive(Debug, Clone, PartialEq)]
pub struct PendingPrompt {
    pub id: String,
    pub server_request_id: Option<String>,
    pub request_id: Option<String>,
    pub kind: PromptKind,
}

#[derive(Debug, Clone, PartialEq)]
pub enum PromptKind {
    Approval(ApprovalPrompt),
    Clarify(ClarifyPrompt),
}

/// A dangerous command awaiting a decision.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ApprovalPrompt {
    /// The redacted command (empty when the gateway omitted it).
    pub command: String,
    /// Display text: the description, else the command, else a fixed label.
    pub description: String,
    /// Offered choices in display order (`once | session | always | deny`).
    pub choices: Vec<String>,
    /// `always` is among the choices.
    pub allow_permanent: bool,
    pub smart_denied: bool,
}

/// A clarify request awaiting answers (mobile `ClarifyUi`). One question is
/// the single shape (`{answer}` reply, Q9); more than one is a batch
/// (`{answers: {qid: text}}` reply, card Q10b).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClarifyPrompt {
    pub questions: Vec<ClarifyItem>,
    /// True for a multi-question request.
    pub batch: bool,
    /// The canonical owner fence (`clarify.request.execution_generation`).
    /// Set means `clarify.respond` must echo it (mobile `ClarifyUi`).
    pub execution_generation: Option<i64>,
}

/// One question of a clarify request (mobile `ClarifyQuestionUi`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClarifyItem {
    /// The question's qid (the legacy `clarify.respond` `question_id`).
    pub qid: String,
    pub question: String,
    pub choices: Vec<String>,
    /// Several choices may be picked (toggles) instead of one (radio-like).
    pub multi_select: bool,
    /// Always true: the wire carries no free-text flag and mobile lets the
    /// user type an answer for every unlocked question (protocol-notes).
    pub allow_free_text: bool,
    /// Set by a server replay: a locked answer is read-only.
    pub lock: ClarifyLock,
    /// The user's unsent answer to this question (engine-owned draft).
    pub draft: ClarifyDraft,
}

/// Whether the server already settled a question (replay `answers`).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum ClarifyLock {
    #[default]
    Open,
    /// Locked with an answer (`answers.qid` is a string).
    Answered(String),
    /// Locked as skipped (`answers.qid` is null): never re-sent.
    Skipped,
}

/// The unsent answer for one question: picked choices plus typed text.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ClarifyDraft {
    pub selected: Vec<String>,
    pub text: String,
}

impl ClarifyPrompt {
    /// Questions the user still has to answer (not locked).
    pub fn open_count(&self) -> usize {
        self.questions
            .iter()
            .filter(|q| q.lock == ClarifyLock::Open)
            .count()
    }

    /// Questions settled by a lock or a draft answer ("2 of 3 answered").
    pub fn answered_count(&self) -> usize {
        self.questions
            .iter()
            .filter(|q| q.lock != ClarifyLock::Open || draft_answer(q).is_some())
            .count()
    }

    /// Every open question has a draft answer: the batch may be submitted.
    pub fn is_complete(&self) -> bool {
        self.questions
            .iter()
            .all(|q| q.lock != ClarifyLock::Open || draft_answer(q).is_some())
    }

    /// The `answers` map of the batch reply: locked answers plus the new
    /// draft answers. Skipped questions are left out.
    pub fn reply_answers(&self) -> std::collections::BTreeMap<String, String> {
        self.questions
            .iter()
            .filter_map(|q| match &q.lock {
                ClarifyLock::Answered(text) => Some((q.qid.clone(), text.clone())),
                ClarifyLock::Skipped => None,
                ClarifyLock::Open => draft_answer(q).map(|text| (q.qid.clone(), text)),
            })
            .collect()
    }

    /// The question with this qid, if any.
    pub fn item_mut(&mut self, qid: &str) -> Option<&mut ClarifyItem> {
        self.questions.iter_mut().find(|q| q.qid == qid)
    }
}

/// The answer text a draft produces (mobile `ClarifyBubble` /
/// `ChatClarifyDelegate`): the picked choices in PICK order, then the typed
/// text, joined with ", ". None when nothing is picked or typed.
pub fn draft_answer(item: &ClarifyItem) -> Option<String> {
    let mut parts: Vec<String> = item.draft.selected.clone();
    let typed = item.draft.text.trim();
    if !typed.is_empty() {
        parts.push(typed.to_owned());
    }
    (!parts.is_empty()).then(|| parts.join(", "))
}

/// Pick or unpick a choice in a draft. A multi-select question toggles the
/// choice; a single-select question holds at most one (picking the held
/// choice again clears it). False when the question does not offer it.
pub fn toggle_choice(item: &mut ClarifyItem, choice: &str) -> bool {
    if !item.choices.iter().any(|offered| offered == choice) {
        return false;
    }
    let picked = item.draft.selected.iter().any(|c| c == choice);
    if item.multi_select {
        if picked {
            item.draft.selected.retain(|c| c != choice);
        } else {
            item.draft.selected.push(choice.to_owned());
        }
    } else if picked {
        item.draft.selected.clear();
    } else {
        item.draft.selected = vec![choice.to_owned()];
    }
    true
}

/// What [`EngineState::upsert_prompt`] did with an incoming prompt.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PromptOutcome {
    Added,
    /// An existing legacy card gained its server request id.
    Upgraded,
    /// Same prompt again (replay / duplicate push): nothing changed.
    Duplicate,
}

/// Mobile default choices (`EventParser.kt` approval branch, identical in
/// `ChatApprovalsDelegate.kt` `parseApprovalMap`): smart-denied → once/deny;
/// otherwise once, then session unless `allow_session == false`, then always
/// unless `allow_permanent == false`, then deny.
pub fn default_approval_choices(
    smart_denied: bool,
    allow_permanent: Option<bool>,
    allow_session: Option<bool>,
) -> Vec<String> {
    if smart_denied {
        return vec!["once".to_owned(), "deny".to_owned()];
    }
    let mut out = vec!["once".to_owned()];
    if allow_session != Some(false) {
        out.push("session".to_owned());
        if allow_permanent != Some(false) {
            out.push("always".to_owned());
        }
    }
    out.push("deny".to_owned());
    out
}

/// Button label for an approval choice (card Q10 copy). The wire value stays
/// the choice itself; this is display text only.
pub fn choice_label(choice: &str) -> String {
    match choice {
        "once" => "Allow once".to_owned(),
        "session" => "Allow for session".to_owned(),
        "always" => "Always allow".to_owned(),
        "deny" => "Deny".to_owned(),
        other => other.to_owned(),
    }
}

/// The hint shown under a smart-denied approval (only once/deny are offered).
pub const SMART_DENIED_HINT: &str =
    "The gateway's smart approval flagged this command, so only one-time allow or deny is offered.";

/// The one-line transcript record an answered approval leaves behind
/// (card Q10: "Approved once: <command>"). A command the gateway omitted is
/// named by its description.
pub fn approval_record(choice: &str, approval: &ApprovalPrompt) -> String {
    let what = if approval.command.is_empty() {
        approval.description.as_str()
    } else {
        approval.command.as_str()
    };
    match choice {
        "once" => format!("Approved once: {what}"),
        "session" => format!("Approved for session: {what}"),
        "always" => format!("Always approved: {what}"),
        "deny" => format!("Denied: {what}"),
        other => format!("{other}: {what}"),
    }
}

/// The transcript record an answered clarify leaves behind.
pub fn clarify_record(question: &str, answer: &str) -> String {
    format!("Answered “{question}”: {answer}")
}

/// Local key for a new prompt: the server request id, else the gateway
/// request id, else a fresh row id.
fn prompt_local_id(server_request_id: Option<&str>, request_id: Option<&str>) -> String {
    server_request_id
        .or(request_id)
        .map(str::to_owned)
        .unwrap_or_else(new_row_id)
}

/// Build an approval prompt from an approval payload: the push
/// `approval.request` (`server_request_id` None) or the server request
/// `approval` (its id). Both carry the contract's `ApprovalRequestParams`.
/// Returns None when the payload does not decode.
pub fn approval_prompt(
    server_request_id: Option<String>,
    payload: &Value,
) -> Option<PendingPrompt> {
    let params: ApprovalRequestParams = serde_json::from_value(payload.clone()).ok()?;
    let smart_denied = params.smart_denied == Some(true);
    // An empty `choices` cannot be answered, so it falls back to the defaults.
    let choices = params.choices.filter(|c| !c.is_empty()).unwrap_or_else(|| {
        default_approval_choices(smart_denied, params.allow_permanent, params.allow_session)
    });
    let command = params.command.unwrap_or_default();
    let description = params
        .description
        .filter(|d| !d.trim().is_empty())
        .unwrap_or_else(|| {
            if command.is_empty() {
                "Unknown command".to_owned()
            } else {
                command.clone()
            }
        });
    let id = prompt_local_id(server_request_id.as_deref(), params.request_id.as_deref());
    Some(PendingPrompt {
        id,
        server_request_id,
        request_id: params.request_id,
        kind: PromptKind::Approval(ApprovalPrompt {
            command,
            description,
            allow_permanent: choices.iter().any(|c| c == "always"),
            choices,
            smart_denied,
        }),
    })
}

/// Build a clarify prompt from its questions. `locks` is the replay's
/// `answers` map (a null value = skipped). A single question ignores a skip
/// lock: it has no batch to submit around it, so it stays answerable.
/// None when there are no questions.
pub fn clarify_prompt(
    server_request_id: Option<String>,
    request_id: Option<String>,
    questions: &[ClarifyQuestion],
    locks: Option<&std::collections::BTreeMap<String, Option<String>>>,
) -> Option<PendingPrompt> {
    if questions.is_empty() {
        return None;
    }
    let batch = questions.len() > 1;
    let items = questions
        .iter()
        .map(|question| {
            let lock = match locks.and_then(|l| l.get(&question.qid)) {
                Some(Some(text)) => ClarifyLock::Answered(text.clone()),
                Some(None) if batch => ClarifyLock::Skipped,
                _ => ClarifyLock::Open,
            };
            ClarifyItem {
                qid: question.qid.clone(),
                question: question.question.clone(),
                choices: question.choices.clone().unwrap_or_default(),
                multi_select: question.multi_select,
                allow_free_text: true,
                lock,
                draft: ClarifyDraft::default(),
            }
        })
        .collect();
    let id = prompt_local_id(server_request_id.as_deref(), request_id.as_deref());
    Some(PendingPrompt {
        id,
        server_request_id,
        request_id,
        kind: PromptKind::Clarify(ClarifyPrompt {
            questions: items,
            batch,
            execution_generation: None,
        }),
    })
}

/// The questions of a push `clarify.request`: the `questions` array, or the
/// legacy single `question|text` + `choices|options` + `qid|question_id`
/// (mobile `EventParser.kt` `clarify.request`).
pub fn clarify_questions_from_push(payload: &Value) -> Vec<ClarifyQuestion> {
    if let Some(items) = payload.get("questions").and_then(Value::as_array)
        && !items.is_empty()
    {
        return items
            .iter()
            .filter_map(|item| serde_json::from_value::<ClarifyQuestion>(item.clone()).ok())
            .collect();
    }
    let Some(question) =
        payload_str(Some(payload), "question").or_else(|| payload_str(Some(payload), "text"))
    else {
        return Vec::new();
    };
    let choices = payload
        .get("choices")
        .or_else(|| payload.get("options"))
        .and_then(Value::as_array)
        .map(|items| {
            items
                .iter()
                .filter_map(|c| c.as_str().map(str::to_owned))
                .collect::<Vec<_>>()
        });
    vec![ClarifyQuestion {
        qid: payload_str(Some(payload), "qid")
            .or_else(|| payload_str(Some(payload), "question_id"))
            .unwrap_or_else(|| "q0".to_owned()),
        question,
        choices,
        multi_select: payload
            .get("multi_select")
            .and_then(Value::as_bool)
            .unwrap_or(false),
    }]
}

/// Build a clarify prompt from the server request `clarify` params.
pub fn clarify_prompt_from_request(
    server_request_id: String,
    payload: &Value,
) -> Option<PendingPrompt> {
    let params: ClarifyRequestParams = serde_json::from_value(payload.clone()).ok()?;
    let request_id = payload_str(Some(payload), "clarify_id")
        .or_else(|| payload_str(Some(payload), "request_id"))
        .or_else(|| payload_str(Some(payload), "prompt_id"));
    clarify_prompt(
        Some(server_request_id),
        request_id,
        &params.questions,
        params.answers.as_ref(),
    )
}

fn merge_prompt_kind(old: &PromptKind, mut incoming: PromptKind) -> PromptKind {
    // An upgrade keeps the legacy command when the server frame omits it.
    if let (PromptKind::Approval(old), PromptKind::Approval(new)) = (old, &mut incoming)
        && new.command.is_empty()
    {
        new.command = old.command.clone();
    }
    // A replay keeps the user's unsent drafts; the server's locks win.
    if let (PromptKind::Clarify(old), PromptKind::Clarify(new)) = (old, &mut incoming) {
        for item in &mut new.questions {
            if item.lock != ClarifyLock::Open {
                continue;
            }
            if let Some(prev) = old.questions.iter().find(|q| q.qid == item.qid) {
                item.draft = prev.draft.clone();
            }
        }
    }
    incoming
}

impl PendingPrompt {
    /// The clarify payload (test helper; panics on an approval).
    #[cfg(test)]
    pub fn kind_clarify_mut(&mut self) -> &mut ClarifyPrompt {
        match &mut self.kind {
            PromptKind::Clarify(clarify) => clarify,
            PromptKind::Approval(_) => panic!("clarify kind expected"),
        }
    }
}

impl EngineState {
    /// Add an incoming prompt, deduped like mobile `handleApprovalRequest`:
    /// a match on `server_request_id` OR `request_id` is the same prompt. A
    /// match that carries a server request id upgrades the existing card in
    /// place (the next answer goes to that JSON-RPC request); any other match
    /// is a duplicate and changes nothing.
    pub fn upsert_prompt(&mut self, incoming: PendingPrompt) -> PromptOutcome {
        // A clarify closed for good (answered, settled, expired) never comes
        // back from a replay (mobile `isClosedClarify`, #1779).
        if matches!(incoming.kind, PromptKind::Clarify(_))
            && [
                incoming.server_request_id.as_deref(),
                incoming.request_id.as_deref(),
            ]
            .into_iter()
            .flatten()
            .any(|id| self.is_closed(id))
        {
            return PromptOutcome::Duplicate;
        }
        let matched = self.matching_prompt(&incoming);
        let Some(idx) = matched else {
            self.prompts.push(incoming);
            return PromptOutcome::Added;
        };
        if incoming.server_request_id.is_none() {
            return PromptOutcome::Duplicate;
        }
        let existing = &mut self.prompts[idx];
        existing.server_request_id = incoming.server_request_id;
        if incoming.request_id.is_some() {
            existing.request_id = incoming.request_id;
        }
        existing.kind = merge_prompt_kind(&existing.kind, incoming.kind);
        PromptOutcome::Upgraded
    }

    /// Record a gateway request id as closed for good. Bounded: the oldest
    /// id drops first (ids are unique per request, so a window covers every
    /// replay a live session can still deliver).
    pub fn close_prompt(&mut self, id: &str) {
        const CLOSED_CAP: usize = 256;
        self.closed_prompts.retain(|closed| closed != id);
        self.closed_prompts.push_back(id.to_owned());
        while self.closed_prompts.len() > CLOSED_CAP {
            self.closed_prompts.pop_front();
        }
    }

    /// Whether a gateway request id was closed for good.
    pub fn is_closed(&self, id: &str) -> bool {
        self.closed_prompts.iter().any(|closed| closed == id)
    }

    /// Whether an incoming prompt is already pending (same server request id
    /// or same gateway request id). Used by the reducer and the notice path.
    pub fn has_matching_prompt(&self, incoming: &PendingPrompt) -> bool {
        self.matching_prompt(incoming).is_some()
    }

    fn matching_prompt(&self, incoming: &PendingPrompt) -> Option<usize> {
        self.prompts.iter().position(|p| {
            (incoming.server_request_id.is_some()
                && p.server_request_id == incoming.server_request_id)
                || (incoming.request_id.is_some() && p.request_id == incoming.request_id)
        })
    }

    /// The prompt with this local id, if still pending.
    pub fn prompt(&self, id: &str) -> Option<&PendingPrompt> {
        self.prompts.iter().find(|p| p.id == id)
    }

    /// Remove one prompt by local id. Returns whether it was pending.
    pub fn remove_prompt(&mut self, id: &str) -> bool {
        let before = self.prompts.len();
        self.prompts.retain(|p| p.id != id);
        self.prompts.len() != before
    }

    /// `request.cancel`: the gateway dropped a server request.
    pub fn remove_prompts_for_server_request(&mut self, server_request_id: &str) {
        self.prompts
            .retain(|p| p.server_request_id.as_deref() != Some(server_request_id));
    }

    /// `clarify.expire` (mobile `onClarifyExpire`): an unset id clears every
    /// clarify; otherwise only the clarify with that request id.
    pub fn expire_clarify(&mut self, request_id: Option<&str>) {
        self.prompts.retain(|p| match (&p.kind, request_id) {
            (PromptKind::Clarify(_), None) => false,
            (PromptKind::Clarify(_), Some(rid)) => p.request_id.as_deref() != Some(rid),
            (PromptKind::Approval(_), _) => true,
        });
    }

    /// `approval.cancelled` (card Q10): the gateway dropped these approval
    /// requests. Only approvals whose request id is listed go; clarify
    /// prompts and unlisted approvals stay.
    pub fn cancel_approvals(&mut self, request_ids: &[String]) {
        self.prompts.retain(|p| match &p.kind {
            PromptKind::Approval(_) => p
                .request_id
                .as_deref()
                .is_none_or(|rid| !request_ids.iter().any(|id| id == rid)),
            PromptKind::Clarify(_) => true,
        });
    }
}

/// The batch clarify payload the QML block reads (card Q10b): progress plus
/// one object per question. Empty for approvals and the single-question
/// shape, which keep the parallel rows of Q9/Q10.
pub fn batch_questions_json(kind: &PromptKind) -> String {
    let PromptKind::Clarify(clarify) = kind else {
        return String::new();
    };
    if !clarify.batch {
        return String::new();
    }
    let questions: Vec<Value> = clarify
        .questions
        .iter()
        .map(|q| {
            let (lock, locked) = match &q.lock {
                ClarifyLock::Open => ("open", String::new()),
                ClarifyLock::Answered(text) => ("answered", text.clone()),
                ClarifyLock::Skipped => ("skipped", String::new()),
            };
            serde_json::json!({
                "qid": q.qid,
                "question": q.question,
                "choices": q.choices,
                "multiSelect": q.multi_select,
                "lock": lock,
                "locked": locked,
                "selected": q.draft.selected,
                "text": q.draft.text,
            })
        })
        .collect();
    serde_json::json!({
        "total": clarify.questions.len(),
        "answered": clarify.answered_count(),
        "open": clarify.open_count(),
        "complete": clarify.is_complete(),
        "questions": questions,
    })
    .to_string()
}

#[cfg(test)]
mod prompt_tests {
    use hermes_proto::jsonrpc2::EventEnvelope;
    use serde_json::{Value, json};

    use super::*;
    use crate::chat::{
        EngineState, GatewayEvent, TimedEvent, WriteAction, parse_gateway_event, reduce,
    };

    fn envelope(event_type: &str, payload: Value) -> EventEnvelope {
        serde_json::from_value(json!({
            "type": event_type,
            "session_id": "rt",
            "payload": payload,
        }))
        .expect("envelope decodes")
    }

    fn approval_payload(request_id: &str) -> Value {
        json!({
            "request_id": request_id,
            "command": "make install",
            "description": "install step",
            "choices": ["once", "session", "always", "deny"],
            "allow_permanent": true,
            "allow_session": true,
        })
    }

    fn server_approval(request_id: &str, server_id: &str) -> PendingPrompt {
        let mut payload = approval_payload(request_id);
        payload["session_id"] = json!("rt");
        approval_prompt(Some(server_id.to_owned()), &payload).expect("approval decodes")
    }

    fn legacy_approval(request_id: &str) -> PendingPrompt {
        approval_prompt(None, &approval_payload(request_id)).expect("approval decodes")
    }

    fn feed(state: &mut EngineState, event: GatewayEvent) -> Vec<WriteAction> {
        reduce(state, &TimedEvent { seq: None, event })
    }

    fn state_with_runtime() -> EngineState {
        EngineState {
            stored_id: "stored".into(),
            runtime_id: "rt".into(),
            ..EngineState::default()
        }
    }

    #[test]
    fn default_choices_follow_mobile_rules() {
        assert_eq!(
            default_approval_choices(true, Some(true), Some(true)),
            ["once", "deny"],
            "smart-denied offers only once/deny"
        );
        assert_eq!(
            default_approval_choices(false, None, None),
            ["once", "session", "always", "deny"]
        );
        assert_eq!(
            default_approval_choices(false, Some(false), None),
            ["once", "session", "deny"],
            "allow_permanent=false drops always"
        );
        assert_eq!(
            default_approval_choices(false, None, Some(false)),
            ["once", "deny"],
            "allow_session=false drops session and always"
        );
    }

    #[test]
    fn approval_payload_builds_a_typed_prompt() {
        let prompt = legacy_approval("req-1");
        assert_eq!(
            prompt.id, "req-1",
            "local id is the request id for legacy prompts"
        );
        assert_eq!(prompt.server_request_id, None);
        let PromptKind::Approval(approval) = prompt.kind else {
            panic!("approval kind expected");
        };
        assert_eq!(approval.command, "make install");
        assert_eq!(approval.description, "install step");
        assert_eq!(approval.choices, ["once", "session", "always", "deny"]);
        assert!(approval.allow_permanent);
        assert!(!approval.smart_denied);
    }

    #[test]
    fn approval_without_description_falls_back_to_the_command() {
        let prompt = approval_prompt(None, &json!({"request_id": "r", "command": "make"})).unwrap();
        let PromptKind::Approval(approval) = prompt.kind else {
            panic!("approval kind expected");
        };
        assert_eq!(approval.description, "make");
        let bare = approval_prompt(None, &json!({"request_id": "r"})).unwrap();
        let PromptKind::Approval(bare) = bare.kind else {
            panic!("approval kind expected");
        };
        assert_eq!(bare.description, "Unknown command");
    }

    #[test]
    fn legacy_push_then_same_request_is_a_duplicate() {
        let mut state = state_with_runtime();
        assert_eq!(
            state.upsert_prompt(legacy_approval("req-1")),
            PromptOutcome::Added
        );
        assert_eq!(
            state.upsert_prompt(legacy_approval("req-1")),
            PromptOutcome::Duplicate
        );
        assert_eq!(state.prompts.len(), 1);
    }

    #[test]
    fn server_request_upgrades_the_legacy_card_in_place() {
        let mut state = state_with_runtime();
        state.upsert_prompt(legacy_approval("req-1"));
        assert_eq!(
            state.upsert_prompt(server_approval("req-1", "srv-7")),
            PromptOutcome::Upgraded
        );
        assert_eq!(state.prompts.len(), 1, "no duplicate card");
        let prompt = &state.prompts[0];
        assert_eq!(prompt.id, "req-1", "the card keeps its identity");
        assert_eq!(prompt.server_request_id.as_deref(), Some("srv-7"));
        assert_eq!(prompt.request_id.as_deref(), Some("req-1"));
    }

    #[test]
    fn server_request_matches_by_server_id_alone() {
        let mut state = state_with_runtime();
        state.upsert_prompt(server_approval("req-2", "srv-9"));
        // Same server id, different request id: still the same prompt.
        let outcome = state.upsert_prompt(server_approval("req-other", "srv-9"));
        assert_eq!(outcome, PromptOutcome::Upgraded);
        assert_eq!(state.prompts.len(), 1);
    }

    #[test]
    fn replayed_clarify_with_the_same_request_is_not_duplicated() {
        let mut state = state_with_runtime();
        let questions = vec![ClarifyQuestion {
            qid: "q0".into(),
            question: "Which branch?".into(),
            choices: Some(vec!["main".into(), "dev".into()]),
            multi_select: false,
        }];
        let first =
            clarify_prompt(Some("srv-3".into()), Some("cl-1".into()), &questions, None).unwrap();
        let again = clarify_prompt(None, Some("cl-1".into()), &questions, None).unwrap();
        assert_eq!(state.upsert_prompt(first), PromptOutcome::Added);
        assert_eq!(state.upsert_prompt(again), PromptOutcome::Duplicate);
        assert_eq!(state.prompts.len(), 1);
        let PromptKind::Clarify(clarify) = &state.prompts[0].kind else {
            panic!("clarify kind expected");
        };
        assert!(!clarify.batch, "one question is the single shape");
        assert_eq!(clarify.questions[0].qid, "q0");
        assert_eq!(clarify.questions[0].choices, ["main", "dev"]);
        assert!(clarify.questions[0].allow_free_text);
    }

    #[test]
    fn push_events_reach_the_reducer_through_the_parser() {
        let mut state = state_with_runtime();
        let event = parse_gateway_event(&envelope("approval.request", approval_payload("req-5")))
            .expect("approval.request parses");
        feed(&mut state, event);
        let event = parse_gateway_event(&envelope(
            "clarify.request",
            json!({"clarify_id": "cl-5", "question": "Proceed?", "choices": ["yes", "no"], "question_id": "q9"}),
        ))
        .expect("clarify.request parses");
        feed(&mut state, event);
        assert_eq!(state.prompts.len(), 2);
        let PromptKind::Clarify(clarify) = &state.prompts[1].kind else {
            panic!("clarify kind expected");
        };
        assert_eq!(clarify.questions[0].qid, "q9");
        assert_eq!(state.prompts[1].request_id.as_deref(), Some("cl-5"));
    }

    #[test]
    fn batch_clarify_becomes_a_batch_prompt() {
        let payload = json!({"questions": [
            {"qid": "q0", "question": "A?"},
            {"qid": "q1", "question": "B?", "multi_select": true, "choices": ["x", "y"]}
        ]});
        let event = parse_gateway_event(&envelope("clarify.request", payload)).expect("parses");
        let GatewayEvent::PromptRequested { prompt } = event else {
            panic!("a batch clarify is answerable: {event:?}");
        };
        let PromptKind::Clarify(clarify) = &prompt.kind else {
            panic!("clarify kind expected");
        };
        assert!(clarify.batch);
        assert_eq!(clarify.questions.len(), 2);
        assert!(clarify.questions[1].multi_select);
    }

    #[test]
    fn clarify_settled_and_fenced_request_parse() {
        let settled =
            parse_gateway_event(&envelope("clarify.settled", json!({"prompt_id": "cl-A"})))
                .expect("clarify.settled parses");
        assert!(
            matches!(
                &settled,
                GatewayEvent::ClarifySettled { request_id: Some(id) } if id == "cl-A"
            ),
            "clarify.settled closes its prompt id: {settled:?}"
        );

        let event = parse_gateway_event(&envelope(
            "clarify.request",
            json!({"prompt_id": "cl-B", "execution_generation": 9, "question": "Go?", "choices": ["yes", "no"]}),
        ))
        .expect("clarify.request parses");
        let GatewayEvent::PromptRequested { prompt } = event else {
            panic!("a fenced clarify is answerable: {event:?}");
        };
        assert_eq!(prompt.request_id.as_deref(), Some("cl-B"));
        let PromptKind::Clarify(clarify) = &prompt.kind else {
            panic!("clarify kind expected");
        };
        assert_eq!(clarify.execution_generation, Some(9));
    }

    #[test]
    fn closed_clarify_is_never_re_shown_by_a_replay() {
        let mut state = state_with_runtime();
        let question = ClarifyQuestion {
            qid: "q0".to_owned(),
            question: "Proceed?".to_owned(),
            choices: None,
            multi_select: false,
        };
        let prompt = clarify_prompt(
            Some("srv-3".to_owned()),
            Some("cl-3".to_owned()),
            std::slice::from_ref(&question),
            None,
        )
        .expect("one question");
        state.upsert_prompt(prompt.clone());
        state.close_prompt("cl-3");
        state.remove_prompt(&prompt.id);
        assert_eq!(state.upsert_prompt(prompt), PromptOutcome::Duplicate);
        assert!(state.prompts.is_empty(), "the closed card stays closed");
    }

    #[test]
    fn request_cancel_and_clarify_expire_remove_their_prompts() {
        let mut state = state_with_runtime();
        state.upsert_prompt(server_approval("req-1", "srv-1"));
        state.upsert_prompt(legacy_approval("req-2"));
        let cancel = parse_gateway_event(&envelope(
            "request.cancel",
            json!({"id": "srv-1", "method": "approval", "reason": "timeout"}),
        ))
        .expect("request.cancel parses");
        feed(&mut state, cancel);
        assert_eq!(state.prompts.len(), 1);
        assert_eq!(state.prompts[0].id, "req-2", "unrelated prompts stay");

        let questions = vec![ClarifyQuestion {
            qid: "q0".into(),
            question: "Ok?".into(),
            choices: None,
            multi_select: false,
        }];
        state.upsert_prompt(clarify_prompt(None, Some("cl-A".into()), &questions, None).unwrap());
        state.upsert_prompt(clarify_prompt(None, Some("cl-B".into()), &questions, None).unwrap());
        let expire =
            parse_gateway_event(&envelope("clarify.expire", json!({"request_id": "cl-A"})))
                .expect("clarify.expire parses");
        feed(&mut state, expire);
        let ids: Vec<&str> = state.prompts.iter().map(|p| p.id.as_str()).collect();
        assert_eq!(ids, ["req-2", "cl-B"]);
    }

    #[test]
    fn approval_cancelled_removes_only_the_listed_approvals() {
        let mut state = state_with_runtime();
        state.upsert_prompt(legacy_approval("req-1"));
        state.upsert_prompt(legacy_approval("req-2"));
        let questions = vec![ClarifyQuestion {
            qid: "q0".into(),
            question: "Ok?".into(),
            choices: None,
            multi_select: false,
        }];
        state.upsert_prompt(clarify_prompt(None, Some("cl-A".into()), &questions, None).unwrap());
        let cancelled = parse_gateway_event(&envelope(
            "approval.cancelled",
            json!({"session_id": "rt", "cancelled_count": 1, "request_ids": ["req-1", ""]}),
        ))
        .expect("approval.cancelled parses");
        assert!(matches!(
            cancelled,
            GatewayEvent::ApprovalCancelled { ref request_ids }
                if request_ids == &["req-1".to_owned()]
        ));
        feed(&mut state, cancelled);
        let ids: Vec<&str> = state.prompts.iter().map(|p| p.id.as_str()).collect();
        assert_eq!(ids, ["req-2", "cl-A"], "only the listed approval leaves");
    }

    #[test]
    fn answering_removes_the_prompt_once() {
        let mut state = state_with_runtime();
        state.upsert_prompt(legacy_approval("req-1"));
        assert!(state.prompt("req-1").is_some());
        assert!(state.remove_prompt("req-1"));
        assert!(!state.remove_prompt("req-1"), "second removal is a no-op");
        assert!(state.prompt("req-1").is_none());
    }

    #[test]
    fn turn_end_clears_open_prompts() {
        let mut state = state_with_runtime();
        state.upsert_prompt(legacy_approval("req-1"));
        feed(&mut state, GatewayEvent::MessageDone);
        assert!(state.prompts.is_empty());

        state.upsert_prompt(legacy_approval("req-2"));
        feed(
            &mut state,
            GatewayEvent::MessageComplete {
                text: "done".into(),
                reasoning: None,
                completion_id: None,
                usage: None,
            },
        );
        assert!(state.prompts.is_empty());
    }

    #[test]
    fn snapshot_prompts_survive_a_round_trip_through_the_reducer_state() {
        let mut state = state_with_runtime();
        state.upsert_prompt(server_approval("req-1", "srv-1"));
        let snapshot_copy = state.prompts.clone();
        assert_eq!(snapshot_copy, state.prompts);
        assert!(matches!(snapshot_copy[0].kind, PromptKind::Approval(_)));
    }
}

#[cfg(test)]
mod clarify_batch_tests {
    use std::collections::BTreeMap;

    use hermes_proto::params::ClarifyQuestion;

    use super::*;

    fn question(qid: &str, choices: Option<&[&str]>, multi: bool) -> ClarifyQuestion {
        ClarifyQuestion {
            qid: qid.into(),
            question: format!("{qid}?"),
            choices: choices.map(|c| c.iter().map(|s| (*s).to_owned()).collect()),
            multi_select: multi,
        }
    }

    fn three_questions(locks: Option<&BTreeMap<String, Option<String>>>) -> ClarifyPrompt {
        let questions = [
            question("q0", Some(&["main", "dev"]), false),
            question("q1", Some(&["lint", "test", "docs"]), true),
            question("q2", None, false),
        ];
        match clarify_prompt(Some("srv".into()), Some("cl".into()), &questions, locks)
            .expect("three questions build")
            .kind
        {
            PromptKind::Clarify(clarify) => clarify,
            other => panic!("clarify kind expected: {other:?}"),
        }
    }

    fn item<'a>(prompt: &'a ClarifyPrompt, qid: &str) -> &'a ClarifyItem {
        prompt.questions.iter().find(|q| q.qid == qid).expect("qid")
    }

    #[test]
    fn multi_select_joins_picks_in_pick_order_then_text() {
        let mut prompt = three_questions(None);
        let q1 = prompt.item_mut("q1").unwrap();
        assert!(toggle_choice(q1, "docs"));
        assert!(toggle_choice(q1, "lint"));
        assert_eq!(
            draft_answer(q1).as_deref(),
            Some("docs, lint"),
            "pick order"
        );
        assert!(toggle_choice(q1, "docs"), "a second press unpicks");
        assert_eq!(draft_answer(q1).as_deref(), Some("lint"));
        q1.draft.text = "  and fmt  ".into();
        assert_eq!(draft_answer(q1).as_deref(), Some("lint, and fmt"));
        assert!(!toggle_choice(q1, "nope"), "an unoffered choice is refused");
    }

    #[test]
    fn single_select_holds_one_choice_and_clears_on_repeat() {
        let mut prompt = three_questions(None);
        let q0 = prompt.item_mut("q0").unwrap();
        toggle_choice(q0, "main");
        toggle_choice(q0, "dev");
        assert_eq!(q0.draft.selected, ["dev"], "picking replaces the choice");
        toggle_choice(q0, "dev");
        assert_eq!(draft_answer(q0), None, "picking the held choice clears it");
    }

    #[test]
    fn incomplete_batch_cannot_submit() {
        let mut prompt = three_questions(None);
        assert!(!prompt.is_complete());
        assert_eq!(prompt.open_count(), 3);
        toggle_choice(prompt.item_mut("q0").unwrap(), "main");
        prompt.item_mut("q1").unwrap().draft.text = "   ".into();
        assert!(!prompt.is_complete(), "blank text is no answer");
        assert_eq!(prompt.answered_count(), 1);
        prompt.item_mut("q2").unwrap().draft.text = "ship it".into();
        assert!(!prompt.is_complete(), "q1 still open");
        toggle_choice(prompt.item_mut("q1").unwrap(), "test");
        assert!(prompt.is_complete());
        assert_eq!(prompt.answered_count(), 3);
    }

    #[test]
    fn batch_reply_carries_locks_and_new_answers() {
        let mut locks = BTreeMap::new();
        locks.insert("q0".to_owned(), Some("dev".to_owned()));
        let mut prompt = three_questions(Some(&locks));
        assert_eq!(
            item(&prompt, "q0").lock,
            ClarifyLock::Answered("dev".into())
        );
        assert_eq!(prompt.open_count(), 2);
        toggle_choice(prompt.item_mut("q1").unwrap(), "lint");
        prompt.item_mut("q2").unwrap().draft.text = "fix: x".into();
        assert!(prompt.is_complete());
        let answers = prompt.reply_answers();
        assert_eq!(answers.len(), 3);
        assert_eq!(answers["q0"], "dev");
        assert_eq!(answers["q1"], "lint");
        assert_eq!(answers["q2"], "fix: x");
    }

    #[test]
    fn replay_locks_are_read_only_and_skips_never_reach_the_reply() {
        let mut locks = BTreeMap::new();
        locks.insert("q0".to_owned(), None);
        locks.insert("q1".to_owned(), Some("test".to_owned()));
        let mut prompt = three_questions(Some(&locks));
        assert_eq!(item(&prompt, "q0").lock, ClarifyLock::Skipped);
        assert_eq!(
            item(&prompt, "q1").lock,
            ClarifyLock::Answered("test".into())
        );
        prompt.item_mut("q2").unwrap().draft.text = "go".into();
        assert!(prompt.is_complete());
        let answers = prompt.reply_answers();
        assert!(!answers.contains_key("q0"), "skipped stays out");
        assert_eq!(answers["q1"], "test", "the lock is the answer");
    }

    #[test]
    fn replay_keeps_the_users_unsent_drafts() {
        let mut state = crate::chat::EngineState {
            stored_id: "stored".into(),
            runtime_id: "rt".into(),
            ..crate::chat::EngineState::default()
        };
        let questions = [question("q0", None, false), question("q1", None, false)];
        state.upsert_prompt(
            clarify_prompt(Some("srv".into()), Some("cl".into()), &questions, None).unwrap(),
        );
        state.prompts[0]
            .kind_clarify_mut()
            .item_mut("q1")
            .unwrap()
            .draft
            .text = "half typed".into();
        let mut locks = BTreeMap::new();
        locks.insert("q0".to_owned(), Some("yes".to_owned()));
        let replay = clarify_prompt(
            Some("srv".into()),
            Some("cl".into()),
            &questions,
            Some(&locks),
        )
        .unwrap();
        assert_eq!(state.upsert_prompt(replay), PromptOutcome::Upgraded);
        let clarify = state.prompts[0].kind_clarify_mut();
        assert_eq!(clarify.item_mut("q1").unwrap().draft.text, "half typed");
        assert_eq!(
            clarify.item_mut("q0").unwrap().lock,
            ClarifyLock::Answered("yes".into())
        );
    }

    #[test]
    fn single_question_ignores_a_skip_lock() {
        let mut locks = BTreeMap::new();
        locks.insert("q0".to_owned(), None);
        let prompt = clarify_prompt(
            None,
            Some("cl".into()),
            &[question("q0", None, false)],
            Some(&locks),
        )
        .unwrap();
        let PromptKind::Clarify(clarify) = prompt.kind else {
            panic!("clarify kind expected");
        };
        assert!(!clarify.batch);
        assert_eq!(clarify.questions[0].lock, ClarifyLock::Open);
    }
}

// ── Keyboard math (card t_1f7cf180: scoped clarify keys) ───────────────────
//
// The QML block keeps the focus (Qt owns it); these functions own the index
// math behind the registry keys, so the rules are unit-tested here and the
// QML only asks the bridge what to do.

/// Tab / Shift+Tab: the question section a step lands on. `from` is the
/// focused section (None when focus sits outside the sections). Wraps at both
/// ends and skips locked questions. None when every question is locked.
pub fn section_step(prompt: &ClarifyPrompt, from: Option<usize>, step: i32) -> Option<usize> {
    let count = prompt.questions.len();
    if count == 0 {
        return None;
    }
    let forward = step >= 0;
    let count_signed = count as isize;
    // Start just before the first section (forward) or just after the last
    // (backward) when nothing holds focus; otherwise at the focused section.
    let mut cursor: isize = match from {
        Some(index) if index < count => index as isize,
        _ if forward => -1,
        _ => count_signed,
    };
    let delta: isize = if forward { 1 } else { -1 };
    for _ in 0..count {
        cursor = (cursor + delta).rem_euclid(count_signed);
        let index = cursor as usize;
        if prompt.questions[index].lock == ClarifyLock::Open {
            return Some(index);
        }
    }
    None
}

/// The highest Alt+digit that answers a choice (Alt+1..9 are the only keys).
pub const MAX_CHOICE_DIGIT: u32 = 9;

/// Alt+1..9: the 0-based choice a digit names among `offered` choices. None
/// for a digit outside 1..=9 (0 included) or past the offered choices.
pub fn choice_position(digit: u32, offered: usize) -> Option<usize> {
    if !(1..=MAX_CHOICE_DIGIT).contains(&digit) {
        return None;
    }
    let position = (digit - 1) as usize;
    (position < offered).then_some(position)
}

/// The key range a choice row names: "" for no choices, "Alt+1" for one,
/// "Alt+1–N" for N choices, with N capped at [`MAX_CHOICE_DIGIT`]. Derived
/// from the same bound as [`choice_position`], so the hint never names a key
/// that does nothing.
pub fn choice_keys_hint(offered: usize) -> String {
    match offered.min(MAX_CHOICE_DIGIT as usize) {
        0 => String::new(),
        1 => "Alt+1".to_owned(),
        n => format!("Alt+1–{n}"),
    }
}

/// The choice key range for a prompt. A batch names the widest question, since
/// the keys answer whichever question is focused.
pub fn prompt_choice_keys(kind: &PromptKind) -> String {
    let offered = match kind {
        PromptKind::Approval(approval) => approval.choices.len(),
        PromptKind::Clarify(clarify) if !clarify.batch => clarify
            .questions
            .first()
            .map_or(0, |item| item.choices.len()),
        PromptKind::Clarify(clarify) => clarify
            .questions
            .iter()
            .map(|item| item.choices.len())
            .max()
            .unwrap_or(0),
    };
    choice_keys_hint(offered)
}

/// The choice text an Alt+digit answers, for the prompt shown at `section`
/// (a question index in a batch; None means the first open question). None
/// when the digit names no offered choice or the target is locked.
pub fn choice_for_digit(kind: &PromptKind, section: Option<usize>, digit: u32) -> Option<String> {
    match kind {
        PromptKind::Approval(approval) => {
            choice_position(digit, approval.choices.len()).map(|p| approval.choices[p].clone())
        }
        PromptKind::Clarify(clarify) if !clarify.batch => {
            let item = clarify.questions.first()?;
            choice_position(digit, item.choices.len()).map(|p| item.choices[p].clone())
        }
        PromptKind::Clarify(clarify) => {
            let index = match section {
                Some(index) => index,
                None => clarify
                    .questions
                    .iter()
                    .position(|q| q.lock == ClarifyLock::Open)?,
            };
            let item = clarify.questions.get(index)?;
            if item.lock != ClarifyLock::Open {
                return None;
            }
            choice_position(digit, item.choices.len()).map(|p| item.choices[p].clone())
        }
    }
}

/// Space toggles a choice only in an open multi-select question of a batch.
/// Single-select chips keep Space as a plain button press.
pub fn can_toggle_section(kind: &PromptKind, section: usize) -> bool {
    match kind {
        PromptKind::Clarify(clarify) if clarify.batch => {
            clarify.questions.get(section).is_some_and(|item| {
                item.multi_select && item.lock == ClarifyLock::Open && !item.choices.is_empty()
            })
        }
        _ => false,
    }
}

/// Ctrl+Enter submits all: only a batch whose every question is answered.
pub fn can_submit_all(kind: &PromptKind) -> bool {
    matches!(kind, PromptKind::Clarify(clarify) if clarify.batch && clarify.is_complete())
}

/// Esc leaves an answer box for the block: only a batch with a focused section.
pub fn can_leave_section(kind: &PromptKind, focused: Option<usize>) -> bool {
    matches!(
        kind,
        PromptKind::Clarify(clarify)
            if clarify.batch && focused.is_some_and(|index| index < clarify.questions.len())
    )
}

#[cfg(test)]
mod keyboard_tests {
    use hermes_proto::params::ClarifyQuestion;

    use super::*;

    fn question(qid: &str, choices: &[&str], multi: bool) -> ClarifyQuestion {
        ClarifyQuestion {
            qid: qid.into(),
            question: format!("{qid}?"),
            choices: (!choices.is_empty())
                .then(|| choices.iter().map(|c| (*c).to_owned()).collect()),
            multi_select: multi,
        }
    }

    fn batch(locks: &[(&str, Option<&str>)], questions: &[ClarifyQuestion]) -> PromptKind {
        let locks: std::collections::BTreeMap<String, Option<String>> = locks
            .iter()
            .map(|(qid, text)| ((*qid).to_owned(), text.map(str::to_owned)))
            .collect();
        clarify_prompt(
            Some("srv".into()),
            Some("cl".into()),
            questions,
            Some(&locks),
        )
        .expect("questions build")
        .kind
    }

    fn three() -> Vec<ClarifyQuestion> {
        vec![
            question("q0", &["main", "dev"], false),
            question("q1", &["lint", "test", "docs"], true),
            question("q2", &[], false),
        ]
    }

    fn clarify(kind: &PromptKind) -> &ClarifyPrompt {
        match kind {
            PromptKind::Clarify(clarify) => clarify,
            other => panic!("clarify expected: {other:?}"),
        }
    }

    #[test]
    fn tab_cycles_forward_and_wraps() {
        let kind = batch(&[], &three());
        let prompt = clarify(&kind);
        assert_eq!(
            section_step(prompt, None, 1),
            Some(0),
            "from outside: first"
        );
        assert_eq!(section_step(prompt, Some(0), 1), Some(1));
        assert_eq!(
            section_step(prompt, Some(2), 1),
            Some(0),
            "wraps at the end"
        );
    }

    #[test]
    fn shift_tab_cycles_backward_and_wraps() {
        let kind = batch(&[], &three());
        let prompt = clarify(&kind);
        assert_eq!(
            section_step(prompt, None, -1),
            Some(2),
            "from outside: last"
        );
        assert_eq!(
            section_step(prompt, Some(0), -1),
            Some(2),
            "wraps at the start"
        );
        assert_eq!(section_step(prompt, Some(2), -1), Some(1));
    }

    #[test]
    fn focus_cycling_skips_locked_questions() {
        // q1 is answered by the server, q2 skipped: only q0 can take focus.
        let kind = batch(&[("q1", Some("test")), ("q2", None)], &three());
        let prompt = clarify(&kind);
        assert_eq!(section_step(prompt, Some(0), 1), Some(0));
        assert_eq!(section_step(prompt, Some(0), -1), Some(0));
        assert_eq!(section_step(prompt, None, 1), Some(0));

        let all_locked = batch(
            &[("q0", Some("a")), ("q1", None), ("q2", Some("b"))],
            &three(),
        );
        assert_eq!(section_step(clarify(&all_locked), None, 1), None);
    }

    #[test]
    fn digit_maps_to_the_nth_choice_of_the_focused_question() {
        let kind = batch(&[], &three());
        assert_eq!(choice_for_digit(&kind, Some(1), 1).as_deref(), Some("lint"));
        assert_eq!(choice_for_digit(&kind, Some(1), 3).as_deref(), Some("docs"));
        assert_eq!(choice_for_digit(&kind, Some(0), 2).as_deref(), Some("dev"));
        // None names the first open question.
        assert_eq!(choice_for_digit(&kind, None, 1).as_deref(), Some("main"));
    }

    #[test]
    fn out_of_range_digits_are_ignored() {
        let kind = batch(&[], &three());
        assert_eq!(choice_for_digit(&kind, Some(0), 0), None, "0 is no key");
        assert_eq!(
            choice_for_digit(&kind, Some(0), 3),
            None,
            "only two choices"
        );
        assert_eq!(
            choice_for_digit(&kind, Some(1), 4),
            None,
            "only three choices"
        );
        assert_eq!(
            choice_for_digit(&kind, Some(2), 1),
            None,
            "free text has none"
        );
        assert_eq!(choice_for_digit(&kind, Some(0), 10), None, "10 is no key");
        assert_eq!(choice_position(10, 20), None, "only Alt+1..9 exist");
        assert_eq!(
            choice_position(9, 20),
            Some(8),
            "Alt+9 names the 9th choice"
        );
        assert_eq!(choice_position(9, 8), None, "Alt+9 needs a 9th choice");
        assert_eq!(choice_position(9, 9), Some(8));
    }

    #[test]
    fn digits_do_not_answer_a_locked_question() {
        let kind = batch(&[("q0", Some("dev"))], &three());
        assert_eq!(choice_for_digit(&kind, Some(0), 1), None);
        assert_eq!(choice_for_digit(&kind, Some(1), 1).as_deref(), Some("lint"));
    }

    #[test]
    fn digit_on_a_single_question_and_an_approval() {
        let single = clarify_prompt(
            None,
            Some("cl".into()),
            &[question("q0", &["yes", "no"], false)],
            None,
        )
        .unwrap()
        .kind;
        assert_eq!(choice_for_digit(&single, None, 2).as_deref(), Some("no"));
        assert_eq!(choice_for_digit(&single, None, 3), None);

        let approval = approval_prompt(
            None,
            &serde_json::json!({"request_id": "r", "choices": ["once", "deny"]}),
        )
        .unwrap()
        .kind;
        assert_eq!(
            choice_for_digit(&approval, None, 2).as_deref(),
            Some("deny")
        );
        assert_eq!(choice_for_digit(&approval, None, 3), None);
    }

    #[test]
    fn choice_hint_names_exactly_the_keys_that_answer() {
        assert_eq!(choice_keys_hint(0), "");
        assert_eq!(choice_keys_hint(1), "Alt+1");
        assert_eq!(choice_keys_hint(4), "Alt+1–4");
        assert_eq!(choice_keys_hint(6), "Alt+1–6", "the 6-option fixture");
        assert_eq!(choice_keys_hint(9), "Alt+1–9");
        assert_eq!(choice_keys_hint(12), "Alt+1–9", "capped at Alt+9");

        // The hint's last digit must be a key that answers, and the next one
        // must not: the text and `choice_position` agree for every count.
        for offered in 1..=12usize {
            let hint = choice_keys_hint(offered);
            let last = hint
                .chars()
                .last()
                .and_then(|c| c.to_digit(10))
                .expect("a digit");
            assert!(choice_position(last, offered).is_some(), "{hint} answers");
            assert_eq!(
                choice_position(last + 1, offered).is_some(),
                last < MAX_CHOICE_DIGIT && (last as usize) < offered,
                "{hint} is the full range"
            );
        }
    }

    #[test]
    fn prompt_hint_follows_the_real_option_count() {
        let six = question("q0", &["a", "b", "c", "d", "e", "f"], false);
        let single = clarify_prompt(None, Some("cl".into()), std::slice::from_ref(&six), None)
            .unwrap()
            .kind;
        assert_eq!(prompt_choice_keys(&single), "Alt+1–6");

        let free_only =
            clarify_prompt(None, Some("cl".into()), &[question("q0", &[], false)], None)
                .unwrap()
                .kind;
        assert_eq!(prompt_choice_keys(&free_only), "", "no choices, no hint");

        let batch = batch(&[], &[question("q0", &["x", "y"], false), six]);
        assert_eq!(prompt_choice_keys(&batch), "Alt+1–6", "widest question");

        let approval = approval_prompt(
            None,
            &serde_json::json!({"request_id": "r", "choices": ["once", "session", "always", "deny"]}),
        )
        .unwrap()
        .kind;
        assert_eq!(prompt_choice_keys(&approval), "Alt+1–4");
    }

    #[test]
    fn space_toggles_only_an_open_multi_select_question() {
        let kind = batch(&[], &three());
        assert!(!can_toggle_section(&kind, 0), "q0 is single-select");
        assert!(can_toggle_section(&kind, 1), "q1 is multi-select and open");
        assert!(!can_toggle_section(&kind, 2), "q2 offers no choices");
        assert!(!can_toggle_section(&kind, 9), "no such question");

        let locked = batch(&[("q1", Some("lint"))], &three());
        assert!(
            !can_toggle_section(&locked, 1),
            "a locked question never toggles"
        );

        let single = clarify_prompt(
            None,
            Some("cl".into()),
            &[question("q0", &["a", "b"], true)],
            None,
        )
        .unwrap()
        .kind;
        assert!(!can_toggle_section(&single, 0), "Space is for batches");
    }

    #[test]
    fn ctrl_enter_submits_only_a_complete_batch() {
        let kind = batch(&[], &three());
        assert!(!can_submit_all(&kind), "incomplete: no-op");
        let mut complete = clarify(&kind).clone();
        complete.questions[0].draft.selected = vec!["main".into()];
        complete.questions[1].draft.selected = vec!["lint".into()];
        complete.questions[2].draft.text = "ship it".into();
        assert!(can_submit_all(&PromptKind::Clarify(complete)));

        let single = clarify_prompt(
            None,
            Some("cl".into()),
            &[question("q0", &["a"], false)],
            None,
        )
        .unwrap()
        .kind;
        assert!(!can_submit_all(&single), "not a batch");
    }

    #[test]
    fn esc_returns_to_the_block_only_from_a_focused_batch_section() {
        let kind = batch(&[], &three());
        assert!(can_leave_section(&kind, Some(2)));
        assert!(!can_leave_section(&kind, None), "nothing to leave");
        assert!(!can_leave_section(&kind, Some(3)), "no such section");
        let single = clarify_prompt(None, Some("cl".into()), &[question("q0", &[], false)], None)
            .unwrap()
            .kind;
        assert!(
            !can_leave_section(&single, Some(0)),
            "single clarify has no box to leave"
        );
    }
}
