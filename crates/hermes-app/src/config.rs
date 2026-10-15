//! The config section engine (E3.4) — one tokio task, one inbox channel,
//! PURE REST (card lock: no change-push events exist for config/env/…).
//!
//! Port of the mobile Config screen's engine side (`ConfigViewModel.kt` +
//! `ConfigFormData.kt` — the trace lives in docs/protocol-notes.md §"E3.4
//! settings shell + config section"). Follows the `logs.rs` split exactly
//! (E1.4 precedent, itself following T8/E1.2): ALL logic lives here
//! (Qt-free); the QObject in `crate::config_bridge` only binds engine
//! snapshots to Qt properties and forwards GUI-side commands.
//!
//! Architecture delta from mobile (recorded, protocol-notes): mobile keeps
//! a SwrCache of schema/defaults per data-scope and awaits config, schema
//! and defaults concurrently with an early config-only paint. The desktop
//! engine instead runs a strictly serial inbox loop (sessions/logs
//! precedent), fetching config, then schema, then defaults in sequence on
//! every refresh, with no cross-profile cache (profile switches rebuild
//! the engine's REST client the same way logs/cron do). The rendered
//! semantics (flatten to dot-path rows, changed-keys-only PUT, uncovered
//! "Other" rows, raw roundtrip failure keeping editor content) are ported
//! field-for-field.

use std::sync::mpsc;
use std::sync::{Arc, Mutex};

use hermes_proto::rest::{
    AuthMode, ConfigSchemaResponse, ConfigUpdateRequest, RestClient, RestError, SchemaField,
    ServerEndpoint, UpdateRawConfigRequest,
};
use hermes_store::{ProfileAuthMode, ProfileStore};
use serde_json::{Map, Value};
use tokio::runtime::Runtime;
use tokio::sync::mpsc as tio_mpsc;

use crate::connect::AUTH_STALE_MESSAGE;

// ── Pure core — no Qt, no tokio, unit-tested here ────────────────────────────

/// Flatten a nested config map into dot-path → leaf-value pairs (mobile
/// `ConfigFormData.flattenConfig`): a JSON object value is walked deeper,
/// anything else (string/number/bool/null/array) is a leaf.
pub fn flatten_config(nested: &Map<String, Value>) -> Vec<(String, Value)> {
    let mut flat = Vec::new();
    fn walk(prefix: &str, map: &Map<String, Value>, out: &mut Vec<(String, Value)>) {
        for (key, value) in map {
            let dot_path = if prefix.is_empty() {
                key.clone()
            } else {
                format!("{prefix}.{key}")
            };
            match value {
                Value::Object(inner) => walk(&dot_path, inner, out),
                other => out.push((dot_path, other.clone())),
            }
        }
    }
    walk("", nested, &mut flat);
    flat
}

/// True when `dot_path` is a schema key or lives under one (mobile
/// `isCoveredBySchema`: ancestor-or-self).
pub fn is_covered_by_schema(dot_path: &str, schema_keys: &[&str]) -> bool {
    schema_keys
        .iter()
        .any(|k| dot_path == *k || dot_path.starts_with(&format!("{k}.")))
}

/// Flat dot-paths present in config but not covered by the schema, sorted
/// (mobile `collectUncoveredPaths`; the desktop "Other" tab).
pub fn collect_uncovered_paths(flat_keys: &[String], schema_keys: &[&str]) -> Vec<String> {
    let mut out: Vec<String> = flat_keys
        .iter()
        .filter(|k| !is_covered_by_schema(k, schema_keys))
        .cloned()
        .collect();
    out.sort();
    out
}

/// Build a nested JSON changeset from dot-path pending changes (mobile
/// `ConfigViewModel.buildChangeset`): the PUT body carries ONLY the
/// changed keys, converted back into their nested shape.
pub fn build_changeset(changes: &[(String, Value)]) -> Map<String, Value> {
    let mut root = Map::new();
    for (dot_path, value) in changes {
        let parts: Vec<&str> = dot_path.split('.').collect();
        let mut current = &mut root;
        for part in &parts[..parts.len().saturating_sub(1)] {
            let entry = current
                .entry((*part).to_owned())
                .or_insert_with(|| Value::Object(Map::new()));
            if !entry.is_object() {
                *entry = Value::Object(Map::new());
            }
            current = entry.as_object_mut().expect("just ensured object");
        }
        if let Some(last) = parts.last() {
            current.insert((*last).to_owned(), value.clone());
        }
    }
    root
}

/// Human label: last dot-path segment, underscores → spaces, first char
/// uppercased (mobile `ConfigRow.label`).
pub fn row_label(key: &str) -> String {
    let last = key.rsplit('.').next().unwrap_or(key).replace('_', " ");
    let mut chars = last.chars();
    match chars.next() {
        Some(c) => c.to_uppercase().collect::<String>() + chars.as_str(),
        None => String::new(),
    }
}

/// A row's category: the schema field's category (default "general"), or
/// "Other" when uncovered (mobile `ConfigRow.category`).
pub fn row_category(field: Option<&SchemaField>) -> String {
    match field {
        None => "Other".to_owned(),
        Some(f) => f.category.clone().unwrap_or_else(|| "general".to_owned()),
    }
}

/// Stable text form of a JSON value for display, search and the editor's
/// round-trip-safe raw text (mobile `jsonText`).
pub fn json_text(value: &Value) -> String {
    match value {
        Value::String(s) => s.clone(),
        Value::Null => String::new(),
        other => other.to_string(),
    }
}

