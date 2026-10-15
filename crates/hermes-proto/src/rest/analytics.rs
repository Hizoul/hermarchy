//! REST analytics client (E4.1): `api/analytics/usage` and
//! `api/analytics/models` — the verbatim mobile surface
//! (`data/remote/HermesApiService.kt:322-332`, `data/model/AnalyticsResponses.kt`);
//! traced facts live in `docs/protocol-notes.md` §"Analytics typed surface (E4.1)".
//!
//! Naming rule (as `rest/skills.rs`): the REST JSON uses the SnakeCase naming
//! strategy, and the Kotlin properties are already snake_case, so they are
//! mirrored directly as Rust field names. Kotlin non-null members with a
//! default (`= 0`, `= ""`, `= emptyList()`) become `#[serde(default)]` fields;
//! Kotlin `Double? = null` members become `Option<f64>` (absent ⇒ `None`).
//!
//! Profile scope: `/api/analytics` is a profile-scoped prefix on mobile
//! (`data/remote/ProfileScopeInterceptor.kt`). This desktop REST layer has no
//! path-prefix interceptor, so the caller passes the profile explicitly per
//! call (same as `get_model_info`); a pinned profile rides as `?profile=`,
//! `None` omits the key.
//!
//! No change-push events exist for analytics (fixture `x-notifications`
//! traced): callers re-fetch on demand.

use serde::{Deserialize, Serialize};

use crate::rest::{RestClient, RestError};

// ── `GET api/analytics/usage` (mobile `AnalyticsResponses.kt` `AnalyticsResponse`) ──

/// `GET api/analytics/usage` payload: usage over a trailing window.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct AnalyticsResponse {
    #[serde(default)]
    pub daily: Vec<AnalyticsDailyEntry>,
    #[serde(default)]
    pub by_model: Vec<AnalyticsModelEntry>,
    #[serde(default)]
    pub totals: AnalyticsTotals,
    #[serde(default)]
    pub period_days: i64,
    #[serde(default)]
    pub skills: AnalyticsSkills,
    #[serde(default)]
    pub tools: Vec<AnalyticsToolUsage>,
}

/// One tool row of the `tools` list (mobile `AnalyticsToolUsage`).
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct AnalyticsToolUsage {
    #[serde(default)]
    pub tool: String,
    #[serde(default)]
    pub count: i64,
    #[serde(default)]
    pub percentage: f64,
}

/// One calendar day (mobile `AnalyticsDailyEntry`).
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct AnalyticsDailyEntry {
    #[serde(default)]
    pub day: String,
    #[serde(default)]
    pub input_tokens: i64,
    #[serde(default)]
    pub output_tokens: i64,
    #[serde(default)]
    pub cache_read_tokens: i64,
    #[serde(default)]
    pub reasoning_tokens: i64,
    #[serde(default)]
    pub estimated_cost: f64,
    #[serde(default)]
    pub actual_cost: f64,
    #[serde(default)]
    pub sessions: i64,
    #[serde(default)]
    pub api_calls: i64,
}

/// One model row of the `by_model` list (mobile `AnalyticsModelEntry`).
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct AnalyticsModelEntry {
    #[serde(default)]
    pub model: String,
    #[serde(default)]
    pub input_tokens: i64,
    #[serde(default)]
    pub output_tokens: i64,
    #[serde(default)]
    pub estimated_cost: f64,
    #[serde(default)]
    pub sessions: i64,
    #[serde(default)]
    pub api_calls: i64,
}

/// Window totals (mobile `AnalyticsTotals`).
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct AnalyticsTotals {
    #[serde(default)]
    pub total_input: i64,
    #[serde(default)]
    pub total_output: i64,
    #[serde(default)]
    pub total_cache_read: i64,
    #[serde(default)]
    pub total_reasoning: i64,
    #[serde(default)]
    pub total_estimated_cost: f64,
    #[serde(default)]
    pub total_actual_cost: f64,
    #[serde(default)]
    pub total_sessions: i64,
    #[serde(default)]
    pub total_api_calls: i64,
}

