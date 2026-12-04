//! The chat engine task (card T8) — one tokio task, one inbox channel.
//!
//! Loop-owned state only (no shared locks): ops from the GUI bridge, WS
//! events + status from small forwarder tasks (generation-tagged; forwarders
//! of replaced clients drop), fixture events from the --chatsmoke canned
//! gateway, and self-directed ops (resync = re-resume after an event
//! overflow). Every processed inbox message flushes ONE [`ChatSnapshot`] to
//! the std mpsc the QML pump drains on the GUI thread.
//!
//! Ownership:
//! * the WS client is spawned per activate; reconnect/backoff/terminal-auth
//!   is the T5 client inside hermes-proto;
//! * credentials re-acquire per generation through [`WireAuth`] (SPA token
//!   re-mint in token mode; a cookie-carrying ws-ticket mint in gated mode);
//! * persistence goes through the hermes-store handles on `spawn_blocking`
//!   jobs (rows persist on seal/complete/tool-status/notice — never
//!   mid-token; partial streamed text is lost on a mid-turn restart, mobile
//!   parity);
//! * backfill/replay (the T8 half of the T5 handoff): when the status flips
//!   to Connected while the session has a process-lifetime seq watermark,
//!   `session.events.since { runtime, last_seen }` replays through the SAME
//!   reducer; truncated/epoch-change/failure → resync (re-resume + canonical
//!   merge). Watermarks are process-lifetime only (mobile ReplayTracker
//!   parity) — after a RESTART there is no full refetch; history restores
//!   from the store + the resume-result canonical merge.

use std::collections::HashSet;
use std::sync::Arc;
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc;
use std::time::Duration;

use crate::chat_export::{self, ExportFile};
use crate::chat_model;
use crate::slash::{self, Local, Route};
use hermes_proto::jsonrpc2::EventEnvelope;
use hermes_proto::methods::{
    APPROVAL_PENDING, APPROVAL_RESPOND, CLARIFY_LOCK, CONFIG_GET, CONFIG_SET, PROCESS_KILL,
    PROCESS_LIST, PROCESS_STOP, SESSION_USAGE,
};
use hermes_proto::params::{
    ApprovalAnswer, ApprovalPendingParams, ApprovalRespondParams, ClarifyAnswer, ClarifyLockParams,
    ClarifyLockResult, ClarifyQuestion, ConfigGetParams, ConfigSetParams, DESKTOP_SESSION_SOURCE,
    ProcessEntry, ProcessKillParams, ProcessKillResult, ProcessListParams, ProcessListResult,
    ProcessStopResult, SessionCorrectionParams, SessionCreateParams, SessionInterruptParams,
    SessionResumeParams, SessionUsageParams, SessionUsageResult,
};
use hermes_proto::rest::{AuthMode, ModelOptionsResponse, RestClient, RestError, ServerEndpoint};
use hermes_proto::ws::{
    CallbackSource, ConnectionStatus, Credential, CredentialError, CredentialSource, RpcCallError,
    WsAuthParam, WsClient, WsConfig, WsIncoming,
};
use hermes_store::{
    ConnectionProfile, ProfileAuthMode, ProfileSecrets, ProfileStore, Provenance, SessionRecord,
    Store,
};
use serde_json::{Value, json};
use tokio::runtime::Runtime;
use tokio::sync::broadcast;
use tokio::sync::mpsc as tio_mpsc;

use crate::chat::{
    self as core, ChatOp, ChatSnapshot, EngineConfig, GatewayEvent, ProcessView, Renewer,
    SessionEntry, TimedEvent, WriteAction, build_canonical_rows, merge_canonical_rows, new_row_id,
    now_ms, parse_gateway_event,
};
use crate::chat_prompts::{
    ClarifyLock, ClarifyPrompt, PendingPrompt, PromptKind, approval_prompt, approval_record,
    clarify_prompt, clarify_prompt_from_request, clarify_record, toggle_choice,
};
use crate::connect::AUTH_STALE_MESSAGE;
use crate::media::{self, MediaAuth};
use crate::stream_gate::{Admission, StreamSegmentGate, stamp_of, turn_id_of};

mod answers;
mod commands;
mod events;
/// `session.create` safety timeout (mobile ChatViewModel 5215-5225 parity).
mod export;
mod meter;
mod picker;
mod processes;
mod prompts;
mod queue;
mod sends;
mod session;
mod submit;
mod task_loop;
use self::submit::*;
mod fixtures;
use self::fixtures::*;
pub use self::fixtures::{FIXTURE_HOLD_MARKER, FIXTURE_OPS, FIXTURE_PIPELINE_MARKER};
mod snapshot;
mod transport;
use self::transport::*;