/// Coerce a raw text-field edit back into a typed JSON value, guided by
/// the schema field's declared type (desktop delta — mobile's typed
/// Compose controls pick the JSON kind at the widget level; the desktop
/// single-TextField editor needs this at commit time instead, recorded in
/// protocol-notes). `boolean` parses `true`/`false` case-insensitively
/// (else unchanged as a string so a mid-edit value never crashes);
/// `number`/`integer` parses an f64/i64 the same way; anything else is a
/// plain string leaf.
pub fn coerce_input(field_type: Option<&str>, raw: &str) -> Value {
    match field_type {
        Some("boolean") => match raw.trim().to_lowercase().as_str() {
            "true" => Value::Bool(true),
            "false" => Value::Bool(false),
            _ => Value::String(raw.to_owned()),
        },
        Some("integer") => raw
            .trim()
            .parse::<i64>()
            .map(Value::from)
            .unwrap_or_else(|_| Value::String(raw.to_owned())),
        Some("number") => raw
            .trim()
            .parse::<f64>()
            .ok()
            .and_then(serde_json::Number::from_f64)
            .map(Value::Number)
            .unwrap_or_else(|| Value::String(raw.to_owned())),
        _ => Value::String(raw.to_owned()),
    }
}

/// Match a row against a search query (mobile `rowMatchesQuery`, ported
/// minus `options` — the desktop editor renders no select-list text to
/// search): key, label, description, category or the current value text.
pub fn row_matches_query(
    key: &str,
    label: &str,
    field: Option<&SchemaField>,
    value_text: &str,
    query: &str,
) -> bool {
    if query.trim().is_empty() {
        return true;
    }
    let q = query.to_lowercase();
    if key.to_lowercase().contains(&q) || label.to_lowercase().contains(&q) {
        return true;
    }
    if let Some(f) = field {
        if f.description
            .as_deref()
            .is_some_and(|d| d.to_lowercase().contains(&q))
        {
            return true;
        }
        if f.category
            .as_deref()
            .is_some_and(|c| c.to_lowercase().contains(&q))
        {
            return true;
        }
    }
    value_text.to_lowercase().contains(&q)
}

// ── Rendered rows + snapshot ────────────────────────────────────────────────

/// One rendered config row (the bridge's parallel-array source).
#[derive(Debug, Clone, PartialEq)]
pub struct ConfigRow {
    pub key: String,
    pub label: String,
    pub category: String,
    pub value_text: String,
    pub field_type: Option<String>,
    pub modified: bool,
    pub uncovered: bool,
    pub clearable: bool,
}

/// Everything the Config bridge renders, in one type.
#[derive(Debug, Clone, Default)]
pub struct ConfigSnapshot {
    /// `category_order` + a trailing "Other" when any row is uncovered.
    pub categories: Vec<String>,
    pub active_category: String,
    pub search_query: String,
    /// Rows for the active category, search-filtered, key-sorted.
    pub rows: Vec<ConfigRow>,
    pub has_pending_changes: bool,
    pub yaml_mode: bool,
    pub yaml_text: String,
    pub yaml_path: String,
    pub loading: bool,
    pub saving: bool,
    pub yaml_loading: bool,
    pub yaml_saving: bool,
    pub error: String,
    pub error_auth_stale: bool,
    pub toast: String,
    /// Completed GET `api/config` fetches (the smoke's load proof).
    pub refresh_seq: u64,
    /// The most recent write call issued (`"PUT api/config"` /
    /// `"PUT api/config/raw"`) — fixture-mode only, the smoke's exact
    /// path+method assertion (card step 4; no live sockets are wired,
    /// chatsmoke/cronsmoke discipline).
    pub last_write_call: String,
}

// ── Engine ops (bridge → engine) ────────────────────────────────────────────

#[derive(Debug)]
pub enum ConfigOp {
    /// Attach to a saved connection profile (secrets via the profile
    /// store — never through QML). Empty id = the SELECTED profile.
    Activate {
        profile_id: String,
    },
    /// Fresh load (screen visit / explicit retry).
    Refresh,
    /// One field edit — pending until Save (mobile `updateField`).
    SetField {
        key: String,
        value: Value,
    },
    /// Reset ONE field to its default (pending until Save).
    ResetField {
        key: String,
    },
    /// Clear a clearable field to blank (pending until Save).
    ClearField {
        key: String,
    },
    SetActiveCategory {
        category: String,
    },
    SetSearchQuery {
        query: String,
    },
    /// Enter/leave the raw YAML editor (entering fetches `api/config/raw`).
    ToggleYamlMode,
    SetYamlText {
        text: String,
    },
    /// PUT the changed keys only, then re-GET `api/config`.
    SaveConfig,
    /// PUT the raw YAML text, then re-GET `api/config`.
    SaveYamlConfig,
    /// Reset every field of one category to its default (pending until
    /// Save).
    ResetCategoryToDefaults {
        category: String,
    },
    /// --settingssmoke: canned fixture REST, in-memory only.
    StartFixture,
    /// --settingssmoke only: flip the fixture's raw-save outcome so the
    /// "invalid raw keeps content" leg can exercise a real failure.
    FixtureSetRawSaveFails {
        fails: bool,
    },
}

#[derive(Default)]
pub struct ConfigEngineConfig {
    pub profiles_dir: Option<std::path::PathBuf>,
}

