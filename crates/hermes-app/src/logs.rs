//! The logs engine (E1.4) — one tokio task, one inbox channel, PURE REST.
//!
//! Port of the mobile Logs screen's engine side (`LogsViewModel.kt` — the
//! trace lives in docs/protocol-notes.md §REST logs screen). It follows the
//! sessions/chat engine split: ALL logic lives here (Qt-free); the QObject in
//! `crate::logs_bridge` only binds engine snapshots to Qt properties and
//! forwards GUI-side commands. Snapshots are cumulative full states; a 33 ms
//! QML pump applies the newest one.
//!
//! Locked architecture (card + protocol-notes): this engine owns NO WsClient
//! and NO persistence — the poll cadence lives in the BRIDGE behind a QML
//! Timer (T10 theme-watcher precedent), and every fetch is one typed
//! `RestClient::get_logs`. Mobile's SwrCache (keyed
//! `${file}:${level}:${component}:${lines}`) is deliberately NOT ported: no
//! store schema, no multi-filter cache — the engine holds the current
//! filter's rows and refetches on every visit/poll/trigger.
//!
//! Failure semantics (mobile parity, protocol-notes): a failed refresh keeps
//! the rows and reports; an EMPTY view shows the error surface; a typed 401
//! surfaces the sessions-class stale flag so the Connect screen owns
//! re-auth (no retry loop anywhere).

use std::sync::mpsc;
use std::sync::{Arc, Mutex};

use hermes_proto::rest::{
    AuthMode, LogFilters, LogResponse, RestClient, RestError, ServerEndpoint,
};
use hermes_store::{ProfileAuthMode, ProfileStore};
use tokio::runtime::Runtime;
use tokio::sync::mpsc as tio_mpsc;

use crate::connect::AUTH_STALE_MESSAGE;

/// Auto-refresh poll cadence (mobile `LogsViewModel.startAutoRefresh`:
/// `while (isActive) { delay(5_000); loadLogs() }`). Surfaced to QML through
/// the snapshot; the page Timer binds `interval: logs.pollIntervalMs`.
pub const POLL_INTERVAL_MS: i64 = 5_000;
/// Fixture mode override so the offscreen leg can actually tick through the
/// real cadence loop within a smoke budget.
const FIXTURE_POLL_INTERVAL_MS: i64 = 300;

// ── Pure core — no Qt, no tokio, unit-tested here ────────────────────────────

// The filter option TABLES (files/levels/components/lines) are page
// presentation data — they live in LogsScreen.qml exactly like mobile's
// FilterChipRow option lists in LogsScreen.kt (the wire VALUES trace lives
// in docs/protocol-notes.md §REST logs screen).

/// Client-side free-text filter over the server-returned lines (mobile
/// `LogsScreen.kt:110-118`): a blank/whitespace query leaves the view whole,
/// anything else matches ignoreCase substring.
pub fn line_matches(query: &str, line: &str) -> bool {
    if query.is_empty() || query.chars().all(char::is_whitespace) {
        return true;
    }
    line.to_lowercase().contains(&query.to_lowercase())
}

/// One `Set*` filter change (mobile `setFilters`: store + reload
/// immediately). The four ops model one chip tap each.
#[derive(Debug)]
pub enum LogOp {
    /// Attach to a saved connection profile (secrets via the profile
    /// store — never through QML). Empty id = the SELECTED profile.
    Activate {
        profile_id: String,
    },
    /// Fresh tail (screen visit / explicit retry / auto-refresh poll tick).
    Refresh,
    SetFile {
        value: String,
    },
    SetLevel {
        value: String,
    },
    SetComponent {
        value: String,
    },
    SetLines {
        value: i64,
    },
    /// Pure client-side view change (no fetch).
    SetSearch {
        query: String,
    },
    /// --logssmoke: canned in-memory responses, no sockets, no stores.
    StartFixture,
}

/// The bridge-side view, one snapshot per processed inbox message.
#[derive(Debug, Clone)]
pub struct LogsSnapshot {
    /// The FILTERED tail (search applied) in wire order — newest LAST
    /// (mobile renders the array as-is and auto-scrolls to the bottom).
    pub lines: Vec<String>,
    /// The active server-side filters (the chips' single truth).
    pub filters: LogFilters,
    pub search_query: String,
    /// A first load is in flight (only the empty view drives the loading
    /// state view, sessions parity).
    pub loading: bool,
    pub error: String,
    /// The failure was a stale credential — the Connect screen owns re-auth.
    pub error_auth_stale: bool,
    /// Completed fetches (the smoke's poll/refetch proof).
    pub refresh_seq: u64,
    pub poll_interval_ms: i64,
}

#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct LogsEngineConfig {
    /// Profiles dir override (tests). `None` = the XDG-managed default.
    pub profiles_dir: Option<std::path::PathBuf>,
}

/// GUI-thread handle: ops enqueue, snapshots pump.
pub struct LogsEngine {
    rx: Arc<Mutex<mpsc::Receiver<LogsSnapshot>>>,
    ops: tio_mpsc::UnboundedSender<LogOp>,
    _rt: Runtime,
}

