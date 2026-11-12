//! REST cron client (E2.1): `api/cron/*` — cron jobs + blueprints, the
//! verbatim mobile surface (`data/remote/HermesApiService.kt:372-417`,
//! table pinned in `docs/protocol-notes.md` §"REST cron"). `CronJob` is the
//! field-for-field port of mobile `data/model/CronJob.kt` (plus its computed
//! views as accessor methods); the request shapes mirror
//! `data/model/CronJobRequests.kt` / `CronBlueprint.kt`.
//!
//! Profile note: NO `api/cron/*` endpoint takes a profile query (global
//! store on the mobile surface); per-scope cron goes through the WS
//! `cron.manage` typed method instead.

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::rest::RestClient;

/// Missed scheduled-fire record stamped on a job when the scheduler cannot
/// forward a fire to the gateway loopback (gateway down / api_server not
/// bound) — nested `{at, detail}` object on this REST shape (the WS
/// `CronJobRow` carries a plain STRING; different shapes per surface).
/// A successful run clears it (mobile `CronJob.kt` doc, backend
/// `cron/jobs.py _stamp_fire_error`).
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct CronJobFireError {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub at: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
}

/// One execution record (mobile `CronJobExecution`): `latest_execution` and
/// `live_execution` on a job. `status` `claimed`/`running` = in flight.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct CronJobExecution {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub status: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub claimed_at: Option<String>,
}

/// `POST api/cron/jobs/{id}/cancel` response (mobile `CronCancelResult`).
/// `cancelled == false` = no run was in flight (`detail` says so).
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct CronCancelResult {
    pub cancelled: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub execution_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub job_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub success: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub status: Option<String>,
}

/// Job repeat policy (mobile `CronJobRepeat`): `times` runs then disables; a
/// missing `times` means unlimited (mobile default `Int? = null`); `completed`
/// counts the fires so far (server default 0 → missing decodes to `None`,
/// read through [`CronJobRepeat::completed_or`]).
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct CronJobRepeat {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub times: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub completed: Option<i64>,
}

impl CronJobRepeat {
    /// Mobile default `completed: Int = 0` — the tolerant view helpers use.
    pub fn completed_or(&self) -> i64 {
        self.completed.unwrap_or(0)
    }
}

/// REST cron job (mobile `data/model/CronJob.kt` field-for-field): `id` +
/// `name` required, everything else nullable. Field NAMES mirror the wire;
/// the mobile surface mixes the legacy fields with their newer spellings —
/// both ride the payload, the accessor methods pick (tolerant aliases):
/// schedule-object/primitive → `schedule_display` → "",
/// `last_run_status ?: last_status`, `next_run ?: next_run_at`,
/// `monitor_script ?: monitor_url`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CronJob {
    pub id: String,
    pub name: String,
    /// Raw alias spelling schedule: a primitive string OR an object
    /// (`{"display": "…"}`) — read through [`CronJob::schedule_text`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub schedule: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub state: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_run_status: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub next_run: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub schedule_display: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_status: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub next_run_at: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_run_at: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_error: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_delivery_error: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_fire_error: Option<CronJobFireError>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub latest_execution: Option<CronJobExecution>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub live_execution: Option<CronJobExecution>,
    // ── Missed-run policy & timezone knobs (mobile v0.22.6) ──
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub timezone: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub grace_minutes: Option<i64>,
    /// `true` = run once on catch-up, `false` = skip missed runs, `null` =
    /// follow the system default (mobile `catch_up: Boolean?`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub catch_up: Option<bool>,
    // ── Editor fields (all optional with defaults, backward compat) ────────
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub enabled: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub prompt: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub deliver: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub skills: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provider: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub base_url: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub script: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub context_from: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub enabled_toolsets: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub workdir: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub no_agent: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub repeat: Option<CronJobRepeat>,
    // ── Monitor-mode jobs (backend cron/monitor.py): a source script/URL
    // hashed each tick — the agent runs only when it changes. ───────────────
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub monitor_script: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub monitor_url: Option<String>,
}

impl CronJob {
    /// Mobile `scheduleText`: primitive content → object["display"] →
    /// `schedule_display` → "".
    pub fn schedule_text(&self) -> String {
        // schedule: primitive string OR object ({"display": "…"} as_ref
        // because Option<Value> has no Deref).
        match self.schedule.as_ref() {
            Some(Value::String(content)) => content.clone(),
            Some(Value::Object(map)) => map
                .get("display")
                .and_then(Value::as_str)
                .map(ToOwned::to_owned)
                .or_else(|| self.schedule_display.clone())
                .unwrap_or_default(),
            _ => self.schedule_display.clone().unwrap_or_default(),
        }
    }

