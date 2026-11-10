//! Typed JSON-RPC method descriptors for the MVP chat subset, mirroring the
//! mobile app's `data/ws/contract/` (`RpcMethod`, `RpcMethods` + the
//! `@Serializable` params/results classes).
//!
//! Layout parity with mobile:
//! * `RpcMethod<P, R>` = mobile `RpcMethod(name, params.serializer(), result.serializer())`.
//! * Params structs derive `Serialize`/`Deserialize` where `None` fields are
//!   **omitted** (mobile's `encodeDefaults = false`) and missing fields
//!   deserialize to `None` (mobile's tolerant `@Serializable` defaults).
//! * Schema-required params (`session_id`, `text`, `key`, ...) are non-`Option`
//!   and fail deserialization when absent — the gateway rejects unknown keys.
//! * Profile injection: `profile` is added by the WS layer (`WsProfileParams`)
//!   for profile-scoped methods; it is deliberately NOT a struct field, so the
//!   drift test enforces we never send it explicitly (mobile `SessionEventsSince.kt`).
//!
//! Results are tolerant readers: every field optional/defaulted, only fields
//! callers read (mobile comment in `SessionEventsSince.kt`).

use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::Value;

/// Typed method descriptor: wire name + params/result codecs.
// Phantom fields exist to carry P/R nominally; they are never read directly.
#[allow(dead_code)]
pub struct RpcMethod<P, R> {
    pub name: &'static str,
    params: PhantomDataParams<P>,
    result: PhantomDataResult<R>,
}

impl<P, R> RpcMethod<P, R> {
    pub const fn new(name: &'static str) -> Self {
        Self {
            name,
            params: PhantomDataParams::NEW,
            result: PhantomDataResult::NEW,
        }
    }
}

impl<P, R> core::fmt::Debug for RpcMethod<P, R> {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("RpcMethod")
            .field("name", &self.name)
            .finish()
    }
}
impl<P, R> Clone for RpcMethod<P, R> {
    fn clone(&self) -> Self {
        *self
    }
}
impl<P, R> Copy for RpcMethod<P, R> {}
impl<P, R> PartialEq for RpcMethod<P, R> {
    fn eq(&self, other: &Self) -> bool {
        self.name == other.name
    }
}
impl<P, R> Eq for RpcMethod<P, R> {}

// PhantomData<fn(&P) -> R> keeps the type params purely nominal (no variance
// or drop-check surprises) while remaining shareable across threads.
struct PhantomDataParams<P>(core::marker::PhantomData<fn(&P)>);
struct PhantomDataResult<R>(core::marker::PhantomData<fn() -> R>);

impl<P> PhantomDataParams<P> {
    const NEW: Self = Self(core::marker::PhantomData);
}
impl<R> PhantomDataResult<R> {
    const NEW: Self = Self(core::marker::PhantomData);
}

impl<P> core::fmt::Debug for PhantomDataParams<P> {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.write_str("PhantomDataParams")
    }
}
impl<R> core::fmt::Debug for PhantomDataResult<R> {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.write_str("PhantomDataResult")
    }
}

impl<P> Clone for PhantomDataParams<P> {
    fn clone(&self) -> Self {
        *self
    }
}
impl<R> Clone for PhantomDataResult<R> {
    fn clone(&self) -> Self {
        *self
    }
}
impl<P> Copy for PhantomDataParams<P> {}
impl<R> Copy for PhantomDataResult<R> {}
impl<P> PartialEq for PhantomDataParams<P> {
    fn eq(&self, _: &Self) -> bool {
        true
    }
}
impl<R> PartialEq for PhantomDataResult<R> {
    fn eq(&self, _: &Self) -> bool {
        true
    }
}
impl<P> Eq for PhantomDataParams<P> {}
impl<R> Eq for PhantomDataResult<R> {}

impl<P: Serialize, R: DeserializeOwned> RpcMethod<P, R> {
    /// Encode params the way the WS layer sends them (typed → JSON object).
    pub fn encode_params(&self, params: &P) -> serde_json::Result<Value> {
        serde_json::to_value(params)
    }

    /// Decode a raw RPC result (mobile `rpcChannel.awaitResult`).
    pub fn decode_result(&self, raw: Value) -> Result<R, serde_json::Error> {
        serde_json::from_value(raw)
    }
}

