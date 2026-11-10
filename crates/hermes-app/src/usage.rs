//! Card E4.6 — per-session token meter: the Qt-free snapshot merge + the
//! display formatting the chat header strip renders.
//!
//! Fed by `session.usage` (request on session open / turn end, and the
//! mid-turn push). The typed payload lives in hermes-proto
//! ([`SessionUsageResult`], every member `Option`); this module owns the two
//! desktop rules on top of it:
//!
//! - [`UsageSnapshot::merge_with`] — port of mobile
//!   `UsageSnapshotResponse.mergeWith`: an incremental snapshot must not erase
//!   a value the backend omitted, so each field keeps the LAST non-null value.
//!   An explicit JSON `null` is treated exactly like an omitted key (serde
//!   decodes both to `None`; mobile's `num()`/`string()` readers return null
//!   for both as well). The struct literal below names every field without a
//!   `..` tail, so a field added to the proto breaks the build here instead of
//!   silently dropping out of the merge.
//! - [`meter_rows`] — label/value pairs for the meter. Missing values render as
//!   "—" (never a fabricated zero, the same reason the proto keeps `Option`).
//!   Cost shows the backend's `cost_usd`, plus a per-1M-token row built from
//!   the E4.2 normalisation helpers ([`cost_per_mtok_in`] /
//!   [`cost_per_mtok_out`]). A side with no token denominator shows "—".

use hermes_proto::params::SessionUsageResult;

use crate::analytics::{cost_per_mtok_in, cost_per_mtok_out, display_or_dash};

/// Placeholder for a meter value the backend has not reported.
pub const MISSING: &str = "—";

/// One cumulative `session.usage` snapshot (the desktop view of the typed
/// result). Merge semantics live in [`UsageSnapshot::merge_with`].
#[derive(Debug, Clone, Default, PartialEq)]
pub struct UsageSnapshot(pub SessionUsageResult);

impl UsageSnapshot {
    /// Merge an incoming snapshot over the previous one: every field the
    /// incoming snapshot omits keeps the previous value (mobile `mergeWith`).
    /// With no previous snapshot the incoming one is returned as-is.
    pub fn merge_with(self, previous: Option<&UsageSnapshot>) -> UsageSnapshot {
        let Some(prev) = previous.map(|p| &p.0) else {
            return self;
        };
        let new = self.0;
        UsageSnapshot(SessionUsageResult {
            model: new.model.or_else(|| prev.model.clone()),
            input: new.input.or(prev.input),
            output: new.output.or(prev.output),
            reasoning: new.reasoning.or(prev.reasoning),
            prompt: new.prompt.or(prev.prompt),
            completion: new.completion.or(prev.completion),
            total: new.total.or(prev.total),
            calls: new.calls.or(prev.calls),
            compressions: new.compressions.or(prev.compressions),
            context_used: new.context_used.or(prev.context_used),
            context_max: new.context_max.or(prev.context_max),
            context_percent: new.context_percent.or(prev.context_percent),
            context_source: new.context_source.or_else(|| prev.context_source.clone()),
            context_estimated: new.context_estimated.or(prev.context_estimated),
            cache_hit_pct: new.cache_hit_pct.or(prev.cache_hit_pct),
            cache_read: new.cache_read.or(prev.cache_read),
            cache_write: new.cache_write.or(prev.cache_write),
            avg_latency_s: new.avg_latency_s.or(prev.avg_latency_s),
            avg_tps: new.avg_tps.or(prev.avg_tps),
            active_subagents: new.active_subagents.or(prev.active_subagents),
            dev_credits_spent_micros: new
                .dev_credits_spent_micros
                .or(prev.dev_credits_spent_micros),
            cost_usd: new.cost_usd.or(prev.cost_usd),
            cost_status: new.cost_status.or_else(|| prev.cost_status.clone()),
            credits_lines: new.credits_lines.or_else(|| prev.credits_lines.clone()),
            credits_usage_window: new.credits_usage_window.or(prev.credits_usage_window),
            plan_gauge: new.plan_gauge.or_else(|| prev.plan_gauge.clone()),
        })
    }
}

/// What the chat header strip shows. `rows` is empty until the first
/// successful `session.usage` (the usage gate); `unavailable` is the
/// meter-local failure flag — it never touches the transcript or the shared
/// RPC error banner.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct UsageMeter {
    pub rows: Vec<(String, String)>,
    pub unavailable: bool,
}

/// Build the meter from the engine's usage state.
pub fn meter(snapshot: Option<&UsageSnapshot>, unavailable: bool) -> UsageMeter {
    UsageMeter {
        rows: snapshot.map(meter_rows).unwrap_or_default(),
        unavailable,
    }
}

