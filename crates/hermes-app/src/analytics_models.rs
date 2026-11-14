//! E4.4 per-model usage table — the pure model (Qt-free, unit-tested here).
//!
//! Owns: the source choice (`GET api/analytics/models`, falling back to the
//! `/usage` `by_model` breakdown when the models list is missing or empty —
//! mobile `AnalyticsScreen.kt` `ModelRow` / `ModelEntryRow`), the row metrics (the
//! E4.2 functions in [`crate::analytics`] are reused, never re-derived), the
//! sort, and the typed table view the bridge merges into `viewJson`.
//!
//! Rules (card t_90384a24):
//! - A fallback row shows the fields `by_model` carries (tokens, estimated
//!   cost, sessions, API calls) and marks the rest "—" (provider, cache,
//!   reasoning, actual cost, avg tokens per session, last used). Metrics
//!   derivable from those fields are computed with the E4.2 functions.
//! - A `/models` row carries the server's `avg_tokens_per_session`; the
//!   fallback has no such field, so its average is "—".
//! - Every ratio with a zero or negative denominator is "—".
//! - Sort: `None` values always sort last, in both directions. Ties break on
//!   model name ascending, then provider ascending — never reversed.
//! - Sort state (column + direction) is owned by the bridge; this module only
//!   applies it.

use std::cmp::Ordering;

use hermes_proto::rest::{AnalyticsModelEntry, ModelsAnalyticsModelEntry, ModelsAnalyticsResponse};
use serde::Serialize;
use serde_json::json;

use crate::analytics::{
    AnalyticsSnapshot, Section, cache_hit_share, cost_per_api_call, cost_per_mtok_in,
    cost_per_mtok_out, cost_per_session, display_or_dash, last_used_copy,
};

/// Shown above the table when the table is the `/usage` fallback.
pub const FALLBACK_NOTICE: &str = "Per-model detail is unavailable, so this table shows the usage \
     breakdown. Provider, cache, reasoning, actual cost, average and last-used are not in that \
     response and show —.";

// ── Columns and sort ─────────────────────────────────────────────────────────

/// The table's columns, in display order. The ids are the wire keys the QML
/// looks labels up by; [`COLUMNS`] fixes the cell order of every row.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Column {
    Model,
    Provider,
    InputTokens,
    OutputTokens,
    CacheRead,
    Reasoning,
    EstimatedCost,
    ActualCost,
    Sessions,
    ApiCalls,
    AvgTokensPerSession,
    LastUsed,
    CostPerMtokIn,
    CostPerMtokOut,
    CostPerSession,
    CostPerApiCall,
    CacheHitShare,
}

/// Every column, in display (and cell) order.
pub const COLUMNS: [Column; 17] = [
    Column::Model,
    Column::Provider,
    Column::InputTokens,
    Column::OutputTokens,
    Column::CacheRead,
    Column::Reasoning,
    Column::EstimatedCost,
    Column::ActualCost,
    Column::Sessions,
    Column::ApiCalls,
    Column::AvgTokensPerSession,
    Column::LastUsed,
    Column::CostPerMtokIn,
    Column::CostPerMtokOut,
    Column::CostPerSession,
    Column::CostPerApiCall,
    Column::CacheHitShare,
];

impl Column {
    /// Wire id (`"estimated_cost"`, …).
    pub fn id(self) -> &'static str {
        match self {
            Column::Model => "model",
            Column::Provider => "provider",
            Column::InputTokens => "input_tokens",
            Column::OutputTokens => "output_tokens",
            Column::CacheRead => "cache_read",
            Column::Reasoning => "reasoning",
            Column::EstimatedCost => "estimated_cost",
            Column::ActualCost => "actual_cost",
            Column::Sessions => "sessions",
            Column::ApiCalls => "api_calls",
            Column::AvgTokensPerSession => "avg_tokens_per_session",
            Column::LastUsed => "last_used",
            Column::CostPerMtokIn => "cost_per_mtok_in",
            Column::CostPerMtokOut => "cost_per_mtok_out",
            Column::CostPerSession => "cost_per_session",
            Column::CostPerApiCall => "cost_per_api_call",
            Column::CacheHitShare => "cache_hit_share",
        }
    }

    /// Text columns sort A→Z by default; numeric columns sort largest first.
    pub fn is_text(self) -> bool {
        matches!(self, Column::Model | Column::Provider)
    }

    /// Position in [`COLUMNS`].
    pub fn index(self) -> usize {
        COLUMNS
            .iter()
            .position(|c| *c == self)
            .expect("every column is listed in COLUMNS")
    }

    /// The column at a QML header index; out of range is `None`.
    pub fn from_index(index: i32) -> Option<Column> {
        usize::try_from(index)
            .ok()
            .and_then(|i| COLUMNS.get(i).copied())
    }
}