/// Per-params metadata for the contract drift test: wire keys + requiredness.
pub trait ContractParams: Serialize + Sized {
    /// Instance with EVERY field populated — must list all fields explicitly so
    /// adding a struct field without updating this fails to compile.
    fn all_fields_set() -> Self;

    /// `(wire key, required)` in declaration order. `required == true` must be
    /// a non-`Option` field, and must be listed as required by the contract or
    /// always sent by the client (e.g. `prompt.submit.text`).
    fn keys() -> &'static [(&'static str, bool)];
}

/// A typed method viewed through the drift-test lens (erases P/R generics).
pub trait ContractMethodMeta {
    fn name(&self) -> &'static str;
    fn params_keys(&self) -> &'static [(&'static str, bool)];
}

impl<P: ContractParams, R> ContractMethodMeta for RpcMethod<P, R> {
    fn name(&self) -> &'static str {
        self.name
    }

    fn params_keys(&self) -> &'static [(&'static str, bool)] {
        P::keys()
    }
}

// ── Method constants (mobile `RpcMethods` MVP subset) ────────────────────────
// Each is a single-source (name, P, R) truth used by clients and the drift test.

use crate::hosted_rooms::{
    GroupsAttachmentDownloadParams, GroupsAttachmentUploadParams, GroupsCapabilitiesParams,
    GroupsCapabilitiesResult, GroupsContextParams, GroupsContextResult, GroupsDiscardParams,
    GroupsDiscardResult, RoomAttachment, RoomAttachmentBytes,
};
use crate::rest::ModelOptionsResponse;

use crate::params::{
    ApprovalPendingParams, ApprovalPendingResult, ApprovalReceivedParams, ApprovalReceivedResult,
    ApprovalRespondParams, ApprovalRespondResult, ClarifyLockParams, ClarifyLockResult,
};
use crate::params::{
    ClientCapabilitiesParams, ConfigGetParams, ConfigSetParams, CronManageParams, CronManageResult,
    InsightsGetParams, InsightsGetResult, ModelOptionsParams, PluginsManageParams,
    PluginsManageResult, ProcessKillParams, ProcessKillResult, ProcessListParams,
    ProcessListResult, ProcessStopParams, ProcessStopResult, PromptSubmitParams,
    PromptSubmitResult, SessionCorrectionParams, SessionCorrectionResult, SessionCreateParams,
    SessionCreateResult, SessionEventsSinceParams, SessionEventsSinceResult, SessionHistoryResult,
    SessionIdParams, SessionInterruptParams, SessionInterruptResult, SessionListParams,
    SessionListResult, SessionResumeParams, SessionResumeResult, SessionStatusResult,
    SessionUsageParams, SessionUsageResult,
};
use crate::params::{McpServersStatusParams, McpServersStatusResult};

/// Start a fresh session (mobile `ChatViewModel.startSession`).
pub const SESSION_CREATE: RpcMethod<SessionCreateParams, SessionCreateResult> =
    RpcMethod::new("session.create");
/// Resume a stored session (mobile `ChatViewModel.resumeSession`).
pub const SESSION_RESUME: RpcMethod<SessionResumeParams, SessionResumeResult> =
    RpcMethod::new("session.resume");
/// Submit a prompt in a session (mobile `WsTransport.sendMessage`).
pub const PROMPT_SUBMIT: RpcMethod<PromptSubmitParams, PromptSubmitResult> =
    RpcMethod::new("prompt.submit");
/// Interrupt the running turn (mobile `ChatViewModel.interruptSession`).
pub const SESSION_INTERRUPT: RpcMethod<SessionInterruptParams, SessionInterruptResult> =
    RpcMethod::new("session.interrupt");
/// Steer a running turn without interrupting (BusySendMode.GUIDE).
pub const SESSION_STEER: RpcMethod<SessionCorrectionParams, SessionCorrectionResult> =
    RpcMethod::new("session.steer");
/// Redirect a running turn: interrupt + queue the new prompt (BusySendMode.CORRECT).
pub const SESSION_REDIRECT: RpcMethod<SessionCorrectionParams, SessionCorrectionResult> =
    RpcMethod::new("session.redirect");
/// Backfill/missed-event replay (mobile `ReplayTracker`).
pub const SESSION_EVENTS_SINCE: RpcMethod<SessionEventsSinceParams, SessionEventsSinceResult> =
    RpcMethod::new("session.events.since");