/// The meter for a session whose model label is known: the Model row shows
/// the session label (mobile `currentSessionModel`), which follows live usage
/// and a `/model reset` echo. Without a snapshot there are no rows to label.
pub fn meter_for_session(
    snapshot: Option<&UsageSnapshot>,
    unavailable: bool,
    session_model: Option<&str>,
) -> UsageMeter {
    let mut meter = meter(snapshot, unavailable);
    if let Some(model) = session_model
        && let Some(row) = meter.rows.iter_mut().find(|(label, _)| label == "Model")
    {
        row.1 = model.to_owned();
    }
    meter
}

/// Label/value rows in display order. Empty for no snapshot.
pub fn meter_rows(snapshot: &UsageSnapshot) -> Vec<(String, String)> {
    let s = &snapshot.0;
    let row = |label: &str, value: String| (label.to_owned(), value);
    vec![
        row(
            "Model",
            s.model.clone().unwrap_or_else(|| MISSING.to_owned()),
        ),
        row("In", opt_count(s.input)),
        row("Out", opt_count(s.output)),
        row("Reasoning", opt_count(s.reasoning)),
        row("Calls", opt_count(s.calls)),
        row(
            "Compressed",
            s.compressions
                .map_or_else(|| MISSING.to_owned(), |n| format!("×{n}")),
        ),
        row("Context", context_value(s)),
        row(
            "Cache hit",
            s.cache_hit_pct
                .map_or_else(|| MISSING.to_owned(), |p| format!("{p}%")),
        ),
        row(
            "Latency",
            s.avg_latency_s
                .map_or_else(|| MISSING.to_owned(), |v| format!("{v:.2} s")),
        ),
        row(
            "Speed",
            s.avg_tps
                .map_or_else(|| MISSING.to_owned(), |v| format!("{v:.1} tok/s")),
        ),
        row("Est. cost", cost_value(s)),
        row("Cost/1M", cost_per_mtok_value(s)),
    ]
}

fn opt_count(value: Option<i64>) -> String {
    value.map_or_else(|| MISSING.to_owned(), grouped)
}

/// `used / max · pct%` from whatever the backend reported; "—" when none.
fn context_value(s: &SessionUsageResult) -> String {
    let mut parts = Vec::new();
    match (s.context_used, s.context_max) {
        (Some(used), Some(max)) => parts.push(format!("{} / {}", compact(used), compact(max))),
        (Some(used), None) => parts.push(compact(used)),
        (None, Some(max)) => parts.push(format!("? / {}", compact(max))),
        (None, None) => {}
    }
    if let Some(pct) = s.context_percent {
        parts.push(format!("{pct}%"));
    }
    if parts.is_empty() {
        MISSING.to_owned()
    } else {
        parts.join(" · ")
    }
}

/// `$0.0123` with the backend's cost status appended when it reports one.
fn cost_value(s: &SessionUsageResult) -> String {
    let amount = s
        .cost_usd
        .map_or_else(|| MISSING.to_owned(), |usd| format!("${usd:.4}"));
    match s.cost_status.as_deref().map(str::trim) {
        Some(status) if !status.is_empty() => format!("{amount} ({status})"),
        _ => amount,
    }
}

/// `in $1.00 · out $184.18`: E4.2 cost per 1M tokens for each side whose
/// token count is a usable denominator; "—" for a missing side or cost.
fn cost_per_mtok_value(s: &SessionUsageResult) -> String {
    let Some(cost) = s.cost_usd else {
        return MISSING.to_owned();
    };
    let side = |per_mtok: Option<f64>| {
        per_mtok.map_or_else(
            || MISSING.to_owned(),
            |v| format!("${}", display_or_dash(Some(v), 2)),
        )
    };
    let input = s.input.and_then(|t| cost_per_mtok_in(cost, t));
    let output = s.output.and_then(|t| cost_per_mtok_out(cost, t));
    if input.is_none() && output.is_none() {
        return MISSING.to_owned();
    }
    format!("in {} · out {}", side(input), side(output))
}

/// Thousands-grouped integer: `12345` → `12,345`.
pub fn grouped(n: i64) -> String {
    let digits = n.unsigned_abs().to_string();
    let mut out = String::new();
    for (i, ch) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(ch);
    }
    if n < 0 { format!("-{out}") } else { out }
}

