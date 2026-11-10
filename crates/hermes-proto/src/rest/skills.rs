//! REST skills client (E3.3): `api/skills*` — installed skills + the skill
//! hub. Mobile surface `data/remote/HermesApiService.kt:334-367`, `:174-179`
//! (content get/save) and `:957` (hub update); the verbatim table + call-site
//! facts live in `docs/protocol-notes.md` §"Skills + plugins typed surface".
//!
//! Models are field-for-field ports of mobile `data/model/{Skill,SkillContentResponse,
//! SkillHubPreviewResponse,SaveSkillContentRequest,ToggleSkillRequest}.kt` (the
//! hub models also live in `Skill.kt`); the REST JSON uses the SnakeCase naming
//! strategy (`OkHttpProvider.kt:74`) so the Kotlin camelCase properties are
//! snake_case wire keys — mirrored directly as Rust field names.
//!
//! NO change-push events exist for skills (fixture `x-notifications` traced):
//! callers re-list after each action, they never watch an event.

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::rest::{ActionResponse, RestClient, RestError};

/// One installed skill (mobile `data/model/Skill.kt` field-for-field):
/// `name` + `enabled` required. `source` carries documented string values
/// (`built-in`/`hub`/`optional`) — deliberately NOT a typed enum on the
/// wire; `content` is list-level inline content (the editor refetches the
/// full body via `api/skills/content`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Skill {
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub category: Option<String>,
    pub enabled: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub content: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pinned: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub linked_files: Option<Vec<String>>,
    /// Lock against agent edits (mobile `Skill.locked`, #385). Absent on
    /// gateways that predate the lock: callers treat `None` as unlocked.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub locked: Option<bool>,
}

/// `PUT api/skills/lock` body (mobile `LockSkillRequest` field-for-field).
/// `profile` is never populated by the desktop: the REST client is already
/// bound to the active profile, so the field stays for gateways that read it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LockSkillRequest {
    pub name: String,
    pub locked: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub profile: Option<String>,
}

/// `PUT api/skills/lock` response (mobile `LockSkillResponse`): all required.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LockSkillResponse {
    pub ok: bool,
    pub name: String,
    pub locked: bool,
}

/// One hub skill in search results / featured lists / the scan preview
/// (mobile `HubSkill` field-for-field): `name` required.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct HubSkill {
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub category: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub identifier: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub trust_level: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub repo: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tags: Option<Vec<String>>,
}

/// Per-source hub-scan verdict for an INSTALLED skill, keyed by skill name
/// (mobile `SkillHubInstalledEntry` — the map key is the indexed skill
/// name, so the inner `name` is optional).
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct SkillHubInstalledEntry {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub trust_level: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scan_verdict: Option<String>,
}

/// `GET api/skills/hub/search` response (mobile `SkillHubSearchResponse`
/// field-for-field): `results` required; `timed_out` lists the source ids
/// that hit the search timeout (partial answers stay valid).
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct SkillHubSearchResponse {
    pub results: Vec<HubSkill>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_counts: Option<std::collections::HashMap<String, i64>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub timed_out: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub installed: Option<std::collections::HashMap<String, SkillHubInstalledEntry>>,
}

/// Security-scanner finding for one hub skill file (mobile
/// `SkillScanFinding` field-for-field): `severity` + `category` required.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SkillScanFinding {
    pub severity: String,
    pub category: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub file: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub line: Option<i64>,
}

/// `GET api/skills/hub/scan` response (mobile `SkillScanResponse`
/// field-for-field): `identifier` required; `findings`/`severity_counts`
/// default to empty (the install UI gates on the verdict + findings).
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct SkillScanResponse {
    pub identifier: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub trust_level: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub verdict: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub summary: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub policy: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub policy_reason: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub findings: Vec<SkillScanFinding>,
    #[serde(default, skip_serializing_if = "std::collections::HashMap::is_empty")]
    pub severity_counts: std::collections::HashMap<String, i64>,
}