impl LogsEngine {
    /// Test/config variant: profiles-dir override, hermetic under --selftest.
    pub fn with_config(cfg: LogsEngineConfig) -> Self {
        let (snapshot_tx, rx) = mpsc::channel();
        let (ops_tx, ops_rx) = tio_mpsc::unbounded_channel();
        let rt = Runtime::new().expect("tokio runtime for the logs engine");
        // Hermetic --selftest: no engine task (sessions parity — no
        // config-dir side effects; nothing then answers ops).
        if !std::env::args().any(|arg| arg == "--selftest") {
            let task = EngineTask {
                fixture: false,
                cfg,
                inbox: ops_rx,
                snapshot_tx,
                profiles: None,
                rest: None,
                wired_profile_id: None,
                filters: LogFilters::default(),
                rows: Vec::new(),
                search_query: String::new(),
                loading: false,
                error: String::new(),
                error_auth_stale: false,
                refresh_seq: 0,
                poll_interval_ms: POLL_INTERVAL_MS,
                dirty: true,
            };
            rt.spawn(task.run());
        }
        LogsEngine {
            rx: Arc::new(Mutex::new(rx)),
            ops: ops_tx,
            _rt: rt,
        }
    }

    /// Drained by the bridge pump on the GUI thread.
    pub fn receiver(&self) -> Arc<Mutex<mpsc::Receiver<LogsSnapshot>>> {
        self.rx.clone()
    }

    pub fn activate(&self, profile_id: &str) {
        let _ = self.ops.send(LogOp::Activate {
            profile_id: profile_id.to_owned(),
        });
    }

    pub fn refresh(&self) {
        let _ = self.ops.send(LogOp::Refresh);
    }

    pub fn set_file(&self, value: &str) {
        let _ = self.ops.send(LogOp::SetFile {
            value: value.to_owned(),
        });
    }

    pub fn set_level(&self, value: &str) {
        let _ = self.ops.send(LogOp::SetLevel {
            value: value.to_owned(),
        });
    }

    pub fn set_component(&self, value: &str) {
        let _ = self.ops.send(LogOp::SetComponent {
            value: value.to_owned(),
        });
    }

    pub fn set_lines(&self, value: i64) {
        let _ = self.ops.send(LogOp::SetLines { value });
    }

    pub fn set_search(&self, query: &str) {
        let _ = self.ops.send(LogOp::SetSearch {
            query: query.to_owned(),
        });
    }

    pub fn start_fixture(&self) {
        let _ = self.ops.send(LogOp::StartFixture);
    }
}

/// The engine task; mutates loop-owned state serially through the inbox.
struct EngineTask {
    fixture: bool,
    cfg: LogsEngineConfig,
    inbox: tio_mpsc::UnboundedReceiver<LogOp>,
    snapshot_tx: mpsc::Sender<LogsSnapshot>,
    profiles: Option<ProfileStore>,
    /// The wired REST client (loop-owned; no ws anywhere).
    rest: Option<RestClient>,
    /// Which saved profile the client was built from (re-activate no-op).
    wired_profile_id: Option<String>,
    filters: LogFilters,
    /// The last server tail for the current filters, wire order.
    rows: Vec<String>,
    search_query: String,
    loading: bool,
    error: String,
    error_auth_stale: bool,
    refresh_seq: u64,
    poll_interval_ms: i64,
    dirty: bool,
}

impl EngineTask {
    /// The inbox loop: strictly serial reduction, one snapshot per message.
    async fn run(mut self) {
        while let Some(op) = self.inbox.recv().await {
            self.handle_op(op).await;
            self.flush();
        }
        // The engine handle dropped; no snapshot consumer left.
    }

    fn mark_dirty(&mut self) {
        self.dirty = true;
    }

    /// Apply the newest state: the filtered view (the pump applies the
    /// latest snapshot — intermediate ones collapse).
    fn flush(&mut self) {
        if !self.dirty {
            return;
        }
        self.dirty = false;
        let lines: Vec<String> = self
            .rows
            .iter()
            .filter(|l| line_matches(&self.search_query, l))
            .cloned()
            .collect();
        let snapshot = LogsSnapshot {
            lines,
            filters: self.filters.clone(),
            search_query: self.search_query.clone(),
            loading: self.loading,
            error: self.error.clone(),
            error_auth_stale: self.error_auth_stale,
            refresh_seq: self.refresh_seq,
            poll_interval_ms: self.poll_interval_ms,
        };
        let _ = self.snapshot_tx.send(snapshot);
    }

    async fn handle_op(&mut self, op: LogOp) {
        match op {
            LogOp::Activate { profile_id } => self.op_activate(profile_id).await,
            LogOp::Refresh => self.op_refresh().await,
            LogOp::SetFile { value } => {
                self.filters.file = value;
                self.op_refresh().await;
            }
            LogOp::SetLevel { value } => {
                self.filters.level = value;
                self.op_refresh().await;
            }
            LogOp::SetComponent { value } => {
                self.filters.component = value;
                self.op_refresh().await;
            }
            LogOp::SetLines { value } => {
                self.filters.lines = value;
                self.op_refresh().await;
            }
            LogOp::SetSearch { query } => {
                self.search_query = query;
                self.mark_dirty();
            }
            LogOp::StartFixture => self.start_fixture(),
        }
    }