/// Read a config key (mobile `ChatViewModel.handleReasoningSlashCommand`).
pub const CONFIG_GET: RpcMethod<ConfigGetParams, Value> = RpcMethod::new("config.get");
/// Write a config key (mobile reasoning/model switch delegates).
pub const CONFIG_SET: RpcMethod<ConfigSetParams, Value> = RpcMethod::new("config.set");
/// Advertise client features right after `gateway.ready` (mobile `HermesWsClient.init`).
pub const CLIENT_CAPABILITIES: RpcMethod<ClientCapabilitiesParams, Value> =
    RpcMethod::new("client.capabilities");

// ── Ops subset (E1.1) ────────────────────────────────────────────────────────

/// List stored sessions for the active profile (mobile `RpcMethod.kt:87`
/// `SESSION_LIST`, `data object SessionListParams` params + `JsonElement`
/// result — the desktop carries the contract-typed `SessionListResult`
/// instead of the passthrough; profile is injected by the WS layer).
pub const SESSION_LIST: RpcMethod<SessionListParams, SessionListResult> =
    RpcMethod::new("session.list");
/// Fetch the durable display transcript (mobile `WsMethods.kt:9` name
/// constant only — no mobile typed class; shapes from the fixture).
pub const SESSION_HISTORY: RpcMethod<SessionIdParams, SessionHistoryResult> =
    RpcMethod::new("session.history");
/// Rendered /status text (mobile `WsMethods.kt:8`, profile-scoped on mobile
/// `WsMethods.kt:197`; also no mobile typed class — fixture shapes).
pub const SESSION_STATUS: RpcMethod<SessionIdParams, SessionStatusResult> =
    RpcMethod::new("session.status");
/// Background processes owned by a session (mobile `WsMethods.kt:100`,
/// E1.3 chat-attached panel).
pub const PROCESS_LIST: RpcMethod<ProcessListParams, ProcessListResult> =
    RpcMethod::new("process.list");
/// Kill one background process (mobile `WsMethods.kt:103` +
/// `ProcessKillParams.kt`).
pub const PROCESS_KILL: RpcMethod<ProcessKillParams, ProcessKillResult> =
    RpcMethod::new("process.kill");
/// Kill every background process — the `/stop` second half (mobile
/// `WsMethods.kt:106`, `ProcessStop.kt` object-params `{}`).
pub const PROCESS_STOP: RpcMethod<ProcessStopParams, ProcessStopResult> =
    RpcMethod::new("process.stop");

/// Every typed method — the drift test iterates this (mobile `RpcMethods.all`).
/// New typed methods must be appended here.
pub fn typed_methods() -> Vec<&'static dyn ContractMethodMeta> {
    vec![
        &SESSION_CREATE,
        &SESSION_RESUME,
        &PROMPT_SUBMIT,
        &SESSION_INTERRUPT,
        &SESSION_STEER,
        &SESSION_REDIRECT,
        &SESSION_EVENTS_SINCE,
        &CONFIG_GET,
        &CONFIG_SET,
        &CLIENT_CAPABILITIES,
        &SESSION_LIST,
        &SESSION_HISTORY,
        &SESSION_STATUS,
        &PROCESS_LIST,
        &PROCESS_KILL,
        &PROCESS_STOP,
        &CRON_MANAGE,
        &MODEL_OPTIONS,
        &PLUGINS_MANAGE,
        &MCP_SERVERS_STATUS,
        &INSIGHTS_GET,
        &SESSION_USAGE,
        &APPROVAL_PENDING,
        &APPROVAL_RECEIVED,
        &APPROVAL_RESPOND,
        &CLARIFY_LOCK,
        &GROUPS_CAPABILITIES,
        &GROUPS_CONTEXT,
        &GROUPS_DISCARD,
        &GROUPS_ATTACHMENT_UPLOAD,
        &GROUPS_ATTACHMENT_DOWNLOAD,
    ]
}