/// GUI-thread handle: ops enqueue, snapshots pump.
pub struct ConfigEngine {
    rx: Arc<Mutex<mpsc::Receiver<ConfigSnapshot>>>,
    ops: tio_mpsc::UnboundedSender<ConfigOp>,
    _rt: Runtime,
}

impl ConfigEngine {
    pub fn with_config(cfg: ConfigEngineConfig) -> Self {
        let (snapshot_tx, rx) = mpsc::channel();
        let (ops_tx, ops_rx) = tio_mpsc::unbounded_channel();
        let rt = Runtime::new().expect("tokio runtime for the config engine");
        // Hermetic --selftest: no engine task (logs/sessions parity).
        if !std::env::args().any(|arg| arg == "--selftest") {
            let task = EngineTask {
                fixture: false,
                fixture_raw_save_fails: false,
                cfg,
                inbox: ops_rx,
                snapshot_tx,
                profiles: None,
                rest: None,
                wired_profile_id: None,
                raw_config: Map::new(),
                flat: Vec::new(),
                schema: None,
                defaults: None,
                pending: Vec::new(),
                active_category: String::new(),
                user_selected_category: false,
                search_query: String::new(),
                yaml_mode: false,
                yaml_text: String::new(),
                yaml_path: String::new(),
                loading: false,
                saving: false,
                yaml_loading: false,
                yaml_saving: false,
                error: String::new(),
                error_auth_stale: false,
                toast: String::new(),
                refresh_seq: 0,
                last_write_call: String::new(),
                dirty: true,
            };
            rt.spawn(task.run());
        }
        ConfigEngine {
            rx: Arc::new(Mutex::new(rx)),
            ops: ops_tx,
            _rt: rt,
        }
    }

    pub fn receiver(&self) -> Arc<Mutex<mpsc::Receiver<ConfigSnapshot>>> {
        self.rx.clone()
    }

    pub fn activate(&self, profile_id: &str) {
        let _ = self.ops.send(ConfigOp::Activate {
            profile_id: profile_id.to_owned(),
        });
    }

    pub fn refresh(&self) {
        let _ = self.ops.send(ConfigOp::Refresh);
    }

    pub fn set_field(&self, key: &str, value: Value) {
        let _ = self.ops.send(ConfigOp::SetField {
            key: key.to_owned(),
            value,
        });
    }

    pub fn reset_field(&self, key: &str) {
        let _ = self.ops.send(ConfigOp::ResetField {
            key: key.to_owned(),
        });
    }

    pub fn clear_field(&self, key: &str) {
        let _ = self.ops.send(ConfigOp::ClearField {
            key: key.to_owned(),
        });
    }

    pub fn set_active_category(&self, category: &str) {
        let _ = self.ops.send(ConfigOp::SetActiveCategory {
            category: category.to_owned(),
        });
    }

    pub fn set_search_query(&self, query: &str) {
        let _ = self.ops.send(ConfigOp::SetSearchQuery {
            query: query.to_owned(),
        });
    }

    pub fn toggle_yaml_mode(&self) {
        let _ = self.ops.send(ConfigOp::ToggleYamlMode);
    }

    pub fn set_yaml_text(&self, text: &str) {
        let _ = self.ops.send(ConfigOp::SetYamlText {
            text: text.to_owned(),
        });
    }

    pub fn save_config(&self) {
        let _ = self.ops.send(ConfigOp::SaveConfig);
    }

    pub fn save_yaml_config(&self) {
        let _ = self.ops.send(ConfigOp::SaveYamlConfig);
    }

    pub fn reset_category_to_defaults(&self, category: &str) {
        let _ = self.ops.send(ConfigOp::ResetCategoryToDefaults {
            category: category.to_owned(),
        });
    }

    pub fn start_fixture(&self) {
        let _ = self.ops.send(ConfigOp::StartFixture);
    }

    pub fn fixture_set_raw_save_fails(&self, fails: bool) {
        let _ = self.ops.send(ConfigOp::FixtureSetRawSaveFails { fails });
    }
}

/// The engine task; mutates loop-owned state serially through the inbox.
struct EngineTask {
    fixture: bool,
    /// --settingssmoke leg 4 ("invalid raw keeps content"): the next raw
    /// save answers an error instead of success.
    fixture_raw_save_fails: bool,
    cfg: ConfigEngineConfig,
    inbox: tio_mpsc::UnboundedReceiver<ConfigOp>,
    snapshot_tx: mpsc::Sender<ConfigSnapshot>,
    profiles: Option<ProfileStore>,
    rest: Option<RestClient>,
    wired_profile_id: Option<String>,
    /// The last-fetched nested config map (the PUT `profile` pair is kept
    /// out of this engine — no profile scoping exists on the desktop
    /// connection model; recorded delta, protocol-notes).
    raw_config: Map<String, Value>,
    /// `raw_config` flattened (dot-path, value), WITH pending edits merged
    /// on top (mobile `values` merged-view parity).
    flat: Vec<(String, Value)>,
    schema: Option<ConfigSchemaResponse>,
    defaults: Option<Map<String, Value>>,
    /// Dot-path → value pending edits (insertion order; last write for a
    /// key wins, mobile `pendingChanges` map parity).
    pending: Vec<(String, Value)>,
    active_category: String,
    /// U1567 port: an explicit user category choice is never reset by
    /// late schema hydration.
    user_selected_category: bool,
    search_query: String,
    yaml_mode: bool,
    yaml_text: String,
    yaml_path: String,
    loading: bool,
    saving: bool,
    yaml_loading: bool,
    yaml_saving: bool,
    error: String,
    error_auth_stale: bool,
    toast: String,
    refresh_seq: u64,
    last_write_call: String,
    dirty: bool,
}