    /// Attach to a saved connection profile (secrets via the profile
    /// store — never through QML). Sessions-screen parity: empty id = the
    /// SELECTED profile; a re-activate of the already-wired profile is a
    /// no-op (the REST client holds no per-generation socket state).
    async fn op_activate(&mut self, profile_id: String) {
        if self.fixture {
            // The canned fixture answers everything; activation is a no-op.
            self.mark_dirty();
            return;
        }
        if self.rest.is_some() && self.wired_profile_id.as_deref() == Some(profile_id.as_str()) {
            self.mark_dirty();
            return;
        }
        if self.profiles.is_none() {
            let opened = match &self.cfg.profiles_dir {
                Some(dir) => ProfileStore::open(dir),
                None => ProfileStore::open_default(),
            };
            match opened {
                Ok(profiles) => self.profiles = Some(profiles),
                Err(e) => {
                    self.error = format!("profile store unavailable: {e}");
                    self.mark_dirty();
                    return;
                }
            }
        }
        let profiles = self.profiles.as_ref().expect("profiles opened");
        let snapshot = profiles.snapshot();
        let profile = if profile_id.is_empty() {
            snapshot.selected().cloned()
        } else {
            snapshot.by_id(&profile_id).cloned()
        };
        let Some(profile) = profile else {
            self.error = "No saved connection profile — connect on the Connect screen.".into();
            self.mark_dirty();
            return;
        };
        let secrets = profiles.secrets_for(&profile.id);
        let endpoint = ServerEndpoint::parse(&profile.base_url).unwrap_or_else(|_| {
            // An unparseable saved URL is a connect-screen concern; every
            // fetch then fails with its typed error (sessions parity).
            ServerEndpoint::parse("http://127.0.0.1:1").expect("fallback endpoint")
        });
        let client = match profile.auth_mode {
            ProfileAuthMode::Ticket => {
                // Gated mode: the cookie is the sole credential (no
                // Authorization header ever — issue #470).
                match secrets.session_cookie.filter(|c| !c.trim().is_empty()) {
                    Some(cookie) => {
                        let rest = RestClient::builder(endpoint)
                            .auth_mode(AuthMode::Basic {
                                username: String::new(),
                                password: String::new(),
                            })
                            .build();
                        match rest {
                            Ok(rest) => {
                                rest.set_session_cookie(Some(cookie.as_str()));
                                rest
                            }
                            Err(e) => {
                                self.fail_activate(format!("rest client unavailable: {e}"));
                                return;
                            }
                        }
                    }
                    None => {
                        self.error = "gated profile has no session cookie — sign in again".into();
                        self.error_auth_stale = true;
                        self.mark_dirty();
                        return;
                    }
                }
            }
            ProfileAuthMode::Token => {
                // Token mode: SPA-mint first (loopback tokens regenerate per
                // server start), stored token fallback (sessions
                // WireAuth.acquire parity); BOTH missing → the fetch's typed
                // 401 owns the stale surface.
                let token = match RestClient::builder(endpoint.clone()).build() {
                    Ok(minter) => match minter.refresh_spa_token().await {
                        Ok(token) => token,
                        Err(_) => secrets.token.unwrap_or_default(),
                    },
                    Err(_) => secrets.token.unwrap_or_default(),
                };
                if token.trim().is_empty() {
                    self.error = AUTH_STALE_MESSAGE.to_owned();
                    self.error_auth_stale = true;
                    self.mark_dirty();
                    return;
                }
                match RestClient::builder(endpoint)
                    .auth_mode(AuthMode::Token { token })
                    .build()
                {
                    Ok(rest) => rest,
                    Err(e) => {
                        self.fail_activate(format!("rest client unavailable: {e}"));
                        return;
                    }
                }
            }
        };
        self.rest = Some(client);
        self.wired_profile_id = Some(profile.id);
        self.error = String::new();
        self.error_auth_stale = false;
        self.mark_dirty();
    }

    /// One failed activation: report class-only (no secrets ever).
    fn fail_activate(&mut self, reason: String) {
        self.error = reason;
        self.error_auth_stale = false;
        self.mark_dirty();
    }

