//! The analytics engine (E4.2) — the window-keyed fetch/cache and the
//! unit-normalised token/cost metrics every E4 screen renders.
//!
//! Port of the mobile analytics view model (`ui/analytics/AnalyticsViewModel.kt`,
//! cache keying in `data/local/AnalyticsCacheStore.kt`; traced facts in
//! docs/protocol-notes.md §"Analytics typed surface (E4.1)"). Split like the
//! cron/logs engines: ALL logic lives here (Qt-free). The pure core
//! ([`AnalyticsCore`]) owns the cache, the stale-while-revalidate state and the
//! fetch scheduling; the tokio task ([`AnalyticsEngine`]) only executes the
//! jobs the core hands out and feeds results back through its inbox.
//!
//! Decisions (card t_70dc2e5a, E4.3–E4.6 must not re-derive):
//! - Windows are [`DAY_OPTIONS`] (7/30/90), default [`DEFAULT_DAYS`].
//! - Cache key = `"<days>:<profile>"` ([`cache_key`]); no profile → `"<days>:"`.
//!   The cache holds ONE profile scope: a scope switch drops everything.
//! - In-memory only (no disk cache in E4).
//! - Two lanes, one fetch in flight each: `models` (fast) and `usage` (the
//!   insights engine, tens of seconds). A usage fetch for a window waits until
//!   that window's models fetch has SETTLED, so models always land first. A
//!   failed models fetch does not block usage (independent failure).
//! - The selected window is revalidated on every `select_window`; the other two
//!   windows are prefetched only while still empty.
//! - Stale-while-revalidate: a refresh keeps the previous data inside
//!   `Loading { cached }` / `Error { cached }`, so the view never blanks.
//! - Metrics return raw `f64`; rounding happens only in [`display_or_dash`].
//!   Every division is guarded: a zero denominator, a negative input or a
//!   non-finite result yields `None` (rendered "—"), never NaN/inf/0.
//! - Currency is the server's unit as received; the engine hard-codes none.

use std::collections::{BTreeMap, VecDeque};
use std::sync::{Arc, Mutex, mpsc};

use hermes_proto::methods::INSIGHTS_GET;
use hermes_proto::params::{InsightsGetParams, InsightsGetResult};
use hermes_proto::rest::{
    AnalyticsResponse, AuthMode, ModelsAnalyticsResponse, RestClient, RestError, ServerEndpoint,
};
use hermes_proto::ws::{
    CallbackSource, Credential, CredentialError, CredentialSource, WsAuthParam, WsClient, WsConfig,
};
use hermes_store::{ProfileAuthMode, ProfileStore};
use serde::Deserialize;
use serde_json::json;
use tokio::runtime::Runtime;
use tokio::sync::mpsc as tio_mpsc;

use crate::connect::AUTH_STALE_MESSAGE;

/// The selectable trailing windows in days (mobile `DAY_OPTIONS`).
pub const DAY_OPTIONS: [i64; 3] = [7, 30, 90];
/// The window selected on first open (mobile default).
pub const DEFAULT_DAYS: i64 = 30;

// ── Pure metrics — no Qt, no tokio, unit-tested here ─────────────────────────

const TOKENS_PER_MTOK: f64 = 1_000_000.0;

/// `num / den` for display metrics: `None` unless both are finite, the
/// numerator is non-negative, the denominator is strictly positive and the
/// quotient itself is finite.
fn quotient(num: f64, den: f64) -> Option<f64> {
    if !num.is_finite() || !den.is_finite() || num < 0.0 || den <= 0.0 {
        return None;
    }
    let q = num / den;
    q.is_finite().then_some(q)
}

/// USD per one million tokens: `cost / (tokens / 1e6)`. Zero or negative
/// token counts yield `None`.
pub fn cost_per_mtok(cost: f64, tokens: i64) -> Option<f64> {
    quotient(cost, tokens as f64 / TOKENS_PER_MTOK)
}

/// `cost_per_mtok_in` = estimated_cost / (input_tokens / 1e6).
pub fn cost_per_mtok_in(estimated_cost: f64, input_tokens: i64) -> Option<f64> {
    cost_per_mtok(estimated_cost, input_tokens)
}

/// `cost_per_mtok_out` = estimated_cost / (output_tokens / 1e6).
pub fn cost_per_mtok_out(estimated_cost: f64, output_tokens: i64) -> Option<f64> {
    cost_per_mtok(estimated_cost, output_tokens)
}

/// `cost_per_session` = estimated_cost / sessions.
pub fn cost_per_session(estimated_cost: f64, sessions: i64) -> Option<f64> {
    quotient(estimated_cost, sessions as f64)
}

/// `cost_per_api_call` = estimated_cost / api_calls.
pub fn cost_per_api_call(estimated_cost: f64, api_calls: i64) -> Option<f64> {
    quotient(estimated_cost, api_calls as f64)
}

/// `tokens_per_session` = (input + output) / sessions. Reasoning tokens are
/// NOT folded in; they have their own column ([`reasoning_per_session`]).
pub fn tokens_per_session(input_tokens: i64, output_tokens: i64, sessions: i64) -> Option<f64> {
    if input_tokens < 0 || output_tokens < 0 {
        return None;
    }
    quotient(input_tokens as f64 + output_tokens as f64, sessions as f64)
}

/// Reasoning tokens per session — the separate reasoning column.
pub fn reasoning_per_session(reasoning_tokens: i64, sessions: i64) -> Option<f64> {
    if reasoning_tokens < 0 {
        return None;
    }
    quotient(reasoning_tokens as f64, sessions as f64)
}

/// `cache_hit_share` = cache_read / (input + cache_read). Zero total → `None`.
pub fn cache_hit_share(cache_read_tokens: i64, input_tokens: i64) -> Option<f64> {
    if cache_read_tokens < 0 || input_tokens < 0 {
        return None;
    }
    quotient(
        cache_read_tokens as f64,
        input_tokens as f64 + cache_read_tokens as f64,
    )
}

/// `actual_vs_estimated` = actual / estimated, only when both are > 0.
pub fn actual_vs_estimated(actual_cost: f64, estimated_cost: f64) -> Option<f64> {
    if actual_cost > 0.0 && estimated_cost > 0.0 {
        quotient(actual_cost, estimated_cost)
    } else {
        None
    }
}

/// The display-layer rounding rule: `None` renders as "—", a value as
/// fixed-point with `decimals` places. The only place rounding happens.
pub fn display_or_dash(value: Option<f64>, decimals: usize) -> String {
    match value {
        Some(v) => format!("{v:.decimals$}"),
        None => "—".to_owned(),
    }
}

// ── Cache key ────────────────────────────────────────────────────────────────

/// Blank or whitespace-only profile = no profile scope.
fn normalise_profile(profile: Option<&str>) -> Option<String> {
    profile.filter(|p| !p.trim().is_empty()).map(str::to_owned)
}

/// The cache identity of one window: trailing days + profile scope.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct CacheKey {
    pub days: i64,
    pub profile: Option<String>,
}

impl CacheKey {
    pub fn new(days: i64, profile: Option<&str>) -> Self {
        Self {
            days,
            profile: normalise_profile(profile),
        }
    }

    /// The mobile string form: `"<days>:<profile>"`, empty profile after the
    /// colon when unscoped. The days prefix ends at the first colon, so a
    /// profile name containing a colon cannot collide with another window.
    pub fn encode(&self) -> String {
        format!("{}:{}", self.days, self.profile.as_deref().unwrap_or(""))
    }
}

/// `cache_key(days, profile)` — the string key the cache is addressed by.
pub fn cache_key(days: i64, profile: Option<&str>) -> String {
    CacheKey::new(days, profile).encode()
}

// ── Stale-while-revalidate section state ─────────────────────────────────────

/// One section (models or usage) of a window.
#[derive(Debug, Clone, PartialEq)]
pub enum Section<T> {
    /// Never fetched.
    Empty,
    /// A fetch is queued or in flight; `cached` is the previous data, kept
    /// visible while the refresh runs.
    Loading { cached: Option<T> },
    /// Fresh data.
    Ready(T),
    /// The last fetch failed. `cached` keeps the previous data visible.
    Error { message: String, cached: Option<T> },
}

// Manual rather than derived: a derive would demand `T: Default`, which the
// insights result (a wire type with no Default) must not have to satisfy.
#[allow(clippy::derivable_impls)]
impl<T> Default for Section<T> {
    fn default() -> Self {
        Section::Empty
    }
}

impl<T> Section<T> {
    /// The most recent data, fresh or stale.
    pub fn data(&self) -> Option<&T> {
        match self {
            Section::Ready(value) => Some(value),
            Section::Loading { cached } | Section::Error { cached, .. } => cached.as_ref(),
            Section::Empty => None,
        }
    }

    pub fn is_loading(&self) -> bool {
        matches!(self, Section::Loading { .. })
    }

    fn into_data(self) -> Option<T> {
        match self {
            Section::Ready(value) => Some(value),
            Section::Loading { cached } | Section::Error { cached, .. } => cached,
            Section::Empty => None,
        }
    }

    /// Enter `Loading`, carrying whatever data was visible.
    fn begin_load(&mut self) {
        let cached = std::mem::take(self).into_data();
        *self = Section::Loading { cached };
    }
}

/// One window's cached sections.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct WindowEntry {
    pub models: Section<ModelsAnalyticsResponse>,
    pub usage: Section<AnalyticsResponse>,
}

/// The two independent fetch lanes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Lane {
    Models,
    Usage,
}