    /// Mobile `lastRunStatus` alias: `last_run_status ?: last_status ?: ""`.
    pub fn last_run_status_view(&self) -> String {
        self.last_run_status
            .clone()
            .or_else(|| self.last_status.clone())
            .unwrap_or_default()
    }

    /// Mobile `nextRunTime` alias: `next_run ?: next_run_at ?: ""`.
    pub fn next_run_time(&self) -> String {
        self.next_run
            .clone()
            .or_else(|| self.next_run_at.clone())
            .unwrap_or_default()
    }

    /// Mobile `isRunInFlight`: an execution is claimed or running (live or
    /// latest). Gates the Stop action.
    pub fn is_run_in_flight(&self) -> bool {
        let in_flight = |e: &Option<CronJobExecution>| {
            e.as_ref().is_some_and(|e| {
                e.status
                    .as_deref()
                    .map(str::to_ascii_lowercase)
                    .is_some_and(|s| s == "claimed" || s == "running")
            })
        };
        self.live_execution.is_some() || in_flight(&self.latest_execution)
    }

    /// Mobile `monitorSource`: the configured monitor source (script or URL).
    pub fn monitor_source(&self) -> Option<String> {
        self.monitor_script
            .clone()
            .or_else(|| self.monitor_url.clone())
    }
}

/// `POST api/cron/jobs` body (mobile `CreateCronJobRequest` field-for-field):
/// `schedule` required, the rest optional. kotlinx `encodeDefaults = false`
/// parity: only set members ride the wire.
///
/// NOTE the mobile doc: the backend CREATE model does NOT carry
/// `monitor_script`/`monitor_url` yet — they are silently dropped on POST;
/// the caller applies them via a follow-up PUT (and rolls the create back if
/// that PUT fails — a half-configured job is worse than no job,
/// `CronJobsViewModel.kt`). The fields stay here for forward compatibility,
/// exactly mobile.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct CreateCronJobRequest {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    pub schedule: String,
    /// Mobile default `""`: omit-when-None; the server prompt default applies.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub prompt: Option<String>,
    /// Mobile default `"local"` — kotlinx omits it whenever the value equals
    /// the default; sending `Some("local")` explicitly is wire-equivalent
    /// (server default is the same value).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub deliver: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub skills: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provider: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub base_url: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub script: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub context_from: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub enabled_toolsets: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub workdir: Option<String>,
    /// Mobile `Boolean = false` with encodeDefaults off: only `true` ever
    /// rides the wire — an explicit false is omitted (mobile parity predicate,
    /// same pattern as `prompt.submit.queued`).
    #[serde(default, skip_serializing_if = "no_agent_hidden")]
    pub no_agent: Option<bool>,
    /// Runs before the job ends (Int? on mobile; typed native int out).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub repeat: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub timezone: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub grace_minutes: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub catch_up: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub monitor_script: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub monitor_url: Option<String>,
}

/// skip predicate for `no_agent` (mobile `takeIf { it }` — explicit false
/// never goes out; the server default applies).
fn no_agent_hidden(no_agent: &Option<bool>) -> bool {
    !matches!(no_agent, Some(true))
}

/// `PUT api/cron/jobs/{id}` body (mobile `UpdateCronJobRequest`):
/// `{"updates": {<key>: <JsonElement>}}` — a free-form map whose values may
/// be explicit `null` to CLEAR a field (mobile clears model/provider/
/// base_url/script/workdir/context_from/monitor_script/monitor_url when the
/// editor field is blank; `context_from` `["self"]` = run-continuity on,
/// `null` = off, `CronJobsViewModel.kt:482-499`). The editor field set is
/// documented in protocol-notes; the map itself stays untyped here, exactly
/// mobile.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct UpdateCronJobRequest {
    pub updates: serde_json::Map<String, Value>,
}

/// `GET api/cron/blueprints` response (mobile `CronBlueprintListResponse`).
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct CronBlueprintListResponse {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub blueprints: Option<Vec<CronBlueprint>>,
}

/// One cron template (mobile `CronBlueprint`): camelCase Kotlin
/// properties map to SNAKE-CASE wire keys automatically (the mobile REST Json
/// uses `JsonNamingStrategy.SnakeCase`, `OkHttpProvider.kt:74`) —
/// `scheduleHuman` → `schedule_human`, `appUrl` → `app_url`.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct CronBlueprint {
    pub key: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub category: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tags: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fields: Option<Vec<CronBlueprintField>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub schedule: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub schedule_human: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub command: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub app_url: Option<String>,
}