/// `GET api/skills/hub/preview` response (mobile `SkillHubPreviewResponse`
/// field-for-field): `name` + `skill_md` required, the rest defaulted "".
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct SkillHubPreviewResponse {
    pub name: String,
    pub skill_md: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub identifier: String,
    #[serde(default)]
    pub files: Vec<String>,
}

/// One hub source (mobile `SkillHubSource` field-for-field): `id` required.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct SkillHubSource {
    pub id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rate_limited: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub available: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub searchable: Option<bool>,
}

/// `GET api/skills/hub/sources` response (mobile `SkillHubSourcesResponse`
/// field-for-field): lists + index flag + the installed map.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct SkillHubSourcesResponse {
    #[serde(default)]
    pub sources: Vec<SkillHubSource>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub index_available: Option<bool>,
    #[serde(default)]
    pub featured: Vec<HubSkill>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub installed: Option<std::collections::HashMap<String, SkillHubInstalledEntry>>,
}

/// `GET api/skills/content` response (mobile `SkillContentResponse`): BOTH
/// members required — the editor feed. Skill bodies are user text; callers
/// never log them at info level (they can carry workspace secrets).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SkillContentResponse {
    pub name: String,
    pub content: String,
}

/// `PUT api/skills/toggle` body (mobile `ToggleSkillRequest` field-for-field).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ToggleSkillRequest {
    pub name: String,
    pub enabled: bool,
}

/// `PUT api/skills/content` body (mobile `SaveSkillContentRequest`
/// field-for-field).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SaveSkillContentRequest {
    pub name: String,
    pub content: String,
}

/// `POST api/skills/hub/install` body (mobile `SkillHubInstallRequest`
/// field-for-field). Mobile never populates `profile` (the call sites send
/// only `identifier`); the field stays for gateways that read it.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct SkillHubInstallRequest {
    pub identifier: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub profile: Option<String>,
}

/// `POST api/skills/hub/uninstall` body (mobile `SkillHubUninstallRequest`
/// field-for-field); same never-populated `profile` note.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct SkillHubUninstallRequest {
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub profile: Option<String>,
}

impl RestClient {
    /// `GET api/skills` — the list rides a BARE JSON array (mobile
    /// `Response<List<Skill>>`).
    pub async fn get_skills(&self) -> Result<Vec<Skill>, RestError> {
        self.request_json(reqwest::Method::GET, "api/skills", &[], None)
            .await
    }

    /// `PUT api/skills/toggle` (mobile `Response<Unit>` — any 2xx, body
    /// never parsed).
    pub async fn toggle_skill(&self, request: ToggleSkillRequest) -> Result<(), RestError> {
        let body = serde_json::to_value(&request).map_err(|e| RestError::Decode {
            message: e.to_string(),
        })?;
        self.request_unit(reqwest::Method::PUT, "api/skills/toggle", &[], Some(body))
            .await
    }

    /// `PUT api/skills/lock` (mobile `Response<LockSkillResponse>`). The
    /// caller checks `ok` and that `name` matches before trusting `locked`.
    pub async fn lock_skill(
        &self,
        request: LockSkillRequest,
    ) -> Result<LockSkillResponse, RestError> {
        let body = serde_json::to_value(&request).map_err(|e| RestError::Decode {
            message: e.to_string(),
        })?;
        self.request_json(reqwest::Method::PUT, "api/skills/lock", &[], Some(body))
            .await
    }

    /// `GET api/skills/content?name=<name>` (mobile `Response<SkillContentResponse>).
    pub async fn get_skill_content(&self, name: &str) -> Result<SkillContentResponse, RestError> {
        let query = [("name", Some(name.to_owned()))];
        self.request_json(reqwest::Method::GET, "api/skills/content", &query, None)
            .await
    }