impl EngineTask {
    async fn run(mut self) {
        while let Some(op) = self.inbox.recv().await {
            self.handle_op(op).await;
            self.flush();
        }
    }

    fn mark_dirty(&mut self) {
        self.dirty = true;
    }

    fn schema_keys(&self) -> Vec<&str> {
        self.schema
            .as_ref()
            .map(|s| s.fields.keys().map(String::as_str).collect())
            .unwrap_or_default()
    }

    /// Recompute `active_category` against the (possibly fresh) schema's
    /// `category_order` (mobile's `validCategory` `when` chain, ported
    /// verbatim): a user-made choice always wins; else keep the current
    /// category if it is still valid (or no categories exist yet); else
    /// the first category; else keep whatever was there.
    fn recompute_active_category(&mut self) {
        let categories: Vec<String> = self
            .schema
            .as_ref()
            .map(|s| s.category_order.clone())
            .unwrap_or_default();
        self.active_category = if (self.user_selected_category && !self.active_category.is_empty())
            || (!self.active_category.is_empty()
                && (categories.is_empty() || categories.contains(&self.active_category)))
        {
            self.active_category.clone()
        } else if let Some(first) = categories.first() {
            first.clone()
        } else {
            self.active_category.clone()
        };
    }

    /// Flatten `raw_config`, then overlay every pending edit (mobile's
    /// merged-view: `values.toMutableMap().apply { putAll(pendingChanges) }`).
    fn recompute_flat(&mut self) {
        let mut flat = flatten_config(&self.raw_config);
        for (key, value) in &self.pending {
            if let Some(slot) = flat.iter_mut().find(|(k, _)| k == key) {
                slot.1 = value.clone();
            } else {
                flat.push((key.clone(), value.clone()));
            }
        }
        self.flat = flat;
    }

    /// Build the rendered rows for the snapshot: active-category + search
    /// filtered, key-sorted (deterministic render order).
    fn build_rows(&self) -> Vec<ConfigRow> {
        let pending_keys: std::collections::HashSet<&str> =
            self.pending.iter().map(|(k, _)| k.as_str()).collect();
        let mut rows: Vec<ConfigRow> = self
            .flat
            .iter()
            .map(|(key, value)| {
                let field = self.schema.as_ref().and_then(|s| s.fields.get(key));
                let label = row_label(key);
                let value_text = json_text(value);
                ConfigRow {
                    key: key.clone(),
                    label: label.clone(),
                    category: row_category(field),
                    value_text: value_text.clone(),
                    field_type: field.map(|f| f.field_type.clone()),
                    modified: pending_keys.contains(key.as_str()),
                    uncovered: field.is_none(),
                    clearable: field.is_some_and(|f| f.clearable),
                }
            })
            .filter(|row| row.category == self.active_category)
            .filter(|row| {
                let field = self.schema.as_ref().and_then(|s| s.fields.get(&row.key));
                row_matches_query(
                    &row.key,
                    &row.label,
                    field,
                    &row.value_text,
                    &self.search_query,
                )
            })
            .collect();
        rows.sort_by(|a, b| a.key.cmp(&b.key));
        rows
    }

    fn categories(&self) -> Vec<String> {
        let mut categories = self
            .schema
            .as_ref()
            .map(|s| s.category_order.clone())
            .unwrap_or_default();
        let flat_keys: Vec<String> = self.flat.iter().map(|(k, _)| k.clone()).collect();
        let schema_keys = self.schema_keys();
        if !collect_uncovered_paths(&flat_keys, &schema_keys).is_empty()
            && !categories.iter().any(|c| c == "Other")
        {
            categories.push("Other".to_owned());
        }
        categories
    }

    fn flush(&mut self) {
        if !self.dirty {
            return;
        }
        self.dirty = false;
        let snapshot = ConfigSnapshot {
            categories: self.categories(),
            active_category: self.active_category.clone(),
            search_query: self.search_query.clone(),
            rows: self.build_rows(),
            has_pending_changes: !self.pending.is_empty(),
            yaml_mode: self.yaml_mode,
            yaml_text: self.yaml_text.clone(),
            yaml_path: self.yaml_path.clone(),
            loading: self.loading,
            saving: self.saving,
            yaml_loading: self.yaml_loading,
            yaml_saving: self.yaml_saving,
            error: self.error.clone(),
            error_auth_stale: self.error_auth_stale,
            toast: self.toast.clone(),
            refresh_seq: self.refresh_seq,
            last_write_call: self.last_write_call.clone(),
        };
        let _ = self.snapshot_tx.send(snapshot);
    }

    async fn handle_op(&mut self, op: ConfigOp) {
        match op {
            ConfigOp::Activate { profile_id } => self.op_activate(profile_id).await,
            ConfigOp::Refresh => self.op_refresh().await,
            ConfigOp::SetField { key, value } => self.apply_pending(key, value),
            ConfigOp::ResetField { key } => {
                if let Some(default) = self.defaults.as_ref().and_then(|d| d.get(&key)).cloned() {
                    self.apply_pending(key, default);
                }
            }
            ConfigOp::ClearField { key } => self.apply_pending(key, Value::String(String::new())),
            ConfigOp::SetActiveCategory { category } => {
                self.user_selected_category = true;
                self.active_category = category;
                self.mark_dirty();
            }
            ConfigOp::SetSearchQuery { query } => {
                self.search_query = query;
                self.mark_dirty();
            }
            ConfigOp::ToggleYamlMode => self.op_toggle_yaml_mode().await,
            ConfigOp::SetYamlText { text } => {
                self.yaml_text = text;
                self.mark_dirty();
            }
            ConfigOp::SaveConfig => self.op_save_config().await,
            ConfigOp::SaveYamlConfig => self.op_save_yaml_config().await,
            ConfigOp::ResetCategoryToDefaults { category } => {
                self.op_reset_category_to_defaults(category)
            }
            ConfigOp::StartFixture => self.start_fixture(),
            ConfigOp::FixtureSetRawSaveFails { fails } => {
                self.fixture_raw_save_fails = fails;
            }
        }
    }