/// One editable blueprint field (mobile `CronBlueprintField`); `default`
/// stays raw JSON (mobile `JsonElement?`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CronBlueprintField {
    pub name: String,
    /// Kotlin property `type` (keyword in Rust) — wire key `type`.
    #[serde(default, rename = "type", skip_serializing_if = "Option::is_none")]
    pub field_type: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub options: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub optional: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub strict: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub help: Option<String>,
}

/// `GET api/cron/delivery-targets` response (mobile
/// `DeliveryTargetsResponse`): the editor's delivery picker feed —
/// `origin` + the targets + `local`-if-missing ordering lives in the
/// editor (mobile `CronJobEditorState.deliveryOptions`); the model is
/// verbatim.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct DeliveryTargetsResponse {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub targets: Option<Vec<DeliveryTarget>>,
}

/// One delivery target (mobile `DeliveryTarget` field-for-field): `id`
/// required, `name` blank → the editor displays the raw id.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct DeliveryTarget {
    pub id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub home_target_set: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub home_env_var: Option<String>,
}

/// `POST api/cron/blueprints/instantiate` body (mobile
/// `InstantiateBlueprintRequest`).
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct InstantiateBlueprintRequest {
    pub blueprint: String,
    /// Form-answered values keyed by the blueprint's field names.
    pub values: std::collections::HashMap<String, String>,
}

impl RestClient {
    /// `GET api/cron/jobs` — the list rides a BARE JSON array (mobile
    /// `Response<List<CronJob>>`).
    pub async fn get_cron_jobs(&self) -> Result<Vec<CronJob>, crate::rest::RestError> {
        self.request_json(reqwest::Method::GET, "api/cron/jobs", &[], None)
            .await
    }

    /// `GET api/cron/jobs/{id}`.
    pub async fn get_cron_job(&self, id: &str) -> Result<CronJob, crate::rest::RestError> {
        self.request_json(
            reqwest::Method::GET,
            &format!("api/cron/jobs/{id}"),
            &[],
            None,
        )
        .await
    }

    /// `POST api/cron/jobs` — create; monitor fields dropped server-side
    /// (see [`CreateCronJobRequest`]): follow with [`RestClient::update_cron_job`].
    pub async fn create_cron_job(
        &self,
        request: CreateCronJobRequest,
    ) -> Result<CronJob, crate::rest::RestError> {
        let body = serde_json::to_value(&request).map_err(|e| crate::rest::RestError::Decode {
            message: e.to_string(),
        })?;
        self.request_json(reqwest::Method::POST, "api/cron/jobs", &[], Some(body))
            .await
    }

    /// `PUT api/cron/jobs/{id}` — apply the free-form `updates` map
    /// (explicit `null`s clear fields; see [`UpdateCronJobRequest`]).
    pub async fn update_cron_job(
        &self,
        id: &str,
        request: UpdateCronJobRequest,
    ) -> Result<CronJob, crate::rest::RestError> {
        let body = serde_json::to_value(&request).map_err(|e| crate::rest::RestError::Decode {
            message: e.to_string(),
        })?;
        self.request_json(
            reqwest::Method::PUT,
            &format!("api/cron/jobs/{id}"),
            &[],
            Some(body),
        )
        .await
    }

    /// `POST api/cron/jobs/{id}/cancel` — stop the in-flight run (mobile
    /// `cancelCronJob`). The body is the cancel result, not unit.
    pub async fn cancel_cron_job(
        &self,
        id: &str,
    ) -> Result<CronCancelResult, crate::rest::RestError> {
        self.request_json(
            reqwest::Method::POST,
            &format!("api/cron/jobs/{id}/cancel"),
            &[],
            None,
        )
        .await
    }

    /// `POST api/cron/jobs/{id}/pause`.
    pub async fn pause_cron_job(&self, id: &str) -> Result<(), crate::rest::RestError> {
        self.request_unit(
            reqwest::Method::POST,
            &format!("api/cron/jobs/{id}/pause"),
            &[],
            None,
        )
        .await
    }

    /// `POST api/cron/jobs/{id}/resume`.
    pub async fn resume_cron_job(&self, id: &str) -> Result<(), crate::rest::RestError> {
        self.request_unit(
            reqwest::Method::POST,
            &format!("api/cron/jobs/{id}/resume"),
            &[],
            None,
        )
        .await
    }