    /// Fresh tail: screen visit / poll tick / filter change / retry. The
    /// serial inbox never overlaps fetches; a queued duplicate refetches
    /// after the current one (sessions rationale).
    async fn op_refresh(&mut self) {
        if self.rest.is_none() && !self.fixture {
            self.error = "Connect to a dashboard first (Connect screen).".to_owned();
            self.mark_dirty();
            return;
        }
        if self.rows.is_empty() {
            self.loading = true;
        }
        self.mark_dirty();
        let filters = self.filters.clone();
        if self.fixture {
            let canned = fixture_response(&filters);
            self.apply_response(canned);
        } else {
            // Hoist the fetch result so the client borrow ends before any
            // state application (the response is owned once decoded).
            let result = match self.rest.as_ref() {
                Some(rest) => rest.get_logs(&filters).await,
                None => return,
            };
            match result {
                Ok(response) => self.apply_response(response),
                Err(RestError::AuthExpired { .. }) => {
                    // T4's typed stale message; the connect screen owns
                    // re-auth (sessions AuthExpired arm parity).
                    self.error = AUTH_STALE_MESSAGE.to_owned();
                    self.error_auth_stale = true;
                }
                Err(err) => {
                    self.error = format!("Failed to load logs: {err}");
                    self.error_auth_stale = false;
                }
            }
        }
        self.loading = false;
        self.refresh_seq += 1;
        self.mark_dirty();
    }

    /// Apply a decoded response: the wire order is kept as-is (newest last,
    /// mobile parity); a successful fetch clears the error surface.
    fn apply_response(&mut self, response: LogResponse) {
        self.rows = response.lines_view();
        self.error = String::new();
        self.error_auth_stale = false;
    }

    // ── fixture (--logssmoke: canned, no sockets, no stores) ─────────────

    fn start_fixture(&mut self) {
        self.fixture = true;
        self.profiles = None;
        self.rest = None;
        self.wired_profile_id = None;
        self.filters = LogFilters::default();
        self.poll_interval_ms = FIXTURE_POLL_INTERVAL_MS;
        self.error = String::new();
        self.error_auth_stale = false;
        self.mark_dirty();
    }
}

