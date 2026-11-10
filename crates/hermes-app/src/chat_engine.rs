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
use std::sync::mpsc;
use std::time::Duration;

use crate::chat_export::{self, ExportFile};
use crate::slash::{self, Local, Route};
use hermes_proto::jsonrpc2::EventEnvelope;
use hermes_proto::methods::{
    APPROVAL_PENDING, APPROVAL_RESPOND, CLARIFY_LOCK, CONFIG_SET, PROCESS_KILL, PROCESS_LIST,
    PROCESS_STOP, SESSION_USAGE,
};
use hermes_proto::params::{
    ApprovalAnswer, ApprovalPendingParams, ApprovalRespondParams, ClarifyAnswer, ClarifyLockParams,
    ClarifyLockResult, ClarifyQuestion, ConfigSetParams, DESKTOP_SESSION_SOURCE, ProcessEntry,
    ProcessKillParams, ProcessKillResult, ProcessListParams, ProcessListResult, ProcessStopResult,
    SessionCorrectionParams, SessionCreateParams, SessionInterruptParams, SessionResumeParams,
    SessionUsageParams, SessionUsageResult,
};
use hermes_proto::rest::{AuthMode, RestClient, RestError, ServerEndpoint};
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
    self as core, ChatOp, ChatSnapshot, EngineConfig, GatewayEvent, ProcessView, SessionEntry,
    TimedEvent, WriteAction, build_canonical_rows, merge_canonical_rows, new_row_id, now_ms,
    parse_gateway_event,
};
use crate::chat_prompts::{
    ClarifyLock, ClarifyPrompt, PendingPrompt, PromptKind, approval_prompt, approval_record,
    clarify_prompt, clarify_prompt_from_request, clarify_record, toggle_choice,
};
use crate::connect::AUTH_STALE_MESSAGE;
use crate::media::{self, MediaAuth};
use crate::stream_gate::{Admission, StreamSegmentGate, stamp_of, turn_id_of};

/// `session.create` safety timeout (mobile ChatViewModel 5215-5225 parity).
mod export;
mod prompts;
mod queue;
mod sends;
mod events;
mod commands;
mod meter;
mod session;
mod answers;
mod processes;
mod submit;
use self::submit::*;
mod fixtures;
pub use self::fixtures::{FIXTURE_HOLD_MARKER, FIXTURE_OPS};
use self::fixtures::*;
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
            );
            rt.spawn(task.run());
        }
        ChatEngine {
            rx: Arc::new(Mutex::new(rx)),
            ops: ops_tx,
            fx_tx: fixture_tx,
            catalog,
            _rt: rt,
        }
    }

    /// Q11: the autocomplete rows for the composer text (see `slash::suggest`).
    pub fn slash_suggest(&self, text: &str) -> Vec<slash::Entry> {
        let catalog = self.catalog.lock().map(|g| g.clone()).unwrap_or_default();
        slash::suggest(text, &catalog)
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

    pub fn resume_session(&self, session_id: &str) {
        let _ = self.ops.send(Inbox::Op(ChatOp::ResumeSession {
            session_id: session_id.to_owned(),
        }));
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
fn engine_task(
    cfg: EngineConfig,
    ops_tx: tio_mpsc::UnboundedSender<Inbox>,
    inbox: tio_mpsc::UnboundedReceiver<Inbox>,
    fixture_tx: tio_mpsc::Sender<GatewayEvent>,
    fixture_rx: tio_mpsc::Receiver<GatewayEvent>,
    snapshot_tx: mpsc::Sender<ChatSnapshot>,
    catalog: Arc<Mutex<Vec<slash::Entry>>>,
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
        pending_export: None,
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
    /// Q11: the slash-command catalog shared with the chat bridge.
    catalog: Arc<Mutex<Vec<slash::Entry>>>,
    /// Stamped stream dedupe (mobile StreamSegmentGate, #382): drops the
    /// re-sent chunks of a reconnect or replay. Reset on profile wiring.
    stream_gate: StreamSegmentGate,
}

impl EngineTask {
    fn ws(&self) -> Option<&WsClient> {
        self.profile.as_ref().map(|p| &p.ws)
    }

    fn active_runtime(&self) -> Option<String> {
        let runtime = &self.state.runtime_id;
        (!runtime.is_empty()).then(|| runtime.clone())
    }

    /// A chat turn is genuinely open (the `turning` predicate — one source
    /// for the snapshot and the interrupt-sentinel guard).
    fn turn_open(&self) -> bool {
        self.state.streaming.is_some() || self.sending || !self.parked.is_empty()
    }

    /// The inbox loop: strictly serial reduction, one snapshot per message.
    async fn run(mut self) {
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

    fn can_submit(&self) -> bool {
        // Fixture mode IS usable (canned gateway; no profile is wired).
        self.fixture || (self.profile.is_some() && self.gateway_label == "connected")
    }

    fn schedule_resync(&mut self, reason: &str) {
        self.state.error = format!("Transcript resync required: {reason}");
        let stored = self.state.stored_id.clone();
        if !stored.is_empty() {
            let _ = self
                .inbox_tx
                .send(Inbox::Op(ChatOp::ResumeSession { session_id: stored }));
        }
        self.mark_dirty();
    }

    // ── ops ───────────────────────────────────────────────────────────────

    async fn handle_op(&mut self, op: ChatOp) {
        match op {
            ChatOp::Activate { profile_id } => self.activate(profile_id).await,
            ChatOp::Send { text, steer } => self.op_send(text, steer).await,
            ChatOp::Queue { text } => self.op_queue(text).await,
            ChatOp::Interrupt => self.op_interrupt().await,
            ChatOp::NewSession => self.reset_for_new_session(),
            ChatOp::ResumeSession { session_id } => {
                // Same drop-on-switch rule (the switch intent, before the
                // flow — mobile's poll refreshes into the new session but
                // the desktop has no cadence).
                self.processes.clear();
                let _ = self.resume_flow(session_id).await;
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
        }
    }

    // ── processes panel (E1.3) ─────────────────────────────────────────────

    // ── approvals + clarify (card Q9) ─────────────────────────────────────

    // ── gateway plumbing ──────────────────────────────────────────────────

    // ── store plumbing ────────────────────────────────────────────────────

    // ── fixture gateway (--chatsmoke: canned, no sockets, no stores) ──────

}

#[cfg(test)]
mod tests;