/// Type-erased params sample with EVERY field populated, keyed by wire name.
/// Used by the drift test to prove the declared key tables match what serde
/// actually emits. Must cover every entry of [`typed_methods`].
pub fn sample_params(method: &str) -> Option<serde_json::Value> {
    use crate::methods::ContractParams;
    if method == SESSION_CREATE.name {
        Some(serde_json::to_value(SessionCreateParams::all_fields_set()).ok()?)
    } else if method == SESSION_RESUME.name {
        Some(serde_json::to_value(SessionResumeParams::all_fields_set()).ok()?)
    } else if method == PROMPT_SUBMIT.name {
        Some(serde_json::to_value(PromptSubmitParams::all_fields_set()).ok()?)
    } else if method == SESSION_INTERRUPT.name {
        Some(serde_json::to_value(SessionInterruptParams::all_fields_set()).ok()?)
    } else if method == SESSION_STEER.name || method == SESSION_REDIRECT.name {
        Some(serde_json::to_value(SessionCorrectionParams::all_fields_set()).ok()?)
    } else if method == SESSION_EVENTS_SINCE.name {
        Some(serde_json::to_value(SessionEventsSinceParams::all_fields_set()).ok()?)
    } else if method == CONFIG_GET.name {
        Some(serde_json::to_value(ConfigGetParams::all_fields_set()).ok()?)
    } else if method == CONFIG_SET.name {
        Some(serde_json::to_value(ConfigSetParams::all_fields_set()).ok()?)
    } else if method == CLIENT_CAPABILITIES.name {
        Some(serde_json::to_value(ClientCapabilitiesParams::all_fields_set()).ok()?)
    } else if method == SESSION_LIST.name {
        Some(serde_json::to_value(SessionListParams::all_fields_set()).ok()?)
    } else if method == SESSION_HISTORY.name || method == SESSION_STATUS.name {
        Some(serde_json::to_value(SessionIdParams::all_fields_set()).ok()?)
    } else if method == PROCESS_LIST.name {
        Some(serde_json::to_value(ProcessListParams::all_fields_set()).ok()?)
    } else if method == PROCESS_KILL.name {
        Some(serde_json::to_value(ProcessKillParams::all_fields_set()).ok()?)
    } else if method == PROCESS_STOP.name {
        Some(serde_json::to_value(ProcessStopParams::all_fields_set()).ok()?)
    } else if method == CRON_MANAGE.name {
        Some(serde_json::to_value(CronManageParams::all_fields_set()).ok()?)
    } else if method == MODEL_OPTIONS.name {
        Some(serde_json::to_value(ModelOptionsParams::all_fields_set()).ok()?)
    } else if method == PLUGINS_MANAGE.name {
        Some(serde_json::to_value(PluginsManageParams::all_fields_set()).ok()?)
    } else if method == MCP_SERVERS_STATUS.name {
        Some(serde_json::to_value(McpServersStatusParams::all_fields_set()).ok()?)
    } else if method == INSIGHTS_GET.name {
        Some(serde_json::to_value(InsightsGetParams::all_fields_set()).ok()?)
    } else if method == SESSION_USAGE.name {
        Some(serde_json::to_value(SessionUsageParams::all_fields_set()).ok()?)
    } else if method == APPROVAL_PENDING.name {
        Some(serde_json::to_value(ApprovalPendingParams::all_fields_set()).ok()?)
    } else if method == APPROVAL_RECEIVED.name {
        Some(serde_json::to_value(ApprovalReceivedParams::all_fields_set()).ok()?)
    } else if method == APPROVAL_RESPOND.name {
        Some(serde_json::to_value(ApprovalRespondParams::all_fields_set()).ok()?)
    } else if method == CLARIFY_LOCK.name {
        Some(serde_json::to_value(ClarifyLockParams::all_fields_set()).ok()?)
    } else if method == GROUPS_CAPABILITIES.name {
        Some(serde_json::to_value(GroupsCapabilitiesParams::all_fields_set()).ok()?)
    } else if method == GROUPS_CONTEXT.name {
        Some(serde_json::to_value(GroupsContextParams::all_fields_set()).ok()?)
    } else if method == GROUPS_DISCARD.name {
        Some(serde_json::to_value(GroupsDiscardParams::all_fields_set()).ok()?)
    } else if method == GROUPS_ATTACHMENT_UPLOAD.name {
        Some(serde_json::to_value(GroupsAttachmentUploadParams::all_fields_set()).ok()?)
    } else if method == GROUPS_ATTACHMENT_DOWNLOAD.name {
        Some(serde_json::to_value(GroupsAttachmentDownloadParams::all_fields_set()).ok()?)
    } else {
        None
    }
}

// ── Scheduling (E2.1) ────────────────────────────────────────────────────────