/// Skill activity block (mobile `AnalyticsSkills`).
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct AnalyticsSkills {
    #[serde(default)]
    pub summary: AnalyticsSkillsSummary,
    #[serde(default)]
    pub top_skills: Vec<AnalyticsSkillEntry>,
}

/// One skill row (mobile `AnalyticsSkillEntry`); `last_used_at` is nullable.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct AnalyticsSkillEntry {
    #[serde(default)]
    pub skill: String,
    #[serde(default)]
    pub view_count: i64,
    #[serde(default)]
    pub manage_count: i64,
    #[serde(default)]
    pub total_count: i64,
    #[serde(default)]
    pub percentage: f64,
    #[serde(default)]
    pub last_used_at: Option<f64>,
}

/// Skill totals (mobile `AnalyticsSkillsSummary`).
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct AnalyticsSkillsSummary {
    #[serde(default)]
    pub total_skill_loads: i64,
    #[serde(default)]
    pub total_skill_edits: i64,
    #[serde(default)]
    pub total_skill_actions: i64,
    #[serde(default)]
    pub distinct_skills_used: i64,
}

// ── `GET api/analytics/models` (mobile `ModelsAnalyticsResponse`) ─────────────

/// `GET api/analytics/models` payload: per-model usage over a trailing window.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct ModelsAnalyticsResponse {
    #[serde(default)]
    pub models: Vec<ModelsAnalyticsModelEntry>,
    #[serde(default)]
    pub totals: ModelsAnalyticsTotals,
    #[serde(default)]
    pub period_days: i64,
}

/// One model row (mobile `ModelsAnalyticsModelEntry`); `last_used_at` is nullable.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct ModelsAnalyticsModelEntry {
    #[serde(default)]
    pub model: String,
    #[serde(default)]
    pub provider: String,
    #[serde(default)]
    pub input_tokens: i64,
    #[serde(default)]
    pub output_tokens: i64,
    #[serde(default)]
    pub cache_read_tokens: i64,
    #[serde(default)]
    pub reasoning_tokens: i64,
    #[serde(default)]
    pub estimated_cost: f64,
    #[serde(default)]
    pub actual_cost: f64,
    #[serde(default)]
    pub sessions: i64,
    #[serde(default)]
    pub api_calls: i64,
    #[serde(default)]
    pub tool_calls: i64,
    #[serde(default)]
    pub last_used_at: Option<f64>,
    #[serde(default)]
    pub avg_tokens_per_session: f64,
}

/// Window totals across models (mobile `ModelsAnalyticsTotals`).
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct ModelsAnalyticsTotals {
    #[serde(default)]
    pub distinct_models: i64,
    #[serde(default)]
    pub total_input: i64,
    #[serde(default)]
    pub total_output: i64,
    #[serde(default)]
    pub total_cache_read: i64,
    #[serde(default)]
    pub total_reasoning: i64,
    #[serde(default)]
    pub total_estimated_cost: f64,
    #[serde(default)]
    pub total_actual_cost: f64,
    #[serde(default)]
    pub total_sessions: i64,
    #[serde(default)]
    pub total_api_calls: i64,
}

// ── Typed REST calls ──────────────────────────────────────────────────────────

impl RestClient {
    /// `GET api/analytics/usage?days=&profile=` (mobile `getAnalytics`).
    /// `days` is always sent (mobile `@Query("days") days: Int`); `profile`
    /// rides only when a scope is pinned.
    pub async fn get_analytics_usage(
        &self,
        days: i64,
        profile: Option<&str>,
    ) -> Result<AnalyticsResponse, RestError> {
        let query: &[(&str, Option<String>)] = &[
            ("days", Some(days.to_string())),
            ("profile", profile.map(str::to_owned)),
        ];
        self.request_json(reqwest::Method::GET, "api/analytics/usage", query, None)
            .await
    }