pub const CREATE_TIMEOUT: Duration = Duration::from_secs(10);
/// `prompt.submit` / steer / interrupt / resume timeouts (fast RPCs; the
/// result is tiny — the actual output streams as events).
const SUBMIT_TIMEOUT: Duration = Duration::from_secs(30);
/// `session.events.since` replay timeout (mobile ReplayTracker 10 s).
const REPLAY_TIMEOUT: Duration = Duration::from_secs(10);
/// `process.list` / `process.kill` — fast RPCs (the prompt.submit timeout
/// shape; E1.3).
const PROCESS_CALL_TIMEOUT: Duration = SUBMIT_TIMEOUT;
/// `process.stop` — mobile parity: it rides `HermesWsClient.call()`, whose
/// default is REQUEST_TIMEOUT_MS = 120 s (it may stop many processes
/// server-side).
const PROCESS_STOP_TIMEOUT: Duration = Duration::from_secs(120);
/// E4.6 `session.usage` read timeout — a meter read, not a turn submit.
const USAGE_CALL_TIMEOUT: Duration = Duration::from_secs(10);
/// Q11 `slash.exec` timeout (mobile's slash worker gives up after 45 s).
const SLASH_EXEC_TIMEOUT: Duration = Duration::from_secs(45);
/// Q11 `commands.catalog` read timeout (a menu fill, not a turn).
const CATALOG_TIMEOUT: Duration = Duration::from_secs(10);

/// The active session + connection (loop-owned).
pub(crate) struct ActiveProfile {
    pub profile_id: String,
    pub ws: WsClient,
}

/// Local tolerant readers for the UNTYPED engine calls (the typed subset
/// stays in hermes-proto for the drift test; the engine decodes what IT
/// reads: session ids, the user-row binding, the resume messages).
pub(crate) mod wire {
    use serde::Deserialize;
    use serde_json::Value;

    /// `session.create` result.
    #[derive(Debug, Default, Deserialize)]
    pub struct CreatedSession {
        #[serde(default)]
        pub session_id: Option<String>,
        #[serde(default)]
        pub stored_session_id: Option<String>,
    }

    /// `session.resume` result (omit_messages unset → TranscriptMessage
    /// rows).
    #[derive(Debug, Default, Deserialize)]
    pub struct ResumedSession {
        #[serde(default)]
        pub session_id: Option<String>,
        #[serde(default)]
        pub messages: Option<Vec<Value>>,
    }

    /// `prompt.submit` result — status + the user-row binding.
    #[derive(Debug, Default, Deserialize)]
    pub struct SubmittedPrompt {
        // `status` rides the wire for parity with mobile; the engine acts
        // only on the user-row binding here.
        #[serde(default)]
        #[allow(dead_code)]
        pub status: Option<String>,
        #[serde(default)]
        pub user_row_id: Option<i64>,
    }

    /// `session.steer` / `session.redirect` result.
    #[derive(Debug, Default, Deserialize)]
    pub struct Correction {
        #[serde(default)]
        pub status: Option<String>,
    }

    /// `session.events.since` result (tolerant, mobile SessionEventsSince).
    #[derive(Debug, Default, Deserialize)]
    pub struct EventsSince {
        #[serde(default)]
        pub events: Option<Vec<Value>>,
        #[serde(default)]
        pub latest_seq: Option<i64>,
        #[serde(default)]
        pub truncated: Option<bool>,
        #[serde(default)]
        pub epoch: Option<String>,
    }
}

/// GUI-thread handle: ops enqueue, snapshots pump.
pub struct ChatEngine {
    rx: Arc<Mutex<mpsc::Receiver<ChatSnapshot>>>,
    ops: tio_mpsc::UnboundedSender<Inbox>,
    /// Fixture-channel clone — the tests/chatsmoke-only seed seam
    /// ([`ChatEngine::fixture_event`]); the run loop drops canned events
    /// unless fixture mode is on.
    #[allow(dead_code)] // consumed by the test/chatsmoke seam below
    fx_tx: tio_mpsc::Sender<GatewayEvent>,
    /// Q11: the slash-command catalog of the current connection (empty until
    /// `commands.catalog` answers; the desktop's static local set fills in).
    catalog: Arc<Mutex<Vec<slash::Entry>>>,
    /// Q23: the provider/model catalog (`model.options`), shared with the
    /// bridge for the model picker rows and the reasoning rule.
    models: Arc<Mutex<ModelOptionsResponse>>,
    /// The newest session switch (see [`ChatEngine::switch_gen`]).
    switch_gen: Arc<AtomicU64>,
    _rt: Runtime,
}