    fn apply_pending(&mut self, key: String, value: Value) {
        if let Some(slot) = self.pending.iter_mut().find(|(k, _)| *k == key) {
            slot.1 = value;
        } else {
            self.pending.push((key, value));
        }
        self.recompute_flat();
        self.mark_dirty();
    }

    fn op_reset_category_to_defaults(&mut self, category: String) {
        let Some(schema) = self.schema.clone() else {
            return;
        };
        let Some(defaults) = self.defaults.clone() else {
            return;
        };
        let mut count = 0u32;
        for (key, field) in &schema.fields {
            let field_category = row_category(Some(field));
            if field_category != category {
                continue;
            }
            if let Some(default) = defaults.get(key) {
                self.apply_pending(key.clone(), default.clone());
                count += 1;
            }
        }
        if count > 0 {
            self.toast = format!("Reset {count} field(s) to defaults (tap Save to apply)");
            self.mark_dirty();
        }
    }

    // ── activation (logs.rs op_activate, verbatim shape) ──────────────────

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

    // ── config load/save ───────────────────────────────────────────────────

    /// Fresh load: GET config (required — success publishes immediately),
    /// then schema, then defaults (optional metadata; mobile parity minus
    /// the SwrCache — protocol-notes).
    async fn op_refresh(&mut self) {
        if self.rest.is_none() && !self.fixture {
            self.error = "Connect to a dashboard first (Connect screen).".to_owned();
            self.mark_dirty();
            return;
        }
        let had_values = !self.raw_config.is_empty();
        if !had_values {
            self.loading = true;
        }
        self.mark_dirty();

        let config_result = if self.fixture {
            Ok(fixture_config())
        } else {
            self.rest
                .as_ref()
                .expect("checked above")
                .get_config(None)
                .await
        };
        match config_result {
            Ok(map) => {
                self.raw_config = map;
                self.recompute_flat();
                self.error = String::new();
                self.error_auth_stale = false;
            }
            Err(RestError::AuthExpired { .. }) => {
                self.error = AUTH_STALE_MESSAGE.to_owned();
                self.error_auth_stale = true;
                self.loading = false;
                self.refresh_seq += 1;
                self.mark_dirty();
                return;
            }
            Err(err) => {
                self.error = if had_values {
                    format!("Failed to refresh config: {err}")
                } else {
                    format!("Failed to load config: {err}")
                };
                self.loading = false;
                self.refresh_seq += 1;
                self.mark_dirty();
                return;
            }
        }

        if self.schema.is_none() {
            let schema_result = if self.fixture {
                Ok(fixture_schema())
            } else {
                self.rest
                    .as_ref()
                    .expect("checked above")
                    .get_config_schema()
                    .await
            };
            if let Ok(schema) = schema_result {
                self.schema = Some(schema);
            }
        }
        if self.defaults.is_none() {
            let defaults_result = if self.fixture {
                Ok(fixture_defaults())
            } else {
                self.rest
                    .as_ref()
                    .expect("checked above")
                    .get_config_defaults()
                    .await
            };
            if let Ok(defaults) = defaults_result {
                self.defaults = Some(defaults);
            }
        }
        self.recompute_active_category();
        self.recompute_flat();
        self.loading = false;
        self.refresh_seq += 1;
        self.mark_dirty();
    }

    async fn op_toggle_yaml_mode(&mut self) {
        if self.yaml_mode {
            self.yaml_mode = false;
            self.yaml_text = String::new();
            self.mark_dirty();
            return;
        }
        self.yaml_mode = true;
        self.yaml_loading = true;
        self.mark_dirty();
        let result = if self.fixture {
            Ok(fixture_raw_config())
        } else if let Some(rest) = self.rest.as_ref() {
            rest.get_raw_config().await
        } else {
            self.error = "Connect to a dashboard first (Connect screen).".to_owned();
            self.yaml_loading = false;
            self.mark_dirty();
            return;
        };
        match result {
            Ok(raw) => {
                self.yaml_text = raw.yaml.unwrap_or_default();
                if let Some(path) = raw.path {
                    self.yaml_path = path;
                }
            }
            Err(err) => {
                self.toast = format!("Failed to load YAML: {err}");
            }
        }
        self.yaml_loading = false;
        self.mark_dirty();
    }