    /// `GET api/analytics/models?days=&profile=` (mobile `getModelsAnalytics`).
    /// Same query rules as [`RestClient::get_analytics_usage`].
    pub async fn get_analytics_models(
        &self,
        days: i64,
        profile: Option<&str>,
    ) -> Result<ModelsAnalyticsResponse, RestError> {
        let query: &[(&str, Option<String>)] = &[
            ("days", Some(days.to_string())),
            ("profile", profile.map(str::to_owned)),
        ];
        self.request_json(reqwest::Method::GET, "api/analytics/models", query, None)
            .await
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn usage_decodes_example_payload_with_defaults() {
        let raw = json!({
            "daily": [{"day": "2026-10-14", "input_tokens": 1200, "output_tokens": 300,
                       "cache_read_tokens": 50, "reasoning_tokens": 0,
                       "estimated_cost": 0.01, "actual_cost": 0.0,
                       "sessions": 2, "api_calls": 4}],
            "by_model": [{"model": "example-model", "input_tokens": 1200,
                          "output_tokens": 300, "estimated_cost": 0.01,
                          "sessions": 2, "api_calls": 4}],
            "totals": {"total_input": 1200, "total_output": 300,
                       "total_cache_read": 50, "total_reasoning": 0,
                       "total_estimated_cost": 0.01, "total_actual_cost": 0.0,
                       "total_sessions": 2, "total_api_calls": 4},
            "period_days": 7,
            "skills": {"summary": {"total_skill_loads": 3, "total_skill_edits": 1,
                                   "total_skill_actions": 4, "distinct_skills_used": 2},
                       "top_skills": [{"skill": "example-skill", "view_count": 3,
                                       "manage_count": 1, "total_count": 4,
                                       "percentage": 100.0, "last_used_at": 1792000000.5}]},
            "tools": [{"tool": "example-tool", "count": 5, "percentage": 62.5}]
        });
        let parsed: AnalyticsResponse = serde_json::from_value(raw).expect("decode");
        assert_eq!(parsed.period_days, 7);
        assert_eq!(parsed.daily[0].day, "2026-10-14");
        assert_eq!(parsed.totals.total_api_calls, 4);
        assert_eq!(parsed.skills.top_skills[0].last_used_at, Some(1792000000.5));
        assert_eq!(parsed.tools[0].count, 5);
    }

    #[test]
    fn usage_tolerates_empty_object_with_kotlin_defaults() {
        let parsed: AnalyticsResponse = serde_json::from_value(json!({})).expect("decode");
        assert_eq!(parsed, AnalyticsResponse::default());
        assert!(parsed.daily.is_empty());
        assert_eq!(parsed.skills.summary.total_skill_loads, 0);
    }

    #[test]
    fn models_decodes_nullable_last_used_and_avg() {
        let raw = json!({
            "models": [{"model": "example-model", "provider": "example-provider",
                        "input_tokens": 10, "output_tokens": 5, "cache_read_tokens": 0,
                        "reasoning_tokens": 0, "estimated_cost": 0.0, "actual_cost": 0.0,
                        "sessions": 1, "api_calls": 2, "tool_calls": 3,
                        "last_used_at": null, "avg_tokens_per_session": 15.0}],
            "totals": {"distinct_models": 1, "total_input": 10, "total_output": 5,
                       "total_cache_read": 0, "total_reasoning": 0,
                       "total_estimated_cost": 0.0, "total_actual_cost": 0.0,
                       "total_sessions": 1, "total_api_calls": 2},
            "period_days": 30
        });
        let parsed: ModelsAnalyticsResponse = serde_json::from_value(raw).expect("decode");
        let row = &parsed.models[0];
        assert_eq!(row.provider, "example-provider");
        assert_eq!(row.last_used_at, None, "explicit null decodes to None");
        assert_eq!(row.avg_tokens_per_session, 15.0);
        assert_eq!(parsed.totals.distinct_models, 1);
        assert_eq!(parsed.period_days, 30);
    }
}