/// A fetch the core handed out. `generation` ties it to one profile scope so a
/// result that outlives a scope switch is dropped.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Job {
    pub key: CacheKey,
    pub lane: Lane,
    pub generation: u64,
}

/// The decoded result of one job (errors already rendered as view copy).
#[derive(Debug, Clone, PartialEq)]
pub enum Outcome {
    Models(Result<ModelsAnalyticsResponse, String>),
    Usage(Result<AnalyticsResponse, String>),
}

#[derive(Debug, Clone, PartialEq)]
pub struct Fetched {
    pub job: Job,
    pub outcome: Outcome,
}

// ── The pure core ────────────────────────────────────────────────────────────

/// Cache + scheduling state machine. No I/O: the engine asks for [`Job`]s,
/// runs them, and reports [`Fetched`] results back.
#[derive(Debug)]
pub struct AnalyticsCore {
    profile: Option<String>,
    selected_days: i64,
    cache: BTreeMap<CacheKey, WindowEntry>,
    models_queue: VecDeque<CacheKey>,
    usage_queue: VecDeque<CacheKey>,
    models_inflight: Option<CacheKey>,
    usage_inflight: Option<CacheKey>,
    generation: u64,
}

impl Default for AnalyticsCore {
    fn default() -> Self {
        Self::new()
    }
}

impl AnalyticsCore {
    pub fn new() -> Self {
        Self {
            profile: None,
            selected_days: DEFAULT_DAYS,
            cache: BTreeMap::new(),
            models_queue: VecDeque::new(),
            usage_queue: VecDeque::new(),
            models_inflight: None,
            usage_inflight: None,
            generation: 0,
        }
    }

    pub fn selected_days(&self) -> i64 {
        self.selected_days
    }

    pub fn profile(&self) -> Option<&str> {
        self.profile.as_deref()
    }

    /// The selected window's sections (default-empty when never fetched).
    pub fn selected_entry(&self) -> WindowEntry {
        let key = CacheKey::new(self.selected_days, self.profile.as_deref());
        self.cache.get(&key).cloned().unwrap_or_default()
    }

    /// Switch the profile scope. Returns `true` when the scope changed; a
    /// change drops every cached window and every queued or in-flight fetch.
    pub fn set_profile(&mut self, profile: Option<&str>) -> bool {
        let next = normalise_profile(profile);
        if next == self.profile {
            return false;
        }
        self.profile = next;
        self.invalidate_all();
        true
    }

    /// Drop the whole cache and cancel queued/in-flight work. Results of jobs
    /// handed out before this call are ignored by [`AnalyticsCore::complete`].
    pub fn invalidate_all(&mut self) {
        self.generation += 1;
        self.cache.clear();
        self.models_queue.clear();
        self.usage_queue.clear();
        self.models_inflight = None;
        self.usage_inflight = None;
    }

    /// Select a window: revalidate it (front of both lanes), and prefetch the
    /// other windows whose sections are still empty (back of the lanes).
    pub fn select_window(&mut self, days: i64) {
        self.selected_days = days;
        let selected = CacheKey::new(days, self.profile.as_deref());
        self.enqueue(selected.clone(), Lane::Models, true);
        self.enqueue(selected, Lane::Usage, true);

        for other in DAY_OPTIONS.into_iter().filter(|d| *d != days) {
            let key = CacheKey::new(other, self.profile.as_deref());
            let (models_empty, usage_empty) = match self.cache.get(&key) {
                Some(entry) => (
                    matches!(entry.models, Section::Empty),
                    matches!(entry.usage, Section::Empty),
                ),
                None => (true, true),
            };
            if models_empty {
                self.enqueue(key.clone(), Lane::Models, false);
            }
            if usage_empty {
                self.enqueue(key, Lane::Usage, false);
            }
        }
    }

    fn enqueue(&mut self, key: CacheKey, lane: Lane, front: bool) {
        let (inflight, queue, section_loading) = match lane {
            Lane::Models => (
                &self.models_inflight,
                &mut self.models_queue,
                self.cache
                    .get(&key)
                    .map(|e| &e.models)
                    .is_some_and(Section::is_loading),
            ),
            Lane::Usage => (
                &self.usage_inflight,
                &mut self.usage_queue,
                self.cache
                    .get(&key)
                    .map(|e| &e.usage)
                    .is_some_and(Section::is_loading),
            ),
        };
        // Already being fetched: the result lands as the revalidation.
        if inflight.as_ref() == Some(&key) {
            return;
        }
        if front {
            queue.retain(|k| k != &key);
            queue.push_front(key.clone());
        } else if queue.contains(&key) || section_loading {
            return;
        } else {
            queue.push_back(key.clone());
        }
        let entry = self.cache.entry(key).or_default();
        match lane {
            Lane::Models => entry.models.begin_load(),
            Lane::Usage => entry.usage.begin_load(),
        }
    }

    /// Hand out the fetches that may start now: at most one per lane. A usage
    /// job is held back while its window's models section is still loading.
    pub fn take_jobs(&mut self) -> Vec<Job> {
        let mut jobs = Vec::new();
        if self.models_inflight.is_none()
            && let Some(key) = self.models_queue.pop_front()
        {
            self.models_inflight = Some(key.clone());
            jobs.push(Job {
                key,
                lane: Lane::Models,
                generation: self.generation,
            });
        }
        if self.usage_inflight.is_none() {
            let ready = self
                .usage_queue
                .iter()
                .position(|key| !self.models_loading(key));
            if let Some(pos) = ready
                && let Some(key) = self.usage_queue.remove(pos)
            {
                self.usage_inflight = Some(key.clone());
                jobs.push(Job {
                    key,
                    lane: Lane::Usage,
                    generation: self.generation,
                });
            }
        }
        jobs
    }

    fn models_loading(&self, key: &CacheKey) -> bool {
        self.cache
            .get(key)
            .is_some_and(|entry| entry.models.is_loading())
    }

    /// Apply a fetch result. Returns `false` (and changes nothing) for a result
    /// from an earlier profile scope.
    pub fn complete(&mut self, fetched: Fetched) -> bool {
        if fetched.job.generation != self.generation {
            return false;
        }
        let key = fetched.job.key;
        let entry = self.cache.entry(key.clone()).or_default();
        match fetched.outcome {
            Outcome::Models(result) => {
                if self.models_inflight.as_ref() == Some(&key) {
                    self.models_inflight = None;
                }
                let prev = std::mem::take(&mut entry.models).into_data();
                entry.models = match result {
                    Ok(value) => Section::Ready(value),
                    Err(message) => Section::Error {
                        message,
                        cached: prev,
                    },
                };
            }
            Outcome::Usage(result) => {
                if self.usage_inflight.as_ref() == Some(&key) {
                    self.usage_inflight = None;
                }
                let prev = std::mem::take(&mut entry.usage).into_data();
                entry.usage = match result {
                    Ok(value) => Section::Ready(value),
                    Err(message) => Section::Error {
                        message,
                        cached: prev,
                    },
                };
            }
        }
        true
    }
}

// ── Engine task (tokio) ──────────────────────────────────────────────────────

/// The bridge-side view, one snapshot per processed inbox message.
#[derive(Debug, Clone, Default)]
pub struct AnalyticsSnapshot {
    /// The selected window in days.
    pub days: i64,
    /// Its sections, fresh or stale.
    pub entry: WindowEntry,
    /// The insights header (WS `insights.get`) for the selected window.
    pub insights: Section<InsightsGetResult>,
    /// A connect/activation failure (empty when healthy).
    pub activation_error: String,
}

#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct AnalyticsEngineConfig {
    /// Profiles dir override (tests). `None` = the XDG-managed default.
    pub profiles_dir: Option<std::path::PathBuf>,
}

/// Commands from the GUI side.
#[derive(Debug)]
pub enum AnalyticsOp {
    /// Wire the REST client to a saved connection profile (empty id = the
    /// SELECTED profile). A re-activate of the wired profile is a no-op.
    Activate { profile_id: String },
    /// The server-side profile scope the analytics are read for (`None` =
    /// default). A change invalidates the cache.
    SetProfile { profile: Option<String> },
    /// Select a window (revalidates it, prefetches the rest).
    SelectWindow { days: i64 },
    /// Revalidate the selected window (screen visit / explicit retry).
    Refresh,
}

/// Everything the task reacts to: GUI commands and its own fetch results.
#[derive(Debug)]
enum Inbox {
    Op(AnalyticsOp),
    /// Boxed: a fetch result is much larger than a GUI command.
    Fetched(Box<Fetched>),
    /// An insights header result (WS lane, outside the window core).
    Insights(InsightsFetched),
}

/// One finished `insights.get`. `generation` drops results from a previous
/// connection / profile scope (same rule as [`Fetched`]).
#[derive(Debug)]
struct InsightsFetched {
    key: CacheKey,
    generation: u64,
    result: Result<InsightsGetResult, String>,
}

/// GUI-thread handle: ops enqueue, snapshots pump.
pub struct AnalyticsEngine {
    rx: Arc<Mutex<mpsc::Receiver<AnalyticsSnapshot>>>,
    ops: tio_mpsc::UnboundedSender<Inbox>,
    _rt: Runtime,
}