impl ChatEngine {
    pub fn new() -> Self {
        Self::with_config(EngineConfig::default())
    }

    /// Test/config variant: fixture mode, an injected credential source / ws
    /// config override, temp store dirs.
    pub fn with_config(cfg: EngineConfig) -> Self {
        let (snapshot_tx, rx) = mpsc::channel();
        let (ops_tx, ops_rx) = tio_mpsc::unbounded_channel();
        let (fixture_tx, fixture_rx) = tio_mpsc::channel(256);
        let rt = Runtime::new().expect("tokio runtime for the chat engine");
        let catalog = Arc::new(Mutex::new(Vec::new()));
        let models = Arc::new(Mutex::new(ModelOptionsResponse::default()));
        let switch_gen = Arc::new(AtomicU64::new(0));
        // Hermetic --selftest: no engine task (T2/T6/T7 parity — no sockets,
        // no config-dir side effects under that smoke).
        if !std::env::args().any(|arg| arg == "--selftest") {
            let task = engine_task(
                cfg,
                ops_tx.clone(),
                ops_rx,
                fixture_tx.clone(),
                fixture_rx,
                snapshot_tx,
                catalog.clone(),
                models.clone(),
                switch_gen.clone(),
            );
            rt.spawn(task.run());
        }
        ChatEngine {
            rx: Arc::new(Mutex::new(rx)),
            ops: ops_tx,
            fx_tx: fixture_tx,
            catalog,
            models,
            switch_gen,
            _rt: rt,
        }
    }

    /// The newest session switch. Every `resume_session` bumps it on the GUI
    /// thread at click time; the engine drops any resume whose generation is
    /// no longer the newest, and the bridge shows rows only for the newest.
    pub fn switch_gen(&self) -> u64 {
        self.switch_gen.load(Ordering::SeqCst)
    }

    /// Q11: the autocomplete rows for the composer text (see `slash::suggest`).
    pub fn slash_suggest(&self, text: &str) -> Vec<slash::Entry> {
        let catalog = self.catalog.lock().map(|g| g.clone()).unwrap_or_default();
        slash::suggest(text, &catalog)
    }

    /// Q23: the picker rows for the model picker's query (see
    /// `chat_model::model_rows`). `current` is the header's model label, so
    /// the row it names is flagged for the highlight.
    pub fn model_rows(&self, query: &str, current: &str) -> Vec<Value> {
        let providers = self
            .models
            .lock()
            .map(|g| g.providers.clone())
            .unwrap_or_default();
        chat_model::model_rows(&providers, query, Some(current))
    }

    /// Q23: switch the bound session's model (the picker's choice).
    pub fn set_session_model(&self, provider: &str, model: &str) {
        let _ = self.ops.send(Inbox::Op(ChatOp::SetSessionModel {
            spec: chat_model::model_set_value(provider, model),
            label: Some(chat_model::session_label(provider, model)),
            notify: false,
        }));
    }

    /// Q23: write the session's reasoning level (the picker's choice).
    pub fn set_reasoning(&self, level: &str) {
        let _ = self.ops.send(Inbox::Op(ChatOp::SetReasoning {
            value: level.to_owned(),
            scope: "session".to_owned(),
            enforce: true,
            notify: false,
        }));
    }

    /// Q23: refresh the model catalog (the picker opens with it loaded).
    pub fn refresh_models(&self) {
        let _ = self.ops.send(Inbox::Op(ChatOp::RefreshModels));
    }

    /// The public engine handle: answer a pending approval by choice.
    pub fn answer_approval(&self, prompt_id: &str, choice: &str) {
        let _ = self.ops.send(Inbox::Op(ChatOp::AnswerApproval {
            prompt_id: prompt_id.to_owned(),
            choice: choice.to_owned(),
        }));
    }

    /// The public engine handle: answer a pending clarify question.
    pub fn answer_clarify(&self, prompt_id: &str, text: &str) {
        let _ = self.ops.send(Inbox::Op(ChatOp::AnswerClarify {
            prompt_id: prompt_id.to_owned(),
            text: text.to_owned(),
        }));
    }

