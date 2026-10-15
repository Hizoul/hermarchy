//! The keys section engine (E3.5) — one tokio task, one inbox channel,
//! PURE REST (card lock: no change-push events exist for env; E3.1 pin).
//!
//! Port of the mobile Keys screen's engine side (`KeysViewModel.kt`) plus
//! the display rules of `KeysScreen.kt` — the field-by-field trace lives in
//! docs/protocol-notes.md §"Keys section (E3.5 …)". Same split as
//! `config.rs` (E3.4): ALL logic lives here (Qt-free); the QObject in
//! `crate::keys_bridge` only binds engine snapshots to Qt properties and
//! forwards GUI-side commands.
//!
//! Secret rule (card step 4): revealed values and PUT `value`s never reach
//! a log line. `KeyRow`'s `Debug` redacts a revealed value, and `KeysOp`
//! deliberately derives no `Debug` (it carries typed values).

use std::collections::{HashMap, HashSet};
use std::fmt;
use std::sync::mpsc;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use hermes_proto::rest::{
    AuthMode, EnvVarConfig, EnvVarDeleteRequest, EnvVarRevealRequest, EnvVarUpdate, RestClient,
    RestError, ServerEndpoint,
};
use hermes_store::{ProfileAuthMode, ProfileStore};
use serde_json::Value;
use tokio::runtime::Runtime;
use tokio::sync::mpsc as tio_mpsc;

use crate::connect::AUTH_STALE_MESSAGE;

// ── Pure core — no Qt, no tokio, unit-tested here ────────────────────────────

/// Mobile `KeysViewModel.CATEGORY_ORDER`: these categories lead, in this order.
pub const CATEGORY_ORDER: [&str; 4] = [
    "LLM Providers",
    "Tool API Keys",
    "Messaging Platforms",
    "Agent Settings",
];

/// Mobile's catch-all for a blank or absent `category`.
pub const OTHER_CATEGORY: &str = "Other";

/// Mobile `KeysScreen` masked placeholder for a set key without a redacted value.
pub const MASKED_PLACEHOLDER: &str = "••••••••••••";

/// Mobile `keys_label_not_configured`.
pub const NOT_CONFIGURED: &str = "Not configured";

/// Mobile `keys_status_configured` / `keys_status_not_set`.
pub const STATUS_CONFIGURED: &str = "Configured";
pub const STATUS_NOT_SET: &str = "Not Set";

/// Mobile toast copy (`keys_copied_toast`, `keys_*` strings, strings.xml).
pub const COPIED_TOAST: &str = "Copied key value to clipboard";
pub const KEY_VALUE_REQUIRED: &str = "Key and value are required";

/// The row's category: the env var's `category`, or `"Other"` when it is
/// absent or blank (mobile `config.category?.ifBlank { null } ?: "Other"`).
pub fn category_of(config: &EnvVarConfig) -> String {
    match config.category.as_deref() {
        Some(c) if !c.trim().is_empty() => c.to_owned(),
        _ => OTHER_CATEGORY.to_owned(),
    }
}

/// Category names in display order (mobile `buildCategoryList`): the known
/// `CATEGORY_ORDER` entries that are present first, then every other name
/// sorted alphabetically (so `Other` sorts among the unknowns).
pub fn ordered_categories<'a>(names: impl IntoIterator<Item = &'a str>) -> Vec<String> {
    let present: HashSet<&str> = names.into_iter().collect();
    let mut out: Vec<String> = CATEGORY_ORDER
        .iter()
        .filter(|known| present.contains(**known))
        .map(|known| (*known).to_owned())
        .collect();
    let mut others: Vec<&str> = present
        .iter()
        .copied()
        .filter(|name| !CATEGORY_ORDER.contains(name))
        .collect();
    others.sort_unstable();
    out.extend(others.into_iter().map(str::to_owned));
    out
}

/// Mobile `KeysScreen` search: an empty/blank query matches everything;
/// otherwise a case-insensitive substring of the KEY NAME or the
/// `description`.
pub fn row_matches_query(key: &str, config: &EnvVarConfig, query: &str) -> bool {
    if query.trim().is_empty() {
        return true;
    }
    let needle = query.to_lowercase();
    key.to_lowercase().contains(&needle)
        || config
            .description
            .as_deref()
            .is_some_and(|d| d.to_lowercase().contains(&needle))
}

/// The value text a row shows (mobile `EnvVarCard.displayValue`): the
/// revealed value when one is held; else the server's `redacted_value` (or
/// the placeholder) when set; else "Not configured".
pub fn display_value(config: &EnvVarConfig, revealed: Option<&str>) -> String {
    if let Some(value) = revealed {
        return value.to_owned();
    }
    if config.is_set {
        config
            .redacted_value
            .clone()
            .unwrap_or_else(|| MASKED_PLACEHOLDER.to_owned())
    } else {
        NOT_CONFIGURED.to_owned()
    }
}

/// The set/unset status badge (mobile `keys_status_*`).
pub fn status_label(is_set: bool) -> &'static str {
    if is_set {
        STATUS_CONFIGURED
    } else {
        STATUS_NOT_SET
    }
}

/// `PUT api/env` body (mobile `EnvVarUpdate`; `profile` is never sent).
pub fn update_body(key: &str, value: &str) -> Value {
    serde_json::to_value(EnvVarUpdate {
        key: key.to_owned(),
        value: value.to_owned(),
        profile: None,
    })
    .unwrap_or(Value::Null)
}

/// `DELETE api/env` body (mobile `EnvVarDeleteRequest`).
pub fn delete_body(key: &str) -> Value {
    serde_json::to_value(EnvVarDeleteRequest {
        key: key.to_owned(),
        profile: None,
    })
    .unwrap_or(Value::Null)
}

/// `POST api/env/reveal` body (mobile `EnvVarRevealRequest`).
pub fn reveal_body(key: &str) -> Value {
    serde_json::to_value(EnvVarRevealRequest {
        key: key.to_owned(),
        profile: None,
    })
    .unwrap_or(Value::Null)
}