    async fn op_save_config(&mut self) {
        if self.pending.is_empty() {
            return;
        }
        self.saving = true;
        self.mark_dirty();
        let changeset = build_changeset(&self.pending);
        let request = ConfigUpdateRequest {
            config: changeset,
            profile: None,
        };
        let result = if self.fixture {
            self.last_write_call = "PUT api/config".to_owned();
            Ok(())
        } else if let Some(rest) = self.rest.as_ref() {
            self.last_write_call = "PUT api/config".to_owned();
            rest.update_config(request).await
        } else {
            Err(RestError::Connection {
                message: "not connected".into(),
            })
        };
        match result {
            Ok(()) => {
                self.pending.clear();
                self.toast = "Configuration saved successfully".to_owned();
                // Re-GET to reconcile with the server's authoritative state
                // (mobile parity); a failed re-fetch keeps the just-saved
                // local view (recorded delta — mobile also keeps `it.values`
                // on a null result).
                let refetch = if self.fixture {
                    Ok(self.raw_config.clone())
                } else {
                    self.rest
                        .as_ref()
                        .expect("checked above")
                        .get_config(None)
                        .await
                };
                if let Ok(map) = refetch {
                    self.raw_config = map;
                }
                self.recompute_flat();
            }
            Err(err) => {
                self.toast = format!("Failed to save: {err}");
            }
        }
        self.saving = false;
        self.mark_dirty();
    }

    async fn op_save_yaml_config(&mut self) {
        self.yaml_saving = true;
        self.mark_dirty();
        let request = UpdateRawConfigRequest {
            yaml_text: self.yaml_text.clone(),
            profile: None,
        };
        let result: Result<(), RestError> = if self.fixture {
            self.last_write_call = "PUT api/config/raw".to_owned();
            if self.fixture_raw_save_fails {
                Err(RestError::Http {
                    code: 422,
                    message: "invalid yaml".into(),
                })
            } else {
                Ok(())
            }
        } else if let Some(rest) = self.rest.as_ref() {
            self.last_write_call = "PUT api/config/raw".to_owned();
            rest.update_raw_config(request).await
        } else {
            Err(RestError::Connection {
                message: "not connected".into(),
            })
        };
        match result {
            Ok(()) => {
                // A validation failure MUST keep the editor content (card
                // step 3, mobile parity has no such case — a 2xx is
                // success on this endpoint — but the desktop still needs
                // the failure arm below for a real backend rejection).
                self.toast = "YAML configuration saved".to_owned();
                let refetch = if self.fixture {
                    Ok(self.raw_config.clone())
                } else {
                    self.rest
                        .as_ref()
                        .expect("checked above")
                        .get_config(None)
                        .await
                };
                if let Ok(map) = refetch {
                    self.raw_config = map;
                    self.recompute_flat();
                }
            }
            Err(err) => {
                // Editor content is left EXACTLY as the user typed it
                // (card step 3's "invalid raw keeps content" requirement).
                self.toast = format!("Failed to save YAML: {err}");
            }
        }
        self.yaml_saving = false;
        self.mark_dirty();
    }

    // ── fixture (--settingssmoke: canned, no sockets, no stores) ──────────

    fn start_fixture(&mut self) {
        self.fixture = true;
        self.profiles = None;
        self.rest = None;
        self.wired_profile_id = None;
        self.raw_config = Map::new();
        self.flat = Vec::new();
        self.schema = None;
        self.defaults = None;
        self.pending = Vec::new();
        self.active_category = String::new();
        self.user_selected_category = false;
        self.search_query = String::new();
        self.yaml_mode = false;
        self.yaml_text = String::new();
        self.yaml_path = String::new();
        self.error = String::new();
        self.error_auth_stale = false;
        self.toast = String::new();
        self.mark_dirty();
    }
}

// ── The canned fixture surface (deterministic, no sockets) ─────────────────

fn fixture_config() -> Map<String, Value> {
    serde_json::from_value(serde_json::json!({
        "model": {"name": "claude-sonnet-5", "temperature": 0.7},
        "automation": {"cron_enabled": true},
        "legacy_unschema_key": "kept-as-is"
    }))
    .expect("fixture config")
}

fn fixture_schema() -> ConfigSchemaResponse {
    serde_json::from_value(serde_json::json!({
        "fields": {
            "model.name": {"type": "string", "category": "models", "searchable": true,
                           "options": ["claude-sonnet-5", "gpt-5"]},
            "model.temperature": {"type": "number", "category": "models", "clearable": true},
            "automation.cron_enabled": {"type": "boolean", "category": "automation"}
        },
        "category_order": ["models", "automation"]
    }))
    .expect("fixture schema")
}

fn fixture_defaults() -> Map<String, Value> {
    serde_json::from_value(serde_json::json!({
        "model.name": "claude-sonnet-5",
        "model.temperature": 1.0,
        "automation.cron_enabled": false
    }))
    .expect("fixture defaults")
}

fn fixture_raw_config() -> hermes_proto::rest::RawConfigResponse {
    hermes_proto::rest::RawConfigResponse {
        path: Some("/home/fixture/.hermes/config.yaml".to_owned()),
        yaml: Some("model:\n  name: claude-sonnet-5\n  temperature: 0.7\n".to_owned()),
    }
}

