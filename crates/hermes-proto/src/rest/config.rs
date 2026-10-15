//! REST config core client (E3.1): `api/config*`, `api/env*`,
//! `api/credentials/pool`, `api/gateway/restart`, `api/actions/<name>/status`
//! — the typed surface every E3 screen section shares. Verbatim mobile
//! ground truth: `data/remote/HermesApiService.kt` (`:546-572`, `:817-833`,
//! `:929-942`, `:422-429`, `:1010-1015`) + the `data/model/` structs; the
//! traced table and the two card-table corrections (restart, pool DELETE)
//! live in `docs/protocol-notes.md` §"E3.1 config core typed surface".
//!
//! Surface notes: NO change-push events exist for any of these families —
//! they are REST manual-refresh with post-action re-list (fixture
//! `x-notifications` carries no `config.changed`/`env.changed`/…; pinned by
//! `tests/contract_drift.rs`). The raw config payload is YAML (`yaml_text`
//! request / `yaml` response) — the Rust names follow the wire, never
//! "toml". 401 → typed [`RestError::AuthExpired`], no retry (T4 policy).

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use std::collections::HashMap;

use crate::rest::RestClient;

// ── Config (saved config map + raw editor + schema) ─────────────────────────

/// `GET api/config` / `GET api/config/raw` raw-editor response is YAML:
/// mobile `RawConfigResponse{path, yaml}` (`data/model/Config.kt`).
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct RawConfigResponse {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub yaml: Option<String>,
}

/// `PUT api/config/raw` body (mobile `UpdateRawConfigRequest`): the payload
/// is YAML text. `profile` omitted when None (kotlinx encodeDefaults parity).
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct UpdateRawConfigRequest {
    pub yaml_text: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub profile: Option<String>,
}

/// One field descriptor of the config schema (mobile `SchemaField`):
/// Kotlin `type` is REQUIRED (absent key fails the decode);
/// `searchable`/`clearable` default false.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct SchemaField {
    /// Kotlin property `type` (Rust keyword) — wire key `type`.
    #[serde(rename = "type")]
    pub field_type: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub category: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub options: Option<Vec<String>>,
    #[serde(default)]
    pub searchable: bool,
    #[serde(default)]
    pub clearable: bool,
}

/// `GET api/config/schema` response (mobile `ConfigSchemaResponse`):
/// `fields` and `category_order` are both required on the wire (Kotlin has
/// no defaults — absent keys fail the decode). Values keyed in a plain
/// `HashMap` — `serde_json::Map` is only usable with `Value` values.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ConfigSchemaResponse {
    pub fields: HashMap<String, SchemaField>,
    pub category_order: Vec<String>,
}

/// `PUT api/config` body (mobile `ConfigUpdateRequest`): a map of arbitrary
/// JSON key → value (values are `JsonElement` on mobile), `profile` optional.
/// Map backing is order-free JSON; serde_json's BTreeMap backing sends
/// alphabetically (client-side shape, documented in protocol-notes).
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct ConfigUpdateRequest {
    #[serde(default)]
    pub config: Map<String, Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub profile: Option<String>,
}

// ── Env vars ────────────────────────────────────────────────────────────────

/// One env-var row of `GET api/env` (mobile `EnvVarConfig` field-for-field):
/// `is_set` and `is_password` are REQUIRED (absent keys fail the decode,
/// mobile decode exception parity); `redacted_value` is the masked
/// placeholder (secret values ride only
/// [`RestClient::reveal_env_var`]'s answer and are never logged).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EnvVarConfig {
    pub is_set: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub redacted_value: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub category: Option<String>,
    pub is_password: bool,
}

/// `PUT api/env` body (mobile `EnvVarUpdate`).
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct EnvVarUpdate {
    pub key: String,
    pub value: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub profile: Option<String>,
}

/// `DELETE api/env` body (mobile `EnvVarDeleteRequest`): the @HTTP
/// DELETE with `hasBody = true` — see [`RestClient::delete_env_var`].
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct EnvVarDeleteRequest {
    pub key: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub profile: Option<String>,
}

