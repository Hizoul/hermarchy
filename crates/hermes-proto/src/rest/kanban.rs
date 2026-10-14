//! REST kanban client (E2.1): the plugin's MVP subset — `api/plugins/kanban/*`
//! (mobile `data/remote/KanbanApiService.kt` driven by
//! `data/repository/KanbanRepository.kt`; the verbatim table is pinned in
//! `docs/protocol-notes.md` §"REST kanban MVP subset").
//!
//! MVP subset (mobile parity, everything else recorded as out-of-scope
//! deltas in protocol-notes): boards list, single board (the events-tail
//! cursor `latest_event_id` rides here), task detail, task worker log,
//! the task PATCH (unblock = `{"status": "ready"}`), task comments, and the
//! dispatcher nudge. Admin variants (`HermesApiService` duplicates),
//! create/rename/delete/export/import board, bulk/reassign/reclaim/specify/
//! estimate, attachments and runs-inspect endpoints are NOT ported.
//!
//! Naming: the mobile REST Json uses
//! `JsonNamingStrategy.SnakeCase` (`OkHttpProvider.kt:74`), so camelCase
//! Kotlin properties are snake_case wire keys — every struct below spells the
//! WIRE name. Non-null Kotlin members (no Kotlin default) stay required on
//! decode (missing → error, mobile's catch-upstream equivalent); Kotlin
//! defaults decode through `#[serde(default)]`.

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::rest::RestClient;
use crate::rest::RestError;

// ── Board models (mobile `data/model/KanbanBoardModels.kt`) ─────────────────

/// One board (`KanbanBoard`): the wire key of the id is `slug` (mobile
/// `@SerialName("slug")` on the Kotlin `id` property).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct KanbanBoard {
    #[serde(rename = "slug")]
    pub id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(default)]
    pub is_current: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub total: Option<i64>,
    #[serde(default)]
    pub counts: std::collections::HashMap<String, i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default_workdir: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default_workspace_kind: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project_name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub created_at: Option<i64>,
    #[serde(default)]
    pub archived: bool,
}

impl KanbanBoard {
    /// Mobile `displayName`: `name` when non-blank, else the `slug`.
    pub fn display_name(&self) -> String {
        self.name
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(ToOwned::to_owned)
            .unwrap_or_else(|| self.id.clone())
    }
}

/// One column of the board (`KanbanColumn`).
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct KanbanColumn {
    pub name: String,
    #[serde(default)]
    pub tasks: Vec<KanbanTask>,
}

/// `GET api/plugins/kanban/board` response (`KanbanBoardResponse`):
/// `latest_event_id` is the events-tail cursor E2.4's socket resumes from.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct KanbanBoardResponse {
    #[serde(default)]
    pub columns: Vec<KanbanColumn>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub assignees: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tenants: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub latest_event_id: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub now: Option<i64>,
}

/// `GET api/plugins/kanban/boards` response (`KanbanBoardsResponse`).
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct KanbanBoardsResponse {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub boards: Option<Vec<KanbanBoard>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub current: Option<String>,
}

// ── Task models (mobile `data/model/KanbanTaskModels.kt`) ───────────────────

/// `link_counts` pair.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct TaskLinkCounts {
    #[serde(default)]
    pub parents: i64,
    #[serde(default)]
    pub children: i64,
}

/// `progress` pair.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct TaskProgress {
    #[serde(default)]
    pub done: i64,
    #[serde(default)]
    pub total: i64,
}

/// `warnings` summary.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct TaskWarnings {
    #[serde(default)]
    pub count: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub highest_severity: Option<String>,
}

/// One suggested/attached diagnostic action.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TaskDiagnosticAction {
    pub kind: String,
    pub label: String,
    #[serde(default)]
    pub payload: serde_json::Map<String, Value>,
    #[serde(default)]
    pub suggested: bool,
}