/// The table's sort: one column and a direction.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ModelSort {
    pub column: Column,
    pub desc: bool,
}

impl Default for ModelSort {
    /// Estimated cost, largest first — the spend view the screen opens on.
    fn default() -> Self {
        Self {
            column: Column::EstimatedCost,
            desc: true,
        }
    }
}

impl ModelSort {
    /// A header click: the active column flips direction; any other column
    /// takes its default direction.
    pub fn choose(self, column: Column) -> Self {
        if column == self.column {
            self.flip()
        } else {
            Self {
                column,
                desc: !column.is_text(),
            }
        }
    }

    /// The next column in display order (wraps), with its default direction.
    pub fn cycle_next(self) -> Self {
        let next = COLUMNS[(self.column.index() + 1) % COLUMNS.len()];
        self.choose(next)
    }

    /// Reverse the direction of the active column.
    pub fn flip(self) -> Self {
        Self {
            desc: !self.desc,
            ..self
        }
    }
}

// ── Rows ─────────────────────────────────────────────────────────────────────

/// Why a last-used cell reads what it reads.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum LastUsed {
    /// The source does not carry it (usage fallback): "—".
    Unknown,
    /// The server sent `null`: "never".
    Never,
    /// Epoch seconds.
    At(f64),
}

/// One table row. Fields the fallback source lacks are `None` and render "—".
#[derive(Debug, Clone, PartialEq)]
pub struct ModelRow {
    pub model: String,
    pub provider: Option<String>,
    pub input_tokens: i64,
    pub output_tokens: i64,
    pub cache_read_tokens: Option<i64>,
    pub reasoning_tokens: Option<i64>,
    pub estimated_cost: f64,
    pub actual_cost: Option<f64>,
    pub sessions: i64,
    pub api_calls: i64,
    pub avg_tokens_per_session: Option<f64>,
    pub last_used: LastUsed,
}

/// A server average is shown only when there is a session to average over.
fn avg_or_none(avg: f64, sessions: i64) -> Option<f64> {
    (sessions > 0 && avg.is_finite() && avg >= 0.0).then_some(avg)
}

/// A row from `GET api/analytics/models` (every field present).
pub fn row_from_models(entry: &ModelsAnalyticsModelEntry) -> ModelRow {
    ModelRow {
        model: entry.model.clone(),
        provider: Some(entry.provider.clone()),
        input_tokens: entry.input_tokens,
        output_tokens: entry.output_tokens,
        cache_read_tokens: Some(entry.cache_read_tokens),
        reasoning_tokens: Some(entry.reasoning_tokens),
        estimated_cost: entry.estimated_cost,
        actual_cost: Some(entry.actual_cost),
        sessions: entry.sessions,
        api_calls: entry.api_calls,
        avg_tokens_per_session: avg_or_none(entry.avg_tokens_per_session, entry.sessions),
        last_used: entry.last_used_at.map_or(LastUsed::Never, LastUsed::At),
    }
}

/// A row from the `/usage` `by_model` fallback: only the fields it carries.
pub fn row_from_usage(entry: &AnalyticsModelEntry) -> ModelRow {
    ModelRow {
        model: entry.model.clone(),
        provider: None,
        input_tokens: entry.input_tokens,
        output_tokens: entry.output_tokens,
        cache_read_tokens: None,
        reasoning_tokens: None,
        estimated_cost: entry.estimated_cost,
        actual_cost: None,
        sessions: entry.sessions,
        api_calls: entry.api_calls,
        avg_tokens_per_session: None,
        last_used: LastUsed::Unknown,
    }
}

/// The E4.2 normalised metrics for one row; `None` = "—".
#[derive(Debug, Clone, Copy, PartialEq)]
struct Metrics {
    cost_in: Option<f64>,
    cost_out: Option<f64>,
    cost_session: Option<f64>,
    cost_call: Option<f64>,
    /// A ratio in 0..=1.
    cache_share: Option<f64>,
}

fn finite(value: f64) -> Option<f64> {
    value.is_finite().then_some(value)
}

fn metrics(row: &ModelRow) -> Metrics {
    let cost = finite(row.estimated_cost);
    Metrics {
        cost_in: cost.and_then(|c| cost_per_mtok_in(c, row.input_tokens)),
        cost_out: cost.and_then(|c| cost_per_mtok_out(c, row.output_tokens)),
        cost_session: cost.and_then(|c| cost_per_session(c, row.sessions)),
        cost_call: cost.and_then(|c| cost_per_api_call(c, row.api_calls)),
        cache_share: row
            .cache_read_tokens
            .and_then(|cache| cache_hit_share(cache, row.input_tokens)),
    }
}