/// Compact token count for the context ratio: `950`, `12.3k`, `200k`, `1.5M`.
pub fn compact(n: i64) -> String {
    let abs = n.unsigned_abs();
    let (scaled, suffix) = if abs >= 1_000_000 {
        (abs as f64 / 1_000_000.0, "M")
    } else if abs >= 1_000 {
        (abs as f64 / 1_000.0, "k")
    } else {
        return n.to_string();
    };
    let text = format!("{scaled:.1}");
    let text = text.strip_suffix(".0").unwrap_or(&text);
    if n < 0 {
        format!("-{text}{suffix}")
    } else {
        format!("{text}{suffix}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn snap(v: serde_json::Value) -> UsageSnapshot {
        UsageSnapshot(serde_json::from_value(v).expect("usage decode"))
    }

    #[test]
    fn omitted_fields_keep_the_previous_value() {
        let prev = snap(json!({"model": "m1", "input": 100, "output": 20, "cost_usd": 0.5}));
        let next = snap(json!({"input": 150}));
        let merged = next.merge_with(Some(&prev));
        assert_eq!(merged.0.input, Some(150), "incoming value wins");
        assert_eq!(merged.0.model.as_deref(), Some("m1"), "omitted model kept");
        assert_eq!(merged.0.output, Some(20), "omitted output kept");
        assert_eq!(merged.0.cost_usd, Some(0.5), "omitted cost kept");
    }

    #[test]
    fn explicit_null_is_treated_as_omitted() {
        let prev = snap(json!({"output": 20, "context_source": "live"}));
        let next = snap(json!({"output": null, "context_source": null}));
        let merged = next.merge_with(Some(&prev));
        assert_eq!(merged.0.output, Some(20));
        assert_eq!(merged.0.context_source.as_deref(), Some("live"));
    }

    #[test]
    fn zero_is_a_real_value_and_overrides() {
        let prev = snap(json!({"calls": 7}));
        let merged = snap(json!({"calls": 0})).merge_with(Some(&prev));
        assert_eq!(merged.0.calls, Some(0), "a reported zero is not 'omitted'");
    }

    #[test]
    fn no_previous_snapshot_returns_incoming_unchanged() {
        let next = snap(json!({"input": 3}));
        assert_eq!(next.clone().merge_with(None), next);
    }

    #[test]
    fn merge_covers_every_field_across_two_pushes() {
        let full = snap(json!({
            "model": "m", "input": 1, "output": 2, "reasoning": 3, "prompt": 4,
            "completion": 5, "total": 6, "calls": 7, "compressions": 8,
            "context_used": 9, "context_max": 10, "context_percent": 11,
            "context_source": "s", "context_estimated": true, "cache_hit_pct": 12,
            "cache_read": 13, "cache_write": 14, "avg_latency_s": 1.5, "avg_tps": 2.5,
            "active_subagents": 15, "dev_credits_spent_micros": 16, "cost_usd": 0.25,
            "cost_status": "estimated", "credits_lines": ["a"]
        }));
        let empty = snap(json!({}));
        assert_eq!(
            empty.merge_with(Some(&full)).0,
            full.0,
            "empty push keeps all 24 fields"
        );
    }

    #[test]
    fn rows_show_dash_for_missing_and_format_present_values() {
        let s = snap(json!({
            "model": "gpt-x", "input": 12345, "output": 67, "calls": 3,
            "compressions": 2, "context_used": 12300, "context_max": 200000,
            "context_percent": 6, "cache_hit_pct": 40, "avg_latency_s": 1.234,
            "avg_tps": 41.25, "cost_usd": 0.01234, "cost_status": "estimated"
        }));
        let rows = meter_rows(&s);
        let get = |label: &str| {
            rows.iter()
                .find(|(l, _)| l == label)
                .map(|(_, v)| v.clone())
                .expect("row present")
        };
        assert_eq!(get("Model"), "gpt-x");
        assert_eq!(get("In"), "12,345");
        assert_eq!(get("Out"), "67");
        assert_eq!(get("Reasoning"), MISSING);
        assert_eq!(get("Compressed"), "×2");
        assert_eq!(get("Context"), "12.3k / 200k · 6%");
        assert_eq!(get("Cache hit"), "40%");
        assert_eq!(get("Latency"), "1.23 s");
        assert_eq!(get("Speed"), "41.2 tok/s");
        assert_eq!(get("Est. cost"), "$0.0123 (estimated)");
        assert_eq!(get("Cost/1M"), "in $1.00 · out $184.18");
    }

    #[test]
    fn empty_snapshot_is_all_dashes_not_zeros() {
        let rows = meter_rows(&UsageSnapshot::default());
        assert!(
            rows.iter()
                .filter(|(l, _)| l != "Model")
                .all(|(_, v)| v == MISSING)
        );
        assert_eq!(rows.len(), 12);
    }

    #[test]
    fn meter_gates_rows_until_a_snapshot_and_flags_failure_locally() {
        assert_eq!(meter(None, false), UsageMeter::default());
        let failed = meter(None, true);
        assert!(failed.rows.is_empty() && failed.unavailable);
        let ok = meter(Some(&UsageSnapshot::default()), false);
        assert_eq!(ok.rows.len(), 12);
        assert!(!ok.unavailable);
    }

    #[test]
    fn grouping_and_compaction() {
        assert_eq!(grouped(0), "0");
        assert_eq!(grouped(999), "999");
        assert_eq!(grouped(1000), "1,000");
        assert_eq!(grouped(-1234567), "-1,234,567");
        assert_eq!(compact(950), "950");
        assert_eq!(compact(1000), "1k");
        assert_eq!(compact(1550), "1.6k");
        assert_eq!(compact(1_500_000), "1.5M");
    }
}