/// One aggregated task diagnostic (desktop renders count + highest severity).
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct TaskDiagnostic {
    pub kind: String,
    pub severity: String,
    pub title: String,
    pub detail: String,
    #[serde(default)]
    pub actions: Vec<TaskDiagnosticAction>,
    #[serde(default)]
    pub count: i64,
    #[serde(default)]
    pub last_seen_at: i64,
    #[serde(default)]
    pub data: serde_json::Map<String, Value>,
}

/// `links` pair in the task detail.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct TaskLinks {
    #[serde(default)]
    pub parents: Vec<String>,
    #[serde(default)]
    pub children: Vec<String>,
}

/// Result snapshot of a finished child task.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChildTaskResult {
    pub id: String,
    pub title: String,
    pub status: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub latest_summary: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub result: Option<String>,
}

/// One board column row (mobile `KanbanTask`): `id`/`title`/`status`
/// required. NOTE `description`/`assignedTo` on mobile are COMPUTED properties
/// over body/assignee — use the fields directly (Rust idiom, no accessors
/// needed for plain passthroughs).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct KanbanTask {
    pub id: String,
    pub title: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub body: Option<String>,
    pub status: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub assignee: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub priority: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tenant: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub created_at: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub latest_summary: Option<String>,
    #[serde(default)]
    pub comment_count: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub link_counts: Option<TaskLinkCounts>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub progress: Option<TaskProgress>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub warnings: Option<TaskWarnings>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub started_at: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub worker_pid: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_heartbeat_at: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub current_run_id: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub workflow_template_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub current_step_key: Option<String>,
}

/// Full task detail (mobile `KanbanTaskFull` = `KanbanTask` + the editor/
/// result fields and diagnostics). The server dataclass ALSO carries the
/// block fields (`block_kind`, `block_recurrences` — kanban_db.py:665-666,
/// retained across unblock): mobile ignores them, the desktop detail renders
/// the kind chip, so they decode here (additive, decode-only).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct KanbanTaskFull {
    pub id: String,
    pub title: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub body: Option<String>,
    pub status: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub assignee: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub priority: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tenant: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub created_at: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub latest_summary: Option<String>,
    #[serde(default)]
    pub comment_count: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub link_counts: Option<TaskLinkCounts>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub progress: Option<TaskProgress>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub warnings: Option<TaskWarnings>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub started_at: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub worker_pid: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_heartbeat_at: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub current_run_id: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub workflow_template_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub current_step_key: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_runtime_seconds: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub result: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub created_by: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model_override: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provider_override: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reasoning_effort: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub completed_at: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_failure_error: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub workspace_kind: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub workspace_path: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub branch_name: Option<String>,
    #[serde(default)]
    pub consecutive_failures: i64,
    #[serde(default)]
    pub diagnostics: Vec<TaskDiagnostic>,
    /// Typed block kind (`dependency|needs_input|capability|transient`; NULL
    /// legacy/un-typed — kept across unblock, rendered current-only while
    /// blocked).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub block_kind: Option<String>,
    /// Unblock-loop counter (0 on legacy payloads).
    #[serde(default)]
    pub block_recurrences: i64,
}

/// Detail-side event row (`KanbanDetailEvent`) — raw payload, history view.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct KanbanDetailEvent {
    pub id: i64,
    pub kind: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub payload: Option<Value>,
    pub created_at: i64,
}

/// Detail-side comment row (`KanbanComment`) — all fields required on mobile.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct KanbanComment {
    pub id: i64,
    pub author: String,
    pub body: String,
    pub created_at: i64,
}

/// One worker run (mobile `KanbanRun`); detail view + (future) run tooling.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct KanbanRun {
    pub id: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub task_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub profile: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub step_key: Option<String>,
    pub status: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub claim_lock: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub claim_expires: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_runtime_seconds: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_heartbeat_at: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub outcome: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub summary: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub metadata: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub worker_pid: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub started_at: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ended_at: Option<i64>,
}