/// The row's display cells, in [`COLUMNS`] order. Every value is copy; the
/// em dash marks absent data and guarded metrics.
pub fn cells(row: &ModelRow) -> Vec<String> {
    let dash = || "—".to_owned();
    let m = metrics(row);
    let opt_int = |v: Option<i64>| v.map_or_else(dash, |n| n.to_string());
    let last_used = match row.last_used {
        LastUsed::Unknown => dash(),
        LastUsed::Never => last_used_copy(None),
        LastUsed::At(ts) => last_used_copy(Some(ts)),
    };
    vec![
        row.model.clone(),
        row.provider.clone().unwrap_or_else(dash),
        row.input_tokens.to_string(),
        row.output_tokens.to_string(),
        opt_int(row.cache_read_tokens),
        opt_int(row.reasoning_tokens),
        display_or_dash(finite(row.estimated_cost), 4),
        display_or_dash(row.actual_cost.and_then(finite), 4),
        row.sessions.to_string(),
        row.api_calls.to_string(),
        display_or_dash(row.avg_tokens_per_session, 0),
        last_used,
        display_or_dash(m.cost_in, 2),
        display_or_dash(m.cost_out, 2),
        display_or_dash(m.cost_session, 4),
        display_or_dash(m.cost_call, 4),
        m.cache_share.map_or_else(dash, |s| {
            format!("{}%", display_or_dash(Some(s * 100.0), 1))
        }),
    ]
}

// ── Sort ─────────────────────────────────────────────────────────────────────

/// The numeric sort key of a column; `None` sorts last.
fn numeric_key(row: &ModelRow, column: Column) -> Option<f64> {
    match column {
        Column::InputTokens => Some(row.input_tokens as f64),
        Column::OutputTokens => Some(row.output_tokens as f64),
        Column::CacheRead => row.cache_read_tokens.map(|v| v as f64),
        Column::Reasoning => row.reasoning_tokens.map(|v| v as f64),
        Column::EstimatedCost => finite(row.estimated_cost),
        Column::ActualCost => row.actual_cost.and_then(finite),
        Column::Sessions => Some(row.sessions as f64),
        Column::ApiCalls => Some(row.api_calls as f64),
        Column::AvgTokensPerSession => row.avg_tokens_per_session,
        Column::LastUsed => match row.last_used {
            LastUsed::At(ts) => Some(ts),
            LastUsed::Never | LastUsed::Unknown => None,
        },
        Column::CostPerMtokIn => metrics(row).cost_in,
        Column::CostPerMtokOut => metrics(row).cost_out,
        Column::CostPerSession => metrics(row).cost_session,
        Column::CostPerApiCall => metrics(row).cost_call,
        Column::CacheHitShare => metrics(row).cache_share,
        Column::Model | Column::Provider => None,
    }
}

/// Compare two rows under `sort`. Presence is decided first (a missing value
/// is last in either direction); then the column; then model, then provider,
/// both ascending.
pub fn compare(a: &ModelRow, b: &ModelRow, sort: ModelSort) -> Ordering {
    let dir = |o: Ordering| if sort.desc { o.reverse() } else { o };
    let primary = match sort.column {
        Column::Model => dir(a.model.cmp(&b.model)),
        Column::Provider => match (&a.provider, &b.provider) {
            (Some(x), Some(y)) => dir(x.cmp(y)),
            (Some(_), None) => Ordering::Less,
            (None, Some(_)) => Ordering::Greater,
            (None, None) => Ordering::Equal,
        },
        column => match (numeric_key(a, column), numeric_key(b, column)) {
            (Some(x), Some(y)) => dir(x.partial_cmp(&y).unwrap_or(Ordering::Equal)),
            (Some(_), None) => Ordering::Less,
            (None, Some(_)) => Ordering::Greater,
            (None, None) => Ordering::Equal,
        },
    };
    primary
        .then_with(|| a.model.cmp(&b.model))
        .then_with(|| a.provider.cmp(&b.provider))
}

/// Sort the rows in place (stable; the comparator is total).
pub fn sort_rows(rows: &mut [ModelRow], sort: ModelSort) {
    rows.sort_by(|a, b| compare(a, b, sort));
}

// ── Source selection ─────────────────────────────────────────────────────────

/// Where the rows came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Source {
    Models,
    UsageFallback,
    /// Nothing to show yet (or nothing at all).
    None,
}

/// What the table body shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum State {
    Loading,
    Error,
    Empty,
    Ready,
}

/// The chosen rows plus the copy that explains them.
#[derive(Debug, Clone, PartialEq)]
pub struct Selection {
    pub source: Source,
    pub state: State,
    pub rows: Vec<ModelRow>,
    /// A models-lane failure message (set even when the fallback is shown).
    pub error: String,
    /// The fallback explanation; empty unless the fallback is the source.
    pub notice: String,
}

fn section_error<T>(section: &Section<T>) -> String {
    match section {
        Section::Error { message, .. } => message.clone(),
        _ => String::new(),
    }
}