/// One rendered key row (the bridge's parallel-array source).
#[derive(Clone, PartialEq, Eq)]
pub struct KeyRow {
    pub key: String,
    pub category: String,
    pub description: String,
    pub url: String,
    pub is_set: bool,
    /// Revealed value when `revealed`, else the masked display text.
    pub value_text: String,
    pub revealed: bool,
    pub deleting: bool,
    /// Non-empty only on the first row of a group while the list shows All
    /// with more than one category: `"<category> (<filtered count>)"`.
    pub group_header: String,
}

impl fmt::Debug for KeyRow {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        // Secret rule: a revealed value never shows up in a Debug dump.
        let value = if self.revealed {
            "<revealed; redacted>"
        } else {
            self.value_text.as_str()
        };
        f.debug_struct("KeyRow")
            .field("key", &self.key)
            .field("category", &self.category)
            .field("is_set", &self.is_set)
            .field("value_text", &value)
            .field("revealed", &self.revealed)
            .field("deleting", &self.deleting)
            .field("group_header", &self.group_header)
            .finish()
    }
}

/// The pure projection of the env map (categories + counts over ALL keys,
/// rows filtered by the search and the active category).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Projection {
    /// Every category present in the map (unfiltered), in display order.
    pub categories: Vec<String>,
    /// Unfiltered count per entry of `categories` (mobile chip counts).
    pub category_counts: Vec<usize>,
    /// Unfiltered env var count.
    pub total_count: usize,
    /// Filtered rows, grouped by category order, key-sorted within a group.
    pub rows: Vec<KeyRow>,
}

/// Project the env map into the rendered view. `active_category` `""` means
/// All. Group headers appear only when the list shows All and more than one
/// category survives the search (mobile `filteredCategories.size > 1`).
pub fn project(
    vars: &HashMap<String, EnvVarConfig>,
    revealed: &HashMap<String, String>,
    deleting: &[String],
    active_category: &str,
    search_query: &str,
) -> Projection {
    let mut counts: HashMap<String, usize> = HashMap::new();
    for config in vars.values() {
        *counts.entry(category_of(config)).or_insert(0) += 1;
    }
    let categories = ordered_categories(counts.keys().map(String::as_str));
    let category_counts: Vec<usize> = categories
        .iter()
        .map(|c| counts.get(c).copied().unwrap_or(0))
        .collect();

    let mut rows: Vec<KeyRow> = vars
        .iter()
        .filter(|(key, config)| row_matches_query(key.as_str(), config, search_query))
        .filter_map(|(key, config)| {
            let category = category_of(config);
            if !active_category.is_empty() && category != active_category {
                return None;
            }
            let revealed_value = revealed.get(key).map(String::as_str);
            Some(KeyRow {
                key: key.clone(),
                category,
                description: config.description.clone().unwrap_or_default(),
                url: config.url.clone().unwrap_or_default(),
                is_set: config.is_set,
                value_text: display_value(config, revealed_value),
                revealed: revealed_value.is_some(),
                deleting: deleting.iter().any(|d| d == key),
                group_header: String::new(),
            })
        })
        .collect();

    let rank = |cat: &str| {
        categories
            .iter()
            .position(|c| c == cat)
            .unwrap_or(usize::MAX)
    };
    rows.sort_by(|a, b| {
        rank(&a.category)
            .cmp(&rank(&b.category))
            .then_with(|| a.key.cmp(&b.key))
    });

    let groups: HashSet<&str> = rows.iter().map(|r| r.category.as_str()).collect();
    if active_category.is_empty() && groups.len() > 1 {
        let mut sizes: HashMap<String, usize> = HashMap::new();
        for row in &rows {
            *sizes.entry(row.category.clone()).or_insert(0) += 1;
        }
        let mut last: Option<String> = None;
        for row in &mut rows {
            if last.as_deref() != Some(row.category.as_str()) {
                row.group_header = format!("{} ({})", row.category, sizes[&row.category]);
                last = Some(row.category.clone());
            }
        }
    }

    Projection {
        categories,
        category_counts,
        total_count: vars.len(),
        rows,
    }
}

// ── Engine ops (bridge → engine) ────────────────────────────────────────────

/// Engine inbox. No `Debug`: `AddKey`/`UpdateKey` carry typed secret values.
pub enum KeysOp {
    /// Attach to a saved connection profile (empty id = the SELECTED profile).
    Activate {
        profile_id: String,
    },
    /// Fresh list (screen visit / manual refresh / retry).
    Refresh,
    /// Filter chip: `""` = All.
    SetActiveCategory {
        category: String,
    },
    SetSearchQuery {
        query: String,
    },
    OpenAdd,
    DismissAdd,
    /// Add dialog submit: trims both fields; blank → toast, no request.
    AddKey {
        name: String,
        value: String,
    },
    /// Inline edit save: PUT with the typed value (no trim — mobile parity).
    UpdateKey {
        key: String,
        value: String,
    },
    /// Delete button: opens the engine-owned confirm gate.
    RequestDelete {
        key: String,
    },
    DismissDelete,
    /// Confirm dialog: performs the DELETE (no-op without an open gate).
    ConfirmDelete,
    /// Eye affordance: GET the live value via `POST api/env/reveal`.
    Reveal {
        key: String,
    },
    Hide {
        key: String,
    },
    /// Copy affordance succeeded (the clipboard write is QML-side).
    NotifyCopied,
    /// Restart banner: opens the engine-owned confirm gate.
    RequestRestart,
    DismissRestart,
    /// Confirm dialog: performs `POST api/gateway/restart` (no-op without an
    /// open gate).
    ConfirmRestart,
    /// --settingssmoke only: canned fixture REST, in-memory (no sockets).
    StartFixture,
}

/// Engine knobs (tests point at a temp profile store; the app uses the default).
#[derive(Default)]
pub struct KeysEngineConfig {
    pub profiles_dir: Option<std::path::PathBuf>,
}