/// One task attachment row (mobile `KanbanAttachment`) — the detail view's
/// attachment roster; upload/download endpoints are out of MVP scope.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct KanbanAttachment {
    pub id: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub task_id: Option<String>,
    pub filename: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub content_type: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub size: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub uploaded_by: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stored_path: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub created_at: Option<i64>,
}

/// `GET api/plugins/kanban/tasks/{id}` response (`KanbanTaskDetailResponse`):
/// `attachments` is a NULLABLE LIST on mobile (absent ≠ empty — only the
/// detail fetch populates it).
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct KanbanTaskDetailResponse {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub task: Option<KanbanTaskFull>,
    #[serde(default)]
    pub comments: Vec<KanbanComment>,
    #[serde(default)]
    pub events: Vec<KanbanDetailEvent>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub attachments: Option<Vec<KanbanAttachment>>,
    #[serde(default)]
    pub links: TaskLinks,
    #[serde(default)]
    pub child_results: Vec<ChildTaskResult>,
    #[serde(default)]
    pub runs: Vec<KanbanRun>,
}

/// `GET api/plugins/kanban/tasks/{id}/log` response (mobile `WorkerLog`):
/// `task_id` required; tail content (default 16384) in `content`.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct WorkerLog {
    pub task_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
    #[serde(default)]
    pub exists: bool,
    #[serde(default)]
    pub size_bytes: i64,
    #[serde(default)]
    pub content: String,
    #[serde(default)]
    pub truncated: bool,
}

/// `PATCH api/plugins/kanban/tasks/{id}` body (mobile `UpdateTaskBody`,
/// field-for-field; `encodeDefaults = false` parity — only set members ride
/// the wire). The MVP UNBLOCK action is exactly `{"status": "ready"}` (mobile
/// `KanbanTaskAction.UNBLOCK` → `moveTask`, `KanbanViewModel.kt:899`);
/// `running` is dispatcher-only and `review` is not in the dashboard
/// whitelist — callers must only offer the transitions the backend accepts.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct UpdateTaskBody {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub status: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub assignee: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub priority: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub body: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub result: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub block_reason: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub summary: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub metadata: Option<serde_json::Map<String, Value>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model_override: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provider_override: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub clear_model_override: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reasoning_effort: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub clear_reasoning_effort: Option<bool>,
}

/// `PATCH api/plugins/kanban/tasks/{id}` response (`UpdateTaskResponse`).
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct UpdateTaskResponse {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub task: Option<KanbanTask>,
}

/// `POST api/plugins/kanban/dispatch` response (`DispatchResult`): the
/// profiles the nudge spawned for (raw rows, mobile `List<JsonElement>`).
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct DispatchResult {
    #[serde(default)]
    pub spawned: Vec<Value>,
}

impl RestClient {
    /// `GET api/plugins/kanban/boards?include_archived=<b>` — the pair is
    /// ALWAYS sent (mobile call-site default false, Retrofit always sends
    /// non-null query params).
    pub async fn get_kanban_boards(
        &self,
        include_archived: bool,
    ) -> Result<KanbanBoardsResponse, RestError> {
        self.request_json(
            reqwest::Method::GET,
            "api/plugins/kanban/boards",
            &[("include_archived", Some(include_archived.to_string()))],
            None,
        )
        .await
    }

    /// `GET api/plugins/kanban/board` — the events-tail cursor
    /// (`latest_event_id`) comes from here. `include_archived` always sent.
    pub async fn get_kanban_board(
        &self,
        board: Option<&str>,
        include_archived: bool,
        tenant: Option<&str>,
        workflow_template_id: Option<&str>,
        current_step_key: Option<&str>,
    ) -> Result<KanbanBoardResponse, RestError> {
        self.request_json(
            reqwest::Method::GET,
            "api/plugins/kanban/board",
            &[
                ("board", board.map(ToOwned::to_owned)),
                ("include_archived", Some(include_archived.to_string())),
                ("tenant", tenant.map(ToOwned::to_owned)),
                (
                    "workflow_template_id",
                    workflow_template_id.map(ToOwned::to_owned),
                ),
                ("current_step_key", current_step_key.map(ToOwned::to_owned)),
            ],
            None,
        )
        .await
    }