    /// `PUT api/skills/content` (mobile `Response<Unit>` — the editor's save).
    pub async fn save_skill_content(
        &self,
        request: SaveSkillContentRequest,
    ) -> Result<(), RestError> {
        let body = serde_json::to_value(&request).map_err(|e| RestError::Decode {
            message: e.to_string(),
        })?;
        self.request_unit(reqwest::Method::PUT, "api/skills/content", &[], Some(body))
            .await
    }

    /// `GET api/skills/hub/search?q=<q>[&source=&limit=]` — `q` always sent;
    /// `source`/`limit` omitted when None (Retrofit null-query parity). The
    /// mobile UI passes only `q` (`SkillsViewModel.searchHub`).
    pub async fn search_skills_hub(
        &self,
        q: &str,
        source: Option<&str>,
        limit: Option<i64>,
    ) -> Result<SkillHubSearchResponse, RestError> {
        let query = [
            ("q", Some(q.to_owned())),
            ("source", source.map(ToOwned::to_owned)),
            ("limit", limit.map(|l| l.to_string())),
        ];
        self.request_json(reqwest::Method::GET, "api/skills/hub/search", &query, None)
            .await
    }

    /// `GET api/skills/hub/preview?identifier=<identifier>`.
    pub async fn preview_hub_skill(
        &self,
        identifier: &str,
    ) -> Result<SkillHubPreviewResponse, RestError> {
        let query = [("identifier", Some(identifier.to_owned()))];
        self.request_json(reqwest::Method::GET, "api/skills/hub/preview", &query, None)
            .await
    }

    /// `GET api/skills/hub/scan?identifier=<identifier>` — the security
    /// scan that gates the install (mobile `SkillsViewModel.scanHubSkill`).
    pub async fn scan_hub_skill(&self, identifier: &str) -> Result<SkillScanResponse, RestError> {
        let query = [("identifier", Some(identifier.to_owned()))];
        self.request_json(reqwest::Method::GET, "api/skills/hub/scan", &query, None)
            .await
    }

    /// `POST api/skills/hub/install` → the generic [`ActionResponse`].
    pub async fn install_hub_skill(
        &self,
        request: SkillHubInstallRequest,
    ) -> Result<ActionResponse, RestError> {
        let body = serde_json::to_value(&request).map_err(|e| RestError::Decode {
            message: e.to_string(),
        })?;
        self.request_json(
            reqwest::Method::POST,
            "api/skills/hub/install",
            &[],
            Some(body),
        )
        .await
    }

    /// `POST api/skills/hub/uninstall` → the generic [`ActionResponse`].
    pub async fn uninstall_hub_skill(
        &self,
        request: SkillHubUninstallRequest,
    ) -> Result<ActionResponse, RestError> {
        let body = serde_json::to_value(&request).map_err(|e| RestError::Decode {
            message: e.to_string(),
        })?;
        self.request_json(
            reqwest::Method::POST,
            "api/skills/hub/uninstall",
            &[],
            Some(body),
        )
        .await
    }

    /// `GET api/skills/hub/sources` — hub source cards + the featured index.
    pub async fn get_skill_hub_sources(&self) -> Result<SkillHubSourcesResponse, RestError> {
        self.request_json(reqwest::Method::GET, "api/skills/hub/sources", &[], None)
            .await
    }