    /// `POST api/cron/jobs/{id}/trigger` — fire now.
    pub async fn trigger_cron_job(&self, id: &str) -> Result<(), crate::rest::RestError> {
        self.request_unit(
            reqwest::Method::POST,
            &format!("api/cron/jobs/{id}/trigger"),
            &[],
            None,
        )
        .await
    }

    /// `DELETE api/cron/jobs/{id}`.
    pub async fn delete_cron_job(&self, id: &str) -> Result<(), crate::rest::RestError> {
        self.request_unit(
            reqwest::Method::DELETE,
            &format!("api/cron/jobs/{id}"),
            &[],
            None,
        )
        .await
    }

    /// `GET api/cron/blueprints`
    pub async fn get_cron_blueprints(
        &self,
    ) -> Result<CronBlueprintListResponse, crate::rest::RestError> {
        self.request_json(reqwest::Method::GET, "api/cron/blueprints", &[], None)
            .await
    }

    /// `GET api/cron/delivery-targets` — the editor's deliver-picker feed
    /// (E2.3; the E2.1 recorded "one GET + tiny structs if a later editor
    /// card needs it" delta resolves here). Silent-failure semantics are
    /// the caller's (mobile `loadDeliveryTargets` falls back to
    /// origin/local).
    pub async fn get_cron_delivery_targets(
        &self,
    ) -> Result<DeliveryTargetsResponse, crate::rest::RestError> {
        self.request_json(reqwest::Method::GET, "api/cron/delivery-targets", &[], None)
            .await
    }