    /// Batch clarify (card Q10b): pick or unpick one choice of one question.
    pub fn toggle_clarify_choice(&self, prompt_id: &str, qid: &str, choice: &str) {
        let _ = self.ops.send(Inbox::Op(ChatOp::ClarifyToggle {
            prompt_id: prompt_id.to_owned(),
            qid: qid.to_owned(),
            choice: choice.to_owned(),
        }));
    }

    /// Batch clarify (card Q10b): replace one question's typed draft.
    pub fn set_clarify_text(&self, prompt_id: &str, qid: &str, text: &str) {
        let _ = self.ops.send(Inbox::Op(ChatOp::ClarifyText {
            prompt_id: prompt_id.to_owned(),
            qid: qid.to_owned(),
            text: text.to_owned(),
        }));
    }

    /// Batch clarify (card Q10b): submit every answer as one reply.
    pub fn submit_clarify(&self, prompt_id: &str) {
        let _ = self.ops.send(Inbox::Op(ChatOp::ClarifySubmit {
            prompt_id: prompt_id.to_owned(),
        }));
    }

    /// Clarify dismiss (card Q10b): the empty answer, no reply text.
    pub fn dismiss_clarify(&self, prompt_id: &str) {
        let _ = self.ops.send(Inbox::Op(ChatOp::ClarifyDismiss {
            prompt_id: prompt_id.to_owned(),
        }));
    }

    /// Fixture mode: emit the canned approval + clarify pair (card Q9).
    pub fn start_fixture_prompts(&self) {
        let _ = self.ops.send(Inbox::Op(ChatOp::FixturePrompts));
    }

    /// Tests only: a connection status change (Reconnecting, Connected, ...)
    /// through the fixture channel (card t_67bb7850).
    #[allow(dead_code)] // tests seam
    pub(crate) fn fixture_status(&self, status: ConnectionStatus) {
        let _ = self.ops.send(Inbox::Op(ChatOp::FixtureStatus(status)));
    }

    /// `--screenshot chat --auth-stale`: the fixture banner state (fixture mode only).
    pub fn start_fixture_auth_stale(&self) {
        let _ = self.ops.send(Inbox::Op(ChatOp::FixtureAuthStale));
    }

    /// Drained by the bridge pump on the GUI thread.
    pub fn receiver(&self) -> Arc<Mutex<mpsc::Receiver<ChatSnapshot>>> {
        self.rx.clone()
    }

    pub fn activate(&self, profile_id: &str) {
        let _ = self.ops.send(Inbox::Op(ChatOp::Activate {
            profile_id: profile_id.to_owned(),
        }));
    }

    pub fn send(&self, text: &str, steer: bool) {
        let _ = self.ops.send(Inbox::Op(ChatOp::Send {
            text: text.to_owned(),
            steer,
        }));
    }

    /// Composer Queue key: hold `text` until the running turn ends.
    pub fn queue(&self, text: &str) {
        let _ = self.ops.send(Inbox::Op(ChatOp::Queue {
            text: text.to_owned(),
        }));
    }

    pub fn interrupt(&self) {
        let _ = self.ops.send(Inbox::Op(ChatOp::Interrupt));
    }

    pub fn new_session(&self) {
        let _ = self.ops.send(Inbox::Op(ChatOp::NewSession));
    }

    /// Start a switch to `session_id`. Returns the switch generation, which
    /// is already the newest one when this returns (click time).
    pub fn resume_session(&self, session_id: &str) -> u64 {
        let generation = self.switch_gen.fetch_add(1, Ordering::SeqCst) + 1;
        let _ = self.ops.send(Inbox::Op(ChatOp::ResumeSession {
            session_id: session_id.to_owned(),
            generation,
        }));
        generation
    }

    pub fn reload_sessions(&self) {
        let _ = self.ops.send(Inbox::Op(ChatOp::ReloadSessions));
    }

    /// Chat menu "Export": request the stored session as a markdown file.
    pub fn export_session(&self) {
        let _ = self.ops.send(Inbox::Op(ChatOp::ExportSession));
    }

    pub fn start_fixture(&self) {
        let _ = self.ops.send(Inbox::Op(ChatOp::StartFixture));
    }

    // ── processes panel (E1.3) ─────────────────────────────────────────────

    /// Panel open / storedId change: pull the active session's `process.list`
    /// snapshot.
    pub fn refresh_processes(&self) {
        let _ = self.ops.send(Inbox::Op(ChatOp::RefreshProcesses));
    }

