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

const FX_STORED_ID: &str = "fx-stored";
const FX_RUNTIME_ID: &str = "fx-runtime";

/// Canned `session.usage` for the --chatsmoke gateway (E4.6): the meter shows
/// real-shaped numbers without a live dashboard.
fn fixture_usage() -> SessionUsageResult {
    SessionUsageResult {
        model: Some("fixture-model".to_owned()),
        input: Some(1_200),
        output: Some(340),
        calls: Some(2),
        compressions: Some(0),
        context_used: Some(4_800),
        context_max: Some(200_000),
        context_percent: Some(2),
        cache_hit_pct: Some(35),
        avg_latency_s: Some(1.2),
        avg_tps: Some(9.5),
        cost_usd: Some(0.0042),
        cost_status: Some("estimated".to_owned()),
        ..SessionUsageResult::default()
    }
}

/// The fixture wire log (fixture mode ONLY): one pre-formatted
/// `<method> <compact params json>` line per process op the fixture path
/// builds — the exact shape the real path would send. Consumed by the
/// engine tests + the chatsmoke driver (bridge `fixtureOps`): the wire-shape
/// proof without sockets (T8 fixture discipline — fixture mode is
/// deliberately transport-free). Production never appends.
pub static FIXTURE_OPS: Mutex<Vec<String>> = Mutex::new(Vec::new());

/// Append one fixture wire call (fixture ops only).
fn record_fixture_call(method: &str, params: &Value) {
    let encoded = serde_json::to_string(params).unwrap_or_else(|_| "<unserializable>".into());
    FIXTURE_OPS
        .lock()
        .expect("fixture ops log poisoned")
        .push(format!("{method} {encoded}"));
}

/// Engine inbox: strictly serial on the engine task (no shared locks).
enum Inbox {
    Op(ChatOp),
    /// A WS frame classified by the T5 client, tagged with the client
    /// generation (stale forwarders of replaced clients drop).
    Incoming {
        generation: u64,
        incoming: WsIncoming,
    },
    Status {
        generation: u64,
        status: ConnectionStatus,
    },
    /// The event sink lagged — events were missed; the transcript resyncs.
    Lagged {
        generation: u64,
    },
    /// --chatsmoke canned fixture events (generation-free; the forwarder
    /// feeds THEM through the same inbox so the reducer stays serial).
    Fixture(GatewayEvent),
}

/// The active session + connection (loop-owned).
pub(crate) struct ActiveProfile {
    pub profile_id: String,
    pub ws: WsClient,
}

/// Per-generation WS credential acquisition — the engine's seam into
/// hermes-proto's `CallbackSource`. Token mode re-mints the SPA token per
/// generation (mobile `DashboardSessionTokenRefresher` parity) with the
/// stored token as the fallback; ticket mode mints `api/auth/ws-ticket` WITH
/// the stored session cookie (the shipped TicketSource cannot carry one —
/// T7 stores the cookie instead).
#[derive(Clone)]
struct WireAuth {
    endpoint: ServerEndpoint,
    ticket: bool,
    token: Option<String>,
    cookie: Option<String>,
}

impl WireAuth {
    pub fn from_profile(profile: &ConnectionProfile, secrets: &ProfileSecrets) -> WireAuth {
        let endpoint = ServerEndpoint::parse(&profile.base_url).unwrap_or_else(|_| {
            // An unparseable saved URL is a connect-screen concern; the chat
            // engine still opens with a dead-endpoint credential path.
            ServerEndpoint::parse("http://127.0.0.1:1").expect("fallback endpoint")
        });
        WireAuth {
            endpoint,
            ticket: profile.auth_mode == ProfileAuthMode::Ticket,
            token: secrets.token.clone(),
            cookie: secrets.session_cookie.clone(),
        }
    }

    /// Gateway file-URL context: the dashboard token in token mode only (a
    /// gated profile authenticates by cookie, which the file URL never carries).
    pub fn media(&self) -> MediaAuth {
        MediaAuth {
            endpoint: self.endpoint.clone(),
            token: if self.ticket {
                None
            } else {
                self.token.clone()
            },
        }
    }

    pub async fn acquire(&self) -> Result<Credential, CredentialError> {
        if self.ticket {
            let cookie = self.cookie.clone().filter(|c| !c.trim().is_empty());
            let Some(cookie) = cookie else {
                return Err(CredentialError::AuthExpired(
                    "gated profile has no session cookie — sign in again".into(),
                ));
            };
            let rest = RestClient::builder(self.endpoint.clone())
                .auth_mode(AuthMode::Basic {
                    username: String::new(),
                    password: String::new(),
                })
                .build()
                .map_err(|e| CredentialError::Rejected(e.to_string()))?;
            rest.set_session_cookie(Some(&cookie));
            // Gated ticket mint (mobile WsTransport.requestWsTicket): the
            // fresh cookie in the jar; classification mirrors mobile —
            // 401/403 terminal, 408/429/5xx + transport transient, else
            // rejected (no auto retry loop anywhere).
            let minted: WsTicket = rest
                .post_json("api/auth/ws-ticket", &json!({}))
                .await
                .map_err(credential_error_from_rest)?;
            if minted.ticket.trim().is_empty() {
                return Err(CredentialError::Rejected("blank ticket".into()));
            }
            return Ok(Credential {
                param: WsAuthParam::Ticket,
                value: minted.ticket,
            });
        }
        // Token mode: SPA re-mint first (loopback tokens regenerate per
        // server start), stored token as fallback.
        let mint = RestClient::builder(self.endpoint.clone())
            .build()
            .map_err(|e| CredentialError::Rejected(e.to_string()))?;
        match mint.refresh_spa_token().await {
            Ok(token) => Ok(Credential {
                param: WsAuthParam::Token,
                value: token,
            }),
            Err(_) => {
                let stored = self.token.clone().unwrap_or_default();
                if stored.trim().is_empty() {
                    return Err(CredentialError::AuthExpired(
                        "no session token available — connect again".into(),
                    ));
                }
                Ok(Credential {
                    param: WsAuthParam::Token,
                    value: stored,
                })
            }
        }
    }
}

/// The gated ws-ticket wire shape (T5's `WsTicketResponse` decode, local).
#[derive(Debug, Default, serde::Deserialize)]
struct WsTicket {
    #[serde(default)]
    ticket: String,
    /// Kept for wire-shape parity; the mint re-runs per generation.
    #[serde(default)]
    #[allow(dead_code)]
    ttl_seconds: Option<i64>,
}

/// Q8: the desktop notice a gateway event may warrant. A completed turn
/// notifies with its reply; a failed turn with the error. Everything else
/// (streaming ticks, tool events, …) is not a notice.
fn desktop_notice(
    event: &GatewayEvent,
    title: &str,
    session_key: &str,
) -> Option<crate::notify::Notice> {
    match event {
        GatewayEvent::MessageComplete { text, .. } => Some(crate::notify::Notice::TurnDone {
            session_key: session_key.to_owned(),
            title: title.to_owned(),
            text: text.clone(),
        }),
        GatewayEvent::GatewayError { message } => Some(crate::notify::Notice::TurnError {
            session_key: session_key.to_owned(),
            title: title.to_owned(),
            message: message
                .clone()
                .unwrap_or_else(|| "Unknown gateway error".into()),
        }),
        _ => None,
    }
}