/// `POST api/env/reveal` body (mobile `EnvVarRevealRequest`).
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct EnvVarRevealRequest {
    pub key: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub profile: Option<String>,
}

/// `POST api/env/reveal` response (mobile `EnvVarRevealResponse`):
/// `value` is a live secret — the typed client decodes it verbatim for the
/// caller; it must never reach a log line (house rule).
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct EnvVarRevealResponse {
    pub key: String,
    pub value: String,
}

// ── Credential pool ─────────────────────────────────────────────────────────

/// `GET api/credentials/pool` response (mobile `CredentialPoolResponse.kt`
/// field-for-field).
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct CredentialPoolResponse {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub providers: Option<Vec<CredentialPoolProvider>>,
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct CredentialPoolProvider {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provider: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub entries: Option<Vec<CredentialPoolEntry>>,
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct CredentialPoolEntry {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub index: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    /// Masked preview (e.g. `…last4`); never a full credential.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub token_preview: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub auth_type: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_status: Option<String>,
}

/// `POST api/credentials/pool` body (mobile `CredentialPoolAddRequest`):
/// the Kotlin property `apiKey` serializes as `api_key` (SerialName + the
/// REST Json SnakeCase strategy agree) — the Rust field carries the wire
/// name directly. Values ride this body only; never logged.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct CredentialPoolAddRequest {
    pub provider: String,
    pub api_key: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
}

// ── Action responses (gateway restart / status; shared with post-setup) ─────

/// Generic action answer (mobile `ActionResponse` field-for-field): all
/// members optional; the restart endpoint answers the `{ok, pid, name}`
/// projection.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct ActionResponse {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub archive: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ok: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pid: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub uploaded_bytes: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub update_command: Option<String>,
}

/// `GET api/actions/{name}/status` response (mobile
/// `ActionStatusResponse.kt` field-for-field).
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct ActionStatusResponse {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub exit_code: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lines: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pid: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub running: Option<bool>,
}

impl RestClient {
    /// `GET api/config` — the saved-config map (mobile `getConfig` /
    /// `getSavedConfig` merged per the card: one typed method with an
    /// optional `profile` pair, omitted when `None`). `include_defaults`
    /// (getSavedConfig's other query arg) has no desktop consumer and is
    /// not ported (recorded delta, protocol-notes).
    pub async fn get_config(
        &self,
        profile: Option<&str>,
    ) -> Result<Map<String, Value>, crate::rest::RestError> {
        self.request_json(
            reqwest::Method::GET,
            "api/config",
            &[("profile", profile.map(str::to_owned))],
            None,
        )
        .await
    }

    /// `PUT api/config` — update a batch of config keys (any 2xx is success;
    /// mobile `Response<Unit>`).
    pub async fn update_config(
        &self,
        request: ConfigUpdateRequest,
    ) -> Result<(), crate::rest::RestError> {
        let body = serde_json::to_value(&request).map_err(|e| crate::rest::RestError::Decode {
            message: e.to_string(),
        })?;
        self.request_unit(reqwest::Method::PUT, "api/config", &[], Some(body))
            .await
    }

    /// `GET api/config/raw`.
    pub async fn get_raw_config(&self) -> Result<RawConfigResponse, crate::rest::RestError> {
        self.request_json(reqwest::Method::GET, "api/config/raw", &[], None)
            .await
    }

    /// `PUT api/config/raw` — write raw YAML text (any 2xx is success).
    pub async fn update_raw_config(
        &self,
        request: UpdateRawConfigRequest,
    ) -> Result<(), crate::rest::RestError> {
        let body = serde_json::to_value(&request).map_err(|e| crate::rest::RestError::Decode {
            message: e.to_string(),
        })?;
        self.request_unit(reqwest::Method::PUT, "api/config/raw", &[], Some(body))
            .await
    }

    /// `GET api/config/schema`.
    pub async fn get_config_schema(&self) -> Result<ConfigSchemaResponse, crate::rest::RestError> {
        self.request_json(reqwest::Method::GET, "api/config/schema", &[], None)
            .await
    }