impl AnalyticsEngine {
    pub fn with_config(cfg: AnalyticsEngineConfig) -> Self {
        let (snapshot_tx, rx) = mpsc::channel();
        let (ops_tx, ops_rx) = tio_mpsc::unbounded_channel();
        let rt = Runtime::new().expect("tokio runtime for the analytics engine");
        let task = EngineTask {
            cfg,
            inbox: ops_rx,
            inbox_tx: ops_tx.clone(),
            snapshot_tx,
            profiles: None,
            rest: None,
            ws: None,
            wired_profile_id: None,
            generation: 0,
            insights: BTreeMap::new(),
            core: AnalyticsCore::new(),
            activation_error: String::new(),
        };
        rt.spawn(task.run());
        AnalyticsEngine {
            rx: Arc::new(Mutex::new(rx)),
            ops: ops_tx,
            _rt: rt,
        }
    }

    /// Drained by the bridge pump on the GUI thread.
    pub fn receiver(&self) -> Arc<Mutex<mpsc::Receiver<AnalyticsSnapshot>>> {
        self.rx.clone()
    }

    pub fn send(&self, op: AnalyticsOp) {
        let _ = self.ops.send(Inbox::Op(op));
    }
}

struct EngineTask {
    cfg: AnalyticsEngineConfig,
    inbox: tio_mpsc::UnboundedReceiver<Inbox>,
    /// Cloned into every spawned fetch so results re-enter the serial inbox.
    inbox_tx: tio_mpsc::UnboundedSender<Inbox>,
    snapshot_tx: mpsc::Sender<AnalyticsSnapshot>,
    profiles: Option<ProfileStore>,
    /// The wired REST client, shared with in-flight fetches.
    rest: Option<Arc<RestClient>>,
    /// The wired gateway WS client (insights header lane).
    ws: Option<WsClient>,
    /// Which saved connection profile the client was built from.
    wired_profile_id: Option<String>,
    /// Bumped on every connection and profile-scope change; insights
    /// results from an earlier generation are dropped.
    generation: u64,
    /// Insights per window (header lane; cleared with the core's cache).
    insights: BTreeMap<CacheKey, Section<InsightsGetResult>>,
    core: AnalyticsCore,
    activation_error: String,
}

impl EngineTask {
    /// The inbox loop: strictly serial reduction, one snapshot per message.
    async fn run(mut self) {
        while let Some(msg) = self.inbox.recv().await {
            match msg {
                Inbox::Op(op) => self.handle_op(op).await,
                Inbox::Fetched(fetched) => {
                    self.core.complete(*fetched);
                }
                Inbox::Insights(fetched) => self.apply_insights(fetched),
            }
            self.dispatch();
            self.flush();
        }
    }

    fn flush(&self) {
        let days = self.core.selected_days();
        let _ = self.snapshot_tx.send(AnalyticsSnapshot {
            days,
            entry: self.core.selected_entry(),
            insights: self.insights_for(days),
            activation_error: self.activation_error.clone(),
        });
    }

    fn insights_for(&self, days: i64) -> Section<InsightsGetResult> {
        self.insights
            .get(&CacheKey::new(days, self.core.profile()))
            .cloned()
            .unwrap_or_default()
    }

    async fn handle_op(&mut self, op: AnalyticsOp) {
        match op {
            AnalyticsOp::Activate { profile_id } => self.op_activate(profile_id).await,
            AnalyticsOp::SetProfile { profile } => {
                // Before a connection exists there is nothing to refetch; the
                // activation itself selects the window (op_activate).
                if self.core.set_profile(profile.as_deref()) {
                    self.generation += 1;
                    self.insights.clear();
                    if self.rest.is_some() {
                        self.core.select_window(self.core.selected_days());
                        self.request_insights(self.core.selected_days());
                    }
                }
            }
            AnalyticsOp::SelectWindow { days } => self.schedule(days),
            AnalyticsOp::Refresh => self.schedule(self.core.selected_days()),
        }
    }

    /// Queue the window's fetches, or report that no dashboard is connected.
    fn schedule(&mut self, days: i64) {
        if self.rest.is_none() {
            self.activation_error = "Connect to a dashboard first (Connect screen).".to_owned();
            return;
        }
        self.core.select_window(days);
        self.request_insights(days);
    }

    /// Start one `insights.get` for the window over the WS lane. A window
    /// already loading keeps its single request in flight. Without a WS
    /// client (not connected yet) the header simply stays empty.
    fn request_insights(&mut self, days: i64) {
        let Some(ws) = self.ws.clone() else {
            return;
        };
        let key = CacheKey::new(days, self.core.profile());
        let entry = self.insights.entry(key.clone()).or_default();
        if entry.is_loading() {
            return;
        }
        entry.begin_load();
        let generation = self.generation;
        let params = InsightsGetParams {
            days: Some(days),
            profile: key.profile.clone(),
        };
        let inbox = self.inbox_tx.clone();
        tokio::spawn(async move {
            let result = ws
                .call_typed(&INSIGHTS_GET, params)
                .await
                .map_err(|e| format!("Failed to load insights: {e}"));
            let _ = inbox.send(Inbox::Insights(InsightsFetched {
                key,
                generation,
                result,
            }));
        });
    }

    fn apply_insights(&mut self, fetched: InsightsFetched) {
        if fetched.generation != self.generation {
            return;
        }
        let entry = self.insights.entry(fetched.key).or_default();
        let prev = std::mem::take(entry).into_data();
        *entry = match fetched.result {
            Ok(value) => Section::Ready(value),
            Err(message) => Section::Error {
                message,
                cached: prev,
            },
        };
    }

    /// Start every job the core releases. Fetches run on their own tasks so a
    /// slow usage call never holds the inbox.
    fn dispatch(&mut self) {
        let Some(rest) = self.rest.clone() else {
            return;
        };
        for job in self.core.take_jobs() {
            let rest = rest.clone();
            let inbox = self.inbox_tx.clone();
            tokio::spawn(async move {
                let days = job.key.days;
                let profile = job.key.profile.clone();
                let outcome = match job.lane {
                    Lane::Models => Outcome::Models(
                        rest.get_analytics_models(days, profile.as_deref())
                            .await
                            .map_err(fetch_error),
                    ),
                    Lane::Usage => Outcome::Usage(
                        rest.get_analytics_usage(days, profile.as_deref())
                            .await
                            .map_err(fetch_error),
                    ),
                };
                let _ = inbox.send(Inbox::Fetched(Box::new(Fetched { job, outcome })));
            });
        }
    }

    /// Attach to a saved connection profile (secrets via the profile store,
    /// never through QML). Mirrors the logs engine's wiring.
    async fn op_activate(&mut self, profile_id: String) {
        if self.rest.is_some() && self.wired_profile_id.as_deref() == Some(profile_id.as_str()) {
            return;
        }
        // Re-open on every activation: the selected profile is written by
        // other stores (the Connect screen). A store cached from an earlier
        // activation keeps the old selection in memory, so a profile switch
        // would stay wired to the previous server (E4.7 step 1d).
        let opened = match &self.cfg.profiles_dir {
            Some(dir) => ProfileStore::open(dir),
            None => ProfileStore::open_default(),
        };
        match opened {
            Ok(profiles) => self.profiles = Some(profiles),
            Err(e) => {
                self.activation_error = format!("profile store unavailable: {e}");
                return;
            }
        }
        let profiles = self.profiles.as_ref().expect("profiles opened");
        match wire_rest(profiles, &profile_id).await {
            Ok(wired) => {
                // Replace the gateway WS client: the old socket is dropped
                // with its pending calls.
                if let Some(old) = self.ws.take() {
                    old.disconnect(true);
                }
                let ws = WsClient::spawn_boxed(wired.ws, wired.credential);
                ws.connect();
                self.ws = Some(ws);
                self.rest = Some(wired.rest);
                self.wired_profile_id = Some(wired.id);
                self.activation_error = String::new();
                // A new connection may serve different data: start clean.
                self.generation += 1;
                self.insights.clear();
                self.core.invalidate_all();
                self.schedule(self.core.selected_days());
            }
            Err(reason) => self.activation_error = reason,
        }
    }
}

/// One wired connection: the REST client plus the WS config and credential
/// source the insights lane connects with (same profile, same secrets).
pub(crate) struct Wired {
    id: String,
    rest: Arc<RestClient>,
    pub(crate) ws: WsConfig,
    pub(crate) credential: Box<dyn CredentialSource>,
}