    /// `GET api/plugins/kanban/tasks/{id}` — full detail (comments, events,
    /// runs, links, child results; `attachments` present only when hydrated).
    pub async fn get_kanban_task(
        &self,
        task_id: &str,
        board: Option<&str>,
        run_state_type: Option<&str>,
        run_state_name: Option<&str>,
    ) -> Result<KanbanTaskDetailResponse, RestError> {
        self.request_json(
            reqwest::Method::GET,
            &format!("api/plugins/kanban/tasks/{task_id}"),
            &[
                ("board", board.map(ToOwned::to_owned)),
                ("run_state_type", run_state_type.map(ToOwned::to_owned)),
                ("run_state_name", run_state_name.map(ToOwned::to_owned)),
            ],
            None,
        )
        .await
    }

    /// `GET api/plugins/kanban/tasks/{id}/log` — the tail pair is ALWAYS
    /// sent (mobile default 16384, `KanbanApiService.getTaskLog`).
    pub async fn get_kanban_task_log(
        &self,
        task_id: &str,
        tail: i64,
        board: Option<&str>,
    ) -> Result<WorkerLog, RestError> {
        self.request_json(
            reqwest::Method::GET,
            &format!("api/plugins/kanban/tasks/{task_id}/log"),
            &[
                ("tail", Some(tail.to_string())),
                ("board", board.map(ToOwned::to_owned)),
            ],
            None,
        )
        .await
    }

    /// `PATCH api/plugins/kanban/tasks/{id}` — the board/task mutations
    /// (status moves, ASSIGN unblock, edits). Unblock = body
    /// `{"status": "ready"}` (mobile parity); a refused move answers 409
    /// carrying the blocking-parent detail (typed `Http` error keeps it).
    pub async fn update_kanban_task(
        &self,
        task_id: &str,
        board: Option<&str>,
        body: &UpdateTaskBody,
    ) -> Result<UpdateTaskResponse, RestError> {
        let value = serde_json::to_value(body).map_err(|e| RestError::Decode {
            message: e.to_string(),
        })?;
        self.request_json(
            reqwest::Method::PATCH,
            &format!("api/plugins/kanban/tasks/{task_id}"),
            &board_pairs(board),
            Some(value),
        )
        .await
    }

    /// `POST api/plugins/kanban/tasks/{id}/comments` with
    /// `{"body": <text>, "author": "desktop"}` (mobile sends the same map
    /// keyed with `author: "mobile"` — desktop delta: its own surface name).
    pub async fn add_kanban_comment(
        &self,
        task_id: &str,
        board: Option<&str>,
        text: &str,
    ) -> Result<(), RestError> {
        let body = serde_json::json!({"body": text, "author": "desktop"});
        self.request_unit(
            reqwest::Method::POST,
            &format!("api/plugins/kanban/tasks/{task_id}/comments"),
            &board_pairs(board),
            Some(body),
        )
        .await
    }

    /// `POST api/plugins/kanban/dispatch?board=<b>` — the dispatcher nudge
    /// (mobile `nudgeDispatcher` through the repository, 400 ms per-board
    /// debounce lives with the E2 app card, not here).
    pub async fn nudge_kanban_dispatcher(
        &self,
        board: Option<&str>,
    ) -> Result<DispatchResult, RestError> {
        self.request_json(
            reqwest::Method::POST,
            "api/plugins/kanban/dispatch",
            &board_pairs(board),
            None,
        )
        .await
    }
}