/// `settings_smoke.rs`'s config-section check (card step 4's registry row):
/// deterministic, Qt-free, no tokio — exercises flatten → changed-keys-only
/// diff → rebuilt nested shape, and the "Other" tab's uncovered-path
/// collection, all against the SAME canned fixture surface the QML
/// `--settingssmoke` leg fixtures.
pub fn smoke_check() -> Result<(), String> {
    let config = fixture_config();
    let schema = fixture_schema();
    let flat = flatten_config(&config);
    let flat_keys: Vec<String> = flat.iter().map(|(k, _)| k.clone()).collect();
    let schema_keys: Vec<&str> = schema.fields.keys().map(String::as_str).collect();
    let uncovered = collect_uncovered_paths(&flat_keys, &schema_keys);
    if uncovered != vec!["legacy_unschema_key".to_owned()] {
        return Err(format!("unexpected uncovered paths: {uncovered:?}"));
    }
    let changes = vec![("model.temperature".to_owned(), serde_json::json!(0.9))];
    let changeset = build_changeset(&changes);
    let expected: Value = serde_json::json!({"model": {"temperature": 0.9}});
    if Value::Object(changeset.clone()) != expected {
        return Err(format!(
            "changed-keys-only diff mismatch: {changeset:?} != {expected:?}"
        ));
    }
    if changeset.get("automation").is_some() {
        return Err("changeset leaked an untouched key".to_owned());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    fn wait_snapshot(
        rx: &Arc<Mutex<mpsc::Receiver<ConfigSnapshot>>>,
        probe: impl Fn(&ConfigSnapshot) -> bool,
        limit_ms: u64,
    ) -> ConfigSnapshot {
        let deadline = std::time::Instant::now() + Duration::from_millis(limit_ms);
        let mut last = None;
        loop {
            let got = {
                let guard = rx.lock().expect("config receiver poisoned");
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
                "config snapshot condition not met within {limit_ms}ms\n last: {last:?}"
            );
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    // ── pure core ──────────────────────────────────────────────────────

    #[test]
    fn flatten_walks_nested_objects_only() {
        let nested: Map<String, Value> = serde_json::from_value(serde_json::json!({
            "model": {"name": "gpt", "temperature": 0.5},
            "flag": true,
            "list": [1, 2, 3]
        }))
        .unwrap();
        let mut flat = flatten_config(&nested);
        flat.sort_by(|a, b| a.0.cmp(&b.0));
        assert_eq!(
            flat,
            vec![
                ("flag".to_owned(), Value::Bool(true)),
                ("list".to_owned(), serde_json::json!([1, 2, 3])),
                ("model.name".to_owned(), Value::String("gpt".into())),
                ("model.temperature".to_owned(), serde_json::json!(0.5)),
            ]
        );
    }

    #[test]
    fn coverage_is_ancestor_or_self() {
        let keys = ["model.name", "automation.cron_enabled"];
        assert!(is_covered_by_schema("model.name", &keys));
        assert!(!is_covered_by_schema("model", &keys), "not a match itself");
        assert!(!is_covered_by_schema("modelx.name", &keys));
        let uncovered = collect_uncovered_paths(
            &[
                "model.name".to_owned(),
                "legacy.weird".to_owned(),
                "automation.cron_enabled".to_owned(),
            ],
            &keys,
        );
        assert_eq!(uncovered, vec!["legacy.weird".to_owned()]);
    }

    #[test]
    fn changeset_rebuilds_nested_shape_from_dot_paths() {
        let changes = vec![
            ("model.name".to_owned(), Value::String("gpt-5".into())),
            ("model.temperature".to_owned(), serde_json::json!(0.2)),
            ("flag".to_owned(), Value::Bool(false)),
        ];
        let changeset = build_changeset(&changes);
        assert_eq!(
            Value::Object(changeset),
            serde_json::json!({"model": {"name": "gpt-5", "temperature": 0.2}, "flag": false})
        );
    }

    #[test]
    fn changeset_is_the_changed_keys_only() {
        // Only one field touched — the PUT body carries ONLY that key,
        // never the rest of the config (acceptance criterion).
        let changes = vec![("automation.cron_enabled".to_owned(), Value::Bool(true))];
        let changeset = build_changeset(&changes);
        assert_eq!(
            Value::Object(changeset),
            serde_json::json!({"automation": {"cron_enabled": true}})
        );
    }

    #[test]
    fn row_label_strips_the_path_and_underscores() {
        assert_eq!(row_label("model.temperature"), "Temperature");
        assert_eq!(row_label("automation.cron_enabled"), "Cron enabled");
        assert_eq!(row_label("flag"), "Flag");
    }

    #[test]
    fn row_category_defaults_general_or_other() {
        let field = SchemaField {
            field_type: "string".into(),
            category: Some("models".into()),
            ..Default::default()
        };
        assert_eq!(row_category(Some(&field)), "models");
        let no_category = SchemaField {
            field_type: "string".into(),
            ..Default::default()
        };
        assert_eq!(row_category(Some(&no_category)), "general");
        assert_eq!(row_category(None), "Other");
    }

    #[test]
    fn coerce_input_follows_the_schema_type() {
        assert_eq!(coerce_input(Some("boolean"), "true"), Value::Bool(true));
        assert_eq!(coerce_input(Some("boolean"), "FALSE"), Value::Bool(false));
        assert_eq!(
            coerce_input(Some("boolean"), "maybe"),
            Value::String("maybe".into())
        );
        assert_eq!(coerce_input(Some("integer"), "42"), serde_json::json!(42));
        assert_eq!(
            coerce_input(Some("integer"), "oops"),
            Value::String("oops".into())
        );
        assert_eq!(coerce_input(Some("number"), "1.5"), serde_json::json!(1.5));
        assert_eq!(coerce_input(None, "hello"), Value::String("hello".into()));
    }

    #[test]
    fn row_matches_query_covers_key_label_description_category_value() {
        let field = SchemaField {
            field_type: "string".into(),
            description: Some("Which model answers turns".into()),
            category: Some("models".into()),
            ..Default::default()
        };
        assert!(row_matches_query(
            "model.name",
            "Name",
            Some(&field),
            "claude-sonnet-5",
            ""
        ));
        assert!(row_matches_query(
            "model.name",
            "Name",
            Some(&field),
            "claude-sonnet-5",
            "sonnet"
        ));
        assert!(row_matches_query(
            "model.name",
            "Name",
            Some(&field),
            "claude-sonnet-5",
            "answers turns"
        ));
        assert!(!row_matches_query(
            "model.name",
            "Name",
            Some(&field),
            "claude-sonnet-5",
            "zzz"
        ));
    }

    // ── engine (plain #[test] — the engine owns its runtime) ────────────

    #[test]
    fn fixture_loads_schema_backed_rows_and_the_other_tab() {
        let engine = ConfigEngine::with_config(ConfigEngineConfig::default());
        let rx = engine.receiver();
        engine.start_fixture();
        engine.refresh();
        let snap = wait_snapshot(&rx, |s| s.refresh_seq >= 1 && !s.loading, 5_000);
        assert_eq!(snap.error, "");
        assert_eq!(
            snap.categories,
            vec![
                "models".to_owned(),
                "automation".to_owned(),
                "Other".to_owned()
            ]
        );
        assert_eq!(snap.active_category, "models");
        let keys: Vec<&str> = snap.rows.iter().map(|r| r.key.as_str()).collect();
        assert_eq!(keys, vec!["model.name", "model.temperature"]);
        assert_eq!(snap.rows[0].value_text, "claude-sonnet-5");
        assert!(!snap.rows[0].modified);
    }

    #[test]
    fn fixture_other_tab_shows_uncovered_paths() {
        let engine = ConfigEngine::with_config(ConfigEngineConfig::default());
        let rx = engine.receiver();
        engine.start_fixture();
        engine.refresh();
        wait_snapshot(&rx, |s| s.refresh_seq >= 1, 5_000);
        engine.set_active_category("Other");
        let snap = wait_snapshot(&rx, |s| s.active_category == "Other", 2_000);
        let keys: Vec<&str> = snap.rows.iter().map(|r| r.key.as_str()).collect();
        assert_eq!(keys, vec!["legacy_unschema_key"]);
        assert!(snap.rows[0].uncovered);
    }

    #[test]
    fn edit_save_sends_only_the_changed_key_and_clears_pending() {
        let engine = ConfigEngine::with_config(ConfigEngineConfig::default());
        let rx = engine.receiver();
        engine.start_fixture();
        engine.refresh();
        wait_snapshot(&rx, |s| s.refresh_seq >= 1, 5_000);
        engine.set_field("model.name", Value::String("gpt-5".into()));
        let snap = wait_snapshot(&rx, |s| s.has_pending_changes, 2_000);
        assert!(
            snap.rows
                .iter()
                .find(|r| r.key == "model.name")
                .unwrap()
                .modified
        );
        engine.save_config();
        let snap = wait_snapshot(
            &rx,
            |s| s.last_write_call == "PUT api/config" && !s.has_pending_changes,
            2_000,
        );
        assert_eq!(snap.toast, "Configuration saved successfully");
        assert!(!snap.saving);
    }

    #[test]
    fn raw_roundtrip_loads_and_saves() {
        let engine = ConfigEngine::with_config(ConfigEngineConfig::default());
        let rx = engine.receiver();
        engine.start_fixture();
        engine.refresh();
        wait_snapshot(&rx, |s| s.refresh_seq >= 1, 5_000);
        engine.toggle_yaml_mode();
        let snap = wait_snapshot(&rx, |s| s.yaml_mode && !s.yaml_loading, 2_000);
        assert!(snap.yaml_text.contains("claude-sonnet-5"));
        assert_eq!(snap.yaml_path, "/home/fixture/.hermes/config.yaml");
        engine.set_yaml_text("model:\n  name: edited\n");
        wait_snapshot(&rx, |s| s.yaml_text.contains("edited"), 2_000);
        engine.save_yaml_config();
        let snap = wait_snapshot(
            &rx,
            |s| s.last_write_call == "PUT api/config/raw" && !s.yaml_saving,
            2_000,
        );
        assert_eq!(snap.toast, "YAML configuration saved");
    }

    #[test]
    fn invalid_raw_save_keeps_the_editor_content() {
        let engine = ConfigEngine::with_config(ConfigEngineConfig::default());
        let rx = engine.receiver();
        engine.start_fixture();
        engine.refresh();
        wait_snapshot(&rx, |s| s.refresh_seq >= 1, 5_000);
        engine.toggle_yaml_mode();
        wait_snapshot(&rx, |s| s.yaml_mode && !s.yaml_loading, 2_000);
        engine.fixture_set_raw_save_fails(true);
        engine.set_yaml_text("not: [valid");
        wait_snapshot(&rx, |s| s.yaml_text == "not: [valid", 2_000);
        engine.save_yaml_config();
        let snap = wait_snapshot(&rx, |s| !s.yaml_saving && !s.toast.is_empty(), 2_000);
        assert!(
            snap.toast.starts_with("Failed to save YAML"),
            "{}",
            snap.toast
        );
        assert_eq!(
            snap.yaml_text, "not: [valid",
            "the editor content must survive a failed save"
        );
    }

    #[test]
    fn refresh_without_a_connection_fails_with_the_connect_copy() {
        let engine = ConfigEngine::with_config(ConfigEngineConfig::default());
        let rx = engine.receiver();
        engine.refresh();
        let snap = wait_snapshot(&rx, |s| !s.error.is_empty(), 2_000);
        assert_eq!(snap.error, "Connect to a dashboard first (Connect screen).");
        assert!(snap.rows.is_empty());
    }
}