/// List/add/remove/pause/resume cron jobs in the (optionally profile-scoped)
/// cron store (fixture `cron.manage`; mobile has NO typed class for it — REST
/// cron is the mobile surface). `profile` is an explicit optional param; the
/// WS layer must NOT inject it (see the params doc).
pub const CRON_MANAGE: RpcMethod<CronManageParams, CronManageResult> =
    RpcMethod::new("cron.manage");

// ── Model options (E3.2) ─────────────────────────────────────────────────────

/// The provider/model catalog (fixture `model.options`; mobile
/// `RpcMethod.kt:478-481` = `RpcMethod<ModelOptionsParams, JsonElement>` with
/// the repository decoding the passthrough into the REST `ModelOptionsResponse`
/// class — desktop reuses the REST struct, mobile parity). Profile-scoped on
/// mobile (`WsMethods.kt:187`): the WS layer injects the active profile; the
/// typed params deliberately carry no `profile` field.
pub const MODEL_OPTIONS: RpcMethod<ModelOptionsParams, ModelOptionsResponse> =
    RpcMethod::new("model.options");

// ── Plugins (E3.3) ───────────────────────────────────────────────────────────

/// The plugins hub's canonical manage surface: list / settings / remove
/// (fixture `plugins.manage`; mobile `data/ws/PluginManageRepository.kt` +
/// `PluginRemovalRepository.kt` — remove because the REST plugins table has
/// NO uninstall endpoint). Profile-scoped: the WS layer injects the active
/// profile (allowlist member, T3 rule) — the typed params carry NO profile.
pub const PLUGINS_MANAGE: RpcMethod<PluginsManageParams, PluginsManageResult> =
    RpcMethod::new("plugins.manage");

/// Cached runtime state per configured MCP server (fixture
/// `mcp.servers.status`; mobile #419 `McpRuntimeStatusDecoder`). Never
/// connects, probes, or starts auth. Profile-scoped: the WS layer injects it.
pub const MCP_SERVERS_STATUS: RpcMethod<McpServersStatusParams, McpServersStatusResult> =
    RpcMethod::new("mcp.servers.status");

// ── Analytics + token usage (E4.1) ───────────────────────────────────────────

/// Session/message counts over the trailing `days` (fixture `insights.get`;
/// no mobile consumer). `profile` is an explicit optional param, never
/// WS-injected (not in `PROFILE_SCOPED_METHODS`).
pub const INSIGHTS_GET: RpcMethod<InsightsGetParams, InsightsGetResult> =
    RpcMethod::new("insights.get");

/// Cumulative token / context / cost counters for one session (fixture
/// `session.usage`; mobile `WsMethods.kt:31` `SESSION_USAGE`). The same name is
/// the mid-turn push event — its payload is [`crate::params::SessionUsagePayload`]
/// (a notification, so it has no entry here).
pub const SESSION_USAGE: RpcMethod<SessionUsageParams, SessionUsageResult> =
    RpcMethod::new("session.usage");

/// Replay the approvals still waiting on a session (reconnect / polling;
/// mobile `RpcMethods.APPROVAL_PENDING`, `ChatApprovalsDelegate` replay).
pub const APPROVAL_PENDING: RpcMethod<ApprovalPendingParams, ApprovalPendingResult> =
    RpcMethod::new("approval.pending");

/// Tell the backend the legacy approval card is on screen (mobile
/// `RpcMethods.APPROVAL_RECEIVED`; sent only without a server request id).
pub const APPROVAL_RECEIVED: RpcMethod<ApprovalReceivedParams, ApprovalReceivedResult> =
    RpcMethod::new("approval.received");

/// Deliver the user's decision on a legacy (non-server-request) approval
/// (mobile `RpcMethods.APPROVAL_RESPOND`).
pub const APPROVAL_RESPOND: RpcMethod<ApprovalRespondParams, ApprovalRespondResult> =
    RpcMethod::new("approval.respond");

/// Lock one answer of a batch clarify request (mobile `RpcMethods.CLARIFY_LOCK`).
/// Used only when the gateway advertised `canonical_clarify_batch`.
pub const CLARIFY_LOCK: RpcMethod<ClarifyLockParams, ClarifyLockResult> =
    RpcMethod::new("clarify.lock");

// ── Hosted rooms (groups.*, t_ebf81ef4) ──────────────────────────────────────

/// Probe the hosted-room surface; the gate lives in `hosted_rooms::gate`
/// (mobile `RpcMethods.GROUPS_CAPABILITIES`).
pub const GROUPS_CAPABILITIES: RpcMethod<GroupsCapabilitiesParams, GroupsCapabilitiesResult> =
    RpcMethod::new("groups.capabilities");