    /// `POST api/skills/hub/update` → the generic [`ActionResponse`]; the
    /// mobile call site sends the DEFAULT empty body `{}` (`@Body body:
    /// Map<String, String> = emptyMap()`), never a populated map.
    pub async fn update_skills_from_hub(&self) -> Result<ActionResponse, RestError> {
        self.request_json(
            reqwest::Method::POST,
            "api/skills/hub/update",
            &[],
            Some(Value::Object(serde_json::Map::new())),
        )
        .await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn skill_decodes_field_for_field_with_required_name_enabled() {
        let full: Skill = serde_json::from_value(serde_json::json!({
            "name": "nowcast", "description": "d", "category": "c", "enabled": true,
            "content": "# body", "source": "hub", "pinned": false,
            "linked_files": ["ref/a.md"]
        }))
        .unwrap();
        assert_eq!(full.name, "nowcast");
        assert!(full.enabled);
        assert_eq!(full.source.as_deref(), Some("hub"));
        assert_eq!(full.pinned, Some(false));
        assert_eq!(
            full.linked_files.as_deref(),
            Some(["ref/a.md".to_owned()].as_slice())
        );

        // required: name + enabled — absent ones are decode failures.
        assert!(serde_json::from_value::<Skill>(serde_json::json!({"enabled": true})).is_err());
        assert!(serde_json::from_value::<Skill>(serde_json::json!({"name": "n"})).is_err());
        let minimal: Skill =
            serde_json::from_value(serde_json::json!({"name": "n", "enabled": false})).unwrap();
        assert_eq!(minimal.content, None);
        assert_eq!(minimal.linked_files, None);
    }

    #[test]
    fn hub_search_response_decodes_with_defaults() {
        let r: SkillHubSearchResponse = serde_json::from_value(serde_json::json!({
            "results": [{"name": "weather", "identifier": "org/hub/weather",
                         "trust_level": "community", "tags": ["weather"]}],
            "source_counts": {"hub": 1},
            "timed_out": ["mcp"],
            "installed": {"weather": {"name": "weather", "trust_level": "community",
                                      "scan_verdict": "pass"}}
        }))
        .unwrap();
        assert_eq!(r.results.len(), 1);
        assert_eq!(r.results[0].identifier.as_deref(), Some("org/hub/weather"));
        assert_eq!(r.timed_out.as_deref(), Some(["mcp".to_owned()].as_slice()));
        let installed = r.installed.as_ref().unwrap();
        assert_eq!(installed["weather"].scan_verdict.as_deref(), Some("pass"));

        let minimal: SkillHubSearchResponse = serde_json::from_value(json_min()).unwrap();
        assert!(minimal.results.is_empty());
        assert_eq!(minimal.installed, None);
    }

    fn json_min() -> Value {
        serde_json::json!({"results": []})
    }

    #[test]
    fn scan_response_gates_on_verdict_and_findings() {
        let s: SkillScanResponse = serde_json::from_value(serde_json::json!({
            "identifier": "org/hub/weather", "verdict": "warn",
            "policy": "allow", "policy_reason": "network tool present",
            "findings": [{"severity": "medium", "category": "network",
                          "file": "SKILL.md", "line": 12}],
            "severity_counts": {"medium": 1}
        }))
        .unwrap();
        assert_eq!(s.verdict.as_deref(), Some("warn"));
        assert_eq!(s.findings[0].category, "network");
        assert_eq!(s.findings[0].line, Some(12));
        assert_eq!(s.severity_counts.get("medium"), Some(&1));

        // The bare `{"identifier": …}` shape decodes with empty
        // findings/counts (mobile defaults).
        let bare: SkillScanResponse =
            serde_json::from_value(serde_json::json!({"identifier": "i"})).unwrap();
        assert_eq!(bare.findings, Vec::new());
        assert_eq!(bare.severity_counts.len(), 0);
        assert!(serde_json::from_value::<SkillScanResponse>(serde_json::json!({})).is_err());
    }

    #[test]
    fn preview_response_defaults_bare_and_requires_both_core_fields() {
        let p: SkillHubPreviewResponse = serde_json::from_value(serde_json::json!({
            "name": "weather", "skill_md": "# Weather", "files": ["SKILL.md"]
        }))
        .unwrap();
        assert_eq!(p.description, "");
        assert_eq!(p.identifier, "");
        assert_eq!(p.files, ["SKILL.md".to_owned()]);
        assert!(
            serde_json::from_value::<SkillHubPreviewResponse>(serde_json::json!({"name": "x"}))
                .is_err()
        );
        assert!(
            serde_json::from_value::<SkillHubPreviewResponse>(
                serde_json::json!({"skill_md": "# x"})
            )
            .is_err()
        );
    }

    #[test]
    fn sources_response_decodes_featured_and_index_availability() {
        let s: SkillHubSourcesResponse = serde_json::from_value(serde_json::json!({
            "sources": [{"id": "hub", "label": "Hermes Hub", "rate_limited": false,
                         "available": true, "searchable": true}],
            "index_available": true,
            "featured": [{"name": "kanban"}]
        }))
        .unwrap();
        assert_eq!(s.sources[0].id, "hub");
        assert_eq!(s.sources[0].available, Some(true));
        assert_eq!(s.index_available, Some(true));
        assert_eq!(s.featured[0].name, "kanban");

        let empty: SkillHubSourcesResponse = serde_json::from_value(serde_json::json!({})).unwrap();
        assert_eq!(empty, SkillHubSourcesResponse::default());
        assert!(
            serde_json::from_value::<SkillHubSource>(serde_json::json!({"label": "x"})).is_err()
        );
    }

    #[test]
    fn skill_content_round_trips_both_members() {
        let r: SkillContentResponse = serde_json::from_value(serde_json::json!({
            "name": "nowcast", "content": "# body"
        }))
        .unwrap();
        assert_eq!(r.name, "nowcast");
        assert!(
            serde_json::from_value::<SkillContentResponse>(serde_json::json!({"name": "n"}))
                .is_err()
        );
        assert!(
            serde_json::from_value::<SkillContentResponse>(serde_json::json!({"content": "c"}))
                .is_err()
        );
    }

    #[test]
    fn hub_requests_serialize_only_populated_members() {
        let install: Value = serde_json::to_value(SkillHubInstallRequest {
            identifier: "org/hub/weather".into(),
            profile: None,
        })
        .unwrap();
        assert_eq!(
            install,
            serde_json::json!({"identifier": "org/hub/weather"})
        );

        let uninstall: Value = serde_json::to_value(SkillHubUninstallRequest {
            name: "weather".into(),
            profile: Some("work".into()),
        })
        .unwrap();
        assert_eq!(
            uninstall,
            serde_json::json!({"name": "weather", "profile": "work"})
        );

        let toggle: Value = serde_json::to_value(ToggleSkillRequest {
            name: "nowcast".into(),
            enabled: false,
        })
        .unwrap();
        assert_eq!(
            toggle,
            serde_json::json!({"name": "nowcast", "enabled": false})
        );

        // An install with an EMPTY identifier still rides the key (mobile has
        // no encodeDefaults-skip on it — identifier is a REQUIRED ctor arg).
        let empty: Value = serde_json::to_value(SkillHubInstallRequest::default()).unwrap();
        assert_eq!(empty, serde_json::json!({"identifier": ""}));
    }

    #[test]
    fn lock_skill_wire_shapes_match_mobile() {
        // Request: `profile` omitted when unset (mobile sends it only when known).
        let req = serde_json::to_value(LockSkillRequest {
            name: "nowcast".into(),
            locked: true,
            profile: None,
        })
        .unwrap();
        assert_eq!(req, serde_json::json!({"name": "nowcast", "locked": true}));
        // Response: all three keys required; a missing `locked` is a decode error.
        let resp: LockSkillResponse = serde_json::from_value(
            serde_json::json!({"ok": true, "name": "nowcast", "locked": true}),
        )
        .unwrap();
        assert!(resp.ok && resp.locked);
        assert!(
            serde_json::from_value::<LockSkillResponse>(
                serde_json::json!({"ok": true, "name": "nowcast"})
            )
            .is_err()
        );
        // The list row: `locked` absent reads as None (pre-lock gateways).
        let row: Skill =
            serde_json::from_value(serde_json::json!({"name": "a", "enabled": true})).unwrap();
        assert_eq!(row.locked, None);
        let locked: Skill = serde_json::from_value(
            serde_json::json!({"name": "a", "enabled": true, "locked": true}),
        )
        .unwrap();
        assert_eq!(locked.locked, Some(true));
    }
}