/// Query pairs for the `board` filter: None omitted (Retrofit parity),
/// present values pair-encoded.
fn board_pairs(board: Option<&str>) -> Vec<(&'static str, Option<String>)> {
    vec![("board", board.map(ToOwned::to_owned))]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn update_task_body_serializes_only_set_members() {
        // Unblock shape (mobile UNBLOCK action): exactly {"status": "ready"}.
        let unblock = UpdateTaskBody {
            status: Some("ready".into()),
            ..Default::default()
        };
        assert_eq!(
            serde_json::to_value(&unblock).unwrap(),
            serde_json::json!({"status": "ready"})
        );

        // Complete-with-summary shape (mobile moveTask needsSummary).
        let complete = UpdateTaskBody {
            status: Some("done".into()),
            summary: Some("shipped".into()),
            result: Some("shipped".into()),
            ..Default::default()
        };
        assert_eq!(
            serde_json::to_value(&complete).unwrap(),
            serde_json::json!({"status": "done", "summary": "shipped", "result": "shipped"})
        );

        // Default body never serializes a bare `{}`-plus-nulls blob.
        assert_eq!(
            serde_json::to_value(UpdateTaskBody::default()).unwrap(),
            serde_json::json!({})
        );
    }

    #[test]
    fn board_response_decodes_snake_wire_and_defaults() {
        let board: KanbanBoardResponse = serde_json::from_value(serde_json::json!({
            "columns": [{"name": "todo", "tasks": [{
                "id": "t_101", "title": "Build kanban", "status": "todo",
                "priority": 1, "created_at": 1718000000,
                "latest_summary": "draft", "comment_count": 3,
                "link_counts": {"parents": 1, "children": 2},
                "progress": {"done": 1, "total": 2},
                "warnings": {"count": 1, "highest_severity": "warning"},
                "worker_pid": 12345, "current_run_id": 7
            }]}],
            "assignees": ["researcher", "reviewer"],
            "tenants": ["mobile"],
            "latest_event_id": 42,
            "now": 1718000500
        }))
        .unwrap();
        assert_eq!(board.latest_event_id, Some(42));
        let task = &board.columns[0].tasks[0];
        assert_eq!(task.comment_count, 3);
        assert_eq!(task.link_counts.as_ref().unwrap().children, 2);
        assert_eq!(task.warnings.as_ref().unwrap().count, 1);
        assert_eq!(task.worker_pid, Some(12_345));

        // Missing keys decode to the mobile defaults, not errors.
        let bare: KanbanBoardResponse = serde_json::from_value(serde_json::json!({})).unwrap();
        assert!(bare.columns.is_empty());
        assert_eq!(bare.latest_event_id, None);
        assert_eq!(bare.now, None);
    }

    #[test]
    fn kanban_board_slug_is_the_id_wire_key() {
        let board: KanbanBoard = serde_json::from_value(serde_json::json!({
            "slug": "rusty-desktop", "name": "Desktop", "is_current": true,
            "counts": {"todo": 4, "running": 1}, "archived": false
        }))
        .unwrap();
        assert_eq!(board.id, "rusty-desktop");
        assert!(board.is_current);
        assert_eq!(board.counts.get("running"), Some(&1));
        assert_eq!(board.display_name(), "Desktop");
        let anon: KanbanBoard =
            serde_json::from_value(serde_json::json!({"slug": "default-board"})).unwrap();
        assert_eq!(anon.display_name(), "default-board");
        assert_eq!(anon.counts.len(), 0);
    }

    #[test]
    fn task_detail_response_decodes_all_sections() {
        let detail: KanbanTaskDetailResponse = serde_json::from_value(serde_json::json!({
            "task": {
                "id": "t_1", "title": "card", "status": "running",
                "consecutive_failures": 1,
                "diagnostics": [{
                    "kind": "stale-claim", "severity": "warning",
                    "title": "Stale claim", "detail": "lock expired",
                    "actions": [{"kind": "reclaim", "label": "Reclaim", "payload": {"a": 1}}],
                    "count": 2, "last_seen_at": 9, "data": {"x": 1}
                }]
            },
            "comments": [{"id": 3, "author": "desktop", "body": "note", "created_at": 5}],
            "events": [{"id": 6, "kind": "task.updated", "created_at": 7}],
            "attachments": [{"id": 10, "filename": "a.txt", "size": 4}],
            "links": {"parents": ["p1"], "children": ["c1", "c2"]},
            "child_results": [{"id": "c1", "title": "child", "status": "done",
                               "latest_summary": "ok", "result": "r"}],
            "runs": [{"id": 55, "task_id": "t_1", "status": "running",
                      "max_runtime_seconds": 600, "worker_pid": 700}]
        }))
        .unwrap();
        let full = detail.task.as_ref().unwrap();
        assert_eq!(full.diagnostics.len(), 1);
        assert_eq!(full.consecutive_failures, 1);
        assert_eq!(detail.comments[0].author, "desktop");
        assert_eq!(detail.events[0].id, 6);
        assert_eq!(detail.attachments.as_ref().unwrap().len(), 1);
        assert_eq!(detail.links.parents.len(), 1);
        assert_eq!(detail.child_results.len(), 1);
        assert_eq!(detail.runs[0].max_runtime_seconds, Some(600));

        // `attachments` ABSENT ≠ empty (mobile nullable list) …
        let without: KanbanTaskDetailResponse = serde_json::from_value(serde_json::json!({
            "task": {"id": "t_2", "title": "x", "status": "ready"}
        }))
        .unwrap();
        assert_eq!(without.attachments, None);
        assert!(without.comments.is_empty());
        assert_eq!(without.links.children.len(), 0);
        // … and required members of the embedded task remain required.
        assert!(
            serde_json::from_value::<KanbanTaskDetailResponse>(serde_json::json!({"task": {}}))
                .is_err(),
            "task without id/title/status must be rejected (mobile parity)"
        );
    }

    /// Block fields decode additively (the server dataclass carries them;
    /// mobile ignores them) — pinned beside the detail test.
    #[test]
    fn task_block_fields_decode_additively() {
        let detail: KanbanTaskDetailResponse = serde_json::from_value(serde_json::json!({
            "task": {
                "id": "t_3", "title": "q", "status": "blocked",
                "block_kind": "needs_input", "block_recurrences": 2
            }
        }))
        .unwrap();
        let full = detail.task.as_ref().unwrap();
        assert_eq!(full.block_kind.as_deref(), Some("needs_input"));
        assert_eq!(full.block_recurrences, 2);
        // Absent keys decode to the mobile defaults (unknown-keys ignored).
        let bare: KanbanTaskDetailResponse = serde_json::from_value(serde_json::json!({
            "task": {"id": "t_4", "title": "b", "status": "ready"}
        }))
        .unwrap();
        let full = bare.task.as_ref().unwrap();
        assert_eq!(full.block_kind, None);
        assert_eq!(full.block_recurrences, 0);
    }

    #[test]
    fn worker_log_and_dispatch_result_decode() {
        let log: WorkerLog = serde_json::from_value(serde_json::json!({
            "task_id": "t_9", "path": "/w/log.txt", "exists": true,
            "size_bytes": 128, "content": "line", "truncated": true
        }))
        .unwrap();
        assert_eq!(log.content, "line");
        assert!(log.exists);

        let truncated_default: WorkerLog =
            serde_json::from_value(serde_json::json!({"task_id": "t_9"})).unwrap();
        assert!(!truncated_default.exists);
        assert_eq!(truncated_default.size_bytes, 0);
        assert_eq!(truncated_default.content, "");

        assert!(serde_json::from_value::<WorkerLog>(serde_json::json!({})).is_err());

        let dispatch: DispatchResult =
            serde_json::from_value(serde_json::json!({"spawned": [{"id": "t_x"}]})).unwrap();
        assert_eq!(dispatch.spawned.len(), 1);
        let none: DispatchResult = serde_json::from_value(serde_json::json!({})).unwrap();
        assert!(none.spawned.is_empty());
    }
}