/// Save the shared room purpose/notes/routing (mobile `RpcMethods.GROUPS_CONTEXT`).
pub const GROUPS_CONTEXT: RpcMethod<GroupsContextParams, GroupsContextResult> =
    RpcMethod::new("groups.context");
/// Withdraw one member's room task (contract-only: no mobile caller yet).
pub const GROUPS_DISCARD: RpcMethod<GroupsDiscardParams, GroupsDiscardResult> =
    RpcMethod::new("groups.discard");
/// Upload one attachment (contract-only: no mobile caller yet).
pub const GROUPS_ATTACHMENT_UPLOAD: RpcMethod<GroupsAttachmentUploadParams, RoomAttachment> =
    RpcMethod::new("groups.attachment.upload");
/// Download one attachment's bytes (contract-only: no mobile caller yet).
pub const GROUPS_ATTACHMENT_DOWNLOAD: RpcMethod<
    GroupsAttachmentDownloadParams,
    RoomAttachmentBytes,
> = RpcMethod::new("groups.attachment.download");

/// Send-only marker for methods whose result is parsed by dedicated parsing
/// code rather than a typed result struct (mobile: `JsonElement` passthrough).
pub type PassthroughResult = Value;

// ── Not in the contract (mobile `GatewayContractAllowlist`) ──────────────────

/// Inline WS liveness check handled by the WS transport itself (`tui_gateway/ws.py`),
/// not a contract method. Untyped requests only.
pub const GATEWAY_PING: &str = "gateway.ping";

/// Legacy fallbacks for gateways before same-`id` response frames (srq):
/// the server request is answered via these untyped contract-less methods.
/// Keep out of `typed_methods`; they must NOT enter the contract.
pub const LEGACY_RESPOND_METHODS: &[&str] = &[
    "clarify.respond",
    "sudo.respond",
    "secret.respond",
    "vault.unlock.respond",
    "vault.code.respond",
    "vault.save_login.respond",
];

/// Server→client request methods the chat UI routes (mobile
/// `GatewayContractTest.APP_HANDLED_SERVER_REQUESTS`). The drift test checks
/// these against the contract's `x-server-requests`.
pub const HANDLED_SERVER_REQUESTS: &[&str] = &[
    "approval",
    "clarify",
    "sudo",
    "secret",
    "vault.code",
    "vault.save_login",
    "vault.unlock_prompt",
];

#[cfg(test)]
mod tests {
    use super::*;
    use crate::params::{SessionCorrectionParams, SessionEventsSinceParams};
    use serde_json::json;

    #[test]
    fn typed_method_names_unique() {
        let methods = typed_methods();
        let mut names: Vec<&str> = methods.iter().map(|m| m.name()).collect();
        let total = names.len();
        names.sort_unstable();
        names.dedup();
        assert_eq!(names.len(), total, "duplicate method name in typed_methods");
        assert!(total >= 10);
    }

    #[test]
    fn encode_decode_roundtrip() {
        let params = SessionCorrectionParams {
            session_id: "s1".into(),
            text: "focus".into(),
        };
        let encoded = SESSION_STEER.encode_params(&params).unwrap();
        assert_eq!(
            encoded,
            json!({"session_id": "s1", "text": "focus"}),
            "steer/redirect params have no optional members here"
        );

        let raw = json!({"status": "queued", "text": "ok"});
        let decoded: SessionCorrectionResult = SESSION_STEER.decode_result(raw).unwrap();
        assert_eq!(decoded.status.as_deref(), Some("queued"));
        assert_eq!(decoded.text.as_deref(), Some("ok"));
    }

    #[test]
    fn optional_keys_omitted_when_none() {
        let params = SessionEventsSinceParams {
            session_id: "s1".into(),
            last_seen: None,
        };
        let encoded = SESSION_EVENTS_SINCE.encode_params(&params).unwrap();
        assert_eq!(
            encoded,
            json!({"session_id": "s1"}),
            "None optionals must not serialize as nulls (gateway forbids unknown keys)"
        );
    }

    #[test]
    fn passthrough_results_decode_to_value() {
        let raw = json!({"declines_not_shown": true, "nested": {"a": 1}});
        let v: Value = CLIENT_CAPABILITIES.decode_result(raw.clone()).unwrap();
        assert_eq!(v, raw);
    }
}