    /// `POST api/cron/blueprints/instantiate` — create a job from a blueprint.
    pub async fn instantiate_cron_blueprint(
        &self,
        request: InstantiateBlueprintRequest,
    ) -> Result<CronJob, crate::rest::RestError> {
        let body = serde_json::to_value(&request).map_err(|e| crate::rest::RestError::Decode {
            message: e.to_string(),
        })?;
        self.request_json(
            reqwest::Method::POST,
            "api/cron/blueprints/instantiate",
            &[],
            Some(body),
        )
        .await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn create_request_omits_unset_and_false_no_agent() {
        // schedule always; name/prompt/deliver unset ride no keys; no_agent
        // only when true (mobile takeIf parity).
        let minimal: Value = serde_json::to_value(CreateCronJobRequest {
            schedule: "0 9 * * *".into(),
            ..Default::default()
        })
        .unwrap();
        assert_eq!(minimal, serde_json::json!({"schedule": "0 9 * * *"}));

        let full: Value = serde_json::to_value(CreateCronJobRequest {
            name: Some("nowcast".into()),
            schedule: "*/5 * * * *".into(),
            deliver: Some("local".into()),
            no_agent: Some(true),
            repeat: Some(3),
            ..Default::default()
        })
        .unwrap();
        assert_eq!(
            full,
            serde_json::json!({
                "name": "nowcast", "schedule": "*/5 * * * *", "deliver": "local",
                "no_agent": true, "repeat": 3
            })
        );
    }

    #[test]
    fn update_request_serializes_updates_map_with_explicit_nulls() {
        let mut updates = serde_json::Map::new();
        updates.insert("model".into(), Value::Null); // explicit clear
        updates.insert("name".into(), Value::String("new".into()));
        let body: Value = serde_json::to_value(UpdateCronJobRequest { updates }).unwrap();
        assert_eq!(
            body,
            serde_json::json!({"updates": {"model": null, "name": "new"}})
        );
        assert!(serde_json::from_value::<UpdateCronJobRequest>(serde_json::json!({})).is_err());
    }

    #[test]
    fn cron_job_views_match_mobile_computed_properties() {
        // Object schedule with display wins over schedule_display.
        let job: CronJob = serde_json::from_value(serde_json::json!({
            "id": "j1", "name": "Nowcast",
            "schedule": {"display": "every 5m"}, "schedule_display": "legacy",
            "last_status": "exited", "next_run_at": "2026-10-14T09:00+02:00",
            "last_fire_error": {"at": "2026-10-14T09:00+02:00", "detail": "gateway down"},
            "repeat": {"times": 3}, "enabled": false
        }))
        .unwrap();
        assert_eq!(job.schedule_text(), "every 5m");
        assert_eq!(job.last_run_status_view(), "exited");
        assert_eq!(job.next_run_time(), "2026-10-14T09:00+02:00");
        assert_eq!(job.repeat.as_ref().and_then(|r| r.times), Some(3));
        assert_eq!(job.repeat.as_ref().map(|r| r.completed_or()), Some(0));
        assert_eq!(
            job.last_fire_error
                .as_ref()
                .and_then(|f| f.detail.as_deref()),
            Some("gateway down")
        );

        // Primitive schedule + legacy-only spellings.
        let legacy: CronJob = serde_json::from_value(serde_json::json!({
            "id": "j2", "name": "n", "schedule": "0 9 * * *",
            "last_run_status": "ok"
        }))
        .unwrap();
        assert_eq!(legacy.schedule_text(), "0 9 * * *");
        assert_eq!(legacy.last_run_status_view(), "ok");
        assert_eq!(legacy.next_run_time(), "");
        assert_eq!(legacy.monitor_source(), None);
        let monitor: CronJob = serde_json::from_value(serde_json::json!({
            "id": "j3", "name": "m", "monitor_url": "https://x/stash.png"
        }))
        .unwrap();
        assert_eq!(
            monitor.monitor_source().as_deref(),
            Some("https://x/stash.png")
        );
    }

    #[test]
    fn run_in_flight_follows_live_then_latest_execution() {
        let job = |live: Value, latest: Value| -> CronJob {
            serde_json::from_value(serde_json::json!({
                "id": "j", "name": "n", "live_execution": live, "latest_execution": latest,
            }))
            .unwrap()
        };
        let running = serde_json::json!({"status": "running"});
        let claimed = serde_json::json!({"status": "Claimed"});
        let done = serde_json::json!({"status": "completed"});
        assert!(job(running, Value::Null).is_run_in_flight());
        assert!(job(Value::Null, claimed).is_run_in_flight());
        assert!(!job(Value::Null, done.clone()).is_run_in_flight());
        assert!(!job(Value::Null, Value::Null).is_run_in_flight());
        // A live execution object counts even without a recognised status.
        assert!(job(serde_json::json!({}), done).is_run_in_flight());
    }

    #[test]
    fn cancel_result_decodes_the_not_running_report() {
        let r: CronCancelResult = serde_json::from_value(serde_json::json!({
            "cancelled": false, "detail": "No run is in flight", "job_id": "j"
        }))
        .unwrap();
        assert!(!r.cancelled);
        assert_eq!(r.detail.as_deref(), Some("No run is in flight"));
    }

    #[test]
    fn missing_required_cron_job_fields_reject() {
        assert!(serde_json::from_value::<CronJob>(serde_json::json!({"name": "n"})).is_err());
        assert!(serde_json::from_value::<CronJob>(serde_json::json!({"id": "j"})).is_err());
    }

    #[test]
    fn blueprint_decodes_snake_case_wire_keys() {
        let b: CronBlueprint = serde_json::from_value(serde_json::json!({
            "key": "weather", "title": "T", "schedule_human": "Every 5 min",
            "app_url": "u", "command": "c", "fields": [{
                "name": "station", "type": "text", "default": "KNMI",
                "options": ["KNMI"], "optional": false, "strict": true
            }]
        }))
        .unwrap();
        assert_eq!(b.schedule_human.as_deref(), Some("Every 5 min"));
        assert_eq!(b.app_url.as_deref(), Some("u"));
        let field = &b.fields.clone().unwrap()[0];
        assert_eq!(field.field_type.as_deref(), Some("text"));
        assert_eq!(field.default.as_ref().and_then(Value::as_str), Some("KNMI"));
    }

    #[test]
    fn delivery_targets_decode_tolerantly() {
        // E2.3: the editor's deliver-picker feed (mobile
        // DeliveryTargetsResponse — id required, the rest defaulted).
        let got: DeliveryTargetsResponse = serde_json::from_value(serde_json::json!({
            "targets": [
                {"id": "local", "name": "Local (save only)", "home_target_set": true},
                {"id": "telegram", "home_env_var": "TELEGRAM_CHAT"}
            ]
        }))
        .unwrap();
        let targets = got.targets.clone().unwrap();
        assert_eq!(targets[0].name.as_deref(), Some("Local (save only)"));
        assert_eq!(targets[0].home_target_set, Some(true));
        assert_eq!(targets[1].home_target_set, None);
        assert_eq!(targets[1].name, None);
        // Missing targets key = an empty picker feed (tolerant reader).
        let none: DeliveryTargetsResponse = serde_json::from_value(serde_json::json!({})).unwrap();
        assert!(none.targets.is_none());
        // id missing → decode failure (required).
        assert!(
            serde_json::from_value::<DeliveryTarget>(serde_json::json!({"name": "n"})).is_err()
        );
    }
}
