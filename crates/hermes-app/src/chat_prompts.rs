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

/// One clarify question awaiting an answer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClarifyPrompt {
    /// The question's qid (the legacy `clarify.respond` `question_id`).
    pub qid: String,
    pub question: String,
    pub choices: Vec<String>,
    /// Always true: the wire carries no free-text flag and mobile lets the
    /// user type an answer for every unlocked question (protocol-notes).
    pub allow_free_text: bool,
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

/// Build a clarify prompt. Only ONE question is answerable here: batch
/// clarify keeps the unsupported notice (protocol-notes § Scope notes).
pub fn clarify_prompt(
    server_request_id: Option<String>,
    request_id: Option<String>,
    questions: &[ClarifyQuestion],
) -> Option<PendingPrompt> {
    let [question] = questions else {
        return None;
    };
    let id = prompt_local_id(server_request_id.as_deref(), request_id.as_deref());
    Some(PendingPrompt {
        id,
        server_request_id,
        request_id,
        kind: PromptKind::Clarify(ClarifyPrompt {
            qid: question.qid.clone(),
            question: question.question.clone(),
            choices: question.choices.clone().unwrap_or_default(),
            allow_free_text: true,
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
        .or_else(|| payload_str(Some(payload), "request_id"));
    clarify_prompt(Some(server_request_id), request_id, &params.questions)
}

fn merge_prompt_kind(old: &PromptKind, mut incoming: PromptKind) -> PromptKind {
    // An upgrade keeps the legacy command when the server frame omits it.
    if let (PromptKind::Approval(old), PromptKind::Approval(new)) = (old, &mut incoming)
        && new.command.is_empty()
    {
        new.command = old.command.clone();
    }
    incoming
}

impl EngineState {
    /// Add an incoming prompt, deduped like mobile `handleApprovalRequest`:
    /// a match on `server_request_id` OR `request_id` is the same prompt. A
    /// match that carries a server request id upgrades the existing card in
    /// place (the next answer goes to that JSON-RPC request); any other match
    /// is a duplicate and changes nothing.
    pub fn upsert_prompt(&mut self, incoming: PendingPrompt) -> PromptOutcome {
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
        let first = clarify_prompt(Some("srv-3".into()), Some("cl-1".into()), &questions).unwrap();
        let again = clarify_prompt(None, Some("cl-1".into()), &questions).unwrap();
        assert_eq!(state.upsert_prompt(first), PromptOutcome::Added);
        assert_eq!(state.upsert_prompt(again), PromptOutcome::Duplicate);
        assert_eq!(state.prompts.len(), 1);
        let PromptKind::Clarify(clarify) = &state.prompts[0].kind else {
            panic!("clarify kind expected");
        };
        assert_eq!(clarify.qid, "q0");
        assert_eq!(clarify.choices, ["main", "dev"]);
        assert!(clarify.allow_free_text);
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
        assert_eq!(clarify.qid, "q9");
        assert_eq!(state.prompts[1].request_id.as_deref(), Some("cl-5"));
    }

    #[test]
    fn batch_clarify_keeps_the_notice_path() {
        let payload = json!({"questions": [
            {"qid": "q0", "question": "A?"},
            {"qid": "q1", "question": "B?"}
        ]});
        let event = parse_gateway_event(&envelope("clarify.request", payload)).expect("parses");
        assert!(
            matches!(event, GatewayEvent::ServerRequestNotice { ref method, .. } if method == "clarify"),
            "a multi-question clarify is not answerable yet: {event:?}"
        );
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
        state.upsert_prompt(clarify_prompt(None, Some("cl-A".into()), &questions).unwrap());
        state.upsert_prompt(clarify_prompt(None, Some("cl-B".into()), &questions).unwrap());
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
        state.upsert_prompt(clarify_prompt(None, Some("cl-A".into()), &questions).unwrap());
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