/// Build the REST client for one saved connection profile, and the WS side
/// from the same secrets. The error is view copy (no secrets).
pub(crate) async fn wire_rest(profiles: &ProfileStore, profile_id: &str) -> Result<Wired, String> {
    let snapshot = profiles.snapshot();
    let profile = if profile_id.is_empty() {
        snapshot.selected().cloned()
    } else {
        snapshot.by_id(profile_id).cloned()
    };
    let Some(profile) = profile else {
        return Err("No saved connection profile — connect on the Connect screen.".to_owned());
    };
    let secrets = profiles.secrets_for(&profile.id);
    let endpoint = ServerEndpoint::parse(&profile.base_url)
        .map_err(|_| "saved server URL is invalid".to_owned())?;
    let ws_url = endpoint.to_string();
    match profile.auth_mode {
        ProfileAuthMode::Ticket => {
            // Gated mode: the cookie is the sole credential (no Authorization
            // header — issue #470).
            let cookie = secrets
                .session_cookie
                .filter(|c| !c.trim().is_empty())
                .ok_or_else(|| "gated profile has no session cookie — sign in again".to_owned())?;
            let rest = RestClient::builder(endpoint)
                .auth_mode(AuthMode::Basic {
                    username: String::new(),
                    password: String::new(),
                })
                .build()
                .map_err(|e| format!("rest client unavailable: {e}"))?;
            rest.set_session_cookie(Some(cookie.as_str()));
            let rest = Arc::new(rest);
            // The WS ticket is minted per generation off the same cookie jar.
            let minting = rest.clone();
            let credential: Box<dyn CredentialSource> =
                Box::new(CallbackSource::new(move |_generation| {
                    let rest = minting.clone();
                    Box::pin(async move { mint_ws_ticket(&rest).await })
                }));
            Ok(Wired {
                id: profile.id,
                rest,
                ws: WsConfig::new(ws_url),
                credential,
            })
        }
        ProfileAuthMode::Token => {
            // SPA-mint first, stored token as fallback (logs/sessions parity).
            let token = match RestClient::builder(endpoint.clone()).build() {
                Ok(minter) => match minter.refresh_spa_token().await {
                    Ok(token) => token,
                    Err(_) => secrets.token.unwrap_or_default(),
                },
                Err(_) => secrets.token.unwrap_or_default(),
            };
            if token.trim().is_empty() {
                return Err(AUTH_STALE_MESSAGE.to_owned());
            }
            let rest = RestClient::builder(endpoint)
                .auth_mode(AuthMode::Token {
                    token: token.clone(),
                })
                .build()
                .map_err(|e| format!("rest client unavailable: {e}"))?;
            let credential: Box<dyn CredentialSource> =
                Box::new(CallbackSource::new(move |_generation| {
                    let token = token.clone();
                    Box::pin(async move {
                        Ok(Credential {
                            param: WsAuthParam::Token,
                            value: token,
                        })
                    })
                }));
            Ok(Wired {
                id: profile.id,
                rest: Arc::new(rest),
                ws: WsConfig::new(ws_url),
                credential,
            })
        }
    }
}

/// Ticket-mode WS credential: `api/auth/ws-ticket` with the session cookie
/// already in the REST jar. Classification mirrors the sessions engine.
async fn mint_ws_ticket(rest: &RestClient) -> Result<Credential, CredentialError> {
    #[derive(Deserialize)]
    struct WsTicket {
        #[serde(default)]
        ticket: String,
    }
    let minted: WsTicket = rest
        .post_json("api/auth/ws-ticket", &json!({}))
        .await
        .map_err(|err| match &err {
            RestError::AuthExpired { .. } => CredentialError::AuthExpired(err.to_string()),
            RestError::Connection { .. } => CredentialError::Transient(err.to_string()),
            RestError::Http { code, .. } if *code == 401 || *code == 403 => {
                CredentialError::AuthExpired(err.to_string())
            }
            RestError::Http { code, .. } if *code == 408 || *code == 429 || *code >= 500 => {
                CredentialError::Transient(err.to_string())
            }
            _ => CredentialError::Rejected(err.to_string()),
        })?;
    if minted.ticket.trim().is_empty() {
        return Err(CredentialError::Rejected("blank ticket".into()));
    }
    Ok(Credential {
        param: WsAuthParam::Ticket,
        value: minted.ticket,
    })
}

/// Fetch failures as view copy: a typed 401 owns the re-auth surface.
fn fetch_error(err: RestError) -> String {
    match err {
        RestError::AuthExpired { .. } => AUTH_STALE_MESSAGE.to_owned(),
        other => format!("Failed to load analytics: {other}"),
    }
}

// ── View model (pure, E4.3 bridge input) ─────────────────────────────────────

/// One daily row as the chart renders it (the server's `day` order is kept).
/// Carried in the bridge's view JSON; cost is the estimated cost in the
/// server's unit.
fn daily_rows(usage: &AnalyticsResponse) -> serde_json::Value {
    serde_json::Value::Array(
        usage
            .daily
            .iter()
            .map(|d| {
                json!({
                    "day": d.day,
                    "input": d.input_tokens,
                    "output": d.output_tokens,
                    "cache_read": d.cache_read_tokens,
                    "reasoning": d.reasoning_tokens,
                    "cost": d.estimated_cost,
                })
            })
            .collect(),
    )
}

/// The server's `percentage` (already 0–100, computed server-side) as display
/// copy: one decimal place and a `%`. Never recomputed here, so the figure
/// matches the web dashboard. A non-finite value renders as the em dash.
pub fn share_copy(percentage: f64) -> String {
    if percentage.is_finite() {
        format!("{}%", display_or_dash(Some(percentage), 1))
    } else {
        "—".to_owned()
    }
}

/// `last_used_at` (epoch seconds, nullable) as display copy. `null`, a
/// non-finite value and a non-positive value all mean "no recorded use" and
/// render as "never" — epoch 0 is never shown as a date.
pub fn last_used_copy(last_used_at: Option<f64>) -> String {
    match last_used_at {
        Some(ts) if ts.is_finite() && ts > 0.0 => format_utc_minute(ts),
        _ => "never".to_owned(),
    }
}

/// Format epoch seconds as `YYYY-MM-DD HH:MM UTC` with no timezone database.
/// Civil date from days since 1970-01-01 (Howard Hinnant's algorithm).
pub fn format_utc_minute(epoch_secs: f64) -> String {
    let secs = epoch_secs.floor() as i64;
    let days = secs.div_euclid(86_400);
    let secs_of_day = secs.rem_euclid(86_400);
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    format!(
        "{year:04}-{month:02}-{day:02} {:02}:{:02} UTC",
        secs_of_day / 3600,
        (secs_of_day % 3600) / 60
    )
}

/// Top-tools rows as the server ranks them (`tools[]`, order kept):
/// `{tool, count, share}`.
fn tool_rows(usage: &AnalyticsResponse) -> serde_json::Value {
    serde_json::Value::Array(
        usage
            .tools
            .iter()
            .map(|t| {
                json!({
                    "tool": t.tool,
                    "count": t.count.to_string(),
                    "share": share_copy(t.percentage),
                })
            })
            .collect(),
    )
}

/// Top-skills rows (`skills.top_skills[]`, order kept): counts as copy, the
/// server share, and the last-used copy.
fn skill_rows(usage: &AnalyticsResponse) -> serde_json::Value {
    serde_json::Value::Array(
        usage
            .skills
            .top_skills
            .iter()
            .map(|s| {
                json!({
                    "skill": s.skill,
                    "total": s.total_count.to_string(),
                    "views": s.view_count.to_string(),
                    "manages": s.manage_count.to_string(),
                    "share": share_copy(s.percentage),
                    "last_used": last_used_copy(s.last_used_at),
                })
            })
            .collect(),
    )
}

/// Every string the analytics screen shows, derived once per snapshot. The
/// bridge copies these onto Qt properties; QML renders them as they are.
/// Missing data and guarded metrics are the em dash ("—"), never a zero.
#[derive(Debug, Clone, PartialEq, Default, serde::Serialize)]
pub struct AnalyticsView {
    pub days: i64,
    /// The usage section is fetching (stale data may still show).
    pub loading: bool,
    /// Usage or activation failure copy; empty when healthy.
    pub error: String,
    /// The insights header copy (days / sessions / messages).
    pub insights_days: String,
    pub insights_sessions: String,
    pub insights_messages: String,
    pub insights_error: String,
    pub total_input: String,
    pub total_output: String,
    pub total_cache_read: String,
    pub total_reasoning: String,
    pub total_sessions: String,
    pub total_api_calls: String,
    pub total_estimated_cost: String,
    pub total_actual_cost: String,
    /// Unit normalisation shown beside the totals (E4.2 metrics).
    pub cost_per_mtok_in: String,
    pub cost_per_mtok_out: String,
    pub tokens_per_session: String,
    pub reasoning_per_session: String,
    pub cost_per_session: String,
    pub cache_hit_share: String,
    pub actual_vs_estimated: String,
    /// Daily rows (see [`daily_rows`]); `[]` before data.
    pub daily: serde_json::Value,
    /// The usage response has landed (E4.5 empty states need this: "no tool
    /// calls in this window" only after a real, empty response).
    pub usage_loaded: bool,
    /// Top tools, server order: `[{tool, count, share}]` (see [`tool_rows`]).
    pub tools: serde_json::Value,
    /// Skill summary copy; "—" before data.
    pub skill_loads: String,
    pub skill_edits: String,
    pub skill_actions: String,
    pub distinct_skills: String,
    /// Top skills, server order: `[{skill, total, views, manages, share,
    /// last_used}]` (see [`skill_rows`]).
    pub top_skills: serde_json::Value,
}