    /// Kill ONE background process (the row's stable id).
    pub fn kill_process(&self, process_id: &str) {
        let _ = self.ops.send(Inbox::Op(ChatOp::KillProcess {
            process_id: process_id.to_owned(),
        }));
    }

    /// `/stop` parity: interrupt the live turn + kill every background
    /// process (global `process.stop`, session_id omitted).
    pub fn stop_all_processes(&self) {
        let _ = self.ops.send(Inbox::Op(ChatOp::StopAllProcesses));
    }

    /// Tests/chatsmoke only: ONE canned gateway event through the fixture
    /// channel — the canned gateway's delivery pipe (the run loop drops it
    /// unless fixture mode is on, so a live session can never see it).
    #[allow(dead_code)] // tests/chatsmoke seam
    pub(crate) fn fixture_event(&self, event: GatewayEvent) {
        let _ = self.fx_tx.try_send(event);
    }
}

/// Build the engine task with the inbox it consumes.
#[allow(clippy::too_many_arguments)] // the handle-shared Arcs ride the constructor
fn engine_task(
    cfg: EngineConfig,
    ops_tx: tio_mpsc::UnboundedSender<Inbox>,
    inbox: tio_mpsc::UnboundedReceiver<Inbox>,
    fixture_tx: tio_mpsc::Sender<GatewayEvent>,
    fixture_rx: tio_mpsc::Receiver<GatewayEvent>,
    snapshot_tx: mpsc::Sender<ChatSnapshot>,
    catalog: Arc<Mutex<Vec<slash::Entry>>>,
    models: Arc<Mutex<ModelOptionsResponse>>,
    switch_gen: Arc<AtomicU64>,
) -> EngineTask {
    EngineTask {
        fixture: cfg.fixture,
        cfg,
        inbox_tx: ops_tx,
        inbox,
        fixture_tx,
        fixture_rx: Some(fixture_rx),
        snapshot_tx,
        catalog,
        models,
        picker_seq: 0,
        picker_request: String::new(),
        generation: 0,
        state: core::EngineState::default(),
        profile: None,
        store: None,
        profiles: None,
        sessions: Vec::new(),
        gateway_label: "disconnected",
        creating: false,
        parked: Vec::new(),
        sending: false,
        queue: crate::send_queue::SendQueue::default(),
        last_send_text: String::new(),
        last_send_at: 0,
        replay_busy: false,
        pending_restore: false,
        dirty: true,
        media_auth: None,
        processes: Vec::new(),
        fixture_processes: None,
        stop_seq: 0,
        fixture_turn: None,
        fixture_drop: false,
        clarify_inflight: HashSet::new(),
        stream_gate: StreamSegmentGate::default(),
        renewer: None,
        reauth: Reauth::default(),
        pending_export: None,
        switch_gen,
        rows_gen: 0,
        loading: false,
    }
}