/// Everything the Keys bridge renders, in one type.
#[derive(Clone, Debug, Default)]
pub struct KeysSnapshot {
    pub categories: Vec<String>,
    pub category_counts: Vec<usize>,
    pub total_count: usize,
    pub active_category: String,
    pub search_query: String,
    pub rows: Vec<KeyRow>,
    pub loading: bool,
    pub error: String,
    pub error_auth_stale: bool,
    pub toast: String,
    /// A write landed since the last restart — the restart banner shows.
    pub keys_changed: bool,
    pub restarting: bool,
    pub restart_confirm_open: bool,
    /// Key awaiting the delete confirm; `""` when no gate is open.
    pub delete_target: String,
    pub add_open: bool,
    pub adding: bool,
    /// Completed `GET api/env` fetches (the smoke's load proof).
    pub refresh_seq: u64,
    /// The most recent WRITE-side call (`"METHOD path"`, never a body:
    /// PUT / DELETE / reveal / restart; the GET re-list is not recorded) —
    /// the smoke's exact path+method assertion (chatsmoke/cronsmoke discipline).
    pub last_call: String,
}

/// GUI-thread handle: ops enqueue, snapshots pump.
pub struct KeysEngine {
    rx: Arc<Mutex<mpsc::Receiver<KeysSnapshot>>>,
    ops: tio_mpsc::UnboundedSender<KeysOp>,
    _rt: Runtime,
}

impl KeysEngine {
    pub fn with_config(cfg: KeysEngineConfig) -> Self {
        let (snapshot_tx, rx) = mpsc::channel();
        let (ops_tx, ops_rx) = tio_mpsc::unbounded_channel();
        let rt = Runtime::new().expect("tokio runtime for the keys engine");
        // Hermetic --selftest: no engine task (logs/sessions/config parity).
        if !std::env::args().any(|arg| arg == "--selftest") {
            let task = EngineTask {
                fixture: false,
                cfg,
                inbox: ops_rx,
                snapshot_tx,
                profiles: None,
                rest: None,
                wired_profile_id: None,
                env: HashMap::new(),
                revealed: HashMap::new(),
                deleting: Vec::new(),
                delete_target: None,
                restart_confirm: false,
                restarting: false,
                add_open: false,
                adding: false,
                keys_changed: false,
                active_category: String::new(),
                search_query: String::new(),
                loading: false,
                error: String::new(),
                error_auth_stale: false,
                toast: String::new(),
                refresh_seq: 0,
                last_call: String::new(),
                dirty: true,
            };
            rt.spawn(task.run());
        }
        KeysEngine {
            rx: Arc::new(Mutex::new(rx)),
            ops: ops_tx,
            _rt: rt,
        }
    }

    pub fn receiver(&self) -> Arc<Mutex<mpsc::Receiver<KeysSnapshot>>> {
        self.rx.clone()
    }

    fn send(&self, op: KeysOp) {
        let _ = self.ops.send(op);
    }

    pub fn activate(&self, profile_id: &str) {
        self.send(KeysOp::Activate {
            profile_id: profile_id.to_owned(),
        });
    }

    pub fn refresh(&self) {
        self.send(KeysOp::Refresh);
    }

    pub fn set_active_category(&self, category: &str) {
        self.send(KeysOp::SetActiveCategory {
            category: category.to_owned(),
        });
    }

    pub fn set_search_query(&self, query: &str) {
        self.send(KeysOp::SetSearchQuery {
            query: query.to_owned(),
        });
    }

    pub fn open_add(&self) {
        self.send(KeysOp::OpenAdd);
    }

    pub fn dismiss_add(&self) {
        self.send(KeysOp::DismissAdd);
    }

    pub fn add_key(&self, name: &str, value: &str) {
        self.send(KeysOp::AddKey {
            name: name.to_owned(),
            value: value.to_owned(),
        });
    }

    pub fn update_key(&self, key: &str, value: &str) {
        self.send(KeysOp::UpdateKey {
            key: key.to_owned(),
            value: value.to_owned(),
        });
    }

    pub fn request_delete(&self, key: &str) {
        self.send(KeysOp::RequestDelete {
            key: key.to_owned(),
        });
    }

    pub fn dismiss_delete(&self) {
        self.send(KeysOp::DismissDelete);
    }

    pub fn confirm_delete(&self) {
        self.send(KeysOp::ConfirmDelete);
    }

    pub fn reveal(&self, key: &str) {
        self.send(KeysOp::Reveal {
            key: key.to_owned(),
        });
    }

    pub fn hide(&self, key: &str) {
        self.send(KeysOp::Hide {
            key: key.to_owned(),
        });
    }

    pub fn notify_copied(&self) {
        self.send(KeysOp::NotifyCopied);
    }

    pub fn request_restart(&self) {
        self.send(KeysOp::RequestRestart);
    }

    pub fn dismiss_restart(&self) {
        self.send(KeysOp::DismissRestart);
    }

    pub fn confirm_restart(&self) {
        self.send(KeysOp::ConfirmRestart);
    }

    pub fn start_fixture(&self) {
        self.send(KeysOp::StartFixture);
    }
}

/// The engine task; mutates loop-owned state serially through the inbox.
struct EngineTask {
    fixture: bool,
    cfg: KeysEngineConfig,
    inbox: tio_mpsc::UnboundedReceiver<KeysOp>,
    snapshot_tx: mpsc::Sender<KeysSnapshot>,
    profiles: Option<ProfileStore>,
    rest: Option<RestClient>,
    wired_profile_id: Option<String>,
    /// The last-fetched env map (fixture mode mutates it on writes so the
    /// canned surface behaves like the server would).
    env: HashMap<String, EnvVarConfig>,
    /// Live values held for display/copy, keyed by env name. Never logged.
    revealed: HashMap<String, String>,
    /// Keys with a DELETE in flight (row spinner).
    deleting: Vec<String>,
    /// The delete confirm gate (`None` = no dialog open).
    delete_target: Option<String>,
    /// The restart confirm gate.
    restart_confirm: bool,
    restarting: bool,
    add_open: bool,
    adding: bool,
    keys_changed: bool,
    /// `""` = All.
    active_category: String,
    search_query: String,
    loading: bool,
    error: String,
    error_auth_stale: bool,
    toast: String,
    refresh_seq: u64,
    last_call: String,
    dirty: bool,
}