/// Map a REST failure to the credential classification (mobile mapping).
fn credential_error_from_rest(err: RestError) -> CredentialError {
    match &err {
        RestError::AuthExpired { .. } => CredentialError::AuthExpired(err.to_string()),
        RestError::Connection { .. } => CredentialError::Transient(err.to_string()),
        RestError::Http { code, .. } => {
            if *code == 401 || *code == 403 {
                CredentialError::AuthExpired(err.to_string())
            } else if *code == 408 || *code == 429 || *code >= 500 {
                CredentialError::Transient(err.to_string())
            } else {
                CredentialError::Rejected(err.to_string())
            }
        }
        _ => CredentialError::Rejected(err.to_string()),
    }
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

    fn mark_dirty(&mut self) {
        self.dirty = true;
    }

    fn flush(&mut self) {
        if !self.dirty {
            return;
        }
        self.dirty = false;
        let turning = self.turn_open();
        let snapshot = ChatSnapshot {
            rows: self.snapshot_rows(),
            active: !self.state.stored_id.is_empty(),
            stored_id: self.state.stored_id.clone(),
            title: self.state.title.clone(),
            gateway_label: self.gateway_label,
            can_submit: self.can_submit(),
            turning,
            status_label: self.state.status_label.clone(),
            thinking_label: crate::chat::thinking_label(&self.state.rows, turning),
            error: self.state.error.clone(),
            error_auth_stale: self.state.error_auth_stale,
            error_offers_new_chat: self.state.error == NOT_OWNED_ERROR_TEXT,
            sessions: self.sessions.clone(),
            processes: self.processes.clone(),
            proc_running_count: core::running_process_count(&self.processes),
            prompts: self.state.prompts.clone(),
            usage: crate::usage::meter_for_session(
                self.state.usage.as_ref(),
                self.state.usage_unavailable,
                self.state.session_model.as_deref(),
            ),
            export: self.pending_export.take(),
            session_model: self.state.session_model.clone(),
        };
        let _ = self.snapshot_tx.send(snapshot);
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

    /// E4.6: request the cumulative `session.usage` for the bound runtime
    /// session. Non-blocking: the call runs on a spawned task holding a clone
    /// of the WS handle (same socket) and posts its result back through the
    /// inbox, so the turn loop never waits on it. Failures are suppressed from
    /// the shared RPC error banner and land only in the meter.
    fn request_usage(&self) {
        let Some(runtime_id) = self.active_runtime() else {
            return;
        };
        let inbox = self.inbox_tx.clone();
        if self.fixture {
            let usage = Some(Box::new(fixture_usage()));
            let _ = inbox.send(Inbox::Op(ChatOp::UsageFetched { runtime_id, usage }));
            return;
        }
        let Some(ws) = self.ws().cloned() else {
            return;
        };
        let params = serde_json::to_value(SessionUsageParams {
            session_id: runtime_id.clone(),
            profile: None,
        })
        .unwrap_or_else(|_| json!({}));
        tokio::spawn(async move {
            let usage = ws
                .call_with_options(SESSION_USAGE.name, params, USAGE_CALL_TIMEOUT, true)
                .await
                .ok()
                .and_then(|raw| serde_json::from_value::<SessionUsageResult>(raw).ok())
                .map(Box::new);
            let _ = inbox.send(Inbox::Op(ChatOp::UsageFetched { runtime_id, usage }));
        });
    }

    /// Chat export (mobile `chat_menu_export_chat`): `session.export` for the
    /// stored session, `format: md`, `redact: true`. Non-blocking, like the
    /// usage read: the call runs on a spawned task and posts its result back.
    fn request_export(&mut self) {
        let stored = self.state.stored_id.clone();
        if stored.is_empty() {
            self.fail_error("Nothing to export yet: send a message first.");
            return;
        }
        if self.fixture {
            let file = chat_export::fixture_export();
            let _ = self
                .inbox_tx
                .send(Inbox::Op(ChatOp::ExportFetched { result: Ok(file) }));
            return;
        }
        let Some(ws) = self.ws().cloned() else {
            self.fail_error("Connect to a dashboard first (Connect screen).");
            return;
        };
        let inbox = self.inbox_tx.clone();
        let params = chat_export::export_params(&stored);
        tokio::spawn(async move {
            let result = ws
                .call(chat_export::EXPORT_METHOD, params)
                .await
                .map_err(|e| e.to_string())
                .and_then(|raw| chat_export::parse_export(&raw));
            let _ = inbox.send(Inbox::Op(ChatOp::ExportFetched { result }));
        });
    }

    /// Apply a `session.export` result: a file waits for the bridge's save
    /// dialog (next snapshot); a failure lands on the chat error line.
    fn on_export_fetched(&mut self, result: Result<ExportFile, String>) {
        match result {
            Ok(file) => self.pending_export = Some(file),
            Err(message) => self.state.error = message,
        }
        self.mark_dirty();
    }

    /// Apply a `session.usage` request result. A result for a binding that
    /// has since changed (session switch / runtime re-resume) is dropped.
    /// Failure keeps the last merged values and flags the meter only.
    fn on_usage_fetched(&mut self, runtime_id: String, usage: Option<Box<SessionUsageResult>>) {
        if runtime_id != self.state.runtime_id {
            return;
        }
        match usage {
            Some(usage) => self.state.apply_usage(*usage),
            None => self.state.usage_unavailable = true,
        }
        self.mark_dirty();
    }

    /// Open-or-reuse both stores; a failure surfaces in the error field (the
    /// chat stays usable as soon as the stores open).
    fn open_stores(&mut self) -> Option<String> {
        if self.store.is_none() {
            let opened = match &self.cfg.store_dir {
                Some(dir) => Store::open(dir.join("chat.db")),
                None => Store::open_default(),
            };
            match opened {
                Ok(store) => self.store = Some(store),
                Err(e) => return Some(format!("chat store unavailable: {e}")),
            }
        }
        if self.profiles.is_none() {
            let opened = match &self.cfg.profiles_dir {
                Some(dir) => ProfileStore::open(dir),
                None => ProfileStore::open_default(),
            };
            match opened {
                Ok(profiles) => self.profiles = Some(profiles),
                Err(e) => return Some(format!("profile store unavailable: {e}")),
            }
        }
        None
    }

    /// Attach to a saved connection profile (secrets via the profile store).
    /// Production path: the profile MUST exist. With BOTH injected seams
    /// (credential + ws config — the live-e2e / loopback-test path) the
    /// profile store is skipped.
    async fn activate(&mut self, profile_id: String) {
        // Fixture mode (--demo, --screenshot, --chatsmoke) owns the state:
        // the page's activate("") must not look for a saved profile and
        // show the "No saved connection profile" error over the fixture.
        if self.fixture {
            return;
        }
        let test_seam = self.cfg.credential.is_some() && self.cfg.ws_config.is_some();
        if test_seam {
            // Both stores open from the OVERRIDDEN dirs (hermetic for the
            // live-e2e/engine tests; production runs never use the seam).
            if let Some(error) = self.open_stores() {
                self.state.error = error;
                self.mark_dirty();
                return;
            }
            let credential = self.cfg.credential.take().expect("seam checked");
            let ws_config = self.cfg.ws_config.take().expect("seam checked");
            self.wire_profile(credential, ws_config, profile_id);
            return;
        }
        if let Some(error) = self.open_stores() {
            self.state.error = error;
            self.mark_dirty();
            return;
        }
        if let Some(active) = &self.profile
            && active.profile_id == profile_id
        {
            // Re-activate: the explicit connect() is also the AUTH_EXPIRED
            // way back in (mobile connect() parity).
            active.ws.connect();
            self.mark_dirty();
            return;
        }
        let profiles = self.profiles.as_ref().expect("profiles opened");
        let snapshot = profiles.snapshot();
        let profile = if profile_id.is_empty() {
            snapshot.selected().cloned()
        } else {
            snapshot.by_id(&profile_id).cloned()
        };
        let Some(profile) = profile else {
            self.state.error =
                "No saved connection profile — connect on the Connect screen.".into();
            self.mark_dirty();
            return;
        };
        let secrets = self
            .profiles
            .as_ref()
            .expect("profiles opened")
            .secrets_for(&profile.id);
        let auth = WireAuth::from_profile(&profile, &secrets);
        self.media_auth = Some(auth.media());
        let ws_config = WsConfig::new(auth.endpoint.to_string());
        let credential: Box<dyn CredentialSource> =
            Box::new(CallbackSource::new(move |_generation| {
                let auth = auth.clone();
                Box::pin(async move { auth.acquire().await })
            }));
        self.wire_profile(credential, ws_config, profile.id.clone());
    }

    /// Spawn the ws client + its inbox forwarders (status + events), record
    /// the ActiveProfile, mark the registry + restore flows pending.
    fn wire_profile(
        &mut self,
        credential: Box<dyn CredentialSource>,
        ws_config: WsConfig,
        profile_id: String,
    ) {
        let generation = self.generation + 1;
        self.generation = generation;
        // Scope change: the dedupe history belongs to the previous profile.
        self.stream_gate.reset();
        let ws = WsClient::spawn_boxed(ws_config, credential);
        // First connect of the fresh generation: spawn_boxed starts
        // DISCONNECTED on purpose (mobile parity — the explicit connect() is
        // the only way in; re-activate's connect() above is the AUTH_EXPIRED
        // exit). Without this a fresh activation never opens a socket and
        // can_submit stays false forever (T11 live-e2e catch).
        ws.connect();
        // Status forwarder.
        let mut status_rx = ws.subscribe_status();
        let status_inbox = self.inbox_tx.clone();
        tokio::spawn(async move {
            loop {
                if status_rx.changed().await.is_err() {
                    break;
                }
                let status = *status_rx.borrow();
                if status_inbox
                    .send(Inbox::Status { generation, status })
                    .is_err()
                {
                    break;
                }
            }
        });
        // Event forwarder (the Lagged recovery is the resync op).
        let mut events_rx = ws.subscribe_events();
        let events_inbox = self.inbox_tx.clone();
        tokio::spawn(async move {
            loop {
                match events_rx.recv().await {
                    Ok(incoming) => {
                        if events_inbox
                            .send(Inbox::Incoming {
                                generation,
                                incoming,
                            })
                            .is_err()
                        {
                            break;
                        }
                    }
                    Err(broadcast::error::RecvError::Lagged(_)) => {
                        let _ = events_inbox.send(Inbox::Lagged { generation });
                        break;
                    }
                    Err(broadcast::error::RecvError::Closed) => break,
                }
            }
        });
        self.profile = Some(ActiveProfile { profile_id, ws });
        self.pending_restore = true;
        // Q11: a new connection starts with no catalog; the Connected status
        // fetches it again (see handle_status).
        if let Ok(mut guard) = self.catalog.lock() {
            guard.clear();
        }
        self.mark_dirty();
    }

    async fn op_send(&mut self, text: String, steer: bool) {
        // Q11: a slash line is a command, never chat text (mobile
        // handleSlashCommand runs before any prompt path).
        if text.trim_start().starts_with('/') {
            self.op_slash(text).await;
            return;
        }
        // Fixture mode has NO wired profile (canned gateway) — the profile
        // guard is for the real path only.
        if !self.fixture && self.profile.is_none() {
            self.state.error = "Connect to a dashboard first (Connect screen).".into();
            self.mark_dirty();
            return;
        }
        if text.trim().is_empty() {
            return;
        }
        // 0.5 s identical-submission suppression (mobile 3440-3443): a
        // double-tap Enter must not double-send (steer path included).
        let now = now_ms();
        if self.last_send_text == text && now.saturating_sub(self.last_send_at) < 500 {
            return;
        }
        self.last_send_text = text.clone();
        self.last_send_at = now;
        // User row first (persist-then-send parity); failed dispatch removes
        // the unconfirmed row again.
        let mut writes = Vec::new();
        let row_id = self.state.append_user_row(&mut writes, &text);
        self.run_writes(writes);
        self.mark_dirty();
        if self.fixture {
            if !steer {
                // "hold the turn" (chat screenshot --thinking): the canned tool
                // never completes, so the indicator's running state stays on screen.
                self.spawn_fixture_turn(text.contains(FIXTURE_HOLD_MARKER));
            }
            return;
        }
        if steer && self.state.streaming.is_some() {
            self.send_steer(&text, row_id).await;
        } else {
            self.deliver(text, row_id).await;
        }
    }

    /// Composer Queue key (card t_aaa23a8e). While a turn runs the text joins
    /// the bound session's FIFO; it is shown as a pending row until
    /// `pump_queue` sends it. Idle, slash and blank input take the Send path.
    async fn op_queue(&mut self, text: String) {
        if !self.turn_open() || text.trim_start().starts_with('/') || text.trim().is_empty() {
            self.op_send(text, false).await;
            return;
        }
        let session = self.state.stored_id.clone();
        self.queue.push(&session, text);
        self.mark_dirty();
    }

    /// Send the oldest queued message of the bound session once its turn is
    /// over (and the gateway is usable). Runs after every inbox message, so
    /// the head goes out as soon as the turn-end event closes the turn.
    async fn pump_queue(&mut self) {
        if self.turn_open() || !self.can_submit() {
            return;
        }
        let session = self.state.stored_id.clone();
        let Some(next) = self.queue.pop_front(&session) else {
            return;
        };
        let mut writes = Vec::new();
        let row_id = self.state.append_user_row(&mut writes, &next.text);
        self.run_writes(writes);
        self.mark_dirty();
        if self.fixture {
            self.spawn_fixture_turn(next.text.contains(FIXTURE_HOLD_MARKER));
            return;
        }
        self.deliver(next.text, row_id).await;
    }

    /// Transcript rows plus the bound session's pending queued sends (user
    /// rows with status `queued`; they persist only once they are sent).
    fn snapshot_rows(&self) -> Vec<crate::chat::RowView> {
        let media_auth = self.media_auth.as_ref();
        let mut rows: Vec<crate::chat::RowView> = self
            .state
            .rows
            .iter()
            .map(|row| {
                let mut row = row.clone();
                row.media = media::resolve_urls(&row.media, media_auth);
                row
            })
            .collect();
        rows.extend(
            self.queue
                .pending(&self.state.stored_id)
                .map(|queued| crate::chat::RowView {
                    id: format!("queued-{}", queued.id),
                    kind: crate::chat::KIND_USER,
                    text: crate::chat::escape_html(&queued.text),
                    status: "queued",
                    key: String::new(),
                    code_blocks: Vec::new(),
                    raw: queued.text.clone(),
                    timestamp: 0,
                    reasoning: String::new(),
                    detail: String::new(),
                    preview: String::new(),
                    image_path: String::new(),
                    media: Vec::new(),
                }),
        );
        rows
    }

    /// Deliver a prompt: create the session when nothing is bound (+ park,
    /// issue #969), re-resume a stale runtime, then submit in FIFO order.
    /// Failed dispatches remove their unconfirmed user row.
    async fn deliver(&mut self, text: String, row_id: String) {
        if self.state.runtime_id.is_empty() {
            if self.creating {
                // Park until the in-flight create resolves (#969).
                self.parked.push((row_id, text));
                self.mark_dirty();
                return;
            }
            // Fresh chat: park the prompt while create runs.
            self.parked.push((row_id, text));
            match self.create_session().await {
                Some((runtime, stored)) => {
                    self.bind_session(&stored, &runtime);
                }
                None => {
                    for (parked_row, _) in std::mem::take(&mut self.parked) {
                        self.remove_live_row(&parked_row).await;
                    }
                    return;
                }
            }
            for (row_id, text) in std::mem::take(&mut self.parked) {
                let outcome = self.submit_prompt(&text, row_id.clone()).await;
                self.settle_submit(&row_id, outcome).await;
            }
            return;
        }
        if self.state.runtime_stale {
            // The runtime binding was reclaimed (gateway restart): re-resume
            // the stored session first for a fresh runtime id.
            let stored = self.state.stored_id.clone();
            if !self.resume_flow(stored).await {
                self.remove_live_row(&row_id).await;
                return;
            }
        }
        let outcome = self.submit_prompt(&text, row_id.clone()).await;
        self.settle_submit(&row_id, outcome).await;
    }

    /// `session.create {source:"desktop"}` with the 10 s guard.
    async fn create_session(&mut self) -> Option<(String, String)> {
        self.creating = true;
        let result = self
            .ws()
            .expect("profile checked by deliver")
            .call_with_timeout(
                "session.create",
                serde_json::to_value(SessionCreateParams {
                    source: Some(DESKTOP_SESSION_SOURCE.to_owned()),
                    ..SessionCreateParams::default()
                })
                .unwrap_or_else(|_| json!({})),
                CREATE_TIMEOUT,
            )
            .await;
        self.creating = false;
        match result {
            Ok(raw) => match serde_json::from_value::<wire::CreatedSession>(raw) {
                Ok(decoded) => {
                    let runtime_id = decoded.session_id.unwrap_or_default();
                    let stored_id = decoded.stored_session_id.unwrap_or_default();
                    if runtime_id.is_empty() || stored_id.is_empty() {
                        self.fail_error("session.create returned no session ids.");
                        None
                    } else {
                        Some((runtime_id, stored_id))
                    }
                }
                Err(e) => {
                    self.fail_error(format!("session.create decode failed: {e}"));
                    None
                }
            },
            Err(_) => {
                self.fail_error("Session creation failed or timed out.");
                None
            }
        }
    }

    /// Bind the freshly created session: the FIRST binding keeps the composed
    /// rows (their store entries re-key via `Rekey`), later bindings reset
    /// (a real session switch). Also registers the session.
    fn bind_session(&mut self, stored: &str, runtime: &str) {
        let first_bind = self.state.stored_id.is_empty();
        if self.state.stored_id != stored {
            if first_bind {
                self.state.stored_id = stored.to_owned();
            } else {
                self.state.reset_for_session(stored);
            }
        }
        self.state.bind_runtime(runtime, false);
        let mut writes = vec![WriteAction::UpsertSession(SessionRecord {
            session_id: stored.to_owned(),
            title: String::new(),
            created_at: now_ms(),
            updated_at: now_ms(),
        })];
        if first_bind {
            for row in self.state.rows.clone() {
                writes.push(WriteAction::Rekey {
                    id: row.id.clone(),
                    to_session: stored.to_owned(),
                });
            }
        }
        self.run_writes(writes);
        self.mark_dirty();
        self.request_usage(); // E4.6: meter read on session open
    }

    /// The user-row canonical binding: `prompt.submit.user_row_id` re-keys
    /// the live row onto the canonical row id (mobile keeps live id +
    /// restId separately; the desktop MVP re-keys — recorded decision).
    async fn bind_user_row(&mut self, live_id: String, row_key: i64) {
        let canonical = format!("rest-{}-{}", self.state.stored_id, row_key);
        if let Some(idx) = self.state.rows.iter().position(|r| r.id == live_id) {
            self.state.rows[idx].id = canonical.clone();
        }
        let Some(store) = self.store.clone() else {
            return;
        };
        let stored_id = self.state.stored_id.clone();
        let _ = tokio::task::spawn_blocking(move || -> Result<(), hermes_store::StoreError> {
            let Some(old) = store.get_message(live_id.clone())? else {
                return Ok(());
            };
            let mut bound = old.clone();
            bound.id = canonical.clone();
            // The canonical id IS the row identity on this store.
            bound.rest_id = None;
            bound.provenance = Provenance::Unknown;
            bound.session_id = stored_id;
            store.upsert_message(bound)?;
            let _ = store.delete_unconfirmed_message(live_id);
            Ok(())
        })
        .await;
        self.mark_dirty();
    }

    /// prompt.submit (30 s): ok → user-row binding; failure → classified by
    /// [`classify_submit_error`] and settled by the caller via
    /// [`ChatEngine::settle_submit`].
    async fn submit_prompt(&mut self, text: &str, row_id: String) -> SubmitOutcome {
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
    async fn settle_submit(&mut self, row_id: &str, outcome: SubmitOutcome) {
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

    fn set_row_status(&mut self, id: &str, status: &'static str) {
        if let Some(row) = self.state.rows.iter_mut().find(|r| r.id == id) {
            row.status = status;
        }
        self.mark_dirty();
    }

    async fn drop_unconfirmed_store_row(&self, id: &str) {
        if let Some(store) = self.store.clone() {
            let oid = id.to_owned();
            let _ =
                tokio::task::spawn_blocking(move || store.delete_unconfirmed_message(oid)).await;
        }
    }

    /// Enter-while-streaming: `session.steer {session_id, text}` — accepted
    /// results are queued|steered (mobile 1936-1937); the turn keeps
    /// streaming. The text was already appended as a (steered) user row.
    async fn send_steer(&mut self, text: &str, _row_id: String) {
        let Some(runtime) = self.active_runtime() else {
            self.fail_error("No active session is bound.");
            return;
        };
        let result = self
            .ws()
            .expect("profile checked")
            .call_with_timeout(
                "session.steer",
                serde_json::to_value(SessionCorrectionParams {
                    session_id: runtime,
                    text: text.to_owned(),
                })
                .unwrap_or_else(|_| json!({})),
                SUBMIT_TIMEOUT,
            )
            .await;
        match result {
            Ok(raw) => match serde_json::from_value::<wire::Correction>(raw) {
                Ok(correction)
                    if matches!(correction.status.as_deref(), Some("queued" | "steered")) => {}
                Ok(_) => {
                    self.fail_error("Steering was rejected by the gateway.");
                }
                Err(e) => {
                    self.fail_error(format!("steer decode failed: {e}"));
                }
            },
            Err(e) => {
                self.fail_error(format!("steer failed: {e}"));
            }
        }
        self.mark_dirty();
    }

    async fn op_interrupt(&mut self) {
        // Seal the streamed partial FIRST (the interrupt is local, instant):
        // the mobile path keeps the partial as its own finalized row.
        let was_live = self.turn_open();
        let mut writes = Vec::new();
        self.state.seal_streaming(&mut writes);
        self.sending = false;
        if self.fixture {
            // REAL-gateway parity for `session.interrupt`: the model call is
            // CANCELLED — the turn's remaining canned stream events never
            // arrive. Abort the canned turn task and swallow whatever
            // residue is already buffered (until the next submit; the
            // sealed partial is persisted above). The interrupted-close
            // SYSTEM notice rides ONLY a genuinely-open turn — an idle
            // interrupt emits nothing (live-e2e fact). The notice rides the
            // SAME key/display the wire sentinel reduces to
            // (reduce_complete's is_interrupt_sentinel branch applies
            // push_notice(text, text)).
            if let Some(task) = self.fixture_turn.take() {
                task.abort();
            }
            self.fixture_drop = was_live;
            if was_live {
                self.state.reasoning.clear();
                self.state.sealed_orphans.clear();
                self.state.push_notice(
                    &mut writes,
                    "Operation interrupted.",
                    "Operation interrupted.",
                );
            }
            self.run_writes(writes);
            self.mark_dirty();
            return;
        }
        self.run_writes(writes);
        self.mark_dirty();
        if let (Some(runtime), Some(ws)) = (self.active_runtime(), self.ws()) {
            // Result ignored ("interrupted"/"not_interrupted"): the turn-side
            // sentinel → notice flow covers the transcript.
            let _ = ws
                .call_with_timeout(
                    "session.interrupt",
                    serde_json::to_value(SessionInterruptParams {
                        session_id: runtime,
                    })
                    .unwrap_or_else(|_| json!({})),
                    SUBMIT_TIMEOUT,
                )
                .await;
        }
    }

    // ── processes panel (E1.3) ─────────────────────────────────────────────

    /// `process.list` for the ACTIVE session (mobile
    /// `ChatProcessesDelegate.refresh(sessionId)` parity: the target derives
    /// from the live binding — the serial loop makes the in-flight
    /// session-switch guard unreachable). Failures keep the last list.
    async fn op_refresh_processes(&mut self) {
        let Some(runtime) = self.active_runtime() else {
            return; // nothing bound — nothing to list
        };
        let params = serde_json::to_value(ProcessListParams {
            session_id: runtime,
        })
        .unwrap_or_else(|_| json!({}));
        if self.fixture {
            // The canned gateway answers through the SAME decode→apply path
            // (the wire-shape proof logs the exact params first).
            record_fixture_call(PROCESS_LIST.name, &params);
            let result = serde_json::to_value(ProcessListResult {
                processes: Some(self.fixture_processes.clone().unwrap_or_default()),
            })
            .unwrap_or_else(|_| json!({}));
            self.apply_process_list(result);
            return;
        }
        let Some(ws) = self.ws() else {
            return;
        };
        let result = ws
            .call_with_options(
                PROCESS_LIST.name,
                params,
                PROCESS_CALL_TIMEOUT,
                true, // suppressErrorEvent parity: failures keep the list
            )
            .await;
        if let Ok(raw) = result {
            self.apply_process_list(raw);
        } // failure parity: keep the last list
    }

    /// Tolerant `process.list` apply (E1.3 rule: the contract requires
    /// nothing — absent `processes` decodes to an EMPTY list, never an
    /// error; mobile `parseProcessList` parity).
    fn apply_process_list(&mut self, raw: Value) {
        let decoded: ProcessListResult = serde_json::from_value(raw).unwrap_or_default();
        self.processes = core::process_views(decoded.processes.as_deref().unwrap_or(&[]));
        self.mark_dirty();
    }

    /// Kill ONE process (`process.kill {session_id, process_id}` — the
    /// process_id IS the row's stable session_id, mobile ProcessInfo doc).
    /// The result fields don't drive the UI (statuses/errors surface
    /// through the tail refresh; the result shape is drift-tested in
    /// E1.1). Mobile parity: single kill, then the finally-refresh.
    async fn op_kill_process(&mut self, process_id: String) {
        let Some(runtime) = self.active_runtime() else {
            return; // mobile kill() bails without a runtime session too
        };
        let params = serde_json::to_value(ProcessKillParams {
            session_id: runtime,
            process_id: process_id.clone(),
        })
        .unwrap_or_else(|_| json!({}));
        if self.fixture {
            record_fixture_call(PROCESS_KILL.name, &params);
            let _ = self.canned_kill_result(&process_id);
        } else if let Some(ws) = self.ws() {
            // Both outcomes ride nothing directly: the tail refresh is the
            // only action (suppression + keep-last-list parity).
            let result = ws
                .call_with_options(PROCESS_KILL.name, params, PROCESS_CALL_TIMEOUT, true)
                .await;
            let _ = result;
        }
        // The "finally" tail: always re-sync after the kill attempt.
        self.op_refresh_processes().await;
    }

    /// Canned kill: flip the registry row to exited on a real kill.
    fn canned_kill_result(&mut self, process_id: &str) -> ProcessKillResult {
        let Some(registry) = self.fixture_processes.as_mut() else {
            return ProcessKillResult::default();
        };
        match registry
            .iter_mut()
            .find(|entry| entry.session_id.as_deref() == Some(process_id))
        {
            Some(entry) if entry.status.as_deref() != Some("exited") => {
                entry.status = Some("exited".into());
                entry.exit_code = Some(143);
                ProcessKillResult {
                    status: Some("killed".into()),
                    exit_code: Some(143),
                    ..Default::default()
                }
            }
            Some(_) => ProcessKillResult {
                status: Some("already_exited".into()),
                ..Default::default()
            },
            None => ProcessKillResult {
                status: Some("not_found".into()),
                ..Default::default()
            },
        }
    }

    /// `/stop` parity (mobile `stopSessionAndProcesses`): interrupt the live
    /// turn through the composer-Stop path, then the GLOBAL
    /// `process.stop {}` (session_id OMITTED — ProcessStop.kt: "the backend
    /// call is global"); the outcome lands as a system notice with the
    /// mobile copy, and the tail refresh re-syncs the panel.
    async fn op_stop_all(&mut self) {
        self.op_interrupt().await;
        let notice = if self.fixture {
            record_fixture_call(PROCESS_STOP.name, &json!({}));
            core::stop_notice_text(self.canned_stop())
        } else if let Some(ws) = self.ws() {
            let result = ws
                .call_with_options(
                    PROCESS_STOP.name,
                    json!({}),
                    PROCESS_STOP_TIMEOUT,
                    true, // suppressErrorEvent parity
                )
                .await;
            match result {
                Ok(raw) => match serde_json::from_value::<ProcessStopResult>(raw) {
                    // mobile `killed ?: 0`
                    Ok(stop) => core::stop_notice_text(stop.killed.unwrap_or(0)),
                    Err(e) => format!("Could not stop background processes: {e}"),
                },
                Err(e) => format!("Could not stop background processes: {e}"),
            }
        } else {
            "Could not stop background processes: not connected.".to_owned()
        };
        // mobile addSystemMessage parity (desktop persist delta recorded in
        // protocol-notes): one notice per stop.
        self.stop_seq += 1;
        let mut writes = Vec::new();
        self.state.push_notice(
            &mut writes,
            &format!("process-stop-{}", self.stop_seq),
            &notice,
        );
        self.run_writes(writes);
        self.mark_dirty();
        self.op_refresh_processes().await;
    }

    /// Canned stop-all: flip every running registry row; return the count.
    fn canned_stop(&mut self) -> i64 {
        let Some(registry) = self.fixture_processes.as_mut() else {
            return 0;
        };
        let mut killed = 0;
        for entry in registry.iter_mut() {
            if entry.status.as_deref() != Some("exited") {
                entry.status = Some("exited".into());
                entry.exit_code = Some(143);
                killed += 1;
            }
        }
        killed
    }

    /// Session switch / restore: fresh binding + transcript reload + the
    /// canonical merge (the resume result carries the projected history when
    /// `omit_messages` is unset). Returns success.
    async fn resume_flow(&mut self, stored_id: String) -> bool {
        if self.profile.is_none() {
            self.fail_error("Connect to a dashboard first (Connect screen).");
            return false;
        }
        let was_turning = self.state.streaming.is_some();
        if was_turning {
            // A switch cancels any open turn state (mobile resets streaming
            // on session switches).
        }
        self.state.reset_for_session(&stored_id);
        // reset_for_session cleared the title; the registry carries the
        // saved one (re-upserting "" would clobber it in the store until a
        // fresh session.title event).
        self.state.title = self
            .sessions
            .iter()
            .find(|s| s.session_id == stored_id)
            .map(|s| s.title.clone())
            .unwrap_or_default();
        self.mark_dirty();
        let raw = self
            .ws()
            .expect("profile checked")
            .call_with_timeout(
                "session.resume",
                serde_json::to_value(SessionResumeParams {
                    session_id: stored_id.clone(),
                    source: Some(DESKTOP_SESSION_SOURCE.to_owned()),
                    // omit_messages UNSET: the result carries the history.
                    omit_messages: None,
                    profile: None,
                })
                .unwrap_or_else(|_| json!({})),
                SUBMIT_TIMEOUT,
            )
            .await;
        let Ok(raw) = raw else {
            self.fail_error("Session resume failed or timed out.");
            return false;
        };
        let Ok(decoded) = serde_json::from_value::<wire::ResumedSession>(raw.clone()) else {
            self.fail_error("session.resume decode failed.");
            return false;
        };
        let runtime = decoded.session_id.unwrap_or_default();
        if runtime.is_empty() {
            self.fail_error("session.resume returned no runtime id.");
            return false;
        }
        self.state.bind_runtime(&runtime, false);
        // Reconnect replay (card Q9): a parked approval comes back on the
        // resume payload (`pending_approval`) and from the approval queue.
        // Parked clarify requests replay as server requests (open_requests).
        self.replay_pending_prompts(&runtime, &raw).await;
        // Canonical merge + store reload (fixture: memory-only).
        if !self.fixture
            && let Some(store) = self.store.clone()
        {
            let canonical =
                build_canonical_rows(&stored_id, decoded.messages.as_deref().unwrap_or(&[]));
            let stored_for_merge = stored_id.clone();
            let merge_result = tokio::task::spawn_blocking(move || {
                merge_canonical_rows(&store, &stored_for_merge, canonical)
            })
            .await;
            match merge_result {
                Ok(Ok(())) => {}
                Ok(Err(e)) => {
                    self.fail_error(format!("canonical merge failed: {e}"));
                    return false;
                }
                Err(e) => {
                    self.fail_error(format!("canonical merge panicked: {e}"));
                    return false;
                }
            }
            if let Some(store) = self.store.clone() {
                let _ = self.state.load_rows_from_store(&store);
            }
        }
        self.run_writes(vec![WriteAction::UpsertSession(SessionRecord {
            session_id: stored_id.clone(),
            title: self.state.title.clone(),
            created_at: now_ms(),
            updated_at: now_ms(),
        })]);
        self.request_usage(); // E4.6: meter read on session open
        true
    }

    // ── approvals + clarify (card Q9) ─────────────────────────────────────

    /// Send a same-id JSON-RPC result to a gateway server request. Fixture
    /// mode records the body on the fixture wire log and succeeds.
    fn respond_server_request(&self, id: &str, body: Value) -> bool {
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
    async fn on_server_request(&mut self, request_id: String, method: String, params: &Value) {
        let prompt = match method.as_str() {
            "approval" => approval_prompt(Some(request_id.clone()), params),
            "clarify" => {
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
    fn prompt_notice(&mut self, text: impl Into<String>) {
        let text = text.into();
        let key = format!("prompt-{}", new_row_id());
        let mut writes = Vec::new();
        self.state.push_notice(&mut writes, &key, &text);
        self.run_writes(writes);
        self.mark_dirty();
    }

    /// The `/new` reset: a fresh unbound chat (the next prompt creates the
    /// session). The registry rides the ACTIVE session, so its rows drop too.
    fn reset_for_new_session(&mut self) {
        self.state = core::EngineState {
            seen_seqs: self.state.seen_seqs.clone(),
            epoch: self.state.epoch.clone(),
            ..core::EngineState::default()
        };
        self.processes.clear();
        self.mark_dirty();
    }

    /// A system notice row for a slash command's result (mobile
    /// `addSystemMessage`-style local feedback).
    fn slash_notice(&mut self, text: String) {
        let key = format!("slash-{}", new_row_id());
        let mut writes = Vec::new();
        self.state.push_notice(&mut writes, &key, &text);
        self.run_writes(writes);
        self.mark_dirty();
    }

    /// Q11: a typed slash line, routed by `slash::route`. Local actions run
    /// here; a gateway command goes to `slash.exec`, falling back to
    /// `command.dispatch` on error (mobile `dispatchViaRpc`). Nothing on this
    /// path is ever sent as a prompt.
    async fn op_slash(&mut self, text: String) {
        let catalog = self.catalog.lock().map(|g| g.clone()).unwrap_or_default();
        match slash::route(&text, &catalog) {
            Route::Prompt => {}
            Route::Local(Local::New) => self.reset_for_new_session(),
            Route::Local(Local::Interrupt) => self.op_interrupt().await,
            Route::Local(Local::Stop) => self.op_stop_all().await,
            Route::Local(Local::Help) => {
                let help = slash::help_text(&catalog);
                self.slash_notice(help);
            }
            Route::Unsupported { name } => self.slash_notice(slash::unsupported_notice(&name)),
            Route::ModelReset => self.op_model_reset().await,
            Route::Deferred { name } => self.slash_notice(slash::deferred_notice(&name)),
            Route::Unknown { name } => self.slash_notice(slash::unknown_notice(&name)),
            Route::Gateway { name, command } => self.op_slash_gateway(&name, command).await,
        }
    }

    /// `/model reset` (mobile `ChatModelSwitchDelegate.resetSessionModel`):
    /// `config.set` key `model` = `reset` on the bound session, which drops the
    /// session pin. Success refreshes the usage meter so the session model
    /// follows the gateway's answer; the echoed value is used when it names a
    /// model (older gateways echo the command, never a label).
    async fn op_model_reset(&mut self) {
        const NAME: &str = "/model reset";
        if self.fixture {
            record_fixture_call(
                CONFIG_SET.name,
                &json!({ "key": "model", "value": "reset" }),
            );
            self.state.session_model = None;
            self.slash_notice("Session model reset to the configured default.".into());
            return;
        }
        let Some(runtime) = self.active_runtime() else {
            self.slash_notice(format!(
                "No active session yet. Send a message first, then run {NAME}."
            ));
            return;
        };
        let Some(ws) = self.ws().cloned() else {
            self.slash_notice(format!("Could not run {NAME}: not connected."));
            return;
        };
        let params = serde_json::to_value(ConfigSetParams {
            key: "model".into(),
            value: "reset".into(),
            session_id: Some(runtime.clone()),
            scope: None,
            confirm_expensive_model: None,
        })
        .unwrap_or(Value::Null);
        let result = ws
            .call_with_options(CONFIG_SET.name, params, SLASH_EXEC_TIMEOUT, true)
            .await;
        if runtime != self.state.runtime_id {
            // The session changed while the call was in flight: its answer is stale.
            return;
        }
        match result {
            Ok(value)
                if value
                    .get("key")
                    .and_then(Value::as_str)
                    .is_some_and(|k| k != "model") =>
            {
                self.slash_notice(format!(
                    "Could not run {NAME}: unexpected config.set answer."
                ));
            }
            Ok(value) => {
                let echoed = value
                    .get("value")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|v| !v.is_empty() && !v.eq_ignore_ascii_case("reset"));
                if let Some(model) = echoed {
                    self.state.session_model = Some(model.to_owned());
                }
                self.slash_notice("Session model reset to the configured default.".into());
                self.request_usage();
            }
            Err(e) => self.slash_notice(format!("Could not run {NAME}: {e}")),
        }
        self.mark_dirty();
    }

    async fn op_slash_gateway(&mut self, name: &str, command: String) {
        if self.fixture {
            record_fixture_call(slash::SLASH_EXEC, &json!({ "command": command }));
            self.slash_notice(format!("fixture: {name} ran"));
            return;
        }
        let Some(runtime) = self.active_runtime() else {
            self.slash_notice(format!(
                "No active session yet. Send a message first, then run {name}."
            ));
            return;
        };
        let Some(ws) = self.ws().cloned() else {
            self.slash_notice(format!("Could not run {name}: not connected."));
            return;
        };
        let exec = ws
            .call_with_options(
                slash::SLASH_EXEC,
                json!({ "session_id": runtime, "command": command }),
                SLASH_EXEC_TIMEOUT,
                true,
            )
            .await;
        let notice = match exec {
            Ok(result) => slash::exec_output(name, &result),
            Err(_) => {
                let arg = command
                    .split_once(' ')
                    .map(|(_, rest)| rest.trim())
                    .unwrap_or("");
                let bare = name.trim_start_matches('/');
                let dispatch = ws
                    .call_with_options(
                        slash::COMMAND_DISPATCH,
                        json!({ "name": bare, "arg": arg, "session_id": runtime }),
                        SLASH_EXEC_TIMEOUT,
                        true,
                    )
                    .await;
                match dispatch {
                    Ok(result) => slash::exec_output(name, &result),
                    Err(e) => format!("Could not run {name}: {e}"),
                }
            }
        };
        self.slash_notice(notice);
    }

    /// Q11: fetch `commands.catalog` for this connection (mobile fetches it
    /// after connect; the cache lives as long as the connection). A failure
    /// leaves the catalog empty, so only the local commands are offered.
    fn fetch_catalog(&self, ws: WsClient) {
        let catalog = self.catalog.clone();
        tokio::spawn(async move {
            let result = ws
                .call_with_options(slash::COMMANDS_CATALOG, json!({}), CATALOG_TIMEOUT, true)
                .await;
            if let Ok(raw) = result
                && let Ok(mut guard) = catalog.lock()
            {
                *guard = slash::parse_catalog(&raw);
            }
        });
    }

    /// Answer a pending approval. A server-request prompt answers its own
    /// JSON-RPC id (synchronous; a failed send keeps the prompt). A legacy
    /// prompt goes through `approval.respond` and settles asynchronously.
    async fn op_answer_approval(&mut self, prompt_id: String, choice: String) {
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
    async fn op_answer_clarify(&mut self, prompt_id: String, text: String) {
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

    /// Batch clarify (card Q10b): pick or unpick one choice of one question.
    /// Locked questions and single-question prompts are left alone.
    fn op_clarify_toggle(&mut self, prompt_id: &str, qid: &str, choice: &str) {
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
    fn op_clarify_text(&mut self, prompt_id: &str, qid: &str, text: &str) {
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

    /// Batch clarify (card Q10b): send one reply with the locked answers and
    /// the new draft answers. Refused until every open question has one.
    async fn op_clarify_submit(&mut self, prompt_id: String) {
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
    async fn op_clarify_dismiss(&mut self, prompt_id: String) {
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

    /// The legacy `clarify.respond` params for one question (mobile
    /// `respondToClarifyBatch` field set; the clarify id rides when known).
    fn legacy_clarify_params(&self, prompt: &PendingPrompt, qid: &str, answer: &str) -> Value {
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
    fn canonical_clarify(&self) -> bool {
        if self.fixture {
            return !self.cfg.legacy_clarify;
        }
        self.ws().is_some_and(|ws| ws.canonical_clarify_batch())
    }

    /// Session authority (mobile `rpcChannel.sessionAuthority`, from
    /// `gateway.ready`). Fixture mode follows [`Self::canonical_clarify`].
    fn session_authority(&self) -> bool {
        if self.fixture {
            return !self.cfg.legacy_clarify;
        }
        self.ws().is_some_and(|ws| ws.session_authority())
    }

    /// Remove a settled prompt and close its gateway ids for good, so a
    /// replay of the same request never re-shows the card (mobile
    /// `markClarifySettled`, #1779).
    fn close_and_remove_prompt(&mut self, prompt_id: &str) {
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
    fn on_clarify_closed(&mut self, prompt_id: String, notice: String) {
        self.clarify_inflight.remove(&prompt_id);
        self.close_and_remove_prompt(&prompt_id);
        self.prompt_notice(notice);
        self.mark_dirty();
    }

    /// The canonical `clarify.respond` params for a single owner prompt
    /// (mobile `canonicalClarifyRespondParams`): exactly
    /// `{session_id, execution_generation, prompt_id, answer}`, because the
    /// owner refuses any other key. None when the prompt is not canonical.
    fn canonical_clarify_respond_params(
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
    fn spawn_clarify_locks(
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
    fn spawn_prompt_replies(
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

    /// Legacy single prompt reply (approvals and single clarify).
    fn spawn_prompt_reply(
        &self,
        prompt_id: String,
        method: &'static str,
        params: Value,
        record: String,
    ) {
        self.spawn_prompt_replies(prompt_id, vec![(method, params)], record);
    }

    /// Settle a legacy reply. Success removes the card and, after an
    /// approval, re-reads the queue for the next parked one (mobile
    /// `respondToApproval` → `replayPendingApproval`). Failure keeps the card.
    async fn on_prompt_settled(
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

    /// Surface what the gateway still holds for a session on (re)attach: the
    /// resume payload's `pending_approval`, then the approval queue
    /// (`approval.pending`). Best-effort: a failed read leaves the cards for
    /// the next resume. Dedupe is the reducer's (same request id = same card).
    async fn replay_pending_prompts(&mut self, runtime: &str, resume: &Value) {
        if let Some(pending) = resume.get("pending_approval").filter(|v| v.is_object())
            && let Some(prompt) = approval_prompt(None, pending)
        {
            self.state.upsert_prompt(prompt);
        }
        let Some(ws) = self.ws().cloned() else {
            return;
        };
        let params = ApprovalPendingParams {
            session_id: runtime.to_owned(),
        };
        let Ok(result) = ws.call_typed(&APPROVAL_PENDING, params).await else {
            return;
        };
        for item in result.approvals {
            let Ok(value) = serde_json::to_value(&item) else {
                continue;
            };
            if let Some(prompt) = approval_prompt(None, &value) {
                self.state.upsert_prompt(prompt);
            }
        }
        self.mark_dirty();
    }

    /// Fixture mode (card Q9): one approval (server-request shape) and one
    /// clarify, through the same reducer path as live prompts.
    async fn emit_fixture_prompts(&mut self) {
        if !self.fixture {
            return;
        }
        let approval = approval_prompt(
            Some("fx-approval-1".to_owned()),
            &json!({
                "session_id": self.state.runtime_id,
                "request_id": "fx-approval-req-1",
                "command": "make install",
                "description": "Fixture: install build tools",
                "choices": ["once", "session", "always", "deny"],
                "allow_permanent": true,
                "allow_session": true,
            }),
        );
        let clarify = clarify_prompt(
            Some("fx-clarify-1".to_owned()),
            Some("fx-clarify-req-1".to_owned()),
            &[ClarifyQuestion {
                qid: "q0".to_owned(),
                question: "Which branch should the fixture use?".to_owned(),
                choices: Some(vec!["main".to_owned(), "dev".to_owned()]),
                multi_select: false,
            }],
            None,
        );
        let batch = clarify_prompt(
            Some("fx-batch-1".to_owned()),
            Some("fx-batch-req-1".to_owned()),
            &[
                ClarifyQuestion {
                    qid: "q0".to_owned(),
                    question: "Which base branch should the fixture use?".to_owned(),
                    choices: Some(vec!["main".to_owned(), "dev".to_owned()]),
                    multi_select: false,
                },
                ClarifyQuestion {
                    qid: "q1".to_owned(),
                    question: "Which checks should run?".to_owned(),
                    choices: Some(vec![
                        "lint".to_owned(),
                        "test".to_owned(),
                        "docs".to_owned(),
                    ]),
                    multi_select: true,
                },
                ClarifyQuestion {
                    qid: "q2".to_owned(),
                    question: "What should the commit say?".to_owned(),
                    choices: None,
                    multi_select: false,
                },
            ],
            // Replay: q0 is already locked by the server.
            Some(&std::collections::BTreeMap::from([(
                "q0".to_owned(),
                Some("main".to_owned()),
            )])),
        );
        for prompt in [approval, clarify, batch].into_iter().flatten() {
            self.apply_gateway_event(
                None,
                GatewayEvent::PromptRequested {
                    prompt: Box::new(prompt),
                },
            )
            .await;
        }
    }

    // ── gateway plumbing ──────────────────────────────────────────────────

    async fn handle_incoming(&mut self, incoming: WsIncoming) {
        match incoming {
            WsIncoming::Event { envelope, .. } => self.on_envelope(envelope).await,
            WsIncoming::ServerRequest {
                id, method, params, ..
            } => {
                self.on_server_request(id.as_str().to_owned(), method, &params)
                    .await;
            }
            WsIncoming::RpcError { error, .. } => {
                self.state.error = format!("rpc error {}: {}", error.code, error.message);
                self.mark_dirty();
            }
            WsIncoming::RpcResult { .. } | WsIncoming::Unknown { .. } => {}
        }
    }

    async fn on_envelope(&mut self, envelope: EventEnvelope) {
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
    fn admit_stream_event(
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
    fn approval_notice(&self, event: &GatewayEvent) -> Option<crate::notify::Notice> {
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
    fn clarify_notice(&self, event: &GatewayEvent) -> Option<crate::notify::Notice> {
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

    async fn apply_gateway_event(&mut self, seq: Option<i64>, event: GatewayEvent) {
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

    async fn handle_status(&mut self, status: ConnectionStatus) {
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
                self.fetch_catalog(ws);
            }
            if self.pending_restore {
                // Restart parity: the first connect after activate restores
                // the most recent registry session.
                self.pending_restore = false;
                self.restore_last().await;
            } else {
                self.trigger_replay().await;
            }
        }
        self.mark_dirty();
    }

    /// Restart parity: resume the most recent registry session on the first
    /// connect after an activate.
    async fn restore_last(&mut self) {
        self.reload_registry().await;
        if let Some(latest) = self.sessions.first().cloned() {
            let _ = self.resume_flow(latest.session_id).await;
            self.mark_dirty();
        }
    }

    /// Backfill: replay via the SAME reducer; resync on truncation/epoch/
    /// failure. Replayed events are seq-checked against the watermark that
    /// armed the replay.
    async fn trigger_replay(&mut self) {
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

    /// Registry (re)load — the picker data (most recent first).
    async fn reload_registry(&mut self) {
        let registry = if self.fixture {
            vec![SessionEntry {
                session_id: FX_STORED_ID.to_owned(),
                title: "Fixture chat".to_owned(),
                updated_at: core::now_ms(),
            }]
        } else if let Some(store) = self.store.clone() {
            let loaded = tokio::task::spawn_blocking(move || store.list_sessions()).await;
            match loaded {
                Ok(Ok(records)) => records
                    .into_iter()
                    .map(|record| SessionEntry {
                        session_id: record.session_id,
                        title: record.title,
                        updated_at: record.updated_at,
                    })
                    .collect(),
                Ok(Err(e)) => {
                    self.state.error = format!("session registry load failed: {e}");
                    self.sessions.clone()
                }
                Err(_) => self.sessions.clone(),
            }
        } else {
            self.sessions.clone()
        };
        self.sessions = registry;
        self.mark_dirty();
    }

    // ── store plumbing ────────────────────────────────────────────────────

    /// Run reducer writes in order, each on the store's owner thread. With
    /// no store (fixture mode) the writes drop — the transcript stays
    /// memory-only; persistence is verified by the engine tests on temp dbs.
    /// Fire-and-forget: the store actor serializes (and spawn_blocking
    /// submissions run in queue order), so a detached handle is safe here.
    #[allow(clippy::let_underscore_future)]
    fn run_writes(&mut self, writes: Vec<WriteAction>) {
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

    async fn remove_live_row(&mut self, id: &str) {
        self.state.rows.retain(|r| r.id != id);
        if let Some(store) = self.store.clone() {
            let oid = id.to_owned();
            let _ =
                tokio::task::spawn_blocking(move || store.delete_unconfirmed_message(oid)).await;
        }
        self.mark_dirty();
    }

    // ── fixture gateway (--chatsmoke: canned, no sockets, no stores) ──────

    fn start_fixture(&mut self) {
        self.fixture = true;
        // Q11: the canned gateway serves one catalog entry, so the fixture
        // exercises both the local and the gateway menu rows.
        if let Ok(mut guard) = self.catalog.lock() {
            *guard = slash::parse_catalog(&json!({
                "pairs": [["/usage", "Show token usage"]]
            }));
        }
        // In-memory only by default (the shipped --chatsmoke: no sockets, no
        // stores); the fixture_persist seam — engine tests — keeps the OPEN
        // temp store so persistence round-trips without sockets.
        if self.cfg.fixture_persist {
            if let Some(error) = self.open_stores() {
                self.state.error = error;
                self.mark_dirty();
            }
        } else {
            self.store = None;
            self.profiles = None;
        }
        self.state.reset_for_session(FX_STORED_ID);
        self.state.bind_runtime(FX_RUNTIME_ID, false);
        self.state.title = "Fixture chat".into();
        self.sessions = vec![SessionEntry {
            session_id: FX_STORED_ID.to_owned(),
            title: "Fixture chat".to_owned(),
            updated_at: core::now_ms(),
        }];
        // E1.3: the canned process registry — the same rows the smoke +
        // unit tests assert against (deterministic; no sockets involved).
        self.fixture_processes = Some(fixture_process_registry());
        self.processes = core::process_views(
            self.fixture_processes
                .as_deref()
                .expect("registry just seeded"),
        );
        // With the persist seam the registry row exists too (restart-parity
        // coverage for the picker); in-memory mode drops it with the rest.
        self.run_writes(vec![WriteAction::UpsertSession(SessionRecord {
            session_id: FX_STORED_ID.to_owned(),
            title: "Fixture chat".to_owned(),
            created_at: now_ms(),
            updated_at: now_ms(),
        })]);
        self.gateway_label = "connected";
        self.mark_dirty();
    }

    fn spawn_fixture_turn(&mut self, hold: bool) {
        let sequence = fixture_turn_sequence(hold);
        let tx = self.fixture_tx.clone();
        self.fixture_turn = Some(tokio::spawn(async move {
            for (delay, event) in sequence {
                tokio::time::sleep(delay).await;
                if tx.send(event).await.is_err() {
                    break; // the engine dropped
                }
            }
        }));
        // A fresh submit re-opens canned delivery (an interrupt may have
        // been dropping the PREVIOUS turn's residue — real-gateway parity:
        // a new model call streams again).
        self.fixture_drop = false;
    }

    fn fail_error(&mut self, message: impl Into<String>) {
        self.state.error = message.into();
        self.mark_dirty();
    }
}

/// Error-surface text for the another-window refusal. The snapshot keys the
/// "New conversation" action on this exact text.
const NOT_OWNED_ERROR_TEXT: &str = "This chat is open in another window, so this message was not sent. \
     Start a new conversation to continue; the text stays in the transcript to copy.";
const OWNER_UNCONFIRMED_ERROR_TEXT: &str = "Delivery not confirmed: the chat owner did not answer in time, \
     so this message may already be queued. Check the transcript before sending it again.";

/// Gateway refusal codes (mobile `ChatViewModel`: 4000..=4999 are refusals).
const REFUSAL_CODE_MIN: i64 = 4000;
const REFUSAL_CODE_MAX: i64 = 4999;
/// Refusal reasons in `error.data.reason` (mobile `ChatSendStore.kt`).
const REASON_SESSION_NOT_OWNED: &str = "SESSION_NOT_OWNED";
const REASON_OWNER_UNCONFIRMED: &str = "SESSION_OWNER_UNCONFIRMED";

/// Outcome of one `prompt.submit` attempt, settled onto its user row.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SubmitOutcome {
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
fn refusal_reason(err: &RpcCallError) -> Option<&str> {
    match err {
        RpcCallError::Rpc(e) if (REFUSAL_CODE_MIN..=REFUSAL_CODE_MAX).contains(&e.code) => {
            e.data.as_ref()?.get("reason")?.as_str()
        }
        _ => None,
    }
}

/// Map a failed `prompt.submit` to its outcome. Timeouts, transport errors
/// and other refusals keep the old remove-row behaviour.
fn classify_submit_error(err: &RpcCallError) -> SubmitOutcome {
    match refusal_reason(err) {
        Some(REASON_SESSION_NOT_OWNED) => SubmitOutcome::Refused,
        Some(REASON_OWNER_UNCONFIRMED) => SubmitOutcome::Uncertain,
        _ => SubmitOutcome::Failed,
    }
}

fn submit_error_text(outcome: SubmitOutcome, err: &RpcCallError) -> String {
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
fn lock_params_value(request_id: &str, question_id: &str, answer: Option<&str>) -> Value {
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
enum LockOutcome {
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
async fn lock_batch(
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

fn fixture_process_registry() -> Vec<ProcessEntry> {
    vec![
        ProcessEntry {
            session_id: Some("fx-proc-1".into()),
            command: Some("watch -n1 date".into()),
            cwd: Some("/tmp/demo".into()),
            pid: Some(101),
            started_at: Some("2026-10-14T10:59:00+02:00".into()),
            uptime_seconds: Some(65),
            status: Some("running".into()),
            output_tail: Some("Tue Oct 14 10:59:00 2026\nTue Oct 14 10:59:02 2026".into()),
            ..ProcessEntry::default()
        },
        ProcessEntry {
            session_id: Some("fx-proc-2".into()),
            command: Some("python -u -m hermes.stream".into()),
            cwd: Some("/work".into()),
            pid: Some(102),
            uptime_seconds: Some(12),
            status: Some("running".into()),
            output_tail: Some("line one\nline two".into()),
            session_scoped: Some(true),
            ..ProcessEntry::default()
        },
        ProcessEntry {
            session_id: Some("fx-proc-3".into()),
            command: Some("echo done".into()),
            pid: Some(103),
            uptime_seconds: Some(400),
            status: Some("exited".into()),
            exit_code: Some(0),
            output_tail: Some("done".into()),
            ..ProcessEntry::default()
        },
    ]
}

/// Canned agent reply after the tool run. Keeps the bold sentence the smokes
/// check, then a list, a link, a fenced block with a language and a small
/// table — the Q4 renderer's visual fixture.
const FIXTURE_FINAL: &str = "The answer is **final**.\n\
\n\
Three things to check:\n\
\n\
- disk usage, see [the report](https://example.com/disk)\n\
- nested: a `<b>` tag in code, and raw <script>x</script> stays text\n\
\x20\x20- the `ls -la` output\n\
\n\
```bash\n\
uptime && df -h /\n\
```\n\
\n\
| service | state |\n\
|:--|--:|\n\
| api | up |\n\
| db | up |\n";

/// Deterministic canned fixture turn: stream an interim narration, run a
/// tool, then complete with the FULL text (which repeats the sealed
/// narration) — pinning the #842 strip — plus usage stats.
/// Prompt text that holds the canned turn open on its running tool.
pub const FIXTURE_HOLD_MARKER: &str = "hold the turn";

fn fixture_turn_sequence(hold: bool) -> Vec<(Duration, GatewayEvent)> {
    // The tool's completion waits this long when holding (fixture only; an
    // interrupt aborts the task).
    let tool_done = if hold {
        Duration::from_secs(600)
    } else {
        Duration::from_millis(45)
    };
    let narration = "I'll check the system state for you.\n";
    vec![
        (Duration::from_millis(30), GatewayEvent::MessageStart),
        (
            Duration::from_millis(35),
            GatewayEvent::Token {
                text: narration.to_owned(),
            },
        ),
        // Three commands in one turn: each gets its own tool block with its
        // command as the detail line; the middle one streams a live preview
        // (tool.progress) before it completes.
        (
            Duration::from_millis(10),
            GatewayEvent::ToolStart {
                name: Some("bash".into()),
                tool_id: Some("fx-tool-1".into()),
                payload: json!({"context": "uptime", "args": {"command": "uptime"}}),
            },
        ),
        (
            tool_done,
            GatewayEvent::ToolComplete {
                name: Some("bash".into()),
                tool_id: Some("fx-tool-1".into()),
                payload: json!({"exit": 0, "result_text": " 12:00:01 up 3 days, load average: 0.42"}),
            },
        ),
        (
            Duration::from_millis(10),
            GatewayEvent::ToolStart {
                name: Some("bash".into()),
                tool_id: Some("fx-tool-2".into()),
                payload: json!({"context": "df -h /", "args": {"command": "df -h /"}}),
            },
        ),
        (
            Duration::from_millis(20),
            GatewayEvent::ToolProgress {
                tool_id: Some("fx-tool-2".into()),
                preview: Some("Filesystem  Size  Used Avail Use% Mounted on\n/dev/sda1   220G   88G  120G  43% /".into()),
            },
        ),
        (
            Duration::from_millis(30),
            GatewayEvent::ToolComplete {
                name: Some("bash".into()),
                tool_id: Some("fx-tool-2".into()),
                payload: json!({"exit": 0}),
            },
        ),
        (
            Duration::from_millis(10),
            GatewayEvent::ToolStart {
                name: Some("bash".into()),
                tool_id: Some("fx-tool-3".into()),
                payload: json!({"context": "systemctl is-active api db", "args": {"command": "systemctl is-active api db"}}),
            },
        ),
        (
            Duration::from_millis(40),
            GatewayEvent::ToolComplete {
                name: Some("bash".into()),
                tool_id: Some("fx-tool-3".into()),
                payload: json!({"exit": 0}),
            },
        ),
        (
            Duration::from_millis(35),
            GatewayEvent::Token {
                text: FIXTURE_FINAL.into(),
            },
        ),
        (
            Duration::from_millis(25),
            GatewayEvent::MessageComplete {
                // The gateway re-sends the FULL text including the sealed
                // narration (#842) — the reducer must strip it back down.
                text: format!("{narration}{FIXTURE_FINAL}"),
                reasoning: Some("fixture thinking trace".into()),
                completion_id: Some("fx-completion-1".into()),
                usage: Some(json!({"output_tokens": 42, "avg_tps": 9.5})),
            },
        ),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    use hermes_store::Role;

    fn rpc_failure(code: i64, data: Option<Value>) -> RpcCallError {
        RpcCallError::Rpc(hermes_proto::jsonrpc2::RpcError {
            code,
            message: "refused".into(),
            data,
        })
    }

    /// Refusal classification follows mobile: a 4000..=4999 code with a
    /// string `reason` decides; everything else keeps the old failure path.
    #[test]
    fn submit_errors_classify_by_refusal_reason() {
        let not_owned = rpc_failure(4009, Some(json!({"reason": "SESSION_NOT_OWNED"})));
        assert_eq!(classify_submit_error(&not_owned), SubmitOutcome::Refused);

        let unconfirmed = rpc_failure(4010, Some(json!({"reason": "SESSION_OWNER_UNCONFIRMED"})));
        assert_eq!(
            classify_submit_error(&unconfirmed),
            SubmitOutcome::Uncertain
        );

        // Same reason outside the refusal code range is not a refusal.
        let wrong_code = rpc_failure(500, Some(json!({"reason": "SESSION_NOT_OWNED"})));
        assert_eq!(classify_submit_error(&wrong_code), SubmitOutcome::Failed);

        // A non-string reason is not part of the contract.
        let object_reason = rpc_failure(4009, Some(json!({"reason": {"x": 1}})));
        assert_eq!(classify_submit_error(&object_reason), SubmitOutcome::Failed);

        let unknown_reason = rpc_failure(4009, Some(json!({"reason": "SOMETHING_ELSE"})));
        assert_eq!(
            classify_submit_error(&unknown_reason),
            SubmitOutcome::Failed
        );

        // Client-side timeout (synthetic code -1) and transport loss.
        let timeout = rpc_failure(-1, None);
        assert_eq!(classify_submit_error(&timeout), SubmitOutcome::Failed);
        let lost = RpcCallError::Disconnected("socket closed".into());
        assert_eq!(classify_submit_error(&lost), SubmitOutcome::Failed);
    }

    #[test]
    fn submit_error_text_names_the_refusal() {
        let not_owned = rpc_failure(4009, Some(json!({"reason": "SESSION_NOT_OWNED"})));
        assert_eq!(
            submit_error_text(SubmitOutcome::Refused, &not_owned),
            NOT_OWNED_ERROR_TEXT
        );
        let unconfirmed = rpc_failure(4010, Some(json!({"reason": "SESSION_OWNER_UNCONFIRMED"})));
        let text = submit_error_text(SubmitOutcome::Uncertain, &unconfirmed);
        assert!(text.starts_with("Delivery not confirmed"), "{text}");
        assert!(text.contains("may already be queued"), "{text}");
    }

    /// The handle builds hermetically (no config dirs touched, no work
    /// spawned) and the pump finds no snapshot before any op.
    #[test]
    fn engine_handle_constructs_hermetically() {
        let engine = ChatEngine::with_config(EngineConfig::default());
        let rx = engine.receiver();
        assert!(
            rx.lock().expect("rx mutex").try_recv().is_err(),
            "no snapshot before any op"
        );
    }

    /// Credential classification mirrors mobile's mapping.
    #[test]
    fn rest_errors_map_to_credential_classes() {
        let auth_expired = credential_error_from_rest(RestError::AuthExpired {
            message: "401".into(),
        });
        assert!(matches!(auth_expired, CredentialError::AuthExpired(_)));
        let transient = credential_error_from_rest(RestError::Http {
            code: 429,
            message: "rate".into(),
        });
        assert!(matches!(transient, CredentialError::Transient(_)));
        let rejected = credential_error_from_rest(RestError::Http {
            code: 404,
            message: "nf".into(),
        });
        assert!(matches!(rejected, CredentialError::Rejected(_)));
    }

    // ── engine pipeline helpers (fixture gateway = no sockets) ──────────

    /// A unique temp dir (no tempfile dep: time + counter; callers clean
    /// up with remove_dir_all in an ensure? guard... simply leak — CI
    /// containers wipe /tmp).
    fn temp_root(tag: &str) -> std::path::PathBuf {
        static SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let seq = SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!(
            "hermes-chat-test-{tag}-{seq}-{}",
            std::process::id()
        ));
        // The store/profile overrides contract mirrors Store::open_default's
        // handled dirs: the override DIRS exist (the default flow creates
        // its XDG dirs with 0700 hardening; overrides arrive pre-made).
        std::fs::create_dir_all(dir.join("store")).expect("store dir created");
        std::fs::create_dir_all(dir.join("profiles")).expect("profiles dir created");
        dir
    }

    /// Pump until `probe` holds (engine reduces serially; every processed
    /// message flushes one snapshot).
    fn wait_snapshot(
        rx: &Arc<Mutex<mpsc::Receiver<ChatSnapshot>>>,
        probe: impl Fn(&ChatSnapshot) -> bool,
        limit_ms: u128,
    ) -> ChatSnapshot {
        let deadline = std::time::Instant::now() + Duration::from_millis(limit_ms as u64);
        let mut last: Option<ChatSnapshot> = None;
        loop {
            let got = {
                let guard = rx.lock().expect("rx mutex");
                let mut drained = None;
                while let Ok(snapshot) = guard.try_recv() {
                    drained = Some(snapshot);
                }
                drained
            };
            if let Some(snapshot) = got {
                last = Some(snapshot);
            }
            if let Some(snapshot) = last.clone()
                && probe(&snapshot)
            {
                return snapshot;
            }
            assert!(
                std::time::Instant::now() < deadline,
                "chat snapshot condition not met within {limit_ms}ms\n\
                 last snapshot: {last:?}",
            );
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    /// Fixture turn END-to-END: user row → streamed narration → tool →
    /// reopened stream → completed final row (#842 strip) with NOTHING
    /// persisted (store stays None — chatsmoke parity).
    #[test]
    fn fixture_turn_streams_and_seals_in_memory() {
        let engine = ChatEngine::with_config(EngineConfig::default());
        let rx = engine.receiver();
        engine.start_fixture();
        let first = wait_snapshot(&rx, |s| s.active && s.can_submit, 5_000);
        assert!(first.active);
        assert!(first.can_submit, "fixture gateway is usable");
        assert_eq!(first.stored_id, "fx-stored");
        assert_eq!(
            first
                .sessions
                .iter()
                .map(|s| s.session_id.as_str())
                .collect::<Vec<_>>(),
            vec!["fx-stored"]
        );

        engine.send("check the system state", false);
        let done = wait_snapshot(
            &rx,
            |s| {
                !s.turning
                    && s.rows.iter().any(|r| {
                        r.kind == "agent" && r.text.contains("The answer") && r.status.is_empty()
                    })
            },
            10_000,
        );
        assert_eq!(done.rows[0].kind, "user");
        assert!(done.rows.iter().any(|r| r.kind == "tool"), "tool ran");
        assert!(
            done.rows
                .iter()
                .any(|r| r.kind == "agent" && r.text.contains("The answer")),
            "final row completed"
        );
        assert!(
            !done.rows.iter().any(|r| r.status == "streaming"),
            "no stream row survives the completed turn"
        );
    }

    /// Card t_aaa23a8e: a Queue send during a canned turn shows at once as a
    /// pending `queued` row, and is sent (a user row + a second turn) once the
    /// running turn has ended.
    #[test]
    fn fixture_queued_send_waits_for_the_turn_then_dispatches() {
        let engine = ChatEngine::with_config(EngineConfig::default());
        let rx = engine.receiver();
        engine.start_fixture();
        wait_snapshot(&rx, |s| s.active && s.can_submit, 5_000);
        engine.send("check the system state", false);
        wait_snapshot(&rx, |s| s.turning, 5_000);
        engine.queue("second question");
        let pending = wait_snapshot(
            &rx,
            |s| {
                s.rows
                    .iter()
                    .any(|r| r.status == "queued" && r.raw == "second question")
            },
            5_000,
        );
        assert!(pending.turning, "the queue does not end the running turn");
        assert_eq!(
            pending.rows.iter().filter(|r| r.status == "queued").count(),
            1
        );
        let done = wait_snapshot(
            &rx,
            |s| {
                !s.rows.iter().any(|r| r.status == "queued")
                    && s.rows
                        .iter()
                        .any(|r| r.kind == "user" && r.raw == "second question")
                    && !s.turning
            },
            15_000,
        );
        assert_eq!(
            done.rows.iter().filter(|r| r.kind == "user").count(),
            2,
            "the queued text was sent exactly once"
        );
    }

    /// E4.6: the canned turn's end requests `session.usage` (fixture answer)
    /// and the meter fills from that read — no transcript change.
    #[test]
    fn fixture_turn_fills_the_usage_meter() {
        let engine = ChatEngine::with_config(EngineConfig::default());
        let rx = engine.receiver();
        engine.start_fixture();
        let first = wait_snapshot(&rx, |s| s.active && s.can_submit, 5_000);
        assert!(
            first.usage.rows.is_empty(),
            "usage gate: no meter before a read"
        );
        engine.send("check the system state", false);
        let done = wait_snapshot(
            &rx,
            |s| !s.turning && s.usage.rows.iter().any(|(l, _)| l == "In"),
            10_000,
        );
        let value = |label: &str| {
            done.usage
                .rows
                .iter()
                .find(|(l, _)| l == label)
                .map(|(_, v)| v.clone())
                .unwrap_or_default()
        };
        assert_eq!(value("Model"), "fixture-model");
        assert_eq!(done.session_model.as_deref(), Some("fixture-model"));
        assert_eq!(value("In"), "1,200");
        assert_eq!(value("Out"), "340");
        assert_eq!(value("Est. cost"), "$0.0042 (estimated)");
        assert!(!done.usage.unavailable);
    }

    /// The FULL canned turn with the #842 strip: narration seals as its own
    /// row at tool.start, the final completion carries the repeated prefix,
    /// the strip removes it, the final row persists under its completion id.
    #[test]
    fn fixture_full_turn_reduces_and_persists_rows() {
        let root = temp_root("fixture-turn");
        let engine = ChatEngine::with_config(EngineConfig {
            store_dir: Some(root.join("store")),
            profiles_dir: Some(root.join("profiles")),
            fixture_persist: true,
            ..EngineConfig::default()
        });
        let rx = engine.receiver();
        engine.start_fixture();
        engine.send("check the system state", false);
        let done = wait_snapshot(
            &rx,
            |s| {
                !s.turning
                    && s.rows.iter().any(|r| {
                        r.status.is_empty() && r.kind == "agent" && r.text.contains("The answer")
                    })
            },
            15_000,
        );
        // Transcript shape: user → narration (sealed) → tool → final.
        let kinds: Vec<&str> = done.rows.iter().map(|r| r.kind).collect();
        assert_eq!(kinds[0], "user");
        assert!(kinds.contains(&"tool"));
        let final_row = done
            .rows
            .iter()
            .find(|r| r.kind == "agent" && r.text.contains("The answer"))
            .expect("final row");
        // #842: the sealed narration renders ONCE — the final row keeps only
        // the remainder.
        assert!(
            !final_row.text.contains("I'll check"),
            "sealed prefix must be stripped: {}",
            final_row.text
        );
        let narration = done
            .rows
            .iter()
            .find(|r| r.kind == "agent" && r.text.contains("I'll check"))
            .expect("sealed narration row");
        assert!(narration.status.is_empty(), "orphan row is done");

        // Restart round trip: REOPEN the store (fresh handle, same db file)
        // and verify everything persisted (plain text, no HTML in store).
        let reopened = Store::open(root.join("store").join("chat.db")).expect("reopen chat.db");
        let messages = reopened
            .messages_for_session("fx-stored".to_owned())
            .expect("session rows");
        assert!(
            messages
                .iter()
                .any(|m| m.role == Role::User && m.content == "check the system state"),
            "user row persists (persist-then-send)"
        );
        assert!(
            messages.iter().any(|m| m.role == Role::Assistant
                && m.content == "I'll check the system state for you.\n"),
            "the sealed narration persists"
        );
        assert!(
            messages
                .iter()
                .any(|m| m.role == Role::Tool && m.tool_name.as_deref() == Some("bash")),
            "the tool row persists"
        );
        let final_persisted = messages
            .iter()
            .find(|m| m.role == Role::Assistant && m.content.contains("The answer"))
            .expect("final agent row");
        assert!(
            !final_persisted.content.contains("I'll check"),
            "#842 strip is what PERSISTS (no re-render surprises)"
        );
        assert_eq!(
            final_persisted.completion_id.as_deref(),
            Some("fx-completion-1")
        );
        assert_eq!(final_persisted.token_count, Some(42));
        let sessions = reopened.list_sessions().expect("registry");
        assert!(sessions.iter().any(|s| s.session_id == "fx-stored"));
        std::fs::remove_dir_all(root).ok();
    }

    /// Chat export (fixture): one request yields the canned file exactly once
    /// (the snapshot that carries it is the only one that has it).
    #[test]
    fn export_session_delivers_the_file_once() {
        let engine = ChatEngine::with_config(EngineConfig::default());
        let rx = engine.receiver();
        engine.start_fixture();
        wait_snapshot(&rx, |s| s.active && s.can_submit, 5_000);
        engine.export_session();
        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        let mut found = Vec::new();
        while std::time::Instant::now() < deadline && found.is_empty() {
            {
                let guard = rx.lock().expect("rx mutex");
                while let Ok(mut snapshot) = guard.try_recv() {
                    if let Some(file) = snapshot.export.take() {
                        found.push(file);
                    }
                }
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        assert_eq!(found, vec![chat_export::fixture_export()]);
    }

    /// A duplicate submission within the 0.5 s window (mobile 3440-3443)
    /// must not append a second user row.
    #[test]
    fn duplicate_submission_suppressed_within_half_a_second() {
        let engine = ChatEngine::with_config(EngineConfig::default());
        let rx = engine.receiver();
        engine.start_fixture();
        engine.send("same text", false);
        engine.send("same text", false);
        let snapshot = wait_snapshot(&rx, |s| s.rows.iter().any(|r| r.kind == "user"), 5_000);
        let user_rows = snapshot
            .rows
            .iter()
            .filter(|r| r.kind == "user" && r.text == "same text")
            .count();
        assert_eq!(user_rows, 1, "0.5 s window suppresses the duplicate");
    }

    /// Fixture interrupt: the streamed partial seals (persisted), the
    /// canned sentinel closes the turn as a SYSTEM notice.
    #[test]
    fn fixture_interrupt_seals_and_notifies() {
        let root = temp_root("fixture-interrupt");
        let engine = ChatEngine::with_config(EngineConfig {
            store_dir: Some(root.join("store")),
            profiles_dir: Some(root.join("profiles")),
            fixture_persist: true,
            ..EngineConfig::default()
        });
        let rx = engine.receiver();
        engine.start_fixture();
        engine.send("tell me something long", false);
        wait_snapshot(&rx, |s| s.turning, 5_000);
        engine.interrupt();
        let done = wait_snapshot(
            &rx,
            |s| {
                !s.turning
                    && s.rows
                        .iter()
                        .any(|r| r.kind == "system" && r.text == "Operation interrupted.")
            },
            5_000,
        );
        assert!(
            !done.rows.iter().any(|r| r.status == "streaming"),
            "interrupt seals the partial"
        );
        // The partial persisted + the notice persisted.
        let store = Store::open(root.join("store").join("chat.db")).expect("reopen");
        let messages = store
            .messages_for_session("fx-stored".to_owned())
            .expect("rows");
        assert!(
            messages
                .iter()
                .any(|m| m.role == Role::User && m.content == "tell me something long"),
        );
        assert!(
            messages
                .iter()
                .any(|m| m.role == Role::System && m.content == "Operation interrupted."),
        );
        std::fs::remove_dir_all(root).ok();
    }

    // ── live end-to-end (feature `live-e2e`, env LIVE_GW_URL) ───────────

    #[cfg(feature = "live-e2e")]
    #[test]
    fn live_e2e_turn_streams_steer_interrupt_persists() {
        let base_url = match std::env::var("LIVE_GW_URL") {
            Ok(url) if !url.trim().is_empty() => url,
            _ => {
                eprintln!(
                    "SKIPPED: set LIVE_GW_URL (dashboard BASE url, token or no-gate mode) to run \
                     the live chat end-to-end test"
                );
                return;
            }
        };
        let dir = temp_root("live-e2e");
        let profiles = temp_root("live-e2e-profiles");
        let endpoint = ServerEndpoint::parse(&base_url).expect("LIVE_GW_URL parses");

        // The REAL per-generation credential path (SPA re-mint with the
        // stored token as fallback; loopback dashboards regenerate tokens
        // per start).
        let mint_endpoint = endpoint.clone();
        let credential = Box::new(CallbackSource::new(move |_generation| {
            let endpoint = mint_endpoint.clone();
            Box::pin(async move {
                let client = RestClient::builder(endpoint)
                    .build()
                    .map_err(|e| CredentialError::Rejected(e.to_string()))?;
                let token = client
                    .refresh_spa_token()
                    .await
                    .map_err(credential_error_from_rest)?;
                Ok(Credential {
                    param: WsAuthParam::Token,
                    value: token,
                })
            })
        }));

        let engine = ChatEngine::with_config(EngineConfig {
            credential: Some(credential),
            ws_config: Some(WsConfig::new(base_url)),
            store_dir: Some(dir.clone().join("store")),
            profiles_dir: Some(profiles),
            ..EngineConfig::default()
        });
        let rx = engine.receiver();
        engine.activate("live-e2e");
        let connected = wait_snapshot(&rx, |s| s.can_submit, 20_000);
        assert_eq!(connected.gateway_label, "connected");

        // A long guaranteed stream: `ok`-style prompts complete before the
        // test can interrupt (fast models — 2026 glm replies in ~2s), and an
        // interrupt on an already-idle session emits no sentinel.
        engine.send(
            "Count from one to eight hundred, one number per line, with no other text",
            false,
        );
        let streamed = wait_snapshot(
            &rx,
            |s| {
                s.turning
                    && s.rows.iter().any(|r| {
                        r.kind == "agent"
                            && r.status == "streaming"
                            && r.text.trim_end().chars().count() > 20
                    })
            },
            60_000,
        );
        assert!(streamed.active, "the turn bound a session");
        // Steer while streaming (accepted statuses: queued|steered).
        engine.send("also mention the dashboard", true);
        wait_snapshot(
            &rx,
            |s| {
                s.rows
                    .iter()
                    .any(|r| r.kind == "user" && r.text == "also mention the dashboard")
            },
            30_000,
        );
        // Interrupt mid-stream (the stream is provably up: >20 chars live).
        // Real gateway close shape (T11 wire probe, 2026-10-14): the turn
        // seals via `message.complete {status:"interrupted", text:<partial>}`
        // — the desktop finalizes the partial through the standard close
        // (no SYSTEM notice for a user interrupt; the "Operation
        // interrupted…" sentinel text only appears on retry-abort closes,
        // fixture-pinned). So wait for the turn END, then assert the
        // interrupted close persisted a partial (the last streamed number
        // `800` never renders if the interrupt was accepted).
        engine.interrupt();
        let done = wait_snapshot(
            &rx,
            |s| {
                !s.turning
                    && (s.rows.iter().any(|r| {
                        r.kind == "system"
                            && (r.text.starts_with("Operation interrupted")
                                || r.text == crate::chat::REPETITION_LOOP_INTERRUPTED)
                    }) || s
                        .rows
                        .iter()
                        .all(|r| !(r.kind == "agent" && r.text.contains("800"))))
            },
            60_000,
        );
        let stored_id = done.stored_id.clone();
        assert!(!stored_id.is_empty());

        // Restart round trip against the REAL store.
        let reopened = Store::open(dir.join("store").join("chat.db")).expect("reopen");
        let messages = reopened
            .messages_for_session(stored_id)
            .expect("persisted rows");
        assert!(
            messages
                .iter()
                .any(|m| m.role == Role::User && m.content.contains("eight hundred")),
            "the prompt persisted"
        );
        assert!(
            messages
                .iter()
                .any(|m| m.role == Role::User && m.content == "also mention the dashboard"),
            "the steered prompt persisted"
        );
        assert!(
            messages.iter().any(|m| m.role == Role::Assistant),
            "streamed agent rows persisted"
        );
    }

    /// LIVE token meter (E4.6): one real turn drives the meter from
    /// `session.usage`, and the meter's numbers equal an INDEPENDENT
    /// `session.usage` read for the same session (second WS connection,
    /// resumed by the stored id). Same env/credential path as the test above.
    #[cfg(feature = "live-e2e")]
    #[test]
    fn live_e2e_turn_fills_the_usage_meter() {
        let base_url = match std::env::var("LIVE_GW_URL") {
            Ok(url) if !url.trim().is_empty() => url,
            _ => {
                eprintln!("SKIPPED: set LIVE_GW_URL to run the live usage-meter test");
                return;
            }
        };
        let endpoint = ServerEndpoint::parse(&base_url).expect("LIVE_GW_URL parses");
        let token_source = |endpoint: ServerEndpoint| -> Box<dyn CredentialSource> {
            Box::new(CallbackSource::new(move |_generation| {
                let endpoint = endpoint.clone();
                Box::pin(async move {
                    let client = RestClient::builder(endpoint)
                        .build()
                        .map_err(|e| CredentialError::Rejected(e.to_string()))?;
                    let token = client
                        .refresh_spa_token()
                        .await
                        .map_err(credential_error_from_rest)?;
                    Ok(Credential {
                        param: WsAuthParam::Token,
                        value: token,
                    })
                })
            }))
        };
        let dir = temp_root("live-usage");
        let engine = ChatEngine::with_config(EngineConfig {
            credential: Some(token_source(endpoint.clone())),
            ws_config: Some(WsConfig::new(base_url.clone())),
            store_dir: Some(dir.clone().join("store")),
            profiles_dir: Some(temp_root("live-usage-profiles")),
            ..EngineConfig::default()
        });
        let rx = engine.receiver();
        engine.activate("live-usage");
        let connected = wait_snapshot(&rx, |s| s.can_submit, 20_000);
        assert_eq!(connected.gateway_label, "connected");

        engine.send("Run the shell command sleep 15 with the terminal tool, then reply with the single word done", false);
        // Turn end: the agent row sealed and the turn closed.
        let done = wait_snapshot(
            &rx,
            |s| {
                !s.turning
                    && s.rows
                        .iter()
                        .any(|r| r.kind == "agent" && r.status.is_empty())
            },
            120_000,
        );
        let stored = done.stored_id.clone();

        // Independent read: a second connection resumes the same stored
        // session and asks for `session.usage` by its runtime id.
        let rt = tokio::runtime::Runtime::new().expect("tokio");
        let independent = rt.block_on(async {
            let second = WsClient::spawn_boxed(
                WsConfig::new(base_url.clone()),
                token_source(endpoint.clone()),
            );
            second.connect();
            for _ in 0..200 {
                if second.is_connected() {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(100)).await;
            }
            assert!(second.is_connected(), "second connection up");
            let resumed = second
                .call(
                    "session.resume",
                    json!({"session_id": stored, "source": DESKTOP_SESSION_SOURCE}),
                )
                .await
                .expect("session.resume");
            let runtime = resumed["session_id"]
                .as_str()
                .expect("runtime id")
                .to_owned();
            let raw = second
                .call(SESSION_USAGE.name, json!({"session_id": runtime}))
                .await
                .expect("session.usage");
            serde_json::from_value::<SessionUsageResult>(raw).expect("usage decodes")
        });
        let expected = crate::usage::meter_rows(&crate::usage::UsageSnapshot(independent));
        assert!(
            expected.iter().any(|(l, v)| l == "In" && v != "—"),
            "the independent read carries token counts: {expected:?}"
        );

        // The engine's meter converges on the same numbers (the turn-end
        // read, or a later push, may land a beat after the turn closes).
        let meter = wait_snapshot(&rx, |s| s.usage.rows == expected, 30_000);
        assert!(!meter.usage.unavailable, "the meter read succeeded");
        eprintln!("live usage meter: {:?}", meter.usage.rows);
    }

    /// LIVE processes-panel leg (E1.5): spawn long-running background
    /// commands THROUGH real chat turns — ONE spawn per turn, because a
    /// single "do this twice" prompt once returned the same tool call
    /// twice and the runner dedupes identical calls (2026-10-14 agent.log)
    /// — watch each row ride the panel (list + an uptime that advances),
    /// kill one live (exit surfaces in the row), then the /stop
    /// semantics: the global `process.stop {}` kills the rest and its
    /// outcome notice persists — with NO interrupt sentinel on an idle
    /// interrupt (E1.3 live fact).
    #[cfg(feature = "live-e2e")]
    #[test]
    fn live_e2e_processes_spawn_kill_stopall() {
        let base_url = match std::env::var("LIVE_GW_URL") {
            Ok(url) if !url.trim().is_empty() => url,
            _ => {
                eprintln!(
                    "SKIPPED: set LIVE_GW_URL (dashboard BASE url) to run the live processes \
                     end-to-end test"
                );
                return;
            }
        };
        let dir = temp_root("live-e2e-procs");
        let profiles = temp_root("live-e2e-procs-profiles");
        let endpoint = ServerEndpoint::parse(&base_url).expect("LIVE_GW_URL parses");

        let mint_endpoint = endpoint.clone();
        let credential = Box::new(CallbackSource::new(move |_generation| {
            let endpoint = mint_endpoint.clone();
            Box::pin(async move {
                let client = RestClient::builder(endpoint)
                    .build()
                    .map_err(|e| CredentialError::Rejected(e.to_string()))?;
                let token = client
                    .refresh_spa_token()
                    .await
                    .map_err(credential_error_from_rest)?;
                Ok(Credential {
                    param: WsAuthParam::Token,
                    value: token,
                })
            })
        }));

        let engine = ChatEngine::with_config(EngineConfig {
            credential: Some(credential),
            ws_config: Some(WsConfig::new(base_url)),
            store_dir: Some(dir.clone().join("store")),
            profiles_dir: Some(profiles),
            ..EngineConfig::default()
        });
        let rx = engine.receiver();
        engine.activate("live-e2e-procs");
        wait_snapshot(&rx, |s| s.can_submit, 30_000);

        // The REAL background-process tool is the terminal tool's background
        // mode (the gateway's registry); a plain (foreground) terminal call
        // never registers a row (2026-10-14 probe). While a row merely runs
        // NO event arrives, so the panel surfaces it only through a poll:
        // this leg drives the SAME refresh op the page could.
        let spawn_prompt = "Use the terminal tool once with command `sleep 240` and \
             parameter background=true (background mode starts the command and returns \
             its process id immediately; never run sleep 240 in the foreground). Then \
             reply with exactly: spawned";

        // Spawn turn 1: gate on the FULL client seal — a completed TOOL ROW
        // (a pre-send snapshot ALSO says !turning, so the turn state is no
        // start gate) and then the agent row sealed (empty status). A prompt
        // submitted while the server still counts the previous turn
        // `running` takes the busy path (redirect → fallback hard interrupt
        // + durable queue, 2026-10-14 live) — never race that settle window.
        engine.send(spawn_prompt, false);
        wait_snapshot(
            &rx,
            |s| {
                s.rows
                    .iter()
                    .any(|r| r.kind == "tool" && r.status == "completed")
            },
            120_000,
        );
        wait_snapshot(
            &rx,
            |s| {
                s.rows
                    .iter()
                    .any(|r| r.kind == "agent" && r.text.contains("spawned") && r.status.is_empty())
            },
            120_000,
        );
        std::thread::sleep(Duration::from_secs(2));
        let first = poll_running_rows(&rx, &engine, 1, 45_000);
        assert!(
            first
                .processes
                .iter()
                .any(|p| p.status == "running" && p.title.contains("sleep")),
            "the first spawn turn left no running panel row: {:?}",
            first.processes
        );

        // Spawn turn 2: the same settle discipline — TWO completed tool rows
        // (turn 1's already sits in the transcript), the sealed turn-2 agent
        // row, then the margin.
        engine.send(spawn_prompt, false);
        wait_snapshot(
            &rx,
            |s| {
                s.rows
                    .iter()
                    .filter(|r| r.kind == "tool" && r.status == "completed")
                    .count()
                    >= 2
            },
            120_000,
        );
        wait_snapshot(
            &rx,
            |s| {
                s.rows
                    .iter()
                    .filter(|r| {
                        r.kind == "agent" && r.text.contains("spawned") && r.status.is_empty()
                    })
                    .count()
                    >= 2
            },
            120_000,
        );
        std::thread::sleep(Duration::from_secs(2));
        let second = poll_running_rows(&rx, &engine, 2, 45_000);
        let sleep_rows: Vec<ProcessView> = second
            .processes
            .iter()
            .filter(|p| p.status == "running" && p.title.contains("sleep"))
            .cloned()
            .collect();
        assert!(
            sleep_rows.len() >= 2,
            "two spawn turns should leave two running panel rows: {:?}",
            second.processes
        );

        // Uptime renders and ADVANCES: detail carries an uptime arm now and
        // a different one after a live second.
        let before_uptime = sleep_rows[0].detail.clone();
        std::thread::sleep(Duration::from_secs(4));
        engine.refresh_processes();
        let advanced = wait_snapshot(
            &rx,
            |s| {
                s.processes.iter().any(|p| {
                    p.process_id == sleep_rows[0].process_id
                        && p.status == "running"
                        && p.detail != before_uptime
                })
            },
            10_000,
        );
        let advanced_uptime = advanced
            .processes
            .iter()
            .find(|p| p.process_id == sleep_rows[0].process_id)
            .expect("the row survives the refresh")
            .detail
            .clone();
        assert_ne!(advanced_uptime, before_uptime, "uptime advanced live");

        // Per-row kill: exact wire shape `process.kill {session_id: <active>,
        // process_id: <row>}`; the tail refresh surfaces the exit.
        let victim = &sleep_rows[0];
        engine.kill_process(&victim.process_id);
        let killed = wait_snapshot(
            &rx,
            |s| {
                s.processes
                    .iter()
                    .any(|p| p.process_id == victim.process_id && p.status == "exited")
            },
            30_000,
        );
        let exited_row = killed
            .processes
            .iter()
            .find(|p| p.process_id == victim.process_id)
            .expect("the killed row stays visible");
        assert!(
            exited_row.detail.contains("exit"),
            "the exit code renders on the exited row: {}",
            exited_row.detail
        );

        // The count post-kill is what /stop should report: exactly the rows
        // stop-all kills. (Exactly one here — the victim already died.)
        let expected_killed = killed
            .processes
            .iter()
            .filter(|p| p.status == "running")
            .count() as i64;
        assert_eq!(
            expected_killed, 1,
            "exactly one spawned row survives the victim kill: {:?}",
            killed.processes
        );

        // Stop-all on an IDLE session (full /stop parity): interrupt emits
        // NOTHING here, the global `process.stop {}` kills the rest, and
        // the persisted notice carries the mobile copy for the kill count.
        engine.stop_all_processes();
        let stopped = wait_snapshot(
            &rx,
            |s| s.proc_running_count == 0 && s.rows.iter().any(|r| r.kind == "system"),
            60_000,
        );
        assert!(
            stopped
                .rows
                .iter()
                .any(|r| r.kind == "system"
                    && r.text == crate::chat::stop_notice_text(expected_killed)),
            "the stop-all outcome notice persists for killed={expected_killed}: {:?}",
            stopped
                .rows
                .iter()
                .filter(|r| r.kind == "system")
                .map(|r| r.text.clone())
                .collect::<Vec<_>>()
        );
        assert!(
            !stopped
                .rows
                .iter()
                .any(|r| r.kind == "system" && r.text.starts_with("Operation interrupted")),
            "an idle interrupt sent no sentinel (E1.3 live fact)"
        );
        assert!(
            stopped.processes.iter().all(|p| p.status == "exited"),
            "stop-all exited every running row"
        );
    }

    /// Drain+probe pump WITHOUT a deadline assert (live legs drive bounded
    /// poll loops of their own; None past the limit).
    #[cfg(feature = "live-e2e")]
    fn try_chat_snapshot(
        rx: &Arc<Mutex<mpsc::Receiver<ChatSnapshot>>>,
        probe: impl Fn(&ChatSnapshot) -> bool,
        limit_ms: u128,
    ) -> Option<ChatSnapshot> {
        let deadline = std::time::Instant::now() + Duration::from_millis(limit_ms as u64);
        let mut last: Option<ChatSnapshot> = None;
        loop {
            let got = {
                let guard = rx.lock().expect("rx mutex");
                let mut drained = None;
                while let Ok(snapshot) = guard.try_recv() {
                    drained = Some(snapshot);
                }
                drained
            };
            if let Some(snapshot) = got {
                last = Some(snapshot);
            }
            if let Some(snapshot) = last.clone()
                && probe(&snapshot)
            {
                return Some(snapshot);
            }
            if std::time::Instant::now() >= deadline {
                return None;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    /// The panel's bounded poll: drive the refresh op and pump until
    /// `want` running rows render, retrying window by window.
    #[cfg(feature = "live-e2e")]
    fn poll_running_rows(
        rx: &Arc<Mutex<mpsc::Receiver<ChatSnapshot>>>,
        engine: &ChatEngine,
        want: usize,
        budget_ms: u128,
    ) -> ChatSnapshot {
        let deadline = std::time::Instant::now() + Duration::from_millis(budget_ms as u64);
        loop {
            engine.refresh_processes();
            if let Some(shown) = try_chat_snapshot(
                rx,
                |s| s.processes.iter().filter(|p| p.status == "running").count() >= want,
                5_000,
            ) {
                return shown;
            }
            assert!(
                std::time::Instant::now() < deadline,
                "no {want} running panel rows within {budget_ms}ms of polls"
            );
        }
    }

    // ── processes panel (E1.3) ─────────────────────────────────────────────

    /// Serializes the fixture-ops-log tests: FIXTURE_OPS is a process-wide
    /// static while tests run on parallel threads.
    static FX_LOG_LOCK: Mutex<()> = Mutex::new(());

    fn fixture_ops_reset() {
        FIXTURE_OPS
            .lock()
            .expect("fixture ops log poisoned")
            .clear();
    }

    fn fixture_ops_snapshot() -> Vec<String> {
        FIXTURE_OPS
            .lock()
            .expect("fixture ops log poisoned")
            .clone()
    }

    fn fixture_ops_contains(line: &str) -> bool {
        fixture_ops_snapshot().iter().any(|op| op == line)
    }

    fn fixture_ops_position(line: &str) -> Option<usize> {
        fixture_ops_snapshot().iter().position(|op| op == line)
    }

    fn find_proc<'snap>(
        snapshot: &'snap ChatSnapshot,
        process_id: &str,
    ) -> Option<&'snap ProcessView> {
        snapshot
            .processes
            .iter()
            .find(|p| p.process_id == process_id)
    }

    /// Fixture panel: the seeded registry lists 3 rows and the panel-open
    /// refresh rides `process.list {"session_id": <active>}` — the exact
    /// wire shape, proven through the fixture-op log (no sockets; T8
    /// fixture discipline).
    #[test]
    fn fixture_processes_list_the_registry_with_exact_params() {
        let _guard = FX_LOG_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        fixture_ops_reset();
        let engine = ChatEngine::with_config(EngineConfig::default());
        let rx = engine.receiver();
        engine.start_fixture();
        let first = wait_snapshot(&rx, |s| s.processes.len() == 3, 5_000);
        assert_eq!(first.proc_running_count, 2);
        // Title derivation (ProcessInfo.title parity).
        assert_eq!(
            find_proc(&first, "fx-proc-1").expect("row 1").title,
            "watch -n1 date"
        );
        // Detail derivation (ProcessInspectionCard.subtitle parity + deskop exit code).
        let p1 = find_proc(&first, "fx-proc-1").expect("row 1");
        assert_eq!(p1.detail, "pid 101 · 1m 5s · /tmp/demo");
        assert_eq!(p1.status, "running");
        assert!(p1.tail.contains("10:59:00"));
        let p2 = find_proc(&first, "fx-proc-2").expect("row 2");
        assert!(p2.scoped, "session_scoped rows flag the cue");
        assert_eq!(p2.title, "python -u -m hermes.stream");
        let p3 = find_proc(&first, "fx-proc-3").expect("row 3");
        assert_eq!(p3.status, "exited");
        assert_eq!(p3.detail, "pid 103 · 6m 40s · exit 0");
        // The explicit refresh op rides the exact wire params.
        engine.refresh_processes();
        wait_snapshot(
            &rx,
            |_| fixture_ops_contains(r#"process.list {"session_id":"fx-runtime"}"#),
            5_000,
        );
        assert!(fixture_ops_contains(
            r#"process.list {"session_id":"fx-runtime"}"#
        ));
    }

    /// Card Q9: fixture prompts answer by their own ids and leave the list.
    #[test]
    fn fixture_prompts_answer_and_remove_through_the_wire_log() {
        let _guard = FX_LOG_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        fixture_ops_reset();
        let engine = ChatEngine::with_config(EngineConfig::default());
        let rx = engine.receiver();
        engine.start_fixture();
        wait_snapshot(&rx, |s| s.can_submit, 5_000);
        engine.start_fixture_prompts();
        let open = wait_snapshot(&rx, |s| s.prompts.len() == 3, 5_000);
        assert_eq!(open.prompts[0].id, "fx-approval-1");
        assert_eq!(open.prompts[1].id, "fx-clarify-1");
        assert_eq!(open.prompts[2].id, "fx-batch-1");

        // A choice the approval does not offer is refused; the card stays.
        engine.answer_approval("fx-approval-1", "bogus");
        let refused = wait_snapshot(
            &rx,
            |s| s.rows.iter().any(|r| r.text.contains("is not offered")),
            5_000,
        );
        assert!(refused.prompts.iter().any(|p| p.id == "fx-approval-1"));

        // An offered choice answers the server request by its own id.
        engine.answer_approval("fx-approval-1", "once");
        let after_approval = wait_snapshot(&rx, |s| s.prompts.len() == 2, 5_000);
        assert_eq!(after_approval.prompts[0].id, "fx-clarify-1");
        let approval_body =
            json!({"id": "fx-approval-1", "result": {"choice": "once", "all": false}});
        assert!(fixture_ops_contains(&format!(
            "server.respond {approval_body}"
        )));

        // Free text answers the clarify with the single-question `answer` body.
        engine.answer_clarify("fx-clarify-1", "  dev  ");
        wait_snapshot(
            &rx,
            |s| s.prompts.len() == 1 && s.prompts[0].id == "fx-batch-1",
            5_000,
        );
        let clarify_body = json!({"id": "fx-clarify-1", "result": {"answer": "dev"}});
        assert!(fixture_ops_contains(&format!(
            "server.respond {clarify_body}"
        )));
    }

    #[test]
    fn fixture_batch_submit_locks_each_open_question_canonically() {
        // Canonical gateway (the fixture default): one clarify.lock per OPEN
        // question with its answer; the locked q0 is not sent again; the
        // legacy `server.respond {answers}` body never goes out.
        let _guard = FX_LOG_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        fixture_ops_reset();
        let engine = ChatEngine::with_config(EngineConfig::default());
        let rx = engine.receiver();
        engine.start_fixture();
        wait_snapshot(&rx, |s| s.can_submit, 5_000);
        engine.start_fixture_prompts();
        wait_snapshot(&rx, |s| s.prompts.len() == 3, 5_000);

        engine.toggle_clarify_choice("fx-batch-1", "q1", "lint");
        engine.set_clarify_text("fx-batch-1", "q2", "  fix docs  ");
        engine.submit_clarify("fx-batch-1");
        // A second submit queued behind the first is single-flight: the
        // first lock run has not settled yet, so it sends nothing.
        engine.submit_clarify("fx-batch-1");
        wait_snapshot(
            &rx,
            |s| !s.prompts.iter().any(|p| p.id == "fx-batch-1"),
            5_000,
        );
        let lock_lines = fixture_ops_snapshot()
            .iter()
            .filter(|op| op.starts_with("clarify.lock"))
            .count();
        assert_eq!(lock_lines, 2, "one lock per open question, once");

        // The lock carries the SERVER request id (mobile ChatClarifyDelegate).
        assert!(fixture_ops_contains(&format!(
            "clarify.lock {}",
            json!({"request_id": "fx-batch-1", "question_id": "q1", "answer": "lint"})
        )));
        assert!(fixture_ops_contains(&format!(
            "clarify.lock {}",
            json!({"request_id": "fx-batch-1", "question_id": "q2", "answer": "fix docs"})
        )));
        let ops = fixture_ops_snapshot();
        assert!(
            !ops.iter()
                .any(|op| op.starts_with("clarify.lock") && op.contains("\"q0\"")),
            "the server-locked question is never re-sent: {ops:?}"
        );
        assert!(
            !ops.iter()
                .any(|op| op.starts_with("server.respond") && op.contains("fx-batch-1")),
            "no legacy batch body: {ops:?}"
        );
    }

    #[test]
    fn fixture_batch_submit_legacy_keeps_the_answers_body() {
        let _guard = FX_LOG_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        fixture_ops_reset();
        let engine = ChatEngine::with_config(EngineConfig {
            legacy_clarify: true,
            ..EngineConfig::default()
        });
        let rx = engine.receiver();
        engine.start_fixture();
        wait_snapshot(&rx, |s| s.can_submit, 5_000);
        engine.start_fixture_prompts();
        wait_snapshot(&rx, |s| s.prompts.len() == 3, 5_000);

        engine.toggle_clarify_choice("fx-batch-1", "q1", "lint");
        engine.set_clarify_text("fx-batch-1", "q2", "  fix docs  ");
        engine.submit_clarify("fx-batch-1");
        wait_snapshot(
            &rx,
            |s| !s.prompts.iter().any(|p| p.id == "fx-batch-1"),
            5_000,
        );
        let body = json!({
            "id": "fx-batch-1",
            "result": {"answers": {"q0": "main", "q1": "lint", "q2": "fix docs"}}
        });
        assert!(fixture_ops_contains(&format!("server.respond {body}")));
        assert!(
            !fixture_ops_snapshot()
                .iter()
                .any(|op| op.starts_with("clarify.lock")),
            "a legacy gateway never sees clarify.lock"
        );
    }

    #[test]
    fn fixture_canonical_single_answer_echoes_the_generation_fence() {
        // An owner prompt (clarify.request + execution_generation, no server
        // request id) answers through clarify.respond with exactly the four
        // canonical keys (mobile canonicalClarifyRespondParams).
        let _guard = FX_LOG_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        fixture_ops_reset();
        let engine = ChatEngine::with_config(EngineConfig::default());
        let rx = engine.receiver();
        engine.start_fixture();
        wait_snapshot(&rx, |s| s.can_submit, 5_000);
        let mut prompt = clarify_prompt(
            None,
            Some("pr-1".to_owned()),
            &[ClarifyQuestion {
                qid: "q0".to_owned(),
                question: "Which branch?".to_owned(),
                choices: Some(vec!["main".to_owned(), "dev".to_owned()]),
                multi_select: false,
            }],
            None,
        )
        .expect("one question");
        if let PromptKind::Clarify(clarify) = &mut prompt.kind {
            clarify.execution_generation = Some(7);
        }
        engine.fixture_event(GatewayEvent::PromptRequested {
            prompt: Box::new(prompt),
        });
        wait_snapshot(&rx, |s| s.prompts.iter().any(|p| p.id == "pr-1"), 5_000);

        engine.answer_clarify("pr-1", " dev ");
        wait_snapshot(&rx, |s| !s.prompts.iter().any(|p| p.id == "pr-1"), 5_000);
        let line = fixture_ops_snapshot()
            .into_iter()
            .find(|op| op.starts_with("clarify.respond "))
            .expect("a clarify.respond went out");
        let params: Value =
            serde_json::from_str(line.trim_start_matches("clarify.respond ")).expect("json body");
        assert_eq!(params["execution_generation"], json!(7));
        assert_eq!(params["prompt_id"], json!("pr-1"));
        assert_eq!(params["answer"], json!("dev"));
        assert!(params["session_id"].is_string());
        for legacy in ["response", "question_id", "clarify_id", "request_id"] {
            assert!(params.get(legacy).is_none(), "no legacy key {legacy}");
        }
    }

    #[test]
    fn fixture_clarify_settled_closes_the_card_for_good() {
        let _guard = FX_LOG_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        fixture_ops_reset();
        let engine = ChatEngine::with_config(EngineConfig::default());
        let rx = engine.receiver();
        engine.start_fixture();
        wait_snapshot(&rx, |s| s.can_submit, 5_000);
        engine.start_fixture_prompts();
        wait_snapshot(&rx, |s| s.prompts.len() == 3, 5_000);

        engine.fixture_event(GatewayEvent::ClarifySettled {
            request_id: Some("fx-clarify-req-1".to_owned()),
        });
        wait_snapshot(
            &rx,
            |s| !s.prompts.iter().any(|p| p.id == "fx-clarify-1"),
            5_000,
        );

        // A replay of the settled request is never re-shown (#1779); a fresh
        // sentinel request behind it proves the replay was processed first.
        let replay = clarify_prompt(
            Some("fx-clarify-1".to_owned()),
            Some("fx-clarify-req-1".to_owned()),
            &[ClarifyQuestion {
                qid: "q0".to_owned(),
                question: "Which branch should the fixture use?".to_owned(),
                choices: Some(vec!["main".to_owned(), "dev".to_owned()]),
                multi_select: false,
            }],
            None,
        );
        engine.fixture_event(GatewayEvent::PromptRequested {
            prompt: Box::new(replay.expect("one question")),
        });
        let sentinel = clarify_prompt(
            None,
            Some("fx-sentinel-req".to_owned()),
            &[ClarifyQuestion {
                qid: "q0".to_owned(),
                question: "Sentinel?".to_owned(),
                choices: None,
                multi_select: false,
            }],
            None,
        );
        engine.fixture_event(GatewayEvent::PromptRequested {
            prompt: Box::new(sentinel.expect("one question")),
        });
        let after = wait_snapshot(
            &rx,
            |s| s.prompts.iter().any(|p| p.id == "fx-sentinel-req"),
            5_000,
        );
        assert!(
            !after.prompts.iter().any(|p| p.id == "fx-clarify-1"),
            "a settled clarify stays closed"
        );
    }

    #[test]
    fn fixture_activate_shows_no_profile_error() {
        // The chat page calls activate("") on load; in fixture mode (--demo)
        // that must not replace the fixture with the "No saved connection
        // profile" error (card t_517f88be bug 4).
        let _guard = FX_LOG_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        fixture_ops_reset();
        let engine = ChatEngine::with_config(EngineConfig::default());
        let rx = engine.receiver();
        engine.start_fixture();
        wait_snapshot(&rx, |s| s.can_submit, 5_000);
        engine.activate("");
        engine.start_fixture_prompts();
        let snap = wait_snapshot(&rx, |s| s.prompts.len() == 3, 5_000);
        assert_eq!(snap.error, "");
    }

    #[test]
    fn model_reset_sends_config_set_and_never_a_prompt() {
        let _guard = FX_LOG_LOCK.lock().expect("fx log lock poisoned");
        fixture_ops_reset();
        let engine = ChatEngine::with_config(EngineConfig::default());
        let rx = engine.receiver();
        engine.start_fixture();
        wait_snapshot(&rx, |s| s.can_submit, 5_000);
        engine.send("/model reset", false);
        let done = wait_snapshot(
            &rx,
            |s| {
                s.rows.iter().any(|r| {
                    r.kind == "system" && r.text == "Session model reset to the configured default."
                })
            },
            5_000,
        );
        assert_eq!(done.error, "");
        assert!(
            fixture_ops_contains(r#"config.set {"key":"model","value":"reset"}"#),
            "the reset is one config.set on key model"
        );
        assert!(
            !fixture_ops_snapshot()
                .iter()
                .any(|op| op.starts_with("prompt.submit") || op.starts_with("session.create")),
            "a slash line never reaches the model"
        );
    }

    #[test]
    fn fixture_clarify_refuses_an_empty_answer() {
        let _guard = FX_LOG_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        fixture_ops_reset();
        let engine = ChatEngine::with_config(EngineConfig::default());
        let rx = engine.receiver();
        engine.start_fixture();
        wait_snapshot(&rx, |s| s.can_submit, 5_000);
        engine.start_fixture_prompts();
        wait_snapshot(&rx, |s| s.prompts.len() == 3, 5_000);
        engine.answer_clarify("fx-clarify-1", "   ");
        let still = wait_snapshot(
            &rx,
            |s| s.rows.iter().any(|r| r.text.contains("Type an answer")),
            5_000,
        );
        assert!(still.prompts.iter().any(|p| p.id == "fx-clarify-1"));
        assert!(
            !fixture_ops_contains("server.respond"),
            "nothing sent for an empty answer"
        );
    }

    /// kill → ack → auto re-sync: `process.kill` carries BOTH the session id
    /// (derived from the live binding) and the row's stable process id, and
    /// the tail `process.list` re-syncs the row to exited.
    #[test]
    fn fixture_kill_sends_the_exact_params_and_refreshes() {
        let _guard = FX_LOG_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        fixture_ops_reset();
        let engine = ChatEngine::with_config(EngineConfig::default());
        let rx = engine.receiver();
        engine.start_fixture();
        wait_snapshot(&rx, |s| s.processes.len() == 3, 5_000);
        engine.kill_process("fx-proc-2");
        let refreshed = wait_snapshot(
            &rx,
            |s| {
                s.proc_running_count == 1
                    && find_proc(s, "fx-proc-2").is_some_and(|p| p.status == "exited")
            },
            5_000,
        );
        // The refreshed row keeps the cwd (the registry reported it; the
        // subtitle joins only the parts the gateway reported) + the kill
        // exit code — the QML smoke asserts the same shape.
        assert_eq!(
            find_proc(&refreshed, "fx-proc-2").expect("row 2").detail,
            "pid 102 · 12s · /work · exit 143"
        );
        // Wire shape + ordering: the kill is followed by the re-sync list.
        let kill_pos = fixture_ops_position(
            r#"process.kill {"process_id":"fx-proc-2","session_id":"fx-runtime"}"#,
        )
        .expect("kill line recorded with session_id + process_id");
        let list_pos = fixture_ops_snapshot()[..=kill_pos]
            .iter()
            .rposition(|op| *op == r#"process.list {"session_id":"fx-runtime"}"#);
        assert!(
            list_pos.is_none(),
            "the re-sync list must come AFTER the kill"
        );
        assert!(
            fixture_ops_snapshot()
                .get(kill_pos + 1)
                .is_some_and(|op| op == r#"process.list {"session_id":"fx-runtime"}"#),
            "the auto re-sync follows the kill"
        );
    }

    /// An unknown process id kills nothing: not_found result, the list
    /// unchanged (mobile kill catch parity).
    #[test]
    fn fixture_kill_unknown_process_keeps_the_rows() {
        let _guard = FX_LOG_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        fixture_ops_reset();
        let engine = ChatEngine::with_config(EngineConfig::default());
        let rx = engine.receiver();
        engine.start_fixture();
        let before = wait_snapshot(&rx, |s| s.processes.len() == 3, 5_000);
        engine.kill_process("fx-nope");
        let after = wait_snapshot(
            &rx,
            |_| {
                fixture_ops_contains(
                    r#"process.kill {"process_id":"fx-nope","session_id":"fx-runtime"}"#,
                )
            },
            5_000,
        );
        assert_eq!(after.processes, before.processes, "rows stay untouched");
        assert_eq!(after.proc_running_count, 2);
    }

    /// `/stop` parity: interrupt (fixture sentinel) + the GLOBAL
    /// `process.stop` with the params object `{}` — session_id OMITTED —
    /// then every running row exits and the outcome lands as a system
    /// notice with the mobile copy.
    #[test]
    fn fixture_stop_all_sends_the_global_shape_and_notices() {
        let _guard = FX_LOG_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        fixture_ops_reset();
        let engine = ChatEngine::with_config(EngineConfig::default());
        let rx = engine.receiver();
        engine.start_fixture();
        wait_snapshot(&rx, |s| s.processes.len() == 3, 5_000);
        engine.stop_all_processes();
        let after = wait_snapshot(
            &rx,
            |s| {
                s.proc_running_count == 0
                    && s.rows
                        .iter()
                        .any(|r| r.kind == "system" && r.text == "Stopped 2 background processes.")
            },
            5_000,
        );
        assert!(
            fixture_ops_contains("process.stop {}"),
            "stop-all omits session_id"
        );
        assert!(
            !fixture_ops_snapshot()
                .iter()
                .any(|op| op.contains("process.stop") && op != "process.stop {}"),
            "no session-scoped stop shape is ever sent"
        );
        // Rows keep the exited state (desktop Display spec: no filtering).
        assert_eq!(
            after
                .processes
                .iter()
                .filter(|p| p.status == "exited")
                .count(),
            3
        );
        // /stop on an IDLE session: the REAL gateway emits NOTHING for an
        // idle interrupt (live-e2e fact: an already-idle interrupt sends no
        // sentinel) — only the stop-all outcome notice lands.
        assert!(
            !after
                .rows
                .iter()
                .any(|r| r.kind == "system" && r.text == "Operation interrupted."),
            "an idle /stop must not emit the interrupt sentinel"
        );

        // ── live second leg: /stop DURING a streamed turn ──
        // mobile stopSessionAndProcesses parity: the live turn goes through
        // the SAME composer-Stop path (interrupted-close sentinel becomes
        // the SYSTEM notice), the turn's remaining canned stream events
        // never land (real gateway cancels the model call — no "The answer"
        // final), and the stale registry still answers process.stop.
        engine.send("stop the live leg", false);
        wait_snapshot(&rx, |s| s.turning, 5_000);
        engine.stop_all_processes();
        // ONE final-state wait: interrupt notice + global-stop notice +
        // zero running rows ALL ride the same post-stop snapshot.
        let live: ChatSnapshot = wait_snapshot(
            &rx,
            |s| {
                s.proc_running_count == 0
                    && s.rows
                        .iter()
                        .any(|r| r.kind == "system" && r.text == "Operation interrupted.")
                    && s.rows
                        .iter()
                        .any(|r| r.kind == "system" && r.text == "No background processes to stop.")
            },
            5_000,
        );
        assert!(
            !live.rows.iter().any(|r| r.text.contains("The answer")),
            "the interrupted turn's canned final never lands (residue drop)"
        );
        assert!(
            !live
                .rows
                .iter()
                .any(|r| r.kind == "agent" && r.status == "streaming"),
            "no stream row survives the /stop interrupt"
        );
        // Each stop-all rode the global shape — exactly once per stop.
        assert_eq!(
            fixture_ops_snapshot()
                .iter()
                .filter(|op| *op == "process.stop {}")
                .count(),
            2,
            "one global process.stop per stop-all"
        );
    }

    /// Q11: a slash line never reaches the model. Unknown and deferred
    /// commands are notices that send nothing; `/help` lists the menu; a
    /// gateway command goes to `slash.exec` with the line minus its slash.
    #[test]
    fn slash_lines_route_locally_or_to_the_gateway_and_never_prompt() {
        let _guard = FX_LOG_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        fixture_ops_reset();
        let engine = ChatEngine::with_config(EngineConfig::default());
        let rx = engine.receiver();
        engine.start_fixture();
        wait_snapshot(&rx, |_| true, 5_000);

        engine.send("/bogus thing", false);
        let unknown = wait_snapshot(
            &rx,
            |s| {
                s.rows.iter().any(|r| {
                    r.kind == "system"
                        && r.text == "Unknown command /bogus — type / to see commands"
                })
            },
            5_000,
        );
        assert!(
            !unknown
                .rows
                .iter()
                .any(|r| r.kind == "user" && r.text.contains("/bogus")),
            "an unknown command is never sent as a prompt"
        );

        engine.send("/model gpt-x", false);
        wait_snapshot(
            &rx,
            |s| {
                s.rows.iter().any(|r| {
                    r.kind == "system" && r.text == "/model is not available in the desktop app yet"
                })
            },
            5_000,
        );

        engine.send("/help", false);
        let help = wait_snapshot(
            &rx,
            |s| {
                s.rows
                    .iter()
                    .any(|r| r.kind == "system" && r.text.starts_with("Slash commands:"))
            },
            5_000,
        );
        let help_text = help
            .rows
            .iter()
            .find(|r| r.kind == "system" && r.text.starts_with("Slash commands:"))
            .map(|r| r.text.clone())
            .unwrap_or_default();
        assert!(
            help_text.contains("/usage — Show token usage"),
            "{help_text}"
        );
        // `/model reset` is the one /model row the desktop runs; the rest of
        // the deferred set (here /reasoning) stays out of the menu.
        assert!(
            help_text.contains("/model reset — "),
            "the reset row is listed: {help_text}"
        );
        assert!(
            !help_text.contains("/reasoning"),
            "deferred names stay out of the menu"
        );

        engine.send("/usage 7d", false);
        let ran = wait_snapshot(
            &rx,
            |s| {
                s.rows
                    .iter()
                    .any(|r| r.kind == "system" && r.text == "fixture: /usage ran")
            },
            5_000,
        );
        assert!(
            fixture_ops_contains("slash.exec {\"command\":\"usage 7d\"}"),
            "a gateway command rides slash.exec without its slash: {:?}",
            fixture_ops_snapshot()
        );
        // Typed slash lines never create a user row: none of them was sent.
        assert!(
            !ran.rows
                .iter()
                .any(|r| r.kind == "user" && r.text.starts_with('/')),
            "no slash line is stored as a user prompt"
        );

        // Suggestions come from the same catalog the route uses.
        let rows = engine.slash_suggest("/us");
        assert_eq!(rows.first().map(|e| e.name.as_str()), Some("/usage"));
    }

    /// The locked-architecture event trigger: a `background.complete` push
    /// re-lists the panel (event-driven only — no cadence).
    #[test]
    fn background_complete_triggers_the_event_driven_relist() {
        let _guard = FX_LOG_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        fixture_ops_reset();
        let engine = ChatEngine::with_config(EngineConfig::default());
        let rx = engine.receiver();
        engine.start_fixture();
        wait_snapshot(&rx, |s| s.processes.len() == 3, 5_000);
        let lists_before = fixture_ops_snapshot()
            .iter()
            .filter(|op| op.starts_with("process.list "))
            .count();
        engine.fixture_event(GatewayEvent::BackgroundComplete);
        wait_snapshot(
            &rx,
            |_| {
                fixture_ops_snapshot()
                    .iter()
                    .filter(|op| op.starts_with("process.list "))
                    .count()
                    == lists_before + 1
            },
            5_000,
        );
    }

    /// The fixture_event seed seam MUST be fixture-gated — a live session
    /// (no fixture mode) never sees canned events.
    #[test]
    fn canned_events_drop_outside_fixture_mode() {
        let engine = ChatEngine::with_config(EngineConfig::default());
        let rx = engine.receiver();
        // The constructor sends nothing (the engine flushes only on
        // PROCESSED messages) — so the canned events go FIRST, and the
        // drain races nothing: outside fixture mode they must not produce
        // a snapshot.
        engine.fixture_event(GatewayEvent::BackgroundComplete);
        engine.fixture_event(GatewayEvent::MessageComplete {
            text: "canned".into(),
            reasoning: None,
            completion_id: None,
            usage: None,
        });
        // The FIRST inbox message flushes the engine's constructor-seeded
        // dirty=true baseline (default state — not canned content). Take it
        // once, drain fully; beyond that point the dropped canned
        // deliveries must produce NO further snapshot (dirty stays false).
        wait_snapshot(&rx, |_| true, 5_000);
        while rx.lock().expect("rx mutex").try_recv().is_ok() {}
        std::thread::sleep(Duration::from_millis(250));
        assert!(
            rx.lock().expect("rx mutex").try_recv().is_err(),
            "no snapshot from a canned event outside fixture mode"
        );
    }

    /// Tolerant process.list decode (E1.3 rule): absent `processes` →
    /// EMPTY list, never an error (fixture ugliness pre-recorded in E1.1).
    #[test]
    fn process_list_decode_is_tolerant() {
        // Absent key.
        let none = core::process_views(
            &serde_json::from_value::<ProcessListResult>(json!({}))
                .expect("{} decodes")
                .processes
                .unwrap_or_default(),
        );
        assert!(none.is_empty());
        // Wrong-shape result (not an object) still yields empty, no error.
        let garbage: Value = json!("not-an-object");
        let decoded: ProcessListResult = serde_json::from_value(garbage).unwrap_or_default();
        assert!(decoded.processes.is_none());
        // A bare row (only the required session_id) renders the fallbacks.
        let views = core::process_views(&[serde_json::from_value::<ProcessEntry>(json!({
            "session_id": "p1"
        }))
        .expect("bare entry decodes")]);
        assert_eq!(views.len(), 1);
        assert_eq!(views[0].title, "background process");
        assert_eq!(views[0].status, "running");
        assert!(views[0].detail.is_empty());
        assert!(!views[0].scoped);
        // Unknown extra keys stay tolerated (additionalProperties: true).
        let extras: ProcessEntry = serde_json::from_value(json!({
            "session_id": "p2",
            "owner_task_id": "t1",
            "completion_reason": "done"
        }))
        .expect("extras tolerated");
        assert_eq!(extras.session_id.as_deref(), Some("p2"));
    }

    /// Uptime + notice copy exact shapes (mobile parity, pinned).
    #[test]
    fn uptime_and_stop_notice_formats() {
        use crate::chat::{format_process_uptime, stop_notice_text};
        assert_eq!(format_process_uptime(0), "0s");
        assert_eq!(format_process_uptime(12), "12s");
        assert_eq!(format_process_uptime(65), "1m 5s");
        assert_eq!(format_process_uptime(400), "6m 40s");
        assert_eq!(format_process_uptime(3600), "1h 0m");
        assert_eq!(stop_notice_text(0), "No background processes to stop.");
        assert_eq!(stop_notice_text(1), "Stopped 1 background process.");
        assert_eq!(stop_notice_text(2), "Stopped 2 background processes.");
    }
}