/// The engine task. Mutates loop-owned state serially through the inbox.
struct EngineTask {
    fixture: bool,
    cfg: EngineConfig,
    /// Self-directed ops (resync) loop back through the same inbox.
    inbox_tx: tio_mpsc::UnboundedSender<Inbox>,
    inbox: tio_mpsc::UnboundedReceiver<Inbox>,
    fixture_tx: tio_mpsc::Sender<GatewayEvent>,
    fixture_rx: Option<tio_mpsc::Receiver<GatewayEvent>>,
    snapshot_tx: mpsc::Sender<ChatSnapshot>,
    /// Generation of the CURRENT ACTIVE profile; forwarders of replaced
    /// clients are dropped by tagging.
    generation: u64,
    state: core::EngineState,
    profile: Option<ActiveProfile>,
    store: Option<Store>,
    profiles: Option<ProfileStore>,
    sessions: Vec<SessionEntry>,
    gateway_label: &'static str,
    /// `session.create` in flight.
    creating: bool,
    /// Parked prompts while create is in flight (#969): (row id, text).
    parked: Vec<(String, String)>,
    /// A prompt delivery is outstanding.
    sending: bool,
    /// Composer sends held while a turn runs (card t_aaa23a8e), per session.
    queue: crate::send_queue::SendQueue,
    /// 0.5 s identical-submission suppression (mobile 3440-3443 mirror).
    last_send_text: String,
    last_send_at: i64,
    replay_busy: bool,
    /// The activate-time restore consumed.
    pending_restore: bool,
    dirty: bool,
    /// Gateway file-URL context of the current production connection (mobile
    /// `gatewayMediaUrl`); None for fixtures and the test seam, so `MEDIA:`
    /// files publish no URL there — mobile drops unresolvable directives.
    media_auth: Option<MediaAuth>,
    // ── processes panel (E1.3): loop-owned, NOT reducer state ──
    /// The panel rows of the last `process.list` snapshot (view-ready).
    processes: Vec<ProcessView>,
    /// Fixture mode: the canned process registry the canned gateway serves
    /// (mutated by canned kill/stop). None on the real path.
    fixture_processes: Option<Vec<ProcessEntry>>,
    /// Uniqueness seed for the stop-outcome notice keys (one per stop).
    stop_seq: u64,
    /// Spawned fixture-turn task handle (abort on interrupt — real-gateway
    /// parity: session.interrupt cancels the model call).
    fixture_turn: Option<tokio::task::JoinHandle<()>>,
    /// Drop canned fixture events until the next submit (interrupt residue
    /// already buffered in the fixture channel).
    fixture_drop: bool,
    /// Prompt ids with a canonical batch (`clarify.lock` run) in flight: a
    /// second submit for the same card is ignored (mobile single-flight).
    clarify_inflight: HashSet<String>,
    /// Chat export result waiting for the next snapshot flush (one-shot).
    pending_export: Option<ExportFile>,
    /// The newest session switch (shared with the handle; see
    /// `ChatEngine::switch_gen`).
    switch_gen: Arc<AtomicU64>,
    /// The switch generation the transcript rows in `state` belong to.
    rows_gen: u64,
    /// A session switch is loading its history (no rows ready yet).
    loading: bool,
    /// Q11: the slash-command catalog shared with the chat bridge.
    catalog: Arc<Mutex<Vec<slash::Entry>>>,
    /// Q23: the model catalog shared with the chat bridge (see `ChatEngine`).
    models: Arc<Mutex<ModelOptionsResponse>>,
    /// Q23: how many picker requests this run has published, and the last one
    /// (the snapshot's `picker_request`; a new value per request).
    picker_seq: u64,
    picker_request: String,
    /// Stamped stream dedupe (mobile StreamSegmentGate, #382): drops the
    /// re-sent chunks of a reconnect or replay. Reset on profile wiring.
    stream_gate: StreamSegmentGate,
    /// Card t_30973a07: the silent-renewal seam of the live connection (None
    /// for fixtures and seams without one) and its one-renewal bookkeeping.
    renewer: Option<Renewer>,
    reauth: Reauth,
}

/// Card t_30973a07: per-generation renewal bookkeeping. `connected` = the
/// session has been live in this generation; `spent` = the one renewal is
/// used up; `inflight` = a renewal (and its reconnect) is running.
#[derive(Default)]
pub(super) struct Reauth {
    connected: bool,
    spent: bool,
    inflight: bool,
}

impl EngineTask {
    // ── ops ───────────────────────────────────────────────────────────────

    // ── processes panel (E1.3) ─────────────────────────────────────────────

    // ── approvals + clarify (card Q9) ─────────────────────────────────────

    // ── gateway plumbing ──────────────────────────────────────────────────

    // ── store plumbing ────────────────────────────────────────────────────

    // ── fixture gateway (--chatsmoke: canned, no sockets, no stores) ──────
}

#[cfg(test)]
mod load_bench;
#[cfg(test)]
mod tests;

/// Read-only worker view (card t_d9c20e3c): the selected saved profile's WS
/// config and credential, built the same way the chat engine's activate
/// builds them. The watcher opens its OWN socket and never shares the chat
/// engine's session state.
pub(crate) fn selected_watch_wire() -> Result<(WsConfig, Box<dyn CredentialSource>), String> {
    let profiles = hermes_store::ProfileStore::open_default()
        .map_err(|e| format!("profile store unavailable: {e}"))?;
    let snapshot = profiles.snapshot();
    let profile = snapshot
        .selected()
        .cloned()
        .ok_or_else(|| "No saved connection profile — connect on the Connect screen.".to_owned())?;
    let secrets = profiles.secrets_for(&profile.id);
    let auth = transport::WireAuth::from_profile(&profile, &secrets);
    let ws_config = WsConfig::new(auth.endpoint.to_string());
    let credential: Box<dyn CredentialSource> = Box::new(CallbackSource::new(move |_generation| {
        let auth = auth.clone();
        Box::pin(async move { auth.acquire().await })
    }));
    Ok((ws_config, credential))
}