impl EngineTask {
    async fn run(mut self) {
        while let Some(op) = self.inbox.recv().await {
            self.handle_op(op).await;
            // Every op answers with a snapshot, even a no-op (a rejected
            // confirm): the bridge and the smoke both use it as a barrier.
            self.mark_dirty();
            self.flush();
        }
    }

    fn mark_dirty(&mut self) {
        self.dirty = true;
    }

    fn flush(&mut self) {
        if !self.dirty {
            return;
        }
        self.dirty = false;
        let snapshot = self.build_snapshot();
        let _ = self.snapshot_tx.send(snapshot);
    }

    fn build_snapshot(&self) -> KeysSnapshot {
        let all = project(&self.env, &self.revealed, &self.deleting, "", "");
        // A chip whose category vanished (after a delete) falls back to All.
        let active = if all.categories.contains(&self.active_category) {
            self.active_category.clone()
        } else {
            String::new()
        };
        let view = project(
            &self.env,
            &self.revealed,
            &self.deleting,
            &active,
            &self.search_query,
        );
        KeysSnapshot {
            categories: all.categories,
            category_counts: all.category_counts,
            total_count: all.total_count,
            active_category: active,
            search_query: self.search_query.clone(),
            rows: view.rows,
            loading: self.loading,
            error: self.error.clone(),
            error_auth_stale: self.error_auth_stale,
            toast: self.toast.clone(),
            keys_changed: self.keys_changed,
            restarting: self.restarting,
            restart_confirm_open: self.restart_confirm,
            delete_target: self.delete_target.clone().unwrap_or_default(),
            add_open: self.add_open,
            adding: self.adding,
            refresh_seq: self.refresh_seq,
            last_call: self.last_call.clone(),
        }
    }

    async fn handle_op(&mut self, op: KeysOp) {
        match op {
            KeysOp::Activate { profile_id } => self.op_activate(profile_id).await,
            KeysOp::Refresh => self.op_refresh(false).await,
            KeysOp::SetActiveCategory { category } => {
                self.active_category = category;
                self.mark_dirty();
            }
            KeysOp::SetSearchQuery { query } => {
                self.search_query = query;
                self.mark_dirty();
            }
            KeysOp::OpenAdd => {
                self.add_open = true;
                self.mark_dirty();
            }
            KeysOp::DismissAdd => {
                if !self.adding {
                    self.add_open = false;
                    self.mark_dirty();
                }
            }
            KeysOp::AddKey { name, value } => self.op_add_key(name, value).await,
            KeysOp::UpdateKey { key, value } => self.op_update_key(key, value).await,
            KeysOp::RequestDelete { key } => {
                self.delete_target = Some(key);
                self.mark_dirty();
            }
            KeysOp::DismissDelete => {
                self.delete_target = None;
                self.mark_dirty();
            }
            KeysOp::ConfirmDelete => self.op_confirm_delete().await,
            KeysOp::Reveal { key } => self.op_reveal(key).await,
            KeysOp::Hide { key } => {
                self.revealed.remove(&key);
                self.mark_dirty();
            }
            KeysOp::NotifyCopied => {
                self.toast = COPIED_TOAST.to_owned();
                self.mark_dirty();
            }
            KeysOp::RequestRestart => {
                if !self.restarting {
                    self.restart_confirm = true;
                    self.mark_dirty();
                }
            }
            KeysOp::DismissRestart => {
                self.restart_confirm = false;
                self.mark_dirty();
            }
            KeysOp::ConfirmRestart => self.op_confirm_restart().await,
            KeysOp::StartFixture => self.start_fixture(),
        }
    }

    // ── helpers ─────────────────────────────────────────────────────────

    /// Stale-token answers surface the typed copy and flag the screen
    /// (E3.4 pattern); every other error is shown through its Display.
    fn note_auth(&mut self, err: &RestError) {
        if matches!(err, RestError::AuthExpired { .. }) {
            self.error = AUTH_STALE_MESSAGE.to_owned();
            self.error_auth_stale = true;
        }
    }

    /// Route one env write: the fixture mutates its canned map; live goes
    /// through the wired client.
    async fn put_env(&mut self, key: &str, value: &str) -> Result<(), RestError> {
        self.last_call = "PUT api/env".to_owned();
        if self.fixture {
            self.env
                .entry(key.to_owned())
                .and_modify(|cfg| {
                    cfg.is_set = true;
                    cfg.redacted_value = Some("fixture-masked".to_owned());
                })
                .or_insert_with(|| EnvVarConfig {
                    is_set: true,
                    redacted_value: Some("fixture-masked".to_owned()),
                    description: None,
                    url: None,
                    category: None,
                    is_password: true,
                });
            return Ok(());
        }
        match self.rest.as_ref() {
            Some(rest) => {
                rest.update_env_var(EnvVarUpdate {
                    key: key.to_owned(),
                    value: value.to_owned(),
                    profile: None,
                })
                .await
            }
            None => Err(not_connected()),
        }
    }

    // ── activation (config.rs op_activate, same shape) ────────────────────