    /// `GET api/config/defaults` — defaults keyed by config key, each an
    /// arbitrary JSON element.
    pub async fn get_config_defaults(&self) -> Result<Map<String, Value>, crate::rest::RestError> {
        self.request_json(reqwest::Method::GET, "api/config/defaults", &[], None)
            .await
    }

    /// `GET api/env` — the env-var map (mobile `Map<String, EnvVarConfig>`;
    /// `serde_json::Map` only exists for `Value`-valued maps, so this is a
    /// plain `HashMap`).
    pub async fn get_env_vars(
        &self,
    ) -> Result<HashMap<String, EnvVarConfig>, crate::rest::RestError> {
        self.request_json(reqwest::Method::GET, "api/env", &[], None)
            .await
    }

    /// `PUT api/env` — set one env var (any 2xx is success).
    pub async fn update_env_var(
        &self,
        request: EnvVarUpdate,
    ) -> Result<(), crate::rest::RestError> {
        let body = serde_json::to_value(&request).map_err(|e| crate::rest::RestError::Decode {
            message: e.to_string(),
        })?;
        self.request_unit(reqwest::Method::PUT, "api/env", &[], Some(body))
            .await
    }

    /// `DELETE api/env` — remove one env var. The endpoint carries a JSON
    /// BODY (mobile `@HTTP(method = "DELETE", hasBody = true)`,
    /// `HermesApiService.kt:830-833`): reqwest's `.delete()` convenience
    /// cannot attach one, so the method is built explicitly via
    /// [`RestClient::request_unit`] with `Method::DELETE`.
    pub async fn delete_env_var(
        &self,
        request: EnvVarDeleteRequest,
    ) -> Result<(), crate::rest::RestError> {
        let body = serde_json::to_value(&request).map_err(|e| crate::rest::RestError::Decode {
            message: e.to_string(),
        })?;
        self.request_unit(reqwest::Method::DELETE, "api/env", &[], Some(body))
            .await
    }

    /// `POST api/env/reveal` — decode the live value for one env var. The
    /// answer carries a SECRET: callers surface it in UI only; nothing
    /// writes it to a log (house rule).
    pub async fn reveal_env_var(
        &self,
        request: EnvVarRevealRequest,
    ) -> Result<EnvVarRevealResponse, crate::rest::RestError> {
        let body = serde_json::to_value(&request).map_err(|e| crate::rest::RestError::Decode {
            message: e.to_string(),
        })?;
        self.request_json(reqwest::Method::POST, "api/env/reveal", &[], Some(body))
            .await
    }

    /// `GET api/credentials/pool` — grouped masked previews.
    pub async fn get_credential_pool(
        &self,
    ) -> Result<CredentialPoolResponse, crate::rest::RestError> {
        self.request_json(reqwest::Method::GET, "api/credentials/pool", &[], None)
            .await
    }

    /// `POST api/credentials/pool` — add one entry (the wire key for the
    /// credential is `api_key`); answers the generic [`ActionResponse`].
    pub async fn add_credential_pool_entry(
        &self,
        request: CredentialPoolAddRequest,
    ) -> Result<ActionResponse, crate::rest::RestError> {
        let body = serde_json::to_value(&request).map_err(|e| crate::rest::RestError::Decode {
            message: e.to_string(),
        })?;
        self.request_json(
            reqwest::Method::POST,
            "api/credentials/pool",
            &[],
            Some(body),
        )
        .await
    }

    /// `DELETE api/credentials/pool/{provider}/{index}` — answers
    /// `ActionResponse` (mobile `:938-942`).
    pub async fn remove_credential_pool_entry(
        &self,
        provider: &str,
        index: i64,
    ) -> Result<ActionResponse, crate::rest::RestError> {
        self.request_json(
            reqwest::Method::DELETE,
            &format!("api/credentials/pool/{provider}/{index}"),
            &[],
            None,
        )
        .await
    }