/// The canned fixture tail: a DETERMINISTIC function of the active filters,
/// so a filter change provably REFETCHES (changed contents + the fetch
/// counter), and both `LogResponse` spellings ride the smoke (file `agent` →
/// `lines`, `gateway` → `logs`, anything else → neither → empty view).
fn fixture_response(filters: &LogFilters) -> LogResponse {
    let canned: &[(&str, &str)] = match filters.file.as_str() {
        "agent" => &[
            ("INFO", "[agent] boot: hermes agent ready"),
            ("INFO", "[agent] turn complete session=fx-a"),
            ("DEBUG", "[agent] heartbeat tick"),
            ("WARNING", "[agent] slow tool output"),
            ("ERROR", "[agent] turn failed session=fx-b"),
        ],
        "gateway" => &[
            ("INFO", "[gateway] transport accepted"),
            ("ERROR", "[gateway] ws handshake timeout"),
        ],
        _ => &[],
    };
    let lines: Vec<String> = canned
        .iter()
        .filter(|(level, _)| {
            filters.level == "ALL" || filters.level.eq_ignore_ascii_case(level.trim())
        })
        .filter(|(_, line)| {
            let component_tag = line
                .split(']')
                .next()
                .and_then(|tag| tag.strip_prefix('['))
                .unwrap_or("");
            filters.component == "all"
                || filters.component.eq_ignore_ascii_case(component_tag.trim())
        })
        .take(filters.lines.clamp(0, 500) as usize)
        .map(|(_, line)| line.to_string())
        .collect();
    // The canned array stands for oldest-first (the tail reads newest last,
    // no reversal needed).
    match filters.file.as_str() {
        "agent" => LogResponse {
            lines: Some(lines),
            logs: None,
        },
        "gateway" => LogResponse {
            lines: None,
            logs: Some(lines),
        },
        _ => LogResponse::default(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    use hermes_store::{ConnectionProfile, ProfileSecrets};

    fn wait_snapshot(
        rx: &Arc<Mutex<mpsc::Receiver<LogsSnapshot>>>,
        probe: impl Fn(&LogsSnapshot) -> bool,
        limit_ms: u64,
    ) -> LogsSnapshot {
        let deadline = std::time::Instant::now() + Duration::from_millis(limit_ms);
        let mut last = None;
        loop {
            let got = {
                let guard = rx.lock().expect("logs receiver poisoned");
                let mut got = None;
                while let Ok(snapshot) = guard.try_recv() {
                    got = Some(snapshot);
                }
                got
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
                "logs snapshot condition not met within {limit_ms}ms\n last: {last:?}"
            );
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    fn temp_profiles(tag: &str) -> std::path::PathBuf {
        static SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let seq = SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!(
            "hermes-logs-test-{tag}-{seq}-{}",
            std::process::id()
        ));
        // The override dir pre-exists; the store contract expects that.
        std::fs::create_dir_all(&dir).expect("profiles dir");
        dir
    }

    // ── pure core ──────────────────────────────────────────────────────

    #[test]
    fn line_search_matches_mobile_semantics() {
        // Blank / whitespace-only queries never filter.
        assert!(line_matches("", "anything"));
        assert!(line_matches("   \t ", "anything"));
        // Case-insensitive substring on one line.
        assert!(line_matches("HEART", "[agent] Heartbeat tick"));
        assert!(line_matches("fx-b", "[agent] turn failed session=fx-b"));
        assert!(!line_matches("telegram", "[agent] heartbeat tick"));
        // The query string is matched literally (mobile contains()).
        assert!(!line_matches("beat tick!", "[agent] heartbeat tick"));
    }

    #[test]
    fn fixture_is_a_deterministic_function_of_the_filters() {
        // Defaults → the full agent tail under the `lines` spelling.
        let default = fixture_response(&LogFilters::default());
        assert_eq!(
            default.lines_view().len(),
            5,
            "ALL level, all component, 100 lines"
        );
        assert!(default.logs.is_none(), "agent file answers `lines`");
        // Level narrowing is a fresh, different tail.
        let errored = fixture_response(&LogFilters {
            level: "ERROR".to_owned(),
            ..LogFilters::default()
        });
        assert_eq!(
            errored.lines_view(),
            vec!["[agent] turn failed session=fx-b"]
        );
        // The gateway file exercises the `logs` spelling.
        let gateway = fixture_response(&LogFilters {
            file: "gateway".to_owned(),
            ..LogFilters::default()
        });
        assert!(gateway.lines.is_none() && gateway.logs.is_some());
        assert_eq!(
            gateway.lines_view(),
            vec![
                "[gateway] transport accepted".to_owned(),
                "[gateway] ws handshake timeout".to_owned(),
            ]
        );
        // A file with neither spelling → the empty view (no error).
        let errors = fixture_response(&LogFilters {
            file: "errors".to_owned(),
            ..LogFilters::default()
        });
        assert_eq!(errors, LogResponse::default());
        // The lines filter caps.
        let tiny = fixture_response(&LogFilters {
            lines: 2,
            ..LogFilters::default()
        });
        assert_eq!(tiny.lines_view().len(), 2);
    }

    // ── engine (plain #[test] — the engine owns its runtime) ───────────

    #[test]
    fn fixture_renders_the_canned_tail() {
        let engine = LogsEngine::with_config(LogsEngineConfig::default());
        let rx = engine.receiver();
        engine.start_fixture();
        engine.refresh();
        let snapshot = wait_snapshot(&rx, |s| s.lines.len() == 5 && s.refresh_seq >= 1, 5_000);
        assert_eq!(snapshot.error, "");
        assert_eq!(snapshot.poll_interval_ms, FIXTURE_POLL_INTERVAL_MS);
        assert_eq!(snapshot.filters.file, "agent");
        assert_eq!(snapshot.filters.lines, 100);
        // Wire order kept as-is (newest last).
        assert!(
            snapshot.lines[0].ends_with("ready"),
            "first canned line still first: {:?}",
            snapshot.lines
        );
        assert!(snapshot.lines.last().expect("lines").contains("failed"));
    }

    #[test]
    fn fixture_filter_change_refetches_with_new_contents() {
        let engine = LogsEngine::with_config(LogsEngineConfig::default());
        let rx = engine.receiver();
        engine.start_fixture();
        engine.refresh();
        wait_snapshot(&rx, |s| s.lines.len() == 5 && s.refresh_seq >= 1, 5_000);
        // One chip tap → an immediate fresh fetch.
        engine.set_level("ERROR");
        let snapshot = wait_snapshot(&rx, |s| !s.lines.is_empty() && s.refresh_seq >= 2, 5_000);
        assert_eq!(snapshot.lines.len(), 1);
        assert!(snapshot.lines[0].contains("turn failed"));
        assert_eq!(snapshot.filters.level, "ERROR");
        // The gateway file decodes through the `logs` spelling; the still-
        // active ERROR level narrows it to its one ERROR line.
        engine.set_file("gateway");
        let snapshot = wait_snapshot(&rx, |s| s.refresh_seq >= 3, 5_000);
        assert_eq!(
            snapshot.lines,
            vec!["[gateway] ws handshake timeout".to_owned()]
        );
        assert_eq!(snapshot.filters.file, "gateway");
        assert_eq!(snapshot.filters.level, "ERROR");
        // A file with neither spelling leaves the EMPTY view (no error) —
        // the EmptyState leg.
        engine.set_file("errors");
        let snapshot = wait_snapshot(
            &rx,
            |s| s.lines.is_empty() && s.refresh_seq >= 4 && s.error.is_empty(),
            5_000,
        );
        assert_eq!(snapshot.filters.file, "errors");
    }

    #[test]
    fn fixture_search_narrows_and_restores() {
        let engine = LogsEngine::with_config(LogsEngineConfig::default());
        let rx = engine.receiver();
        engine.start_fixture();
        engine.refresh();
        wait_snapshot(&rx, |s| s.lines.len() == 5, 5_000);
        engine.set_search("heartbeat");
        let snapshot = wait_snapshot(&rx, |s| s.lines.len() == 1, 2_000);
        assert!(snapshot.lines[0].contains("heartbeat"));
        assert_eq!(snapshot.search_query, "heartbeat");
        engine.set_search("   ");
        let snapshot = wait_snapshot(&rx, |s| s.lines.len() == 5, 2_000);
        assert_eq!(snapshot.search_query, "   ", "blank restores the view");
    }

    #[test]
    fn refresh_without_a_connection_fails_with_the_connect_copy() {
        let engine = LogsEngine::with_config(LogsEngineConfig::default());
        let rx = engine.receiver();
        engine.refresh();
        let snapshot = wait_snapshot(&rx, |s| !s.error.is_empty(), 2_000);
        assert_eq!(
            snapshot.error,
            "Connect to a dashboard first (Connect screen)."
        );
        assert!(snapshot.lines.is_empty());
        assert!(!snapshot.error_auth_stale);
    }

    #[test]
    fn profile_activate_drives_the_rest_transport() {
        // Mock setup only needs the test runtime; the ENGINE owns its own
        // (a plain #[test] — dropping a Runtime inside a tokio test context
        // is illegal, protocol-notes).
        let rt = tokio::runtime::Runtime::new().expect("mock-setup runtime");
        let server =
            rt.block_on(async {
                let server = wiremock::MockServer::start().await;
                // The activation pre-mint (SPA root) then the logs fetch.
                wiremock::Mock::given(wiremock::matchers::method("GET"))
                    .and(wiremock::matchers::path("/"))
                    .respond_with(wiremock::ResponseTemplate::new(200).set_body_string(
                        r#"<script>__HERMES_SESSION_TOKEN__ = "spa-tok-1";</script>"#,
                    ))
                    .expect(1)
                    .mount(&server)
                    .await;
                wiremock::Mock::given(wiremock::matchers::method("GET"))
                    .and(wiremock::matchers::path("/api/logs"))
                    .and(wiremock::matchers::query_param("file", "agent"))
                    .and(wiremock::matchers::query_param("lines", "100"))
                    .and(wiremock::matchers::query_param("level", "ALL"))
                    .and(wiremock::matchers::query_param("component", "all"))
                    .and(wiremock::matchers::header(
                        "authorization",
                        "Bearer spa-tok-1",
                    ))
                    .respond_with(
                        wiremock::ResponseTemplate::new(200)
                            .set_body_json(serde_json::json!({"lines": ["INFO wire line"]})),
                    )
                    .expect(2) // initial visit refresh + one poll tick
                    .mount(&server)
                    .await;
                server
            });

        // Seed one selected token-profile pointing at the mock.
        let root = temp_profiles("rest-roundtrip");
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
                    id: "p-roundtrip".to_owned(),
                    name: "mock".to_owned(),
                    host: "127.0.0.1".to_owned(),
                    port,
                    base_url: server.uri(),
                    auth_mode: ProfileAuthMode::Token,
                    username: None,
                    reprompt_on_expiry: false,
                },
                Some(ProfileSecrets {
                    token: Some("stored-fallback".to_owned()),
                    session_cookie: None,
                }),
            )
            .expect("seed profile");
        store.set_selected(Some("p-roundtrip")).expect("select");
        drop(store);

        let engine = LogsEngine::with_config(LogsEngineConfig {
            profiles_dir: Some(root),
        });
        let rx = engine.receiver();
        engine.activate("");
        engine.refresh();
        let snapshot = wait_snapshot(&rx, |s| !s.lines.is_empty() && s.refresh_seq >= 1, 5_000);
        assert_eq!(
            snapshot.lines,
            vec!["INFO wire line".to_owned()],
            "the wired profile fetched through the typed REST client"
        );
        assert_eq!(snapshot.error, "");
        assert_eq!(snapshot.filters, LogFilters::default());
        // The cadence: the page Timer calls the SAME op — the transport
        // keeps answering (the mock's expect(2) proves it rode the wire).
        engine.refresh();
        wait_snapshot(&rx, |s| s.refresh_seq >= 2, 5_000);
        rt.block_on(server.verify());
    }

    #[test]
    fn stale_token_fetch_surfaces_the_connect_route() {
        let rt = tokio::runtime::Runtime::new().expect("mock-setup runtime");
        let server = rt.block_on(async {
            let server = wiremock::MockServer::start().await;
            // Pre-mint: the SPA root carries NO token (mint fails → stored
            // fallback below).
            wiremock::Mock::given(wiremock::matchers::method("GET"))
                .and(wiremock::matchers::path("/"))
                .respond_with(
                    wiremock::ResponseTemplate::new(200).set_body_string("<html>plain</html>"),
                )
                .expect(1)
                .mount(&server)
                .await;
            // The stored token is stale → typed 401.
            wiremock::Mock::given(wiremock::matchers::method("GET"))
                .and(wiremock::matchers::path("/api/logs"))
                .and(wiremock::matchers::header(
                    "authorization",
                    "Bearer stale-fx",
                ))
                .respond_with(
                    wiremock::ResponseTemplate::new(401)
                        .set_body_json(serde_json::json!({"detail": "expired"})),
                )
                .expect(1)
                .mount(&server)
                .await;
            server
        });

        let root = temp_profiles("stale");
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
                    id: "p-stale".to_owned(),
                    name: "mock".to_owned(),
                    host: "127.0.0.1".to_owned(),
                    port,
                    base_url: server.uri(),
                    auth_mode: ProfileAuthMode::Token,
                    username: None,
                    reprompt_on_expiry: false,
                },
                Some(ProfileSecrets {
                    token: Some("stale-fx".to_owned()),
                    session_cookie: None,
                }),
            )
            .expect("seed profile");
        store.set_selected(Some("p-stale")).expect("select");
        drop(store);

        let engine = LogsEngine::with_config(LogsEngineConfig {
            profiles_dir: Some(root),
        });
        let rx = engine.receiver();
        engine.activate("");
        engine.refresh();
        let snapshot = wait_snapshot(&rx, |s| s.error_auth_stale, 5_000);
        assert_eq!(snapshot.error, AUTH_STALE_MESSAGE.to_owned());
        assert!(snapshot.lines.is_empty(), "an empty view keeps the error");
        rt.block_on(server.verify());
    }

    // Fixture mode answers everything in memory — an ACTIVATE is a no-op.
    #[test]
    fn fixture_mode_activation_is_a_noop() {
        let engine = LogsEngine::with_config(LogsEngineConfig::default());
        let rx = engine.receiver();
        engine.start_fixture();
        engine.activate("p-anything");
        engine.refresh();
        let snapshot = wait_snapshot(
            &rx,
            |s| s.lines.len() == 5 && s.refresh_seq >= 1 && s.error.is_empty(),
            5_000,
        );
        assert!(
            !snapshot.error.contains("No saved connection profile"),
            "fixture mode never consults the profile store: {:?}",
            snapshot.error
        );
    }

    // ── E1.5 live leg (feature `live-e2e`, env LIVE_GW_URL) ─────────────

    #[cfg(feature = "live-e2e")]
    use hermes_proto::ws::{
        CallbackSource, Credential, CredentialError, CredentialSource, WsAuthParam, WsConfig,
    };
    #[cfg(feature = "live-e2e")]
    use hermes_store::ProfileStore;

    /// The credential classification (mobile mapping; the app engines'
    /// helper parity — private to each engine, so the leg owns one here):
    /// 401/403 terminal, 408/429/5xx + transport transient, else rejected.
    #[cfg(feature = "live-e2e")]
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

    /// A REAL per-generation credential: SPA re-mint (mobile
    /// `DashboardSessionTokenRefresher` parity — loopback dashboards
    /// regenerate the token per server start; statics get stale).
    #[cfg(feature = "live-e2e")]
    fn spa_credential(endpoint: ServerEndpoint) -> Box<dyn CredentialSource> {
        Box::new(CallbackSource::new(move |_generation| {
            let endpoint = endpoint.clone();
            Box::pin(async move {
                let rest = RestClient::builder(endpoint)
                    .build()
                    .map_err(|e| CredentialError::Rejected(e.to_string()))?;
                let token = rest
                    .refresh_spa_token()
                    .await
                    .map_err(credential_error_from_rest)?;
                Ok(Credential {
                    param: WsAuthParam::Token,
                    value: token,
                })
            })
        }))
    }

    /// The live base URL must carry an explicit port (loopback test
    /// dashboards always do; the profile validates host/port separately).
    #[cfg(feature = "live-e2e")]
    fn live_host_port(base_url: &str) -> (String, u16) {
        let authority = base_url
            .split_once("://")
            .expect("LIVE_GW_URL has a scheme")
            .1;
        let authority = authority.split(['/', '?']).next().expect("authority");
        match authority.rsplit_once(':') {
            Some((host, port)) => (
                host.to_owned(),
                port.parse().expect("LIVE_GW_URL carries an explicit port"),
            ),
            None => panic!("LIVE_GW_URL must carry an explicit port for the live logs leg"),
        }
    }

    /// Chat-side pump WITHOUT a deadline assert — the log leg's growth turn
    /// runs in a poll loop of its own (`None` past the limit).
    #[cfg(feature = "live-e2e")]
    fn try_chat_snapshot(
        rx: &Arc<Mutex<mpsc::Receiver<crate::chat::ChatSnapshot>>>,
        probe: impl Fn(&crate::chat::ChatSnapshot) -> bool,
        limit_ms: u64,
    ) -> Option<crate::chat::ChatSnapshot> {
        let deadline = std::time::Instant::now() + Duration::from_millis(limit_ms);
        let mut last = None;
        loop {
            let got = {
                let guard = rx.lock().expect("chat receiver poisoned");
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
                // NONE — the probe pass is the only acceptance path.
                return None;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    /// Logs-side pump WITHOUT a deadline assert (the growth loop polls).
    #[cfg(feature = "live-e2e")]
    fn try_logs_snapshot(
        rx: &Arc<Mutex<mpsc::Receiver<LogsSnapshot>>>,
        probe: impl Fn(&LogsSnapshot) -> bool,
        limit_ms: u64,
    ) -> Option<LogsSnapshot> {
        let deadline = std::time::Instant::now() + Duration::from_millis(limit_ms);
        let mut last = None;
        loop {
            let got = {
                let guard = rx.lock().expect("logs receiver poisoned");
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
                // NONE — the probe pass is the only acceptance path.
                return None;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    /// LIVE logs leg: the REAL activation path (profile → SPA-mint → typed
    /// REST client — no stored token, so a broken mint fails the leg), the
    /// default file fetch, chip-driven filter refetches against the real
    /// server, and an auto-refresh tick picking up NEW server lines after a
    /// real chat turn writes the agent log.
    #[cfg(feature = "live-e2e")]
    #[test]
    fn live_e2e_logs_fetch_filters_and_refresh() {
        let base_url = match std::env::var("LIVE_GW_URL") {
            Ok(url) if !url.trim().is_empty() => url,
            _ => {
                eprintln!(
                    "SKIPPED: set LIVE_GW_URL (dashboard BASE url) to run the live logs \
                     end-to-end test"
                );
                return;
            }
        };
        let root = temp_profiles("live-e2e-logs");
        let (host, port) = live_host_port(&base_url);
        let store = ProfileStore::open(&root).expect("open seed profiles");
        store
            .upsert(
                ConnectionProfile {
                    id: "p-live".to_owned(),
                    name: "live".to_owned(),
                    host,
                    port,
                    base_url: base_url.clone(),
                    auth_mode: ProfileAuthMode::Token,
                    username: None,
                    reprompt_on_expiry: false,
                },
                Some(ProfileSecrets {
                    token: None, // the SPA mint owns the credential
                    session_cookie: None,
                }),
            )
            .expect("seed profile");
        store.set_selected(Some("p-live")).expect("select");
        drop(store);

        let engine = LogsEngine::with_config(LogsEngineConfig {
            profiles_dir: Some(root),
        });
        let rx = engine.receiver();
        engine.activate("");
        engine.refresh();
        let first = wait_snapshot(
            &rx,
            |s| !s.lines.is_empty() && s.error.is_empty() && s.refresh_seq >= 1,
            30_000,
        );
        assert_eq!(
            first.filters,
            LogFilters::default(),
            "the chip mirror starts at the mobile defaults"
        );
        assert_eq!(first.poll_interval_ms, POLL_INTERVAL_MS);

        // Chip tap #1 — lines window: a fresh server fetch serves the cap.
        engine.set_lines(5);
        engine.refresh();
        let tail5 = wait_snapshot(
            &rx,
            |s| s.filters.lines == 5 && s.refresh_seq >= 2 && !s.lines.is_empty(),
            30_000,
        );
        assert!(tail5.lines.len() <= 5, "the lines window is served");
        let before: std::collections::HashSet<String> = tail5.lines.iter().cloned().collect();

        // Chip tap #2 — level: the filter rides the wire (WARNING rows are
        // the only content the level-WARNING tail returns; verified live
        // against this dashboard's log format).
        engine.set_level("WARNING");
        engine.refresh();
        let warned = wait_snapshot(
            &rx,
            |s| s.filters.level == "WARNING" && s.refresh_seq >= 3 && s.error.is_empty(),
            30_000,
        );
        assert!(
            warned.lines.iter().all(|line| line.contains("WARNING")),
            "the level filter reached the server: {:?}",
            warned.lines.get(0)
        );
        engine.set_level("ALL");

        // Auto-refresh picks up NEW server lines: a real chat turn writes
        // the agent log (conversation-loop lines), then bounded poll ticks
        // must surface content the previous fetch did not carry. The
        // chat engine rides its own pre-created override dirs (Store
        // contract).
        let chat_store = temp_profiles("live-e2e-logs-chat");
        let chat_profiles = temp_profiles("live-e2e-logs-profiles");
        let chat_engine = crate::chat_engine::ChatEngine::with_config(crate::chat::EngineConfig {
            credential: Some(spa_credential(
                ServerEndpoint::parse(&base_url).expect("parses"),
            )),
            ws_config: Some(WsConfig::new(base_url.clone())),
            store_dir: Some(chat_store),
            profiles_dir: Some(chat_profiles),
            ..Default::default()
        });
        let chat_rx = chat_engine.receiver();
        chat_engine.activate("live-e2e");
        try_chat_snapshot(&chat_rx, |s| s.can_submit, 30_000).expect("chat connected");
        chat_engine.send("Reply with exactly: ok", false);
        try_chat_snapshot(
            &chat_rx,
            |s| {
                !s.turning
                    && s.rows
                        .iter()
                        .any(|r| r.kind == "agent" && r.status.is_empty() && r.text.contains("ok"))
            },
            120_000,
        )
        .expect("the growth turn streamed and sealed");

        let mut grew = None;
        for _ in 0..30 {
            engine.refresh();
            if let Some(pick) = try_logs_snapshot(
                &rx,
                |s| {
                    s.refresh_seq >= 4
                        && s.error.is_empty()
                        && s.lines.iter().any(|l| !before.contains(l))
                },
                2_500,
            ) && pick.lines.iter().any(|l| !before.contains(l))
            {
                grew = Some(pick);
                break;
            }
        }
        let pick = grew.expect("a poll tick fetched new server lines after the turn");
        assert!(
            pick.refresh_seq >= 4,
            "the auto-refresh tick ran through the SAME refresh op the page Timer arms"
        );
    }
}