fn finish(source: Source, rows: Vec<ModelRow>, error: String, notice: String) -> Selection {
    let state = if rows.is_empty() {
        State::Empty
    } else {
        State::Ready
    };
    Selection {
        source,
        state,
        rows,
        error,
        notice,
    }
}

fn failed(error: String) -> Selection {
    Selection {
        source: Source::None,
        state: State::Error,
        rows: Vec::new(),
        error,
        notice: String::new(),
    }
}

/// Choose the rows for a snapshot.
///
/// Mobile parity (`ui/analytics/AnalyticsScreen.kt:208-219`): a non-empty
/// `/models` list is the table; when that list is missing or empty, a non-empty
/// `/usage` `by_model` list is the table instead.
///
/// 1. `/models` rows → the models source.
/// 2. `/usage` `by_model` rows → the fallback, with its notice (and the
///    `/models` failure copy, if the call failed).
/// 3. `/models` answered with an empty list → empty.
/// 4. An activation failure with nothing cached → error.
/// 5. `/models` still loading → loading.
/// 6. `/usage` answered with nothing usable → empty (a `/models` failure
///    stays visible as the error copy).
/// 7. `/models` failed and `/usage` is not pending → error (the models copy).
/// 8. `/usage` failed → error (its copy). Otherwise loading.
pub fn select(snapshot: &AnalyticsSnapshot) -> Selection {
    let entry = &snapshot.entry;
    let models_error = section_error(&entry.models);
    let model_rows: Option<Vec<ModelRow>> = entry
        .models
        .data()
        .map(|models| models.models.iter().map(row_from_models).collect());
    if let Some(rows) = model_rows.as_ref().filter(|rows| !rows.is_empty()) {
        return finish(Source::Models, rows.clone(), models_error, String::new());
    }
    if let Some(usage) = entry.usage.data().filter(|u| !u.by_model.is_empty()) {
        let rows = usage.by_model.iter().map(row_from_usage).collect();
        return finish(
            Source::UsageFallback,
            rows,
            models_error,
            FALLBACK_NOTICE.to_owned(),
        );
    }
    if let Some(rows) = model_rows {
        return finish(Source::Models, rows, models_error, String::new());
    }
    if !snapshot.activation_error.is_empty() {
        return failed(snapshot.activation_error.clone());
    }
    if entry.models.is_loading() {
        return pending();
    }
    if entry.usage.data().is_some() {
        return finish(Source::None, Vec::new(), models_error, String::new());
    }
    if !models_error.is_empty() && !entry.usage.is_loading() {
        return failed(models_error);
    }
    let usage_error = section_error(&entry.usage);
    if !usage_error.is_empty() {
        return failed(usage_error);
    }
    pending()
}

fn pending() -> Selection {
    Selection {
        source: Source::None,
        state: State::Loading,
        rows: Vec::new(),
        error: String::new(),
        notice: String::new(),
    }
}

// ── View ─────────────────────────────────────────────────────────────────────

/// The table as the screen renders it. `rows[i]` holds the cells in
/// `columns` order; the QML never formats or sorts.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ModelsTableView {
    /// `"loading"` | `"error"` | `"empty"` | `"ready"`.
    pub state: &'static str,
    /// `"models"` | `"usage_fallback"` | `"none"`.
    pub source: &'static str,
    pub error: String,
    pub notice: String,
    pub columns: Vec<&'static str>,
    pub sort_column: &'static str,
    pub sort_desc: bool,
    pub rows: Vec<Vec<String>>,
}

fn state_id(state: State) -> &'static str {
    match state {
        State::Loading => "loading",
        State::Error => "error",
        State::Empty => "empty",
        State::Ready => "ready",
    }
}

fn source_id(source: Source) -> &'static str {
    match source {
        Source::Models => "models",
        Source::UsageFallback => "usage_fallback",
        Source::None => "none",
    }
}

/// The table view for one snapshot under one sort.
pub fn table_view(snapshot: &AnalyticsSnapshot, sort: ModelSort) -> ModelsTableView {
    let mut selection = select(snapshot);
    sort_rows(&mut selection.rows, sort);
    ModelsTableView {
        state: state_id(selection.state),
        source: source_id(selection.source),
        error: selection.error,
        notice: selection.notice,
        columns: COLUMNS.iter().map(|c| c.id()).collect(),
        sort_column: sort.column.id(),
        sort_desc: sort.desc,
        rows: selection.rows.iter().map(cells).collect(),
    }
}

/// The table view as the JSON value the bridge merges under `models`.
pub fn table_json(snapshot: &AnalyticsSnapshot, sort: ModelSort) -> serde_json::Value {
    serde_json::to_value(table_view(snapshot, sort)).unwrap_or(serde_json::Value::Null)
}