/// Build the view for one snapshot. Pure: no Qt, no I/O.
pub fn view_of(snapshot: &AnalyticsSnapshot) -> AnalyticsView {
    let usage = snapshot.entry.usage.data();
    let t = usage.map(|u| u.totals.clone()).unwrap_or_default();
    let has_usage = usage.is_some();
    let dash = |v: Option<f64>, decimals: usize| display_or_dash(v, decimals);
    let whole = |n: i64| {
        if has_usage {
            n.to_string()
        } else {
            "—".to_owned()
        }
    };
    let (ins_days, ins_sessions, ins_messages, ins_error) = match snapshot.insights.data() {
        Some(i) => (
            i.days.to_string(),
            i.sessions.to_string(),
            i.messages.to_string(),
            String::new(),
        ),
        None => {
            let err = match &snapshot.insights {
                Section::Error { message, .. } => message.clone(),
                _ => String::new(),
            };
            ("—".into(), "—".into(), "—".into(), err)
        }
    };
    let error = if !snapshot.activation_error.is_empty() {
        snapshot.activation_error.clone()
    } else {
        match &snapshot.entry.usage {
            Section::Error { message, .. } => message.clone(),
            _ => String::new(),
        }
    };
    AnalyticsView {
        days: snapshot.days,
        loading: snapshot.entry.usage.is_loading(),
        error,
        insights_days: ins_days,
        insights_sessions: ins_sessions,
        insights_messages: ins_messages,
        insights_error: ins_error,
        total_input: whole(t.total_input),
        total_output: whole(t.total_output),
        total_cache_read: whole(t.total_cache_read),
        total_reasoning: whole(t.total_reasoning),
        total_sessions: whole(t.total_sessions),
        total_api_calls: whole(t.total_api_calls),
        total_estimated_cost: if has_usage {
            dash(Some(t.total_estimated_cost), 4)
        } else {
            dash(None, 4)
        },
        total_actual_cost: if has_usage {
            dash(Some(t.total_actual_cost), 4)
        } else {
            dash(None, 4)
        },
        cost_per_mtok_in: dash(cost_per_mtok_in(t.total_estimated_cost, t.total_input), 2),
        cost_per_mtok_out: dash(cost_per_mtok_out(t.total_estimated_cost, t.total_output), 2),
        tokens_per_session: dash(
            tokens_per_session(t.total_input, t.total_output, t.total_sessions),
            0,
        ),
        reasoning_per_session: dash(
            reasoning_per_session(t.total_reasoning, t.total_sessions),
            0,
        ),
        cost_per_session: dash(
            cost_per_session(t.total_estimated_cost, t.total_sessions),
            4,
        ),
        cache_hit_share: dash(
            cache_hit_share(t.total_cache_read, t.total_input).map(|s| s * 100.0),
            1,
        ),
        actual_vs_estimated: dash(
            actual_vs_estimated(t.total_actual_cost, t.total_estimated_cost),
            2,
        ),
        daily: usage
            .map(daily_rows)
            .unwrap_or_else(|| serde_json::Value::Array(Vec::new())),
        usage_loaded: has_usage,
        tools: usage
            .map(tool_rows)
            .unwrap_or_else(|| serde_json::Value::Array(Vec::new())),
        skill_loads: whole(usage.map_or(0, |u| u.skills.summary.total_skill_loads)),
        skill_edits: whole(usage.map_or(0, |u| u.skills.summary.total_skill_edits)),
        skill_actions: whole(usage.map_or(0, |u| u.skills.summary.total_skill_actions)),
        distinct_skills: whole(usage.map_or(0, |u| u.skills.summary.distinct_skills_used)),
        top_skills: usage
            .map(skill_rows)
            .unwrap_or_else(|| serde_json::Value::Array(Vec::new())),
    }
}