    /// `POST api/gateway/restart` — kick off a background `hermes gateway
    /// restart`. Always sends an EXPLICIT `{}` JSON body: the mobile
    /// surface posts bodyless (`Response<Unit>`) while backend revisions
    /// disagree about body models — `{}` satisfies both (route without a
    /// body model ignores it; documented in protocol-notes). Answers the
    /// `{ok, pid, name}` projection of [`ActionResponse`].
    pub async fn restart_gateway(&self) -> Result<ActionResponse, crate::rest::RestError> {
        self.request_json(
            reqwest::Method::POST,
            "api/gateway/restart",
            &[],
            Some(serde_json::json!({})),
        )
        .await
    }

    /// `GET api/actions/{name}/status` — the action log poller. Mobile's
    /// Retrofit default `@Query("lines") Int = 200` is ALWAYS sent
    /// (default values are values, never omissions — logs E1.4 rule);
    /// `None` sends `lines=200`, `Some(n)` overrides (mobile's three call
    /// sites all ride the default).
    pub async fn get_action_status(
        &self,
        name: &str,
        lines: Option<i64>,
    ) -> Result<ActionStatusResponse, crate::rest::RestError> {
        self.request_json(
            reqwest::Method::GET,
            &format!("api/actions/{name}/status"),
            &[("lines", Some(lines.unwrap_or(200).to_string()))],
            None,
        )
        .await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn schema_field_carries_the_type_wire_name() {
        // Kotlin `type` is REQUIRED; searchable/clearable default false.
        let field: SchemaField =
            serde_json::from_value(serde_json::json!({"type": "string", "searchable": true}))
                .unwrap();
        assert_eq!(field.field_type, "string");
        assert!(field.searchable);
        assert!(!field.clearable);
        assert!(
            serde_json::from_value::<SchemaField>(serde_json::json!({"searchable": false}))
                .is_err(),
            "missing type must reject (mobile required field)"
        );

        let schema: ConfigSchemaResponse = serde_json::from_value(serde_json::json!({
            "fields": {
                "model": {"type": "string", "category": "models", "clearable": true,
                          "options": ["gpt", "claude"]},
                "yolo": {"type": "boolean"}
            },
            "category_order": ["models", "misc"]
        }))
        .unwrap();
        assert_eq!(schema.category_order, vec!["models", "misc"]);
        let model = schema.fields.get("model").unwrap();
        assert_eq!(model.field_type, "string");
        assert_eq!(model.category.as_deref(), Some("models"));
        let yolo = schema.fields.get("yolo").unwrap();
        assert_eq!(yolo.field_type, "boolean");
        assert!(!yolo.searchable, "default false");
        assert!(
            serde_json::from_value::<ConfigSchemaResponse>(serde_json::json!({
                "fields": {}
            }))
            .is_err(),
            "missing category_order must reject"
        );
    }

    #[test]
    fn raw_config_shapes_use_yaml_not_toml() {
        let raw: RawConfigResponse = serde_json::from_value(serde_json::json!({
            "path": "/home/me/.hermes/config.yaml", "yaml": "model: gpt\n"
        }))
        .unwrap();
        assert_eq!(raw.yaml.as_deref(), Some("model: gpt\n"));

        // Request: yaml_text required, profile omitted when None.
        let req: Value = serde_json::to_value(UpdateRawConfigRequest {
            yaml_text: "model: gpt".into(),
            profile: None,
        })
        .unwrap();
        assert_eq!(req, serde_json::json!({"yaml_text": "model: gpt"}));
        let scoped: Value = serde_json::to_value(UpdateRawConfigRequest {
            yaml_text: "model: gpt".into(),
            profile: Some("work".into()),
        })
        .unwrap();
        assert_eq!(
            scoped,
            serde_json::json!({"yaml_text": "model: gpt", "profile": "work"})
        );
    }

    #[test]
    fn env_var_config_requires_is_set_and_is_password() {
        let var: EnvVarConfig = serde_json::from_value(serde_json::json!({
            "is_set": true, "redacted_value": "sk-…ab12", "is_password": true
        }))
        .unwrap();
        assert!(var.is_set && var.is_password);
        assert_eq!(var.redacted_value.as_deref(), Some("sk-…ab12"));
        assert!(
            serde_json::from_value::<EnvVarConfig>(serde_json::json!({"is_set": true})).is_err(),
            "missing is_password must reject"
        );
        assert!(
            serde_json::from_value::<EnvVarConfig>(serde_json::json!({"is_password": false}))
                .is_err(),
            "missing is_set must reject"
        );

        // Env request shapes: key (+value) required, profile optional.
        let update: Value = serde_json::to_value(EnvVarUpdate {
            key: "ANTHROPIC_API_KEY".into(),
            value: "sk-example".into(),
            profile: Some("work".into()),
        })
        .unwrap();
        assert_eq!(
            update,
            serde_json::json!({"key": "ANTHROPIC_API_KEY", "value": "sk-example", "profile": "work"})
        );
        let delete: Value = serde_json::to_value(EnvVarDeleteRequest {
            key: "K".into(),
            profile: None,
        })
        .unwrap();
        assert_eq!(delete, serde_json::json!({"key": "K"}));
    }

    #[test]
    fn credential_pool_add_request_serializes_the_api_key_wire_name() {
        let req: Value = serde_json::to_value(CredentialPoolAddRequest {
            provider: "openrouter".into(),
            api_key: "sk-example-not-a-secret".into(),
            label: Some("work".into()),
        })
        .unwrap();
        assert_eq!(
            req,
            serde_json::json!({"provider": "openrouter", "api_key": "sk-example-not-a-secret", "label": "work"})
        );
        let minimal: Value = serde_json::to_value(CredentialPoolAddRequest {
            provider: "openrouter".into(),
            api_key: "sk-example-not-a-secret".into(),
            label: None,
        })
        .unwrap();
        assert_eq!(
            minimal,
            serde_json::json!({"provider": "openrouter", "api_key": "sk-example-not-a-secret"})
        );
    }

    #[test]
    fn credential_pool_and_action_models_decode_tolerantly() {
        // Full + minimal projections of the pool response.
        let pool: CredentialPoolResponse = serde_json::from_value(serde_json::json!({
            "providers": [{
                "provider": "openrouter",
                "entries": [{"index": 0, "label": "work", "token_preview": "…ab12",
                             "auth_type": "api_key", "last_status": "ok"},
                            {"index": 1}]
            }]
        }))
        .unwrap();
        let providers = pool.providers.unwrap();
        assert_eq!(providers[0].provider.as_deref(), Some("openrouter"));
        assert_eq!(providers[0].entries.as_ref().unwrap().len(), 2);
        assert_eq!(providers[0].entries.as_ref().unwrap()[1].label, None);
        // Missing providers key = tolerant read (Nothing yet listed).
        let empty: CredentialPoolResponse = serde_json::from_value(serde_json::json!({})).unwrap();
        assert!(empty.providers.is_none());

        // ActionResponse: restart projection + the backup-style fields.
        let restart: ActionResponse = serde_json::from_value(serde_json::json!({
            "ok": true, "pid": 12345, "name": "gateway-restart"
        }))
        .unwrap();
        assert_eq!(restart.ok, Some(true));
        assert_eq!(restart.pid, Some(12345));
        assert_eq!(restart.name.as_deref(), Some("gateway-restart"));
        let action: ActionResponse = serde_json::from_value(serde_json::json!({
            "ok": false, "error": "boom", "uploaded_bytes": 7,
            "update_command": "hermes update", "archive": "a.tar.gz"
        }))
        .unwrap();
        assert_eq!(action.ok, Some(false));
        assert_eq!(action.uploaded_bytes, Some(7));

        // ActionStatus: all members optional.
        let status: ActionStatusResponse = serde_json::from_value(serde_json::json!({
            "exit_code": 0, "lines": ["step 1"], "name": "gateway-restart",
            "pid": 9, "running": false
        }))
        .unwrap();
        assert_eq!(
            status.lines.as_deref(),
            Some(["step 1".to_owned()].as_slice())
        );
        assert!(matches!(
            status,
            ActionStatusResponse {
                running: Some(false),
                ..
            }
        ));
        let bare: ActionStatusResponse = serde_json::from_value(serde_json::json!({})).unwrap();
        assert!(bare.exit_code.is_none() && bare.lines.is_none());
    }
}