// ── Fixture (analyticssmoke only) ────────────────────────────────────────────

/// Canned `/models` payload for `--analyticssmoke`: three rows that exercise
/// the ordering (distinct cost, a tie on provider), a null last-used, and a
/// zero-denominator row whose derived metrics must read "—". Example values.
pub fn fixture_models() -> ModelsAnalyticsResponse {
    serde_json::from_value(json!({
        "models": [
            {"model": "model-alpha", "provider": "prov-one",
             "input_tokens": 120000, "output_tokens": 30000,
             "cache_read_tokens": 80000, "reasoning_tokens": 5000,
             "estimated_cost": 0.5, "actual_cost": 0.4,
             "sessions": 2, "api_calls": 6, "tool_calls": 4,
             "last_used_at": 1792000000.5, "avg_tokens_per_session": 75000.0},
            {"model": "model-beta", "provider": "prov-two",
             "input_tokens": 60000, "output_tokens": 10000,
             "cache_read_tokens": 20000, "reasoning_tokens": 0,
             "estimated_cost": 0.25, "actual_cost": 0.25,
             "sessions": 1, "api_calls": 3, "tool_calls": 2,
             "last_used_at": null, "avg_tokens_per_session": 70000.0},
            {"model": "model-zero", "provider": "prov-one",
             "input_tokens": 0, "output_tokens": 0,
             "cache_read_tokens": 0, "reasoning_tokens": 0,
             "estimated_cost": 0.0, "actual_cost": 0.0,
             "sessions": 0, "api_calls": 0, "tool_calls": 0,
             "last_used_at": null, "avg_tokens_per_session": 0.0}
        ],
        "totals": {
            "distinct_models": 3, "total_input": 180000, "total_output": 40000,
            "total_cache_read": 100000, "total_reasoning": 5000,
            "total_estimated_cost": 0.75, "total_actual_cost": 0.65,
            "total_sessions": 3, "total_api_calls": 9
        },
        "period_days": 30
    }))
    .expect("fixture models decode")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::analytics::{WindowEntry, fixture_snapshot};
    use hermes_proto::rest::AnalyticsResponse;

    fn row(model: &str, provider: Option<&str>, est: f64, sessions: i64) -> ModelRow {
        ModelRow {
            model: model.to_owned(),
            provider: provider.map(str::to_owned),
            input_tokens: 1000,
            output_tokens: 100,
            cache_read_tokens: Some(0),
            reasoning_tokens: Some(0),
            estimated_cost: est,
            actual_cost: None,
            sessions,
            api_calls: 1,
            avg_tokens_per_session: None,
            last_used: LastUsed::Unknown,
        }
    }

    fn names(rows: &[ModelRow]) -> Vec<&str> {
        rows.iter().map(|r| r.model.as_str()).collect()
    }

    fn models_snapshot(section: Section<ModelsAnalyticsResponse>) -> AnalyticsSnapshot {
        AnalyticsSnapshot {
            days: 30,
            entry: WindowEntry {
                models: section,
                usage: Section::Empty,
            },
            ..AnalyticsSnapshot::default()
        }
    }

    fn usage_with_by_model(names: &[&str]) -> AnalyticsResponse {
        let by_model = names
            .iter()
            .map(|n| AnalyticsModelEntry {
                model: (*n).to_owned(),
                input_tokens: 1000,
                output_tokens: 500,
                estimated_cost: 0.1,
                sessions: 1,
                api_calls: 2,
            })
            .collect();
        AnalyticsResponse {
            by_model,
            ..AnalyticsResponse::default()
        }
    }

    // ── columns and sort state ───────────────────────────────────────────

    #[test]
    fn column_ids_are_unique_and_indexed_in_order() {
        let mut ids: Vec<&str> = COLUMNS.iter().map(|c| c.id()).collect();
        ids.sort_unstable();
        ids.dedup();
        assert_eq!(ids.len(), COLUMNS.len(), "no duplicate wire ids");
        for (i, column) in COLUMNS.iter().enumerate() {
            assert_eq!(column.index(), i);
            assert_eq!(Column::from_index(i as i32), Some(*column));
        }
        assert_eq!(Column::from_index(-1), None);
        assert_eq!(Column::from_index(COLUMNS.len() as i32), None);
    }

    #[test]
    fn header_click_flips_same_column_and_defaults_new_ones() {
        let sort = ModelSort::default();
        assert_eq!(sort.column, Column::EstimatedCost);
        assert!(sort.desc, "spend view opens largest first");
        assert!(
            !sort.choose(Column::EstimatedCost).desc,
            "same column flips"
        );
        let text = sort.choose(Column::Model);
        assert_eq!(
            text,
            ModelSort {
                column: Column::Model,
                desc: false
            }
        );
        let numeric = text.choose(Column::Sessions);
        assert_eq!(
            numeric,
            ModelSort {
                column: Column::Sessions,
                desc: true
            }
        );
    }

    #[test]
    fn keyboard_cycle_wraps_through_every_column() {
        let mut sort = ModelSort::default();
        let start = sort.column.index();
        for _ in 0..COLUMNS.len() {
            sort = sort.cycle_next();
        }
        assert_eq!(sort.column.index(), start, "cycle wraps to the start");
        assert_eq!(sort.flip().desc, !sort.desc);
    }

    // ── source selection ─────────────────────────────────────────────────

    #[test]
    fn models_data_is_the_source() {
        let snap = models_snapshot(Section::Ready(fixture_models()));
        let sel = select(&snap);
        assert_eq!(sel.source, Source::Models);
        assert_eq!(sel.state, State::Ready);
        assert_eq!(sel.rows.len(), 3);
        assert!(sel.error.is_empty() && sel.notice.is_empty());
    }

    #[test]
    fn failed_models_fall_back_to_by_model_with_a_notice() {
        let snap = AnalyticsSnapshot {
            days: 30,
            entry: WindowEntry {
                models: Section::Error {
                    message: "Failed to load analytics: down".into(),
                    cached: None,
                },
                usage: Section::Ready(usage_with_by_model(&["m-a", "m-b"])),
            },
            ..AnalyticsSnapshot::default()
        };
        let sel = select(&snap);
        assert_eq!(sel.source, Source::UsageFallback);
        assert_eq!(sel.state, State::Ready);
        assert_eq!(names(&sel.rows), ["m-a", "m-b"]);
        assert_eq!(sel.error, "Failed to load analytics: down");
        assert_eq!(sel.notice, FALLBACK_NOTICE);
    }

    #[test]
    fn empty_models_list_falls_back_to_by_model_like_mobile() {
        let snap = AnalyticsSnapshot {
            days: 30,
            entry: WindowEntry {
                models: Section::Empty,
                usage: Section::Ready(usage_with_by_model(&["m-a"])),
            },
            ..AnalyticsSnapshot::default()
        };
        let sel = select(&snap);
        assert_eq!(sel.source, Source::UsageFallback);
        assert_eq!(sel.state, State::Ready);
        assert!(sel.error.is_empty(), "an empty list is not a failure");
        assert_eq!(sel.notice, FALLBACK_NOTICE);
    }

    #[test]
    fn models_loading_without_cache_waits() {
        let snap = models_snapshot(Section::Loading { cached: None });
        let sel = select(&snap);
        assert_eq!(sel.state, State::Loading);
        assert_eq!(sel.source, Source::None);
    }

    #[test]
    fn failed_models_wait_while_usage_is_pending() {
        let snap = AnalyticsSnapshot {
            days: 30,
            entry: WindowEntry {
                models: Section::Error {
                    message: "boom".into(),
                    cached: None,
                },
                usage: Section::Loading { cached: None },
            },
            ..AnalyticsSnapshot::default()
        };
        assert_eq!(select(&snap).state, State::Loading);
    }

    #[test]
    fn failed_models_and_failed_usage_show_an_error() {
        let snap = AnalyticsSnapshot {
            days: 30,
            entry: WindowEntry {
                models: Section::Error {
                    message: "models boom".into(),
                    cached: None,
                },
                usage: Section::Error {
                    message: "usage boom".into(),
                    cached: None,
                },
            },
            ..AnalyticsSnapshot::default()
        };
        let sel = select(&snap);
        assert_eq!(sel.state, State::Error);
        assert_eq!(sel.error, "models boom");
    }

    #[test]
    fn activation_error_with_nothing_cached_is_an_error() {
        let snap = AnalyticsSnapshot {
            days: 30,
            activation_error: "Connect to a dashboard first".into(),
            ..AnalyticsSnapshot::default()
        };
        let sel = select(&snap);
        assert_eq!(sel.state, State::Error);
        assert_eq!(sel.error, "Connect to a dashboard first");
    }

    #[test]
    fn nothing_fetched_is_loading_and_empty_data_is_empty() {
        assert_eq!(select(&AnalyticsSnapshot::default()).state, State::Loading);
        let empty = models_snapshot(Section::Ready(ModelsAnalyticsResponse::default()));
        assert_eq!(select(&empty).state, State::Empty);
    }

    #[test]
    fn stale_models_stay_visible_while_refreshing() {
        let snap = models_snapshot(Section::Loading {
            cached: Some(fixture_models()),
        });
        let sel = select(&snap);
        assert_eq!(sel.source, Source::Models);
        assert_eq!(sel.state, State::Ready);
    }

    // ── fallback row shape ───────────────────────────────────────────────

    #[test]
    fn fallback_row_marks_missing_fields_and_derives_only_what_it_can() {
        let r = row_from_usage(&AnalyticsModelEntry {
            model: "m".into(),
            input_tokens: 500_000,
            output_tokens: 250_000,
            estimated_cost: 2.0,
            sessions: 4,
            api_calls: 8,
        });
        let c = cells(&r);
        assert_eq!(c.len(), COLUMNS.len());
        assert_eq!(c[Column::Provider.index()], "—");
        assert_eq!(c[Column::CacheRead.index()], "—");
        assert_eq!(c[Column::Reasoning.index()], "—");
        assert_eq!(c[Column::ActualCost.index()], "—");
        assert_eq!(c[Column::AvgTokensPerSession.index()], "—");
        assert_eq!(c[Column::LastUsed.index()], "—");
        assert_eq!(c[Column::CacheHitShare.index()], "—");
        assert_eq!(c[Column::CostPerMtokIn.index()], "4.00");
        assert_eq!(c[Column::CostPerMtokOut.index()], "8.00");
        assert_eq!(c[Column::CostPerSession.index()], "0.5000");
        assert_eq!(c[Column::CostPerApiCall.index()], "0.2500");
    }

    // ── cells and zero denominators ──────────────────────────────────────

    #[test]
    fn models_row_formats_every_column() {
        let rows = select(&models_snapshot(Section::Ready(fixture_models()))).rows;
        let alpha = cells(&rows[0]);
        assert_eq!(alpha[Column::Model.index()], "model-alpha");
        assert_eq!(alpha[Column::Provider.index()], "prov-one");
        assert_eq!(alpha[Column::InputTokens.index()], "120000");
        assert_eq!(alpha[Column::CacheRead.index()], "80000");
        assert_eq!(alpha[Column::EstimatedCost.index()], "0.5000");
        assert_eq!(alpha[Column::ActualCost.index()], "0.4000");
        assert_eq!(alpha[Column::AvgTokensPerSession.index()], "75000");
        assert_eq!(
            alpha[Column::LastUsed.index()],
            crate::local_time::format_local_minute(1_792_000_000)
        );
        assert_eq!(alpha[Column::CostPerMtokIn.index()], "4.17");
        assert_eq!(alpha[Column::CostPerMtokOut.index()], "16.67");
        // cache share = 80000 / (120000 + 80000) = 40.0%
        assert_eq!(alpha[Column::CacheHitShare.index()], "40.0%");
    }

    #[test]
    fn zero_denominators_render_dashes_not_zeros() {
        let rows = select(&models_snapshot(Section::Ready(fixture_models()))).rows;
        let zero = cells(&rows[2]);
        assert_eq!(zero[Column::Model.index()], "model-zero");
        assert_eq!(
            zero[Column::EstimatedCost.index()],
            "0.0000",
            "a real zero cost"
        );
        assert_eq!(zero[Column::LastUsed.index()], "never");
        for column in [
            Column::CostPerMtokIn,
            Column::CostPerMtokOut,
            Column::CostPerSession,
            Column::CostPerApiCall,
            Column::CacheHitShare,
            Column::AvgTokensPerSession,
        ] {
            assert_eq!(
                zero[column.index()],
                "—",
                "{column:?} has a zero denominator"
            );
        }
    }

    // ── sort ─────────────────────────────────────────────────────────────

    #[test]
    fn default_sort_is_estimated_cost_descending() {
        let mut rows = select(&models_snapshot(Section::Ready(fixture_models()))).rows;
        sort_rows(&mut rows, ModelSort::default());
        assert_eq!(names(&rows), ["model-alpha", "model-beta", "model-zero"]);
    }

    #[test]
    fn ties_break_on_model_name_even_when_descending() {
        let mut rows = vec![
            row("zeta", Some("p"), 1.0, 1),
            row("alpha", Some("p"), 1.0, 1),
            row("mid", Some("p"), 2.0, 1),
        ];
        let desc = ModelSort {
            column: Column::EstimatedCost,
            desc: true,
        };
        sort_rows(&mut rows, desc);
        assert_eq!(names(&rows), ["mid", "alpha", "zeta"]);
        let asc = ModelSort {
            column: Column::EstimatedCost,
            desc: false,
        };
        sort_rows(&mut rows, asc);
        assert_eq!(names(&rows), ["alpha", "zeta", "mid"]);
    }

    #[test]
    fn provider_ties_break_on_model_name() {
        let mut rows = vec![
            row("beta", Some("p1"), 1.0, 1),
            row("alpha", Some("p2"), 1.0, 1),
            row("gamma", Some("p1"), 1.0, 1),
        ];
        sort_rows(
            &mut rows,
            ModelSort {
                column: Column::Provider,
                desc: false,
            },
        );
        assert_eq!(names(&rows), ["beta", "gamma", "alpha"]);
        sort_rows(
            &mut rows,
            ModelSort {
                column: Column::Provider,
                desc: true,
            },
        );
        assert_eq!(names(&rows), ["alpha", "beta", "gamma"]);
    }

    #[test]
    fn missing_values_sort_last_in_both_directions() {
        // Fallback rows have no provider; `last_used` Unknown/Never are absent.
        let mut rows = vec![
            ModelRow {
                provider: None,
                ..row("a-missing", None, 1.0, 1)
            },
            row("b-present", Some("p"), 1.0, 1),
        ];
        for desc in [false, true] {
            sort_rows(
                &mut rows,
                ModelSort {
                    column: Column::Provider,
                    desc,
                },
            );
            assert_eq!(names(&rows), ["b-present", "a-missing"], "desc={desc}");
        }
        let mut dated = vec![
            row("never", Some("p"), 1.0, 1),
            ModelRow {
                last_used: LastUsed::At(10.0),
                ..row("dated", Some("p"), 1.0, 1)
            },
        ];
        for desc in [false, true] {
            sort_rows(
                &mut dated,
                ModelSort {
                    column: Column::LastUsed,
                    desc,
                },
            );
            assert_eq!(names(&dated), ["dated", "never"], "desc={desc}");
        }
    }

    #[test]
    fn sorting_by_a_derived_column_uses_the_same_metric() {
        // cost per session: alpha 0.5/2 = 0.25, beta 0.25/1 = 0.25, zero None.
        let mut rows = select(&models_snapshot(Section::Ready(fixture_models()))).rows;
        sort_rows(
            &mut rows,
            ModelSort {
                column: Column::CostPerSession,
                desc: true,
            },
        );
        assert_eq!(names(&rows), ["model-alpha", "model-beta", "model-zero"]);
    }

    #[test]
    fn table_view_carries_state_sort_and_cell_rows() {
        let view = table_view(
            &models_snapshot(Section::Ready(fixture_models())),
            ModelSort::default(),
        );
        assert_eq!(view.state, "ready");
        assert_eq!(view.source, "models");
        assert_eq!(view.sort_column, "estimated_cost");
        assert!(view.sort_desc);
        assert_eq!(view.columns.len(), COLUMNS.len());
        assert!(view.rows.iter().all(|r| r.len() == COLUMNS.len()));
        assert_eq!(view.rows[0][0], "model-alpha");
    }

    #[test]
    fn table_view_for_an_empty_window_is_empty_not_ready() {
        let view = table_view(&fixture_snapshot(30), ModelSort::default());
        // fixture_snapshot has no /models section and an empty by_model list:
        // nothing to show from either source, and no fallback to announce.
        assert_eq!(view.state, "empty");
        assert_eq!(view.source, "none");
        assert!(view.notice.is_empty());
        assert!(view.rows.is_empty());
    }

    /// Live check (card t_90384a24): the engine's own `/models` fetch feeding
    /// the table. Ignored by default. Run it on the host network:
    /// `container/run.sh hostnet env LIVE_ANALYTICS_URL=http://127.0.0.1:PORT
    /// LIVE_ANALYTICS_TOKEN=... cargo test -p hermes-app live_models_table
    /// -- --ignored --nocapture`. Prints one `LIVE_TABLE` JSON line; the
    /// token is never printed.
    #[test]
    #[ignore = "live: needs LIVE_ANALYTICS_URL and LIVE_ANALYTICS_TOKEN"]
    fn live_models_table() {
        use crate::analytics::WindowEntry;
        use hermes_proto::rest::{AuthMode, RestClient, ServerEndpoint};

        let (Some(url), Some(token)) = (
            std::env::var_os("LIVE_ANALYTICS_URL"),
            std::env::var_os("LIVE_ANALYTICS_TOKEN"),
        ) else {
            eprintln!("SKIPPED: set LIVE_ANALYTICS_URL and LIVE_ANALYTICS_TOKEN");
            return;
        };
        let url = url.into_string().expect("URL is UTF-8");
        let token = token.into_string().expect("token is UTF-8");
        let endpoint = ServerEndpoint::parse(&url).expect("URL parses");
        let rest = RestClient::builder(endpoint)
            .auth_mode(AuthMode::Token { token })
            .build()
            .expect("REST client builds");
        let runtime = tokio::runtime::Runtime::new().expect("runtime");
        let models = runtime
            .block_on(rest.get_analytics_models(30, None))
            .expect("models fetch");
        let snapshot = AnalyticsSnapshot {
            days: 30,
            entry: WindowEntry {
                models: Section::Ready(models),
                usage: Section::Empty,
            },
            ..AnalyticsSnapshot::default()
        };
        let table = table_view(&snapshot, ModelSort::default());
        println!(
            "LIVE_TABLE {}",
            serde_json::to_string(&table).expect("table serialises")
        );
        assert_eq!(table.source, "models");
    }
}