    async fn op_activate(&mut self, profile_id: String) {
        if self.fixture {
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
            ServerEndpoint::parse("http://127.0.0.1:1").expect("fallback endpoint")
        });
        let client = match profile.auth_mode {
            ProfileAuthMode::Ticket => {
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
        if self.wired_profile_id.as_deref() != Some(profile.id.as_str()) {
            // A different dashboard: nothing held for the old one may leak
            // into the new one's list (revealed values included).
            self.env.clear();
            self.revealed.clear();
        }
        self.rest = Some(client);
        self.wired_profile_id = Some(profile.id);
        self.error = String::new();
        self.error_auth_stale = false;
        self.mark_dirty();
    }

    fn fail_activate(&mut self, reason: String) {
        self.error = reason;
        self.error_auth_stale = false;
        self.mark_dirty();
    }

    // ── list load ─────────────────────────────────────────────────────────

    /// `GET api/env`. `quiet` (post-write re-list) never raises the spinner:
    /// the rows already on screen stay put (card: refresh, not spinner).
    async fn op_refresh(&mut self, quiet: bool) {
        if self.rest.is_none() && !self.fixture {
            self.error = "Connect to a dashboard first (Connect screen).".to_owned();
            self.mark_dirty();
            return;
        }
        if !quiet && self.env.is_empty() {
            self.loading = true;
        }
        self.mark_dirty();

        // `last_call` records writes/reveal/restart only: a re-list must not
        // hide the write that caused it from the smoke's assertions.
        let result = if self.fixture {
            Ok(self.env.clone())
        } else {
            self.rest
                .as_ref()
                .expect("checked above")
                .get_env_vars()
                .await
        };
        match result {
            Ok(map) => {
                self.env = map;
                self.error = String::new();
                self.error_auth_stale = false;
            }
            Err(err) => {
                let had_rows = !self.env.is_empty();
                self.note_auth(&err);
                if !matches!(err, RestError::AuthExpired { .. }) {
                    self.error = if had_rows {
                        format!("Failed to refresh keys: {err}")
                    } else {
                        format!("Failed to load keys: {err}")
                    };
                }
            }
        }
        self.loading = false;
        self.refresh_seq += 1;
        self.mark_dirty();
    }

    // ── writes ────────────────────────────────────────────────────────────

    async fn op_add_key(&mut self, name: String, value: String) {
        let key = name.trim().to_owned();
        let value = value.trim().to_owned();
        if key.is_empty() || value.is_empty() {
            self.toast = KEY_VALUE_REQUIRED.to_owned();
            self.mark_dirty();
            return;
        }
        self.adding = true;
        self.mark_dirty();
        let result = self.put_env(&key, &value).await;
        self.adding = false;
        match result {
            Ok(()) => {
                self.add_open = false;
                self.keys_changed = true;
                self.revealed.remove(&key);
                self.toast = "Key added successfully".to_owned();
                self.op_refresh(true).await;
            }
            Err(err) => {
                self.note_auth(&err);
                self.toast = format!("Failed to add key: {}", describe(&err));
            }
        }
        self.mark_dirty();
    }

    async fn op_update_key(&mut self, key: String, value: String) {
        match self.put_env(&key, &value).await {
            Ok(()) => {
                self.keys_changed = true;
                self.revealed.remove(&key);
                self.toast = "Key updated successfully".to_owned();
                self.op_refresh(true).await;
            }
            Err(err) => {
                self.note_auth(&err);
                self.toast = format!("Failed to update key: {}", describe(&err));
            }
        }
        self.mark_dirty();
    }

    async fn op_confirm_delete(&mut self) {
        // The gate: no open confirm, no DELETE.
        let Some(key) = self.delete_target.take() else {
            return;
        };
        self.deleting.push(key.clone());
        self.last_call = "DELETE api/env".to_owned();
        self.mark_dirty();
        let result: Result<(), RestError> = if self.fixture {
            self.env.remove(&key);
            Ok(())
        } else {
            match self.rest.as_ref() {
                Some(rest) => {
                    rest.delete_env_var(EnvVarDeleteRequest {
                        key: key.clone(),
                        profile: None,
                    })
                    .await
                }
                None => Err(not_connected()),
            }
        };
        self.deleting.retain(|k| k != &key);
        match result {
            Ok(()) => {
                self.keys_changed = true;
                self.revealed.remove(&key);
                self.toast = "Key deleted successfully".to_owned();
                self.op_refresh(true).await;
            }
            Err(err) => {
                self.note_auth(&err);
                self.toast = format!("Failed to delete key: {}", describe(&err));
            }
        }
        self.mark_dirty();
    }

    async fn op_reveal(&mut self, key: String) {
        // Mobile offers reveal only on set keys; an unset key makes no call.
        if !self.env.get(&key).is_some_and(|cfg| cfg.is_set) {
            return;
        }
        self.last_call = "POST api/env/reveal".to_owned();
        let result: Result<(String, String), RestError> = if self.fixture {
            Ok((key.clone(), format!("fixture-value-{key}")))
        } else {
            match self.rest.as_ref() {
                Some(rest) => rest
                    .reveal_env_var(EnvVarRevealRequest {
                        key: key.clone(),
                        profile: None,
                    })
                    .await
                    .map(|body| (body.key, body.value)),
                None => Err(not_connected()),
            }
        };
        match result {
            Ok((revealed_key, value)) => {
                self.revealed.insert(revealed_key, value);
            }
            Err(err) => {
                self.note_auth(&err);
                self.toast = format!("Failed to reveal key: {}", describe(&err));
            }
        }
        self.mark_dirty();
    }

    async fn op_confirm_restart(&mut self) {
        // The gate: no open confirm (or a restart already running), no POST.
        if !self.restart_confirm || self.restarting {
            return;
        }
        self.restart_confirm = false;
        self.restarting = true;
        self.last_call = "POST api/gateway/restart".to_owned();
        self.mark_dirty();
        let result: Result<(), RestError> = if self.fixture {
            Ok(())
        } else {
            match self.rest.as_ref() {
                Some(rest) => rest.restart_gateway().await.map(|_| ()),
                None => Err(not_connected()),
            }
        };
        self.restarting = false;
        match result {
            Ok(()) => {
                self.keys_changed = false;
                self.toast = "Gateway restart initiated".to_owned();
            }
            Err(err) => {
                self.note_auth(&err);
                self.toast = format!("Failed to restart gateway: {}", describe(&err));
            }
        }
        self.mark_dirty();
    }

    // ── fixture (--settingssmoke: canned, no sockets, no stores) ──────────

    fn start_fixture(&mut self) {
        self.fixture = true;
        self.profiles = None;
        self.rest = None;
        self.wired_profile_id = None;
        self.env = fixture_env();
        self.revealed.clear();
        self.deleting.clear();
        self.delete_target = None;
        self.restart_confirm = false;
        self.restarting = false;
        self.add_open = false;
        self.adding = false;
        self.keys_changed = false;
        self.active_category = String::new();
        self.search_query = String::new();
        self.loading = false;
        self.error = String::new();
        self.error_auth_stale = false;
        self.toast = String::new();
        self.last_call = String::new();
        self.mark_dirty();
    }
}

fn not_connected() -> RestError {
    RestError::Connection {
        message: "not connected".into(),
    }
}

/// The toast/error suffix for a failed call. Stale tokens get the typed copy.
fn describe(err: &RestError) -> String {
    match err {
        RestError::AuthExpired { .. } => AUTH_STALE_MESSAGE.to_owned(),
        other => other.to_string(),
    }
}

// ── The canned fixture surface (deterministic, no sockets) ─────────────────

fn fixture_env() -> HashMap<String, EnvVarConfig> {
    let entry = |is_set: bool,
                 redacted: Option<&str>,
                 description: Option<&str>,
                 url: Option<&str>,
                 category: Option<&str>,
                 is_password: bool| EnvVarConfig {
        is_set,
        redacted_value: redacted.map(str::to_owned),
        description: description.map(str::to_owned),
        url: url.map(str::to_owned),
        category: category.map(str::to_owned),
        is_password,
    };
    HashMap::from([
        (
            "OPENROUTER_API_KEY".to_owned(),
            entry(
                true,
                Some("sk-or-…4f2a"),
                Some("OpenRouter API key"),
                Some("https://openrouter.ai/keys"),
                Some("LLM Providers"),
                true,
            ),
        ),
        (
            "ANTHROPIC_API_KEY".to_owned(),
            entry(
                false,
                None,
                Some("Anthropic API key"),
                None,
                Some("LLM Providers"),
                true,
            ),
        ),
        (
            "FIRECRAWL_API_KEY".to_owned(),
            entry(
                true,
                Some("fc-…9b"),
                Some("Web scraping key"),
                None,
                Some("Tool API Keys"),
                true,
            ),
        ),
        (
            "TELEGRAM_BOT_TOKEN".to_owned(),
            entry(
                true,
                Some("1234…:AA"),
                Some("Telegram bot token"),
                None,
                Some("Messaging Platforms"),
                true,
            ),
        ),
        (
            "HERMES_MAX_ITERATIONS".to_owned(),
            entry(
                true,
                Some("90"),
                Some("Agent loop cap"),
                None,
                Some("Agent Settings"),
                false,
            ),
        ),
        (
            "LEGACY_UNCATEGORIZED".to_owned(),
            entry(false, None, None, None, None, false),
        ),
    ])
}

/// Wait for a snapshot satisfying `probe` (the engine runs on its own
/// runtime; the smoke drives it from a plain thread).
fn await_snapshot(
    rx: &Arc<Mutex<mpsc::Receiver<KeysSnapshot>>>,
    what: &str,
    probe: impl Fn(&KeysSnapshot) -> bool,
) -> Result<KeysSnapshot, String> {
    let deadline = Instant::now() + Duration::from_secs(5);
    let mut last: Option<KeysSnapshot> = None;
    loop {
        {
            let guard = rx.lock().map_err(|_| "keys receiver poisoned".to_owned())?;
            while let Ok(snapshot) = guard.try_recv() {
                last = Some(snapshot);
            }
        }
        if let Some(snapshot) = last.as_ref()
            && probe(snapshot)
        {
            return Ok(snapshot.clone());
        }
        if Instant::now() >= deadline {
            return Err(format!("keys engine never reached: {what}"));
        }
        std::thread::sleep(Duration::from_millis(10));
    }
}

/// Card step 5 smoke: the pure body pins (exact REST bodies for PUT, DELETE
/// and reveal) plus one run of the fixture engine that asserts the exact
/// `last_call` path+method for set/delete/reveal/restart, the delete and
/// restart confirm gates, and the add validation. Returns an error message
/// (never a value) on the first mismatch.
pub fn smoke_check() -> Result<(), String> {
    if update_body("OPENROUTER_API_KEY", "v")
        != serde_json::json!({"key": "OPENROUTER_API_KEY", "value": "v"})
    {
        return Err("PUT api/env body is not exactly {key, value}".to_owned());
    }
    if delete_body("OPENROUTER_API_KEY") != serde_json::json!({"key": "OPENROUTER_API_KEY"}) {
        return Err("DELETE api/env body is not exactly {key}".to_owned());
    }
    if reveal_body("OPENROUTER_API_KEY") != serde_json::json!({"key": "OPENROUTER_API_KEY"}) {
        return Err("POST api/env/reveal body is not exactly {key}".to_owned());
    }

    let engine = KeysEngine::with_config(KeysEngineConfig::default());
    let rx = engine.receiver();
    engine.start_fixture();
    engine.refresh();
    let snap = await_snapshot(&rx, "fixture load", |s| s.refresh_seq >= 1 && !s.loading)?;
    let cats: Vec<&str> = snap.categories.iter().map(String::as_str).collect();
    if cats
        != [
            "LLM Providers",
            "Tool API Keys",
            "Messaging Platforms",
            "Agent Settings",
            "Other",
        ]
    {
        return Err(format!("category order wrong: {cats:?}"));
    }
    if snap.total_count != 6 || snap.rows.len() != 6 {
        return Err("fixture list must carry six env rows under All".to_owned());
    }
    if snap.rows[0].key != "ANTHROPIC_API_KEY" || snap.rows[0].group_header != "LLM Providers (2)" {
        return Err("first group header / key order wrong".to_owned());
    }
    let unset = snap.rows.iter().find(|r| r.key == "ANTHROPIC_API_KEY");
    if unset.map(|r| r.value_text.as_str()) != Some(NOT_CONFIGURED) {
        return Err("an unset key must show the Not configured copy".to_owned());
    }
    if snap.rows.iter().any(|r| r.revealed) {
        return Err("no row may start revealed".to_owned());
    }

    engine.set_search_query("scrap");
    let searched = await_snapshot(&rx, "description search", |s| s.search_query == "scrap")?;
    if searched.rows.len() != 1 || searched.rows[0].key != "FIRECRAWL_API_KEY" {
        return Err("search must match the description, not just the key".to_owned());
    }
    engine.set_search_query("");
    engine.set_active_category("Tool API Keys");
    let chip = await_snapshot(&rx, "category chip", |s| {
        s.active_category == "Tool API Keys"
    })?;
    if chip.rows.len() != 1 || !chip.rows[0].group_header.is_empty() {
        return Err("a category chip shows only its rows, without group headers".to_owned());
    }
    if chip.category_counts != snap.category_counts {
        return Err("chip counts must stay unfiltered by the chip".to_owned());
    }

    engine.reveal("FIRECRAWL_API_KEY");
    let revealed = await_snapshot(&rx, "reveal", |s| {
        s.rows
            .iter()
            .any(|r| r.key == "FIRECRAWL_API_KEY" && r.revealed)
    })?;
    if revealed.last_call != "POST api/env/reveal" {
        return Err(format!("reveal call wrong: {}", revealed.last_call));
    }
    // An unset key makes no reveal call; the restart gate op after it is
    // the ordering barrier (the engine is serial).
    engine.reveal("ANTHROPIC_API_KEY");
    engine.request_restart();
    let barrier = await_snapshot(&rx, "reveal barrier", |s| s.restart_confirm_open)?;
    if barrier.last_call != "POST api/env/reveal" {
        return Err("revealing an unset key must not call the wire".to_owned());
    }
    engine.hide("FIRECRAWL_API_KEY");
    await_snapshot(&rx, "hide", |s| s.rows.iter().all(|r| !r.revealed))?;

    // Restart gate: dismissing never POSTs; confirm without a gate is a no-op.
    engine.dismiss_restart();
    await_snapshot(&rx, "restart dismissed", |s| !s.restart_confirm_open)?;
    engine.confirm_restart();
    let still = await_snapshot(&rx, "confirm without gate", |s| !s.restarting)?;
    if still.last_call != "POST api/env/reveal" {
        return Err("confirm without an open gate must not POST".to_owned());
    }

    // Delete gate: request → dismiss leaves the wire alone; confirm DELETEs.
    engine.request_delete("FIRECRAWL_API_KEY");
    let gated = await_snapshot(&rx, "delete gate open", |s| {
        s.delete_target == "FIRECRAWL_API_KEY"
    })?;
    if gated.last_call != "POST api/env/reveal" {
        return Err("opening the delete gate must not call the wire".to_owned());
    }
    engine.dismiss_delete();
    await_snapshot(&rx, "delete gate dismissed", |s| s.delete_target.is_empty())?;
    // Confirm without an open gate is a no-op: the wire stays untouched.
    engine.confirm_delete();
    let ungated = await_snapshot(&rx, "confirm without delete gate", |s| {
        s.delete_target.is_empty()
    })?;
    if ungated.last_call != "POST api/env/reveal" || ungated.total_count != 6 {
        return Err("confirm without an open delete gate must not DELETE".to_owned());
    }
    engine.request_delete("FIRECRAWL_API_KEY");
    await_snapshot(&rx, "delete gate reopened", |s| {
        s.delete_target == "FIRECRAWL_API_KEY"
    })?;
    engine.confirm_delete();
    let deleted = await_snapshot(&rx, "delete confirmed", |s| {
        s.total_count == 5 && !s.loading && s.toast == "Key deleted successfully"
    })?;
    if deleted.last_call != "DELETE api/env" || !deleted.keys_changed {
        return Err("confirmed delete must DELETE api/env and raise the restart prompt".to_owned());
    }

    // Add: blank → validation toast, no wire; valid → PUT and close the dialog.
    engine.open_add();
    await_snapshot(&rx, "add dialog open", |s| s.add_open)?;
    engine.add_key("   ", "x");
    let blank = await_snapshot(&rx, "add validation", |s| s.toast == KEY_VALUE_REQUIRED)?;
    if blank.last_call != "DELETE api/env" {
        return Err("a blank add must not touch the wire".to_owned());
    }
    engine.add_key(" NEW_KEY ", " v ");
    let added = await_snapshot(&rx, "add landed", |s| {
        !s.add_open && s.toast == "Key added successfully" && !s.loading
    })?;
    if added.last_call != "PUT api/env" {
        return Err(format!("add must PUT api/env, saw: {}", added.last_call));
    }
    if added.total_count != 6 {
        return Err("the added key must appear in the re-listed map".to_owned());
    }

    // Restart: confirm once → POST; banner cleared; toast copy.
    engine.request_restart();
    await_snapshot(&rx, "restart gate open", |s| s.restart_confirm_open)?;
    engine.confirm_restart();
    let restarted = await_snapshot(&rx, "restart done", |s| {
        !s.restarting && s.toast == "Gateway restart initiated"
    })?;
    if restarted.last_call != "POST api/gateway/restart" || restarted.keys_changed {
        return Err(
            "confirmed restart must POST api/gateway/restart and clear the prompt".to_owned(),
        );
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cfg(is_set: bool, category: Option<&str>, description: Option<&str>) -> EnvVarConfig {
        EnvVarConfig {
            is_set,
            redacted_value: is_set.then(|| "sk-…1234".to_owned()),
            description: description.map(str::to_owned),
            url: None,
            category: category.map(str::to_owned),
            is_password: true,
        }
    }

    #[test]
    fn blank_or_absent_category_is_other() {
        assert_eq!(category_of(&cfg(true, None, None)), "Other");
        assert_eq!(category_of(&cfg(true, Some("   "), None)), "Other");
        assert_eq!(
            category_of(&cfg(true, Some("Tool API Keys"), None)),
            "Tool API Keys"
        );
    }

    #[test]
    fn known_categories_lead_then_others_sort_alphabetically() {
        let names = ["Zeta", "Other", "Agent Settings", "LLM Providers", "Alpha"];
        assert_eq!(
            ordered_categories(names.iter().copied()),
            vec!["LLM Providers", "Agent Settings", "Alpha", "Other", "Zeta"]
        );
    }

    #[test]
    fn set_and_unset_cues_follow_is_set() {
        assert_eq!(status_label(true), "Configured");
        assert_eq!(status_label(false), "Not Set");
        assert_eq!(display_value(&cfg(false, None, None), None), NOT_CONFIGURED);
        assert_eq!(display_value(&cfg(true, None, None), None), "sk-…1234");
        assert_eq!(
            display_value(
                &EnvVarConfig {
                    redacted_value: None,
                    ..cfg(true, None, None)
                },
                None
            ),
            MASKED_PLACEHOLDER
        );
        assert_eq!(
            display_value(&cfg(true, None, None), Some("the-live-value")),
            "the-live-value"
        );
    }

    #[test]
    fn search_matches_key_or_description_case_insensitively() {
        let c = cfg(true, None, Some("Web scraping key"));
        assert!(row_matches_query("FIRECRAWL_API_KEY", &c, "fire"));
        assert!(row_matches_query("FIRECRAWL_API_KEY", &c, "SCRAP"));
        assert!(row_matches_query("FIRECRAWL_API_KEY", &c, "  "));
        assert!(!row_matches_query("FIRECRAWL_API_KEY", &c, "telegram"));
    }

    #[test]
    fn projection_groups_with_headers_only_under_all() {
        let mut vars = HashMap::new();
        vars.insert("A_KEY".to_owned(), cfg(true, Some("Tool API Keys"), None));
        vars.insert("B_KEY".to_owned(), cfg(false, Some("LLM Providers"), None));
        vars.insert("C_KEY".to_owned(), cfg(true, Some("LLM Providers"), None));
        let revealed = HashMap::new();

        let all = project(&vars, &revealed, &[], "", "");
        assert_eq!(all.categories, vec!["LLM Providers", "Tool API Keys"]);
        assert_eq!(all.category_counts, vec![2, 1]);
        let keys: Vec<&str> = all.rows.iter().map(|r| r.key.as_str()).collect();
        assert_eq!(keys, vec!["B_KEY", "C_KEY", "A_KEY"]);
        assert_eq!(all.rows[0].group_header, "LLM Providers (2)");
        assert_eq!(all.rows[1].group_header, "");
        assert_eq!(all.rows[2].group_header, "Tool API Keys (1)");

        let chip = project(&vars, &revealed, &[], "LLM Providers", "");
        assert_eq!(chip.rows.len(), 2);
        assert!(chip.rows.iter().all(|r| r.group_header.is_empty()));
        assert_eq!(
            chip.category_counts,
            vec![2, 1],
            "chip counts stay unfiltered"
        );

        let searched = project(&vars, &revealed, &[], "", "a_key");
        assert_eq!(searched.rows.len(), 1);
        assert!(
            searched.rows[0].group_header.is_empty(),
            "one group: no header"
        );
    }

    #[test]
    fn projection_overlays_reveal_and_delete_state() {
        let mut vars = HashMap::new();
        vars.insert("A_KEY".to_owned(), cfg(true, None, None));
        let mut revealed = HashMap::new();
        revealed.insert("A_KEY".to_owned(), "plain-secret".to_owned());
        let view = project(&vars, &revealed, &["A_KEY".to_owned()], "", "");
        assert!(view.rows[0].revealed);
        assert!(view.rows[0].deleting);
        assert_eq!(view.rows[0].value_text, "plain-secret");
    }

    #[test]
    fn revealed_value_never_appears_in_debug_output() {
        let row = KeyRow {
            key: "A_KEY".to_owned(),
            category: "Other".to_owned(),
            description: String::new(),
            url: String::new(),
            is_set: true,
            value_text: "sk-live-SECRET".to_owned(),
            revealed: true,
            deleting: false,
            group_header: String::new(),
        };
        assert!(!format!("{row:?}").contains("sk-live-SECRET"));
    }

    #[test]
    fn wire_bodies_are_exact() {
        assert_eq!(
            update_body("K", "V"),
            serde_json::json!({"key": "K", "value": "V"})
        );
        assert_eq!(delete_body("K"), serde_json::json!({"key": "K"}));
        assert_eq!(reveal_body("K"), serde_json::json!({"key": "K"}));
    }

    #[test]
    fn fixture_surface_is_six_keys_across_five_groups() {
        let view = project(&fixture_env(), &HashMap::new(), &[], "", "");
        assert_eq!(view.total_count, 6);
        assert_eq!(view.categories.len(), 5);
        assert_eq!(view.categories.last().map(String::as_str), Some("Other"));
    }

    #[test]
    fn smoke_check_runs_green() {
        smoke_check().expect("keys smoke check");
    }

    #[test]
    fn refresh_without_a_connection_fails_with_the_connect_copy() {
        let engine = KeysEngine::with_config(KeysEngineConfig::default());
        let rx = engine.receiver();
        engine.refresh();
        let snap = await_snapshot(&rx, "refresh failure", |s| {
            s.refresh_seq == 1 || !s.error.is_empty()
        })
        .expect("snapshot");
        assert_eq!(snap.error, "Connect to a dashboard first (Connect screen).");
        assert_eq!(snap.refresh_seq, 0);
    }
}