/// Canned snapshot for `--analyticssmoke` (in-memory, no sockets): one
/// two-day window with a model row and insights, so every display chain
/// runs. Values are examples only.
pub fn fixture_snapshot(days: i64) -> AnalyticsSnapshot {
    let usage: AnalyticsResponse = serde_json::from_value(json!({
        "daily": [
            {"day": "2026-10-13", "input_tokens": 120000, "output_tokens": 30000,
             "cache_read_tokens": 80000, "reasoning_tokens": 5000,
             "estimated_cost": 0.5, "actual_cost": 0.4, "sessions": 2, "api_calls": 6},
            {"day": "2026-10-14", "input_tokens": 60000, "output_tokens": 10000,
             "cache_read_tokens": 20000, "reasoning_tokens": 0,
             "estimated_cost": 0.25, "actual_cost": 0.25, "sessions": 1, "api_calls": 3}
        ],
        "totals": {
            "total_input": 180000, "total_output": 40000, "total_cache_read": 100000,
            "total_reasoning": 5000, "total_estimated_cost": 0.75, "total_actual_cost": 0.65,
            "total_sessions": 3, "total_api_calls": 9
        },
        "period_days": days,
        "tools": [
            {"tool": "terminal", "count": 42, "percentage": 60.0},
            {"tool": "read_file", "count": 28, "percentage": 40.0}
        ],
        "skills": {
            "summary": {
                "total_skill_loads": 6, "total_skill_edits": 3,
                "total_skill_actions": 9, "distinct_skills_used": 2
            },
            "top_skills": [
                {"skill": "github-pr-workflow", "view_count": 4, "manage_count": 1,
                 "total_count": 5, "percentage": 55.6, "last_used_at": 1792000000.5},
                {"skill": "himalaya", "view_count": 2, "manage_count": 2,
                 "total_count": 4, "percentage": 44.4, "last_used_at": null}
            ]
        }
    }))
    .expect("fixture usage decodes");
    let insights = InsightsGetResult {
        days,
        sessions: 3,
        messages: 42,
    };
    AnalyticsSnapshot {
        days,
        entry: WindowEntry {
            models: Section::Empty,
            usage: Section::Ready(usage),
        },
        insights: Section::Ready(insights),
        activation_error: String::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn models_ok() -> Outcome {
        Outcome::Models(Ok(ModelsAnalyticsResponse::default()))
    }

    fn fetched(job: &Job, outcome: Outcome) -> Fetched {
        Fetched {
            job: job.clone(),
            outcome,
        }
    }

    /// Complete every released job with a default success until none remain.
    fn drain(core: &mut AnalyticsCore) {
        loop {
            let jobs = core.take_jobs();
            if jobs.is_empty() {
                break;
            }
            for job in jobs {
                let outcome = match job.lane {
                    Lane::Models => Outcome::Models(Ok(ModelsAnalyticsResponse::default())),
                    Lane::Usage => Outcome::Usage(Ok(AnalyticsResponse::default())),
                };
                core.complete(fetched(&job, outcome));
            }
        }
    }

    // ── metrics ──────────────────────────────────────────────────────────

    #[test]
    fn per_mtok_normalises_to_one_million_tokens() {
        // 2.0 USD over 500k tokens is 4.0 USD per 1M tokens.
        assert_eq!(cost_per_mtok_in(2.0, 500_000), Some(4.0));
        assert_eq!(cost_per_mtok_out(3.0, 1_000_000), Some(3.0));
        assert_eq!(cost_per_mtok_out(0.0, 42), Some(0.0), "free is a value");
    }

    #[test]
    fn zero_or_negative_denominators_yield_none() {
        assert_eq!(cost_per_mtok_in(1.0, 0), None);
        assert_eq!(cost_per_mtok_in(1.0, -5), None);
        assert_eq!(cost_per_session(1.0, 0), None);
        assert_eq!(cost_per_session(1.0, -1), None);
        assert_eq!(cost_per_api_call(1.0, 0), None);
        assert_eq!(tokens_per_session(10, 10, 0), None);
        assert_eq!(reasoning_per_session(10, 0), None);
        assert_eq!(cache_hit_share(0, 0), None, "zero total, not NaN");
    }

    #[test]
    fn negative_or_non_finite_inputs_yield_none() {
        assert_eq!(cost_per_mtok_in(-1.0, 100), None, "negative cost rejected");
        assert_eq!(cost_per_session(-0.01, 2), None);
        assert_eq!(cost_per_session(f64::NAN, 2), None);
        assert_eq!(cost_per_session(f64::INFINITY, 2), None);
        assert_eq!(tokens_per_session(-1, 10, 2), None);
        assert_eq!(tokens_per_session(10, -1, 2), None);
        assert_eq!(reasoning_per_session(-3, 2), None);
        assert_eq!(cache_hit_share(-1, 10), None);
        assert_eq!(cache_hit_share(10, -1), None);
    }

    #[test]
    fn huge_values_stay_finite_or_become_none() {
        // i64::MAX tokens: a tiny but finite per-Mtok figure.
        let per_mtok = cost_per_mtok_in(1.0, i64::MAX).expect("finite");
        assert!(per_mtok.is_finite() && per_mtok > 0.0);
        // The per-token figure overflows f64 → None, never inf.
        assert_eq!(cost_per_mtok_in(f64::MAX, 1), None);
        assert_eq!(cost_per_session(f64::MAX, 1), Some(f64::MAX));
        // Two huge token counts summed stay finite in f64.
        let total = tokens_per_session(i64::MAX, i64::MAX, 1).expect("finite");
        assert!(total.is_finite());
    }

    #[test]
    fn tokens_per_session_excludes_reasoning() {
        // (1000 + 500) / 3 = 500; reasoning is its own column.
        assert_eq!(tokens_per_session(1000, 500, 3), Some(500.0));
        assert_eq!(reasoning_per_session(300, 3), Some(100.0));
    }

    #[test]
    fn cache_hit_share_is_read_over_input_plus_read() {
        // 50 / (1200 + 50)
        let share = cache_hit_share(50, 1200).expect("share");
        assert!((share - 50.0 / 1250.0).abs() < 1e-12);
        assert_eq!(cache_hit_share(0, 100), Some(0.0));
        assert_eq!(cache_hit_share(100, 0), Some(1.0));
    }

    #[test]
    fn actual_vs_estimated_needs_both_positive() {
        assert_eq!(actual_vs_estimated(0.5, 1.0), Some(0.5));
        assert_eq!(actual_vs_estimated(0.0, 1.0), None, "no actual yet");
        assert_eq!(actual_vs_estimated(0.5, 0.0), None);
        assert_eq!(actual_vs_estimated(-0.5, 1.0), None);
    }

    #[test]
    fn display_rounds_and_dashes_none() {
        assert_eq!(display_or_dash(Some(1.23456), 2), "1.23");
        assert_eq!(display_or_dash(None, 2), "—");
    }

    // ── cache key ────────────────────────────────────────────────────────

    #[test]
    fn cache_key_scopes_by_days_and_profile() {
        assert_eq!(cache_key(30, None), "30:");
        assert_eq!(cache_key(30, Some("work")), "30:work");
        assert_eq!(cache_key(7, Some("work")), "7:work");
        assert_eq!(cache_key(30, Some("   ")), "30:", "blank = no profile");
        assert_ne!(cache_key(30, None), cache_key(30, Some("work")));
        assert_ne!(cache_key(7, None), cache_key(30, None));
    }

    // ── state machine ────────────────────────────────────────────────────

    /// The job the core released on `lane` (the models lane may also start the
    /// next prefetch in the same pass, so tests select by lane).
    fn lane_job(jobs: &[Job], lane: Lane) -> Job {
        jobs.iter()
            .find(|job| job.lane == lane)
            .cloned()
            .expect("a job on the requested lane")
    }

    #[test]
    fn models_arrive_before_usage_is_dispatched() {
        let mut core = AnalyticsCore::new();
        core.select_window(30);
        let jobs = core.take_jobs();
        assert_eq!(jobs.len(), 1, "usage held back while models are loading");
        assert_eq!(jobs[0].lane, Lane::Models);
        assert_eq!(jobs[0].key.days, 30);
        assert!(core.take_jobs().is_empty(), "one models fetch in flight");

        core.complete(fetched(&jobs[0], models_ok()));
        assert!(matches!(core.selected_entry().models, Section::Ready(_)));

        let jobs = core.take_jobs();
        let usage = lane_job(&jobs, Lane::Usage);
        assert_eq!(usage.key.days, 30, "usage for the settled window");
        assert!(
            core.selected_entry().usage.is_loading(),
            "placeholder shows"
        );
    }

    #[test]
    fn usage_error_keeps_models_visible() {
        let mut core = AnalyticsCore::new();
        core.select_window(30);
        let models = lane_job(&core.take_jobs(), Lane::Models);
        core.complete(fetched(&models, models_ok()));
        let usage = lane_job(&core.take_jobs(), Lane::Usage);
        core.complete(fetched(
            &usage,
            Outcome::Usage(Err("Failed to load analytics: boom".to_owned())),
        ));
        let entry = core.selected_entry();
        assert!(matches!(entry.models, Section::Ready(_)), "models survive");
        match entry.usage {
            Section::Error { message, cached } => {
                assert!(message.contains("boom"));
                assert_eq!(cached, None);
            }
            other => panic!("expected usage Error, got {other:?}"),
        }
    }

    #[test]
    fn models_error_does_not_block_usage() {
        let mut core = AnalyticsCore::new();
        core.select_window(30);
        let models = lane_job(&core.take_jobs(), Lane::Models);
        core.complete(fetched(
            &models,
            Outcome::Models(Err("Failed to load analytics: down".to_owned())),
        ));
        let jobs = core.take_jobs();
        let usage = lane_job(&jobs, Lane::Usage);
        assert_eq!(
            usage.key.days, 30,
            "a settled (failed) models fetch releases usage"
        );
        assert!(matches!(
            core.selected_entry().models,
            Section::Error { .. }
        ));
    }

    #[test]
    fn revalidation_keeps_previous_data_visible() {
        let mut core = AnalyticsCore::new();
        core.select_window(30);
        drain(&mut core);
        assert!(core.selected_entry().models.data().is_some());

        core.select_window(30);
        let entry = core.selected_entry();
        assert!(entry.models.is_loading());
        assert!(entry.models.data().is_some(), "stale data stays on screen");
    }

    #[test]
    fn prefetch_fills_the_other_windows() {
        let mut core = AnalyticsCore::new();
        core.select_window(30);
        drain(&mut core);
        for days in DAY_OPTIONS {
            let key = CacheKey::new(days, None);
            let entry = core.cache.get(&key).expect("window cached");
            assert!(matches!(entry.models, Section::Ready(_)), "models {days}");
            assert!(matches!(entry.usage, Section::Ready(_)), "usage {days}");
        }
    }

    #[test]
    fn profile_switch_invalidates_cache_and_drops_stale_results() {
        let mut core = AnalyticsCore::new();
        core.select_window(30);
        drain(&mut core);
        // Revalidate: the models fetch for profile None is now in flight.
        core.select_window(30);
        let stale = lane_job(&core.take_jobs(), Lane::Models);
        assert!(
            core.selected_entry().models.data().is_some(),
            "stale data shown"
        );

        assert!(core.set_profile(Some("work")), "scope changed");
        assert!(core.cache.is_empty(), "old profile's cache is gone");
        assert!(!core.set_profile(Some("work")), "same scope is a no-op");

        // The old scope's result arriving late changes nothing.
        assert!(!core.complete(fetched(&stale, models_ok())));
        assert!(core.selected_entry().models.data().is_none());

        // The new scope fetches under its own key, and the lane is free again.
        core.select_window(30);
        let jobs = core.take_jobs();
        let models = lane_job(&jobs, Lane::Models);
        assert_eq!(models.key, CacheKey::new(30, Some("work")));
    }

    #[test]
    fn blank_profile_is_the_unscoped_profile() {
        let mut core = AnalyticsCore::new();
        assert!(!core.set_profile(Some("  ")), "blank is still no profile");
        assert_eq!(core.profile(), None);
    }

    #[test]
    fn selected_window_is_served_before_prefetch() {
        let mut core = AnalyticsCore::new();
        core.select_window(90);
        let first = core.take_jobs();
        assert_eq!(first[0].key.days, 90, "selected window fetches first");
        assert_eq!(first[0].lane, Lane::Models);
    }

    // ── engine (plain #[test] — the engine owns its runtime) ─────────────

    use std::time::Duration;

    use hermes_store::{ConnectionProfile, ProfileSecrets};

    fn wait_snapshot(
        rx: &Arc<Mutex<mpsc::Receiver<AnalyticsSnapshot>>>,
        probe: impl Fn(&AnalyticsSnapshot) -> bool,
        limit_ms: u64,
    ) -> AnalyticsSnapshot {
        let deadline = std::time::Instant::now() + Duration::from_millis(limit_ms);
        let mut last: Option<AnalyticsSnapshot> = None;
        loop {
            {
                let guard = rx.lock().expect("analytics receiver poisoned");
                while let Ok(snapshot) = guard.try_recv() {
                    last = Some(snapshot);
                }
            }
            if let Some(snapshot) = last.clone()
                && probe(&snapshot)
            {
                return snapshot;
            }
            assert!(
                std::time::Instant::now() < deadline,
                "analytics snapshot condition not met within {limit_ms}ms; last: {:?}",
                last.as_ref().map(|s| s.entry.clone())
            );
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    fn temp_profiles(tag: &str) -> std::path::PathBuf {
        static SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let seq = SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!(
            "hermes-analytics-test-{tag}-{seq}-{}",
            std::process::id()
        ));
        std::fs::create_dir_all(&dir).expect("profiles dir");
        dir
    }

    /// Mock dashboard + one selected token profile wired to it. The returned
    /// runtime must outlive the test (it drives the mock server).
    fn mock_dashboard(
        tag: &str,
        mount: impl FnOnce(&wiremock::MockServer, &tokio::runtime::Runtime) + Send,
    ) -> (
        tokio::runtime::Runtime,
        wiremock::MockServer,
        std::path::PathBuf,
    ) {
        let rt = tokio::runtime::Runtime::new().expect("mock runtime");
        let server = rt.block_on(wiremock::MockServer::start());
        mount(&server, &rt);
        let root = temp_profiles(tag);
        let port = server
            .uri()
            .rsplit(':')
            .next()
            .and_then(|p| p.parse::<u16>().ok())
            .expect("mock port");
        let store = ProfileStore::open(&root).expect("open seed profiles");
        store
            .upsert(
                ConnectionProfile {
                    id: "p-analytics".to_owned(),
                    name: "mock".to_owned(),
                    host: "127.0.0.1".to_owned(),
                    port,
                    base_url: server.uri(),
                    auth_mode: ProfileAuthMode::Token,
                },
                Some(ProfileSecrets {
                    token: Some("stored-fallback".to_owned()),
                    session_cookie: None,
                }),
            )
            .expect("seed profile");
        store.set_selected(Some("p-analytics")).expect("select");
        drop(store);
        (rt, server, root)
    }

    async fn mount_spa_mint(server: &wiremock::MockServer) {
        wiremock::Mock::given(wiremock::matchers::method("GET"))
            .and(wiremock::matchers::path("/"))
            .respond_with(
                wiremock::ResponseTemplate::new(200)
                    .set_body_string(r#"<script>__HERMES_SESSION_TOKEN__ = "spa-tok-1";</script>"#),
            )
            .expect(1)
            .mount(server)
            .await;
    }

    fn models_body() -> serde_json::Value {
        serde_json::json!({
            "models": [{"model": "example-model", "provider": "example-provider",
                        "input_tokens": 10, "output_tokens": 5,
                        "estimated_cost": 0.5, "sessions": 1, "api_calls": 2}],
            "totals": {"distinct_models": 1, "total_input": 10, "total_output": 5,
                       "total_estimated_cost": 0.5, "total_sessions": 1,
                       "total_api_calls": 2},
            "period_days": 30
        })
    }

    fn usage_body() -> serde_json::Value {
        serde_json::json!({
            "totals": {"total_input": 10, "total_output": 5,
                       "total_estimated_cost": 0.5, "total_sessions": 1,
                       "total_api_calls": 2},
            "period_days": 30
        })
    }

    #[test]
    fn models_land_before_slow_usage_over_rest() {
        let (rt, server, root) = mock_dashboard("slow-usage", |server, rt| {
            rt.block_on(async {
                mount_spa_mint(server).await;
                wiremock::Mock::given(wiremock::matchers::method("GET"))
                    .and(wiremock::matchers::path("/api/analytics/models"))
                    .and(wiremock::matchers::query_param("days", "30"))
                    .respond_with(wiremock::ResponseTemplate::new(200).set_body_json(models_body()))
                    .expect(1)
                    .mount(server)
                    .await;
                wiremock::Mock::given(wiremock::matchers::method("GET"))
                    .and(wiremock::matchers::path("/api/analytics/usage"))
                    .and(wiremock::matchers::query_param("days", "30"))
                    .respond_with(
                        wiremock::ResponseTemplate::new(200)
                            .set_body_json(usage_body())
                            .set_delay(Duration::from_millis(1_500)),
                    )
                    .expect(1)
                    .mount(server)
                    .await;
            });
        });

        let engine = AnalyticsEngine::with_config(AnalyticsEngineConfig {
            profiles_dir: Some(root),
        });
        let rx = engine.receiver();
        // Activation selects the default window (30 days) itself.
        engine.send(AnalyticsOp::Activate {
            profile_id: String::new(),
        });

        let early = wait_snapshot(&rx, |s| matches!(s.entry.models, Section::Ready(_)), 5_000);
        assert!(early.entry.usage.is_loading(), "usage still in flight");
        assert_eq!(early.activation_error, "");
        assert_eq!(
            early
                .entry
                .models
                .data()
                .and_then(|m| m.models.first())
                .map(|m| m.model.as_str()),
            Some("example-model")
        );

        let done = wait_snapshot(&rx, |s| matches!(s.entry.usage, Section::Ready(_)), 5_000);
        assert_eq!(
            done.entry.usage.data().map(|u| u.totals.total_sessions),
            Some(1)
        );
        rt.block_on(server.verify());
    }

    #[test]
    fn usage_failure_over_rest_keeps_models_on_screen() {
        // `_server` keeps the mock alive for the test's duration.
        let (rt, _server, root) = mock_dashboard("usage-500", |server, rt| {
            rt.block_on(async {
                mount_spa_mint(server).await;
                wiremock::Mock::given(wiremock::matchers::method("GET"))
                    .and(wiremock::matchers::path("/api/analytics/models"))
                    .respond_with(wiremock::ResponseTemplate::new(200).set_body_json(models_body()))
                    .mount(server)
                    .await;
                wiremock::Mock::given(wiremock::matchers::method("GET"))
                    .and(wiremock::matchers::path("/api/analytics/usage"))
                    .respond_with(wiremock::ResponseTemplate::new(500).set_body_string("boom"))
                    .mount(server)
                    .await;
            });
        });

        let engine = AnalyticsEngine::with_config(AnalyticsEngineConfig {
            profiles_dir: Some(root),
        });
        let rx = engine.receiver();
        engine.send(AnalyticsOp::Activate {
            profile_id: String::new(),
        });

        let snapshot = wait_snapshot(
            &rx,
            |s| matches!(s.entry.usage, Section::Error { .. }) && s.entry.models.data().is_some(),
            5_000,
        );
        match snapshot.entry.usage {
            Section::Error { message, cached } => {
                assert!(message.starts_with("Failed to load analytics"), "{message}");
                assert!(cached.is_none());
            }
            other => panic!("expected usage Error, got {other:?}"),
        }
        drop(rt);
    }

    #[test]
    fn select_without_a_connection_reports_the_connect_route() {
        let engine = AnalyticsEngine::with_config(AnalyticsEngineConfig::default());
        let rx = engine.receiver();
        engine.send(AnalyticsOp::SelectWindow { days: 7 });
        let snapshot = wait_snapshot(&rx, |s| !s.activation_error.is_empty(), 5_000);
        assert!(snapshot.activation_error.contains("Connect to a dashboard"));
        assert!(snapshot.entry.models.data().is_none());
    }
}

#[cfg(test)]
mod view_tests {
    use super::*;

    fn snap(entry: WindowEntry, insights: Section<InsightsGetResult>) -> AnalyticsSnapshot {
        AnalyticsSnapshot {
            days: 30,
            entry,
            insights,
            activation_error: String::new(),
        }
    }

    #[test]
    fn fixture_totals_and_normalised_metrics_render_with_units() {
        let view = view_of(&fixture_snapshot(30));
        // Totals are the server's totals, unchanged.
        assert_eq!(view.total_input, "180000");
        assert_eq!(view.total_output, "40000");
        assert_eq!(view.total_cache_read, "100000");
        assert_eq!(view.total_reasoning, "5000");
        assert_eq!(view.total_sessions, "3");
        assert_eq!(view.total_api_calls, "9");
        assert_eq!(view.total_estimated_cost, "0.7500");
        assert_eq!(view.total_actual_cost, "0.6500");
        // Normalised: 0.75 / 0.18 Mtok = 4.1666…, 0.75 / 0.04 Mtok = 18.75.
        assert_eq!(view.cost_per_mtok_in, "4.17");
        assert_eq!(view.cost_per_mtok_out, "18.75");
        // (180000 + 40000) / 3 sessions, reasoning kept out of it.
        assert_eq!(view.tokens_per_session, "73333");
        assert_eq!(view.reasoning_per_session, "1667");
        assert_eq!(view.cost_per_session, "0.2500");
        // 100000 / (180000 + 100000) = 35.7 %.
        assert_eq!(view.cache_hit_share, "35.7");
        assert_eq!(view.actual_vs_estimated, "0.87");
        assert_eq!(
            (view.insights_days.as_str(), view.insights_sessions.as_str()),
            ("30", "3")
        );
        assert_eq!(view.insights_messages, "42");
        assert!(view.error.is_empty() && view.insights_error.is_empty());
        assert!(!view.loading);
    }

    #[test]
    fn daily_json_carries_each_series_in_server_order() {
        let view = view_of(&fixture_snapshot(7));
        let rows = view.daily.as_array().expect("array");
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0]["day"], "2026-10-13");
        assert_eq!(rows[0]["input"], 120000);
        assert_eq!(rows[0]["output"], 30000);
        assert_eq!(rows[0]["cache_read"], 80000);
        assert_eq!(rows[0]["reasoning"], 5000);
        assert_eq!(rows[0]["cost"], 0.5);
        assert_eq!(rows[1]["day"], "2026-10-14");
    }

    /// A snapshot whose usage response is `usage`, healthy and ready.
    fn usage_view(usage: serde_json::Value) -> AnalyticsView {
        let usage: AnalyticsResponse = serde_json::from_value(usage).expect("usage decodes");
        view_of(&snap(
            WindowEntry {
                models: Section::Empty,
                usage: Section::Ready(usage),
            },
            Section::Empty,
        ))
    }

    #[test]
    fn fixture_tools_and_skills_render_server_values() {
        let view = view_of(&fixture_snapshot(30));
        assert!(view.usage_loaded);
        let tools = view.tools.as_array().expect("tools array");
        assert_eq!(tools.len(), 2);
        assert_eq!(tools[0]["tool"], "terminal");
        assert_eq!(tools[0]["count"], "42");
        assert_eq!(tools[0]["share"], "60.0%");
        assert_eq!(tools[1]["tool"], "read_file");
        assert_eq!(view.skill_loads, "6");
        assert_eq!(view.skill_edits, "3");
        assert_eq!(view.skill_actions, "9");
        assert_eq!(view.distinct_skills, "2");
        let skills = view.top_skills.as_array().expect("skills array");
        assert_eq!(skills.len(), 2);
        assert_eq!(skills[0]["skill"], "github-pr-workflow");
        assert_eq!(skills[0]["total"], "5");
        assert_eq!(skills[0]["views"], "4");
        assert_eq!(skills[0]["manages"], "1");
        assert_eq!(skills[0]["share"], "55.6%");
        assert_eq!(skills[0]["last_used"], "2026-10-14 17:46 UTC");
        assert_eq!(skills[1]["last_used"], "never");
    }

    #[test]
    fn null_or_zero_last_used_is_never_not_epoch() {
        assert_eq!(last_used_copy(None), "never");
        assert_eq!(last_used_copy(Some(0.0)), "never");
        assert_eq!(last_used_copy(Some(f64::NAN)), "never");
        let view = usage_view(json!({
            "skills": {"top_skills": [
                {"skill": "a", "total_count": 1, "percentage": 100.0, "last_used_at": null},
                {"skill": "b", "total_count": 1, "percentage": 0.0, "last_used_at": 0.0}
            ]}
        }));
        let skills = view.top_skills.as_array().expect("array");
        assert_eq!(skills[0]["last_used"], "never");
        assert_eq!(skills[1]["last_used"], "never");
        assert!(!view.top_skills.to_string().contains("1970"));
    }

    #[test]
    fn last_used_formats_utc_minute_without_timezone_database() {
        assert_eq!(format_utc_minute(0.0), "1970-01-01 00:00 UTC");
        assert_eq!(format_utc_minute(1_700_000_000.0), "2023-11-14 22:13 UTC");
        // Leap day: 2024-02-29 00:00 UTC.
        assert_eq!(format_utc_minute(1_709_164_800.0), "2024-02-29 00:00 UTC");
        assert_eq!(
            last_used_copy(Some(1_700_000_000.9)),
            "2023-11-14 22:13 UTC"
        );
    }

    #[test]
    fn share_is_server_percentage_passthrough_one_decimal() {
        assert_eq!(share_copy(55.555), "55.6%");
        assert_eq!(share_copy(40.0), "40.0%");
        assert_eq!(share_copy(0.0), "0.0%");
        assert_eq!(share_copy(f64::INFINITY), "—");
    }

    #[test]
    fn rows_keep_server_order_and_empty_usage_is_loaded_not_dashed() {
        let view = usage_view(json!({"tools": [
            {"tool": "z_last_alpha", "count": 1, "percentage": 1.0},
            {"tool": "a_first_alpha", "count": 9, "percentage": 9.0}
        ]}));
        let tools = view.tools.as_array().expect("array");
        assert_eq!(tools[0]["tool"], "z_last_alpha");
        assert_eq!(tools[1]["tool"], "a_first_alpha");
        // Loaded but no skill activity: real zeros, not the no-data dash.
        assert!(view.usage_loaded);
        assert_eq!(view.skill_loads, "0");
        assert!(view.top_skills.as_array().expect("array").is_empty());
    }

    #[test]
    fn no_usage_yields_no_rows_and_dashed_skill_summary() {
        let view = view_of(&snap(WindowEntry::default(), Section::Empty));
        assert!(!view.usage_loaded);
        assert!(view.tools.as_array().expect("array").is_empty());
        assert!(view.top_skills.as_array().expect("array").is_empty());
        assert_eq!(view.skill_loads, "—");
        assert_eq!(view.distinct_skills, "—");
    }

    #[test]
    fn empty_snapshot_renders_dashes_never_zeros() {
        let view = view_of(&snap(WindowEntry::default(), Section::Empty));
        assert_eq!(view.total_input, "—");
        assert_eq!(view.total_estimated_cost, "—");
        assert_eq!(view.cost_per_mtok_in, "—");
        assert_eq!(view.tokens_per_session, "—");
        assert_eq!(view.cache_hit_share, "—");
        assert_eq!(view.insights_sessions, "—");
        assert_eq!(view.daily, serde_json::json!([]));
        assert!(view.error.is_empty());
    }

    #[test]
    fn zero_sessions_guard_yields_dash_for_per_session_metrics() {
        let usage = AnalyticsResponse {
            totals: serde_json::from_value(json!({
                "total_input": 10, "total_output": 5, "total_estimated_cost": 1.0,
                "total_sessions": 0
            }))
            .expect("totals decode"),
            ..Default::default()
        };
        let view = view_of(&snap(
            WindowEntry {
                models: Section::Empty,
                usage: Section::Ready(usage),
            },
            Section::Empty,
        ));
        assert_eq!(view.tokens_per_session, "—");
        assert_eq!(view.cost_per_session, "—");
        assert_eq!(view.total_sessions, "0");
    }

    #[test]
    fn stale_usage_stays_visible_while_loading_and_failure_keeps_copy() {
        let mut fixture = fixture_snapshot(30);
        let cached = fixture.entry.usage.data().cloned();
        fixture.entry.usage = Section::Loading {
            cached: cached.clone(),
        };
        let loading = view_of(&fixture);
        assert!(loading.loading);
        assert_eq!(loading.total_input, "180000", "stale totals stay on screen");

        fixture.entry.usage = Section::Error {
            message: "Failed to load analytics: boom".into(),
            cached,
        };
        let failed = view_of(&fixture);
        assert_eq!(failed.error, "Failed to load analytics: boom");
        assert_eq!(failed.total_input, "180000");
    }

    #[test]
    fn activation_error_wins_and_insights_failure_only_shows_in_header() {
        let mut snapshot = fixture_snapshot(90);
        snapshot.insights = Section::Error {
            message: "Failed to load insights: timeout".into(),
            cached: None,
        };
        let view = view_of(&snapshot);
        assert_eq!(view.insights_sessions, "—");
        assert_eq!(view.insights_error, "Failed to load insights: timeout");
        assert_eq!(view.total_input, "180000", "usage unaffected by insights");

        snapshot.activation_error = "Connect to a dashboard first (Connect screen).".into();
        assert_eq!(
            view_of(&snapshot).error,
            "Connect to a dashboard first (Connect screen)."
        );
    }
}

#[cfg(test)]
mod live_tests {
    use super::*;
    use hermes_proto::methods::INSIGHTS_GET;
    use hermes_proto::params::InsightsGetParams;

    /// Live check (E4.3 acceptance): the totals the screen renders equal the
    /// `api/analytics/usage` response for each window, and the insights header
    /// equals a live `insights.get`. Needs a running dashboard; never on CI:
    /// `LIVE_ANALYTICS_URL=http://127.0.0.1:<port> LIVE_ANALYTICS_TOKEN=<tok>
    /// container/run.sh hostnet cargo test -p hermes-app live_ -- --ignored --nocapture`
    #[test]
    #[ignore = "live: needs LIVE_ANALYTICS_URL + LIVE_ANALYTICS_TOKEN (dashboard)"]
    fn live_totals_and_insights_match_the_dashboard() {
        let url = std::env::var("LIVE_ANALYTICS_URL").expect("LIVE_ANALYTICS_URL");
        let token = std::env::var("LIVE_ANALYTICS_TOKEN").expect("LIVE_ANALYTICS_TOKEN");
        let endpoint = ServerEndpoint::parse(&url).expect("live endpoint");
        let rt = tokio::runtime::Runtime::new().expect("runtime");
        let rest = RestClient::builder(endpoint.clone())
            .auth_mode(AuthMode::Token {
                token: token.clone(),
            })
            .build()
            .expect("rest client");
        rt.block_on(async {
            let ws = WsClient::spawn_boxed(
                WsConfig::new(endpoint.to_string()),
                Box::new(CallbackSource::new(move |_generation| {
                    let token = token.clone();
                    Box::pin(async move {
                        Ok(Credential {
                            param: WsAuthParam::Token,
                            value: token,
                        })
                    })
                })),
            );
            ws.connect();
            for days in DAY_OPTIONS {
                let usage = rest
                    .get_analytics_usage(days, None)
                    .await
                    .expect("usage over REST");
                let insights = ws
                    .call_typed(
                        &INSIGHTS_GET,
                        InsightsGetParams {
                            days: Some(days),
                            profile: None,
                        },
                    )
                    .await
                    .expect("insights.get over WS");
                let view = view_of(&AnalyticsSnapshot {
                    days,
                    entry: WindowEntry {
                        models: Section::Empty,
                        usage: Section::Ready(usage.clone()),
                    },
                    insights: Section::Ready(insights.clone()),
                    activation_error: String::new(),
                });
                let t = &usage.totals;
                assert_eq!(view.total_input, t.total_input.to_string());
                assert_eq!(view.total_output, t.total_output.to_string());
                assert_eq!(view.total_cache_read, t.total_cache_read.to_string());
                assert_eq!(view.total_reasoning, t.total_reasoning.to_string());
                assert_eq!(view.total_sessions, t.total_sessions.to_string());
                assert_eq!(view.total_api_calls, t.total_api_calls.to_string());
                assert_eq!(
                    view.total_estimated_cost,
                    format!("{:.4}", t.total_estimated_cost)
                );
                assert_eq!(view.insights_days, insights.days.to_string());
                assert_eq!(view.insights_sessions, insights.sessions.to_string());
                assert_eq!(view.insights_messages, insights.messages.to_string());
                assert_eq!(view.daily.as_array().map(Vec::len), Some(usage.daily.len()));
                // E4.5: the top tool and top skill, and the skill summary,
                // must equal the same window's usage response.
                let tools = view.tools.as_array().expect("tools array");
                assert_eq!(tools.len(), usage.tools.len());
                if let (Some(top), Some(row)) = (usage.tools.first(), tools.first()) {
                    assert_eq!(row["tool"], top.tool);
                    assert_eq!(row["count"], top.count.to_string());
                    assert_eq!(row["share"], share_copy(top.percentage));
                }
                let skills = view.top_skills.as_array().expect("skills array");
                assert_eq!(skills.len(), usage.skills.top_skills.len());
                if let (Some(top), Some(row)) = (usage.skills.top_skills.first(), skills.first()) {
                    assert_eq!(row["skill"], top.skill);
                    assert_eq!(row["total"], top.total_count.to_string());
                    assert_eq!(row["views"], top.view_count.to_string());
                    assert_eq!(row["manages"], top.manage_count.to_string());
                    assert_eq!(row["share"], share_copy(top.percentage));
                    assert_eq!(row["last_used"], last_used_copy(top.last_used_at));
                }
                assert_eq!(
                    view.skill_loads,
                    usage.skills.summary.total_skill_loads.to_string()
                );
                println!(
                    "live window={days} top_tool={:?} top_skill={:?} skill_loads={}",
                    usage.tools.first().map(|t| (&t.tool, t.count)),
                    usage
                        .skills
                        .top_skills
                        .first()
                        .map(|s| (&s.skill, s.total_count)),
                    view.skill_loads,
                );
                println!(
                    "live window={days} daily_rows={} input={} output={} cache_read={} sessions={} \
                     est_cost={} tok/session={} header=({}d {}s {}m) insights_days={}",
                    usage.daily.len(),
                    view.total_input,
                    view.total_output,
                    view.total_cache_read,
                    view.total_sessions,
                    view.total_estimated_cost,
                    view.tokens_per_session,
                    view.insights_days,
                    view.insights_sessions,
                    view.insights_messages,
                    insights.days,
                );
            }
            ws.disconnect(true);
        });
    }
}
