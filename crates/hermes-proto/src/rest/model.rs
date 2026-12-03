//! REST model/toolsets/providers client (E3.2): `api/model/*`,
//! `api/tools/toolsets*`, `api/providers/oauth*` and the model-screen subset
//! of `api/profiles/*` — the verbatim mobile surface
//! (`data/remote/HermesApiService.kt:314/314/650-670/498-529/780-812` +
//! `data/model/{Toolset,ToolsetConfig,ModelInfoResponse,ModelOption,
//! ModelAssignment,OAuthProvider,Profile}.kt`), tables pinned in
//! `docs/protocol-notes.md` §"E3.2 model/toolsets/providers typed surface".
//!
//! Naming rule (mobile `OkHttpProvider.kt`): the REST Json runs
//! `JsonNamingStrategy.SnakeCase` + `ignoreUnknownKeys` + kotlinx
//! `encodeDefaults = false` — camelCase Kotlin properties spell snake_case
//! wire keys here, Kotlin-default request members never ride the wire (e.g.
//! `confirm_expensive_model = false`, `degraded_reference_policy = "loud"`),
//! and non-null members WITHOUT defaults serialize even as `""` (the aux
//! reset-all call sends `provider: "", model: ""`). No change-push events
//! exist for this surface (fixture `x-notifications`): clients re-list after
//! every action — nothing here subscribes.
//!
//! NO UI/engine here: the status tail behind the toolset post-setup spawn is
//! E3.1's `get_action_status` (`src/rest/config.rs`); the WS `model.options`
//! result REUSES [`ModelOptionsResponse`] (mobile `ModelOptionsRepository`
//! decodes the JsonElement passthrough into the REST class).

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::rest::RestClient;

// ── Model capabilities + info (mobile `data/model/ModelOption.kt`,
//    `ModelInfoResponse.kt`) ────────────────────────────────────────────────

/// Per-model capability flags for BOTH surfaces: the REST
/// `api/model/info` payload and the per-model maps inside
/// [`ModelProvider`] (mobile `ModelCapabilities`, one class used by
/// both — the WS contract's strict 4-field row is the subset and unknown
/// extras decode away). The newer `supports_*` spellings and the legacy
/// flags coexist on the wire; [`ModelCapabilities::reasoning_support`]
/// implements mobile's `reasoningSupport` alias rule.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct ModelCapabilities {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fast: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reasoning: Option<bool>,
    /// Daybreak eligibility (mobile `ModelCapabilities.daybreak`, #420): the
    /// account's catalog lists this model for `daybreak_blue`. True means the
    /// profile-wide Daybreak switch may be shown; it does NOT mean Daybreak is
    /// on (that is `config.get` key `daybreak`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub daybreak: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub can_disable_reasoning: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub supports_tools: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub supports_vision: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub supports_reasoning: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub context_window: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_output_tokens: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model_family: Option<String>,
}

impl ModelCapabilities {
    /// Mobile `reasoningSupport` (ModelOption.kt): the newer spelling wins,
    /// the legacy `reasoning` flag is the fallback.
    pub fn reasoning_support(&self) -> Option<bool> {
        self.supports_reasoning.or(self.reasoning)
    }

    /// Mobile `mergedWithCanonical` (ModelOption.kt): per field, the
    /// canonical catalog row wins when present; the legacy
    /// fast/reasoning/can_disable_reasoning flags always ride the catalog
    /// (`this`) row verbatim. `canonical: None` keeps `self` unchanged.
    pub fn merged_with_canonical(
        &self,
        canonical: Option<&ModelCapabilities>,
    ) -> ModelCapabilities {
        let merged = |a: Option<bool>, b: Option<bool>| b.or(a);
        let merged_i = |a: Option<i64>, b: Option<i64>| b.or(a);
        let merged_s = |a: Option<String>, b: Option<&String>| b.map(ToOwned::to_owned).or(a);
        let canonical = canonical.cloned().unwrap_or_default();
        ModelCapabilities {
            fast: self.fast,
            reasoning: self.reasoning,
            daybreak: self.daybreak,
            can_disable_reasoning: self.can_disable_reasoning,
            supports_tools: merged(self.supports_tools, canonical.supports_tools),
            supports_vision: merged(self.supports_vision, canonical.supports_vision),
            supports_reasoning: merged(self.supports_reasoning, canonical.supports_reasoning),
            context_window: merged_i(self.context_window, canonical.context_window),
            max_output_tokens: merged_i(self.max_output_tokens, canonical.max_output_tokens),
            model_family: merged_s(self.model_family.clone(), canonical.model_family.as_ref()),
        }
    }
}

/// `GET api/model/info` response (mobile `ModelInfoResponse.kt`,
/// field-for-field): PUBLIC endpoint (no auth required — live gateway,
/// 2026-07-25). `effective_context_length` is the authoritative full window;
/// per-session used tokens ride the chat surface, not this response.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct ModelInfoResponse {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provider: Option<String>,
    /// Context window the runtime resolved from the provider catalog.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub auto_context_length: Option<i64>,
    /// User-configured override (0 when unset).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub config_context_length: Option<i64>,
    /// Effective context window actually in use (max of auto/config + caps).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub effective_context_length: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub capabilities: Option<ModelCapabilities>,
}

// ── Model options / provider catalog (mobile `ModelOption.kt`) ──────────────

/// `GET api/model/options` response — AND the WS `model.options` result's
/// typed reader (mobile `ModelOptionsRepository` decodes the JsonElement
/// passthrough into this same class; the WS shape's top-level
/// `model`/`provider` keys decode away as unknown extras). `providers` is
/// required on both transports.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct ModelOptionsResponse {
    pub providers: Vec<ModelProvider>,
    /// The profile's CONFIGURED default (contract `ModelOptionsResult.provider`
    /// / `.model`, both optional on the wire; `docs/protocol-notes.md`). Empty
    /// or absent when the gateway has no default. Not the REST
    /// `api/model/auxiliary` `main` pair — that one is a different endpoint.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provider: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
}

/// One provider row (mobile `ModelProvider`, field-for-field): `slug` +
/// `name` required, everything else nullable. The fixture's WS row carries
/// more fields (aliases, api_url, key_env, featured_models, pricing, …) —
/// deliberately unparsed (tolerant-reader rule; typed when a card needs one).
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct ModelProvider {
    pub slug: String,
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub is_current: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub is_user_defined: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub models: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub total_models: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub authenticated: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub auth_type: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub warning: Option<String>,
    /// Per-model capability map (model name → row, BTreeMap for the
    /// deterministic picker order the desktop reads).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub capabilities: Option<BTreeMap<String, ModelCapabilities>>,
    /// Subscription / quota windows (mobile `ProviderUsage`, #1576).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub usage: Option<ProviderUsage>,
    /// Active rate-limit cooldown (mobile `ProviderLimit`, #1576).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub limit: Option<ProviderLimit>,
}

/// Mobile `ProviderUsage`: the provider's usage windows.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct ProviderUsage {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub windows: Option<Vec<UsageWindow>>,
}

/// Mobile `UsageWindow`: one quota window. `used_percent` is 0–100.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct UsageWindow {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub used_percent: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resets_at: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scope: Option<String>,
}

/// Mobile `ProviderLimit`: a cooldown. `scope == "models"` with a non-empty
/// `models` map limits only those models, not the whole provider.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct ProviderLimit {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resets_at: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scope: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub models: Option<BTreeMap<String, String>>,
}

/// Mobile `withModelInfoCapabilities` (ModelOption.kt): enrich the matching
/// provider's per-model capabilities from the `api/model/info` payload — the
/// canonical row wins per field ([`ModelCapabilities::merged_with_canonical`]
/// over the provider's existing entry, the canonical row itself when absent).
/// Provider must match the info row case-INSENSITIVELY and list the model;
/// when nothing matched, the input list is returned untouched (mobile
/// identity branch).
pub fn with_model_info_capabilities(
    providers: &[ModelProvider],
    info: Option<&ModelInfoResponse>,
) -> Vec<ModelProvider> {
    let info = match info {
        Some(info) => info,
        None => return providers.to_vec(),
    };
    let provider_slug = info.provider.as_deref().filter(|p| !p.is_empty());
    let model_name = info.model.as_deref().filter(|m| !m.is_empty());
    let (Some(provider_slug), Some(model_name)) = (provider_slug, model_name) else {
        return providers.to_vec();
    };
    let Some(canonical) = info.capabilities.as_ref() else {
        return providers.to_vec();
    };
    let mut changed = false;
    let enriched = providers
        .iter()
        .map(|provider| {
            let matches = provider.slug.eq_ignore_ascii_case(provider_slug)
                && provider
                    .models
                    .as_ref()
                    .is_some_and(|models| models.iter().any(|m| m == model_name));
            if !matches {
                return provider.clone();
            }
            changed = true;
            let mut copy = provider.clone();
            let caps = provider
                .capabilities
                .as_ref()
                .and_then(|caps| caps.get(model_name));
            let merged = match caps {
                Some(caps) => caps.merged_with_canonical(Some(canonical)),
                None => canonical.clone(),
            };
            copy.capabilities
                .get_or_insert_with(BTreeMap::new)
                .insert(model_name.to_owned(), merged);
            copy
        })
        .collect::<Vec<_>>();
    if changed {
        enriched
    } else {
        providers.to_vec()
    }
}

// ── Auxiliary assignments + MoA (mobile `data/model/ModelAssignment.kt`) ───

/// One auxiliary-task assignment (mobile `AuxiliaryTaskAssignment`): the
/// member names are already snake_case on the wire.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct AuxiliaryTaskAssignment {
    pub task: String,
    pub provider: String,
    pub model: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub base_url: Option<String>,
}

/// `GET api/model/auxiliary` response (mobile `AuxiliaryModelsResponse`):
/// the aux rows plus the CURRENT main assignment (both Kotlin non-null
/// without defaults → required).
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct AuxiliaryModelsResponse {
    pub tasks: Vec<AuxiliaryTaskAssignment>,
    pub main: MainModelAssignment,
}

/// The main model pair (mobile `MainModelAssignment`).
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct MainModelAssignment {
    pub provider: String,
    pub model: String,
}

/// One MoA slot (mobile `MoaModelSlot`): `provider` + `model` required (no
/// Kotlin defaults — they serialize even as ""), `reasoning_effort` optional,
/// `enabled` Kotlin-defaults TRUE so missing decodes true and `false` rides
/// while `true` never does (kotlinx `encodeDefaults = false`).
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct MoaModelSlot {
    pub provider: String,
    pub model: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reasoning_effort: Option<String>,
    #[serde(default = "kotlin_true", skip_serializing_if = "kotlin_is_true")]
    pub enabled: bool,
}

impl MoaModelSlot {
    /// The kotlinx response default the config struct omits:
    /// `MoaModelSlot("", "")` (enabled: true).
    pub fn kotlin_default() -> Self {
        Self {
            provider: String::new(),
            model: String::new(),
            reasoning_effort: None,
            enabled: true,
        }
    }
}

/// `MoaConfigPreset` (mobile field-for-field): slot list + aggregator,
/// temperatures (`null = omitted from API calls — the provider default`,
/// also the Kotlin decode defaults), `degraded_reference_policy`
/// Kotlin-defaults "loud", `max_tokens` 4096, `enabled` true — every KOTLIN
/// DEFAULT omits itself from request bodies and fills itself when a payload
/// omits it (kotlinx `encodeDefaults = false` + `@Serializable` default
/// decode parity).
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct MoaConfigPreset {
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub reference_models: Vec<MoaModelSlot>,
    pub aggregator: MoaModelSlot,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reference_temperature: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub aggregator_temperature: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reference_timeout: Option<f64>,
    #[serde(default = "kotlin_loud", skip_serializing_if = "kotlin_is_loud")]
    pub degraded_reference_policy: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fanout: Option<String>,
    #[serde(default = "kotlin_4096", skip_serializing_if = "kotlin_is_4096")]
    pub max_tokens: i64,
    #[serde(default = "kotlin_true", skip_serializing_if = "kotlin_is_true")]
    pub enabled: bool,
}

/// `GET api/model/moa` response — AND the `PUT api/model/moa` request body
/// (mobile `saveMoaModels` `@Body body: MoaConfigResponse` round-trips the
/// whole config, not just a preset). Every Kotlin-defaulted member omits
/// itself from the PUT body: an all-defaults config serializes as `{}`.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct MoaConfigResponse {
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub default_preset: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub active_preset: String,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub presets: BTreeMap<String, MoaConfigPreset>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub reference_models: Vec<MoaModelSlot>,
    /// The response-level convenience slot (Kotlin default
    /// `MoaModelSlot("", "")` — decode fills it; the default value never
    /// rides the PUT body).
    #[serde(
        default = "MoaModelSlot::kotlin_default",
        skip_serializing_if = "kotlin_is_default_slot"
    )]
    pub aggregator: MoaModelSlot,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reference_temperature: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub aggregator_temperature: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reference_timeout: Option<f64>,
    #[serde(default = "kotlin_loud", skip_serializing_if = "kotlin_is_loud")]
    pub degraded_reference_policy: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fanout: Option<String>,
    #[serde(default = "kotlin_4096", skip_serializing_if = "kotlin_is_4096")]
    pub max_tokens: i64,
    #[serde(default = "kotlin_true", skip_serializing_if = "kotlin_is_true")]
    pub enabled: bool,
}

// Kotlin initializer parity for the omission/default helpers above:
fn kotlin_true() -> bool {
    true
}
fn kotlin_is_true(v: &bool) -> bool {
    *v
}
/// Kotlin `degraded_reference_policy = "loud"` — decode default + the value
/// that never rides a request body.
fn kotlin_loud() -> String {
    "loud".to_owned()
}
fn kotlin_is_loud(v: &str) -> bool {
    v == "loud"
}
/// Kotlin `max_tokens = 4096` — decode default + omission rule.
fn kotlin_4096() -> i64 {
    4096
}
fn kotlin_is_4096(v: &i64) -> bool {
    *v == 4096
}
/// `MoaConfigResponse.aggregator`'s Kotlin default member value.
fn kotlin_is_default_slot(v: &MoaModelSlot) -> bool {
    *v == MoaModelSlot::kotlin_default()
}

/// `POST api/model/set` body (mobile `ModelAssignmentRequest`
/// field-for-field): `confirm_expensive_model` Kotlin-defaults false (omitted
/// unless the confirm-resend sets it true — `ModelViewModel.kt:340/:402`);
/// `scope`/`provider`/`model` are required and serialize ALWAYS, even as ""
/// (the aux reset-all call `ModelViewModel.kt:518` rides exactly that);
/// `base_url`/`task` ride only when set.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct ModelAssignmentRequest {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub confirm_expensive_model: Option<bool>,
    pub scope: String,
    pub provider: String,
    pub model: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub base_url: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub task: Option<String>,
}

/// `POST api/model/set` response (mobile `ModelAssignmentResponse`):
/// `confirm_required`/`confirm_message` drive the expensive-model confirm
/// dialog; `tasks` lists the aux scope reset.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct ModelAssignmentResponse {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub confirm_message: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub confirm_required: Option<bool>,
    #[serde(default)]
    pub ok: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scope: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provider: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tasks: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reset: Option<bool>,
}

// ── Profiles — the model-screen subset (mobile `Profile.kt:12-16/267-295`) ──

/// `GET api/profiles` response (mobile `ProfilesResponse`): the
/// worker-profile list the model screen picks from. `profiles` required.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct ProfilesResponse {
    #[serde(default)]
    pub profiles: Vec<ProfileInfo>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bot_mode_protocol: Option<bool>,
}

/// The worker-profile row SUBSET the model screen consumes (mobile
/// `ProfileInfo` name/pick find + provider/model match cues, `ModelViewModel
/// .kt:161` + `ModelScreen.kt:629/:830`): `name` required, `model`/`provider`
/// optional. The REST row carries a much richer mobile shape (path,
/// is_default, description/ui_meta, canonical_session, …) — deliberately
/// unparsed here (tolerant-reader deltas; typed when a consumer card needs
/// it).
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct ProfileInfo {
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provider: Option<String>,
}

/// `GET api/profiles/active` response (mobile `ActiveProfileResponse`):
/// `active` is the name the screens match against the list rows.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct ActiveProfileResponse {
    pub active: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub current: Option<String>,
}

/// `POST api/profiles/active` body (mobile `SetActiveProfileRequest`).
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct SetActiveProfileRequest {
    pub name: String,
}

/// `PUT api/profiles/{name}/model` body (mobile `UpdateProfileModelRequest`,
/// `ModelViewModel.kt:627` — `Response<Unit>`).
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct UpdateProfileModelRequest {
    pub provider: String,
    pub model: String,
}

// ── Toolsets (mobile `data/model/Toolset.kt`) ───────────────────────────────

/// One toolset row (`Toolset`, mobile field-for-field): `name` + `enabled`
/// required (Kotlin non-null without defaults), the rest nullable.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct Toolset {
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    pub enabled: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub available: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub configured: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tools: Option<Vec<String>>,
}

/// `PUT api/tools/toolsets/{name}` body (`ToolsetToggleRequest`): `enabled`
/// required; `profile` exists on the mobile class but NO mobile call site
/// sets it — carried for the scoped desktop callers.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct ToolsetToggleRequest {
    pub enabled: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub profile: Option<String>,
}

// ── Per-toolset management (mobile `data/model/ToolsetConfig.kt`; backend
//    contract verified there against hermes_cli/web_routers/tools.py) ───────

/// `GET api/tools/toolsets/{name}/config` response
/// (`ToolsetConfigResponse`): the provider matrix + key status; Kotlin
/// non-null-with-default members decode to their defaults (`has_category`
/// false, `providers` []). The web toolset additionally resolves the two
/// `active_*_backend` fields.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct ToolsetConfigResponse {
    pub name: String,
    #[serde(default)]
    pub has_category: bool,
    #[serde(default)]
    pub providers: Vec<ToolsetProvider>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub active_provider: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub active_search_backend: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub active_extract_backend: Option<String>,
}

impl ToolsetConfigResponse {
    /// Mobile's claimed default (first provider where `is_active || name ==
    /// active_provider`, else the first) — claimed once per detail view.
    pub fn default_expanded_provider(&self) -> Option<String> {
        self.providers
            .iter()
            .find(|p| p.is_active || Some(&p.name) == self.active_provider.as_ref())
            .or_else(|| self.providers.first())
            .map(|p| p.name.clone())
    }
}

/// One selectable provider row (`ToolsetProvider`): the list/flag members
/// are Kotlin non-null WITH defaults (empty list / false) — plain fields +
/// `#[serde(default)]`; the rest nullable.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct ToolsetProvider {
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub badge: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tag: Option<String>,
    #[serde(default)]
    pub env_vars: Vec<ToolsetEnvVar>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub post_setup: Option<String>,
    #[serde(default)]
    pub requires_nous_auth: bool,
    #[serde(default)]
    pub is_active: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub status: Option<String>,
}

/// One env-var row (`ToolsetEnvVar`): `key` required; `is_set` Kotlin
/// defaults false.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct ToolsetEnvVar {
    pub key: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub prompt: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default: Option<String>,
    #[serde(default)]
    pub is_set: bool,
}

/// `PUT api/tools/toolsets/{name}/provider` body
/// (`ToolsetProviderSelectRequest` — mobile sends provider only).
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct ToolsetProviderSelectRequest {
    pub provider: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub profile: Option<String>,
}

/// `PUT …/provider` response (`ToolsetProviderSelectResponse`):
/// `needs_nous_auth` — managed Nous rows without Portal entitlement write
/// the keys but stay inactive until sign-in.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct ToolsetProviderSelectResponse {
    #[serde(default)]
    pub ok: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provider: Option<String>,
    #[serde(default)]
    pub needs_nous_auth: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub feature: Option<String>,
}

/// `PUT api/tools/toolsets/{name}/env` body (`ToolsetEnvUpdateRequest`): the
/// keys validated against the toolset category's env-var allowlist,
/// blank values mean "leave unchanged" (never sent — the mobile VM guards
/// blank input); mobile saves ONE pair per call.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct ToolsetEnvUpdateRequest {
    pub env: BTreeMap<String, String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub profile: Option<String>,
}

/// `PUT …/env` response (`ToolsetEnvUpdateResponse`): list/map members are
/// Kotlin non-null WITH defaults.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct ToolsetEnvUpdateResponse {
    #[serde(default)]
    pub ok: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(default)]
    pub saved: Vec<String>,
    #[serde(default)]
    pub skipped: Vec<String>,
    #[serde(default)]
    pub is_set: BTreeMap<String, bool>,
}

/// `POST api/tools/toolsets/{name}/post-setup` body
/// (`ToolsetPostSetupRequest`): spawns `hermes tools post-setup <key>`.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct ToolsetPostSetupRequest {
    pub key: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub profile: Option<String>,
}

/// `POST …/post-setup` response (`ToolsetPostSetupResponse`): the screen
/// then tails E3.1's `get_action_status(name)` (~1.2 s cadence until
/// `running != true`, mobile `ToolsetDetailViewModel.kt:266-310`).
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct ToolsetPostSetupResponse {
    #[serde(default)]
    pub ok: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pid: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub key: Option<String>,
}

// ── OAuth providers (mobile `data/model/OAuthProvider.kt`) ──────────────────

/// Tolerant string-ish wire value (mobile `LenientStringSerializer`): a JSON
/// string, number or boolean carried in its primitive `content` form —
/// `expires_at`/`last_refresh` arrive as an ISO string OR a numeric epoch
/// depending on the credential source. `null`/non-primitive stays absent.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize)]
#[serde(transparent)]
pub struct LenientPrimitive(pub String);

impl<'de> Deserialize<'de> for LenientPrimitive {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        let value = serde_json::Value::deserialize(deserializer)?;
        let text = match value {
            serde_json::Value::String(s) => Some(s),
            serde_json::Value::Number(n) => Some(n.to_string()),
            serde_json::Value::Bool(b) => Some(b.to_string()),
            _ => None,
        };
        match text {
            Some(text) => Ok(Self(text)),
            None => Err(serde::de::Error::custom(
                "expected a JSON string, number or boolean",
            )),
        }
    }
}

/// One OAuth provider catalog entry (`OAuthProvider`; wire schema =
/// hermes_cli/web_server.py `list_oauth_providers`): `flow` is
/// "pkce" | "device_code" | "external".
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct OAuthProvider {
    pub id: String,
    pub name: String,
    /// Kotlin property `flow` (keyword in Rust) — wire key `flow`.
    pub flow: String,
    #[serde(default)]
    pub cli_command: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub docs_url: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub disconnect_hint: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub disconnect_command: Option<String>,
    #[serde(default = "kotlin_true")]
    pub disconnectable: bool,
    #[serde(default)]
    pub status: OAuthProviderStatus,
}

impl OAuthProvider {
    /// External providers never fire `POST …/start` from the app — the
    /// backend 400s them and the screen shows `cli_command` directly
    /// (mobile `ProvidersViewModel.startOAuthFlow`, first branch).
    pub fn flow_is_external(&self) -> bool {
        self.flow == "external"
    }
}

/// The per-provider credential status (`OAuthProviderStatus`):
/// `expires_at`/`last_refresh` decode through [`LenientPrimitive`]
/// (ISO string OR numeric epoch).
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct OAuthProviderStatus {
    #[serde(default)]
    pub logged_in: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_label: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub token_preview: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expires_at: Option<LenientPrimitive>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub has_refresh_token: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_refresh: Option<LenientPrimitive>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

/// `GET api/providers/oauth` response (`OAuthProvidersResponse`).
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct OAuthProvidersResponse {
    #[serde(default)]
    pub providers: Vec<OAuthProvider>,
}

/// `POST api/providers/oauth/{provider_id}/start` response
/// (`OAuthStartResponse`): ONE decoder for both flow shapes — pkce fills
/// `auth_url`, device_code fills `user_code`/`verification_url`/
/// `poll_interval`; `expires_in` is int seconds.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct OAuthStartResponse {
    #[serde(default)]
    pub session_id: String,
    #[serde(default)]
    pub flow: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub auth_url: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub user_code: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub verification_url: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expires_in: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub poll_interval: Option<i64>,
}

/// `POST api/providers/oauth/{provider_id}/submit` body
/// (`OAuthSubmitRequest`); mobile validates the code non-blank screen-side.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct OAuthSubmitRequest {
    pub session_id: String,
    pub code: String,
}

/// `POST …/submit` response (`OAuthSubmitResponse`).
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct OAuthSubmitResponse {
    #[serde(default)]
    pub ok: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub status: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
}

/// `GET api/providers/oauth/{provider_id}/poll/{session_id}` response
/// (`OAuthPollResponse`): `expires_at` is a FLOAT epoch (web_server.py
/// `time.time()`, Double?). States the screen acts on: `approved` → done,
/// `denied`/`expired`/`error` → failure, else keep polling (transient
/// failures never kill the flow unless a hard 4xx).
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct OAuthPollResponse {
    #[serde(default)]
    pub session_id: String,
    /// Kotlin default "pending" — missing decodes to the still-polling value.
    #[serde(default = "kotlin_pending")]
    pub status: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error_message: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expires_at: Option<f64>,
}

fn kotlin_pending() -> String {
    "pending".to_owned()
}

/// `DELETE api/providers/oauth/sessions/{session_id}` response
/// (`OAuthCancelResponse` — the flow-cancel; present in
/// `ProvidersViewModel.cancelOAuthFlow` though the card table omitted it).
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct OAuthCancelResponse {
    #[serde(default)]
    pub ok: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
}

// ── Typed REST calls (impl blocks on the T4 RestClient) ─────────────────────

impl RestClient {
    /// `GET api/model/info` — `?profile=` rides only when a scope is pinned
    /// (mobile `getModelInfoCall(requestScope.activeProfileId)`; Retrofit
    /// omits null queries). PUBLIC endpoint — credential-only when set.
    pub async fn get_model_info(
        &self,
        profile: Option<&str>,
    ) -> Result<ModelInfoResponse, crate::rest::RestError> {
        let query: &[(&str, Option<String>)] = &[("profile", profile.map(str::to_owned))];
        self.request_json(reqwest::Method::GET, "api/model/info", query, None)
            .await
    }

    /// `GET api/model/options` — BOTH bool pairs always sent (mobile
    /// defaults are real values, never omissions).
    pub async fn get_model_options(
        &self,
        refresh: bool,
        include_unconfigured: bool,
    ) -> Result<ModelOptionsResponse, crate::rest::RestError> {
        let query: &[(&str, Option<String>)] = &[
            ("refresh", Some(refresh.to_string())),
            (
                "include_unconfigured",
                Some(include_unconfigured.to_string()),
            ),
        ];
        self.request_json(reqwest::Method::GET, "api/model/options", query, None)
            .await
    }

    /// `GET api/model/auxiliary` — aux assignments + main pair.
    pub async fn get_auxiliary_models(
        &self,
    ) -> Result<AuxiliaryModelsResponse, crate::rest::RestError> {
        self.request_json(reqwest::Method::GET, "api/model/auxiliary", &[], None)
            .await
    }

    /// `GET api/model/moa`.
    pub async fn get_moa_models(&self) -> Result<MoaConfigResponse, crate::rest::RestError> {
        self.request_json(reqwest::Method::GET, "api/model/moa", &[], None)
            .await
    }

    /// `PUT api/model/moa` — the WHOLE config round-trips (mobile
    /// `saveMoaModels` `@Body MoaConfigResponse`); defaulted members never
    /// ride the body (kotlinx `encodeDefaults = false` parity).
    pub async fn save_moa_models(
        &self,
        config: &MoaConfigResponse,
    ) -> Result<MoaConfigResponse, crate::rest::RestError> {
        let body = serde_json::to_value(config).map_err(|e| crate::rest::RestError::Decode {
            message: e.to_string(),
        })?;
        self.request_json(reqwest::Method::PUT, "api/model/moa", &[], Some(body))
            .await
    }

    /// `POST api/model/set` — the four mobile intents carry: main,
    /// main+confirm (`confirm_expensive_model: true`), auxiliary+task, and
    /// the aux reset-all (`task: "__reset__"`, `provider: ""`, `model: ""`).
    pub async fn set_model_assignment(
        &self,
        request: &ModelAssignmentRequest,
    ) -> Result<ModelAssignmentResponse, crate::rest::RestError> {
        let body = serde_json::to_value(request).map_err(|e| crate::rest::RestError::Decode {
            message: e.to_string(),
        })?;
        self.request_json(reqwest::Method::POST, "api/model/set", &[], Some(body))
            .await
    }

    /// `GET api/profiles` — the worker-profile list (model-screen pick).
    pub async fn get_profiles(&self) -> Result<ProfilesResponse, crate::rest::RestError> {
        self.request_json(reqwest::Method::GET, "api/profiles", &[], None)
            .await
    }

    /// `GET api/profiles/active`.
    pub async fn get_active_profile(
        &self,
    ) -> Result<ActiveProfileResponse, crate::rest::RestError> {
        self.request_json(reqwest::Method::GET, "api/profiles/active", &[], None)
            .await
    }

    /// `POST api/profiles/active` — switch the active profile (`Response<Unit>`:
    /// any 2xx is success, the body is never parsed).
    pub async fn set_active_profile(&self, name: &str) -> Result<(), crate::rest::RestError> {
        let body = serde_json::to_value(SetActiveProfileRequest {
            name: name.to_owned(),
        })
        .map_err(|e| crate::rest::RestError::Decode {
            message: e.to_string(),
        })?;
        self.request_unit(
            reqwest::Method::POST,
            "api/profiles/active",
            &[],
            Some(body),
        )
        .await
    }

    /// `PUT api/profiles/{name}/model` — the profile model write
    /// (`Response<Unit>`; the UI re-lists aux + profiles after, mobile
    /// `ModelViewModel.selectModel` → `loadQuick`).
    pub async fn update_profile_model(
        &self,
        name: &str,
        request: &UpdateProfileModelRequest,
    ) -> Result<(), crate::rest::RestError> {
        let body = serde_json::to_value(request).map_err(|e| crate::rest::RestError::Decode {
            message: e.to_string(),
        })?;
        self.request_unit(
            reqwest::Method::PUT,
            &format!("api/profiles/{name}/model"),
            &[],
            Some(body),
        )
        .await
    }

    /// `GET api/tools/toolsets` — bare JSON array.
    pub async fn get_toolsets(&self) -> Result<Vec<Toolset>, crate::rest::RestError> {
        self.request_json(reqwest::Method::GET, "api/tools/toolsets", &[], None)
            .await
    }

    /// `PUT api/tools/toolsets/{name}` — toggle (`Response<Unit>`).
    pub async fn toggle_toolset(
        &self,
        name: &str,
        request: &ToolsetToggleRequest,
    ) -> Result<(), crate::rest::RestError> {
        let body = serde_json::to_value(request).map_err(|e| crate::rest::RestError::Decode {
            message: e.to_string(),
        })?;
        self.request_unit(
            reqwest::Method::PUT,
            &format!("api/tools/toolsets/{name}"),
            &[],
            Some(body),
        )
        .await
    }

    /// `GET api/tools/toolsets/{name}/config`.
    pub async fn get_toolset_config(
        &self,
        name: &str,
    ) -> Result<ToolsetConfigResponse, crate::rest::RestError> {
        self.request_json(
            reqwest::Method::GET,
            &format!("api/tools/toolsets/{name}/config"),
            &[],
            None,
        )
        .await
    }

    /// `PUT api/tools/toolsets/{name}/provider` — backend row switch.
    pub async fn select_toolset_provider(
        &self,
        name: &str,
        request: &ToolsetProviderSelectRequest,
    ) -> Result<ToolsetProviderSelectResponse, crate::rest::RestError> {
        let body = serde_json::to_value(request).map_err(|e| crate::rest::RestError::Decode {
            message: e.to_string(),
        })?;
        self.request_json(
            reqwest::Method::PUT,
            &format!("api/tools/toolsets/{name}/provider"),
            &[],
            Some(body),
        )
        .await
    }

    /// `PUT api/tools/toolsets/{name}/env` — save (one pair per call on
    /// mobile); the response names the skipped keys.
    pub async fn save_toolset_env(
        &self,
        name: &str,
        request: &ToolsetEnvUpdateRequest,
    ) -> Result<ToolsetEnvUpdateResponse, crate::rest::RestError> {
        let body = serde_json::to_value(request).map_err(|e| crate::rest::RestError::Decode {
            message: e.to_string(),
        })?;
        self.request_json(
            reqwest::Method::PUT,
            &format!("api/tools/toolsets/{name}/env"),
            &[],
            Some(body),
        )
        .await
    }

    /// `POST api/tools/toolsets/{name}/post-setup` — spawn the backend's
    /// install hook; the caller tails E3.1's
    /// [`crate::rest::RestClient::get_action_status`] on the returned name.
    pub async fn run_toolset_post_setup(
        &self,
        name: &str,
        request: &ToolsetPostSetupRequest,
    ) -> Result<ToolsetPostSetupResponse, crate::rest::RestError> {
        let body = serde_json::to_value(request).map_err(|e| crate::rest::RestError::Decode {
            message: e.to_string(),
        })?;
        self.request_json(
            reqwest::Method::POST,
            &format!("api/tools/toolsets/{name}/post-setup"),
            &[],
            Some(body),
        )
        .await
    }

    /// `GET api/providers/oauth` — the catalog + credential status.
    pub async fn get_oauth_providers(
        &self,
    ) -> Result<OAuthProvidersResponse, crate::rest::RestError> {
        self.request_json(reqwest::Method::GET, "api/providers/oauth", &[], None)
            .await
    }

    /// `DELETE api/providers/oauth/{provider_id}` — disconnect
    /// (`Response<Unit>`; `_require_token`-gated on the dashboard).
    pub async fn disconnect_oauth_provider(
        &self,
        provider_id: &str,
    ) -> Result<(), crate::rest::RestError> {
        self.request_unit(
            reqwest::Method::DELETE,
            &format!("api/providers/oauth/{provider_id}"),
            &[],
            None,
        )
        .await
    }

    /// `POST api/providers/oauth/{provider_id}/start` — begin the
    /// `pkce`/`device_code` flow (NO request body; external providers must
    /// never reach this — the screen shows `cli_command` instead).
    pub async fn start_oauth_login(
        &self,
        provider_id: &str,
    ) -> Result<OAuthStartResponse, crate::rest::RestError> {
        self.request_json(
            reqwest::Method::POST,
            &format!("api/providers/oauth/{provider_id}/start"),
            &[],
            None,
        )
        .await
    }

    /// `POST api/providers/oauth/{provider_id}/submit` — deliver the code.
    pub async fn submit_oauth_code(
        &self,
        provider_id: &str,
        request: &OAuthSubmitRequest,
    ) -> Result<OAuthSubmitResponse, crate::rest::RestError> {
        let body = serde_json::to_value(request).map_err(|e| crate::rest::RestError::Decode {
            message: e.to_string(),
        })?;
        self.request_json(
            reqwest::Method::POST,
            &format!("api/providers/oauth/{provider_id}/submit"),
            &[],
            Some(body),
        )
        .await
    }

    /// `GET api/providers/oauth/{provider_id}/poll/{session_id}` — the
    /// device-flow poll (TOKENLESS on the dashboard — read-only session
    /// state; the typed client still stamps its credential when one is set).
    pub async fn poll_oauth_session(
        &self,
        provider_id: &str,
        session_id: &str,
    ) -> Result<OAuthPollResponse, crate::rest::RestError> {
        self.request_json(
            reqwest::Method::GET,
            &format!("api/providers/oauth/{provider_id}/poll/{session_id}"),
            &[],
            None,
        )
        .await
    }

    /// `DELETE api/providers/oauth/sessions/{session_id}` — cancel the
    /// device-flow session (gated; present on mobile
    /// `ProvidersViewModel.cancelOAuthFlow`).
    pub async fn cancel_oauth_session(
        &self,
        session_id: &str,
    ) -> Result<OAuthCancelResponse, crate::rest::RestError> {
        self.request_json(
            reqwest::Method::DELETE,
            &format!("api/providers/oauth/sessions/{session_id}"),
            &[],
            None,
        )
        .await
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{Value, json};

    #[test]
    fn moa_config_request_round_trip_omits_kotlin_defaults() {
        // An all-defaults config serializes as `{}` (kotlinx
        // encodeDefaults = false parity; the card's table simplified the PUT
        // body to MoaConfigPreset — the mobile @Body is the whole response).
        let empty: MoaConfigResponse = serde_json::from_value(json!({})).unwrap();
        assert_eq!(serde_json::to_value(&empty).unwrap(), json!({}));

        // Non-default members ride; defaults stay off the wire (aggregator's
        // `enabled: true` IS the Kotlin default → omitted inside the slot
        // object; the reference slot's explicit false rides).
        let config = MoaConfigResponse {
            reference_models: vec![MoaModelSlot {
                provider: "nous".into(),
                model: "m1".into(),
                reasoning_effort: None,
                enabled: false,
            }],
            aggregator: MoaModelSlot {
                provider: "nous".into(),
                model: "m2".into(),
                reasoning_effort: Some("high".into()),
                enabled: true,
            },
            degraded_reference_policy: "silent".into(),
            max_tokens: 8192,
            enabled: false,
            ..Default::default()
        };
        assert_eq!(
            serde_json::to_value(&config).unwrap(),
            json!({
                "reference_models": [
                    {"provider": "nous", "model": "m1", "enabled": false}
                ],
                "aggregator": {
                    "provider": "nous", "model": "m2",
                    "reasoning_effort": "high"
                },
                "degraded_reference_policy": "silent",
                "max_tokens": 8192,
                "enabled": false
            }),
            "aggregator's provider/model required members ride; enabled=true \
             defaults omitted; temperatures null = omitted"
        );
    }

    #[test]
    fn moa_decode_reads_backend_defaults() {
        let config: MoaConfigResponse = serde_json::from_value(json!({
            "default_preset": "fast", "active_preset": "fast",
            "reference_temperature": 0.7, "fanout": "parallel"
        }))
        .unwrap();
        assert_eq!(
            config.degraded_reference_policy, "loud",
            "missing = the Kotlin default (decode parity)"
        );
        assert_eq!(config.max_tokens, 4096);
        assert!(config.enabled);
        assert_eq!(config.default_preset, "fast");
        assert_eq!(config.reference_temperature, Some(0.7));
        // The response-level convenience slot decodes to the Kotlin default.
        assert_eq!(config.aggregator, MoaModelSlot::kotlin_default());
    }

    #[test]
    fn model_assignment_bodies_match_the_mobile_call_sites() {
        // Main picker (:340): flag false omitted from the wire.
        let main: Value = serde_json::to_value(ModelAssignmentRequest {
            scope: "main".into(),
            provider: "nous".into(),
            model: "m".into(),
            ..Default::default()
        })
        .unwrap();
        assert_eq!(
            main,
            json!({"scope": "main", "provider": "nous", "model": "m"})
        );

        // Confirm-resend (:402).
        let confirmed: Value = serde_json::to_value(ModelAssignmentRequest {
            confirm_expensive_model: Some(true),
            scope: "main".into(),
            provider: "nou".into(),
            model: "m".into(),
            ..Default::default()
        })
        .unwrap();
        assert_eq!(confirmed.get("confirm_expensive_model"), Some(&json!(true)));

        // Aux reset-all (:518): "" members REQUIRED and riding.
        let reset: Value = serde_json::to_value(ModelAssignmentRequest {
            scope: "auxiliary".into(),
            task: Some("__reset__".into()),
            provider: String::new(),
            model: String::new(),
            ..Default::default()
        })
        .unwrap();
        assert_eq!(
            reset,
            json!({"scope": "auxiliary", "task": "__reset__", "provider": "", "model": ""})
        );

        // Response decodes.
        let got: ModelAssignmentResponse = serde_json::from_value(json!({
            "ok": true, "scope": "auxiliary", "reset": true,
            "tasks": ["vision", "web_search"], "confirm_required": false
        }))
        .unwrap();
        assert!(got.ok);
        assert_eq!(got.reset, Some(true));
        assert_eq!(
            got.tasks.as_deref().map(|t| t.len()),
            Some(2),
            "tasks: [] rides the aux reset"
        );
    }

    #[test]
    fn reasoning_alias_and_merge_follow_mobile() {
        let caps = ModelCapabilities {
            supports_reasoning: None,
            reasoning: Some(true),
            ..Default::default()
        };
        assert_eq!(caps.reasoning_support(), Some(true), "legacy fallback");
        let newer = ModelCapabilities {
            supports_reasoning: Some(false),
            reasoning: Some(true),
            ..Default::default()
        };
        assert_eq!(
            newer.reasoning_support(),
            Some(false),
            "the newer spelling wins"
        );

        // merged_with_canonical: canonical wins per field; fast stays.
        let catalog = ModelCapabilities {
            fast: Some(true),
            supports_tools: Some(false),
            context_window: Some(8192),
            ..Default::default()
        };
        let canonical = ModelCapabilities {
            supports_tools: Some(true),
            context_window: Some(131072),
            model_family: Some("glm".into()),
            ..Default::default()
        };
        let merged = catalog.merged_with_canonical(Some(&canonical));
        assert_eq!(merged.supports_tools, Some(true));
        assert_eq!(merged.context_window, Some(131072));
        assert_eq!(merged.model_family.as_deref(), Some("glm"));
        assert_eq!(merged.fast, Some(true), "fast rides the catalog row");
        assert_eq!(
            catalog.merged_with_canonical(None),
            catalog,
            "canonical absent = unchanged"
        );
    }

    #[test]
    fn with_model_info_capabilities_enriches_the_matching_provider() {
        let info = ModelInfoResponse {
            model: Some("glm-x".into()),
            provider: Some("nous".into()),
            capabilities: Some(ModelCapabilities {
                context_window: Some(200_000),
                ..Default::default()
            }),
            ..Default::default()
        };
        let providers = vec![ModelProvider {
            slug: "Nous".into(),
            name: "Nous".into(),
            models: Some(vec!["glm-x".into(), "other".into()]),
            capabilities: Some(BTreeMap::from([(
                "glm-x".into(),
                ModelCapabilities {
                    supports_vision: Some(true),
                    ..Default::default()
                },
            )])),
            ..Default::default()
        }];
        let enriched = with_model_info_capabilities(&providers, Some(&info));
        let caps = &enriched[0].capabilities.as_ref().unwrap()["glm-x"];
        assert_eq!(caps.context_window, Some(200_000), "canonical wins");
        assert_eq!(
            caps.supports_vision,
            Some(true),
            "per-model value kept otherwise"
        );

        // Case-insensitive slug + no other provider touched + identity when
        // nothing matched.
        assert_eq!(with_model_info_capabilities(&providers, None), providers);
        assert_eq!(
            with_model_info_capabilities(&[], Some(&info)),
            Vec::<ModelProvider>::new()
        );
    }

    #[test]
    fn oauth_lenient_fields_accept_string_number_and_boolean() {
        let provider: OAuthProvider = serde_json::from_value(json!({
            "id": "nous", "name": "Nous", "flow": "pkce",
            "cli_command": "hermes provider login", "docs_url": "https://d",
            "disconnect_hint": "h", "disconnect_command": "c",
            "disconnectable": true,
            "status": {
                "logged_in": true, "source": "env", "source_label": "Env",
                "token_preview": "sk-…", "expires_at": "2026-10-15T00:00:00Z",
                "has_refresh_token": true,
                "last_refresh": 1781234567890i64
            }
        }))
        .unwrap();
        assert_eq!(
            provider.status.expires_at.as_ref().map(|v| v.0.clone()),
            Some("2026-10-15T00:00:00Z".into())
        );
        assert_eq!(
            provider.status.last_refresh.as_ref().map(|v| v.0.clone()),
            Some("1781234567890".into()),
            "numeric epoch → its string form (LenientStringSerializer)"
        );
        assert!(provider.status.logged_in);
        assert_eq!(provider.docs_url.as_deref(), Some("https://d"));
        assert_eq!(
            provider.cli_command, "hermes provider login",
            "cli_command: no Kotlin default here (\"\") — present when sent"
        );
        assert!(provider.disconnectable);

        // null stays absent (JsonNull branch).
        let minimal: OAuthProvider = serde_json::from_value(json!({
            "id": "anthropic", "name": "Anthropic", "flow": "device_code",
            "status": {"expires_at": null, "last_refresh": null}
        }))
        .unwrap();
        assert_eq!(minimal.status.expires_at, None);
        assert_eq!(minimal.status.last_refresh, None);
        assert!(!minimal.status.logged_in, "logged_in Kotlin default false");
        assert!(!minimal.flow_is_external());
        // Non-primitive is a decode error (mobile: JsonNull/non-primitive → null
        // is only null; arrays are invalid, mobile decode FAILS on the field).
        assert!(
            serde_json::from_value::<OAuthProvider>(json!({
                "id": "x", "name": "x", "flow": "pkce",
                "status": {"expires_at": ["nope"]}
            }))
            .is_err()
        );
        // Boolean content stringifies (JsonPrimitive content).
        let flagged: OAuthProvider = serde_json::from_value(json!({
            "id": "x", "name": "x", "flow": "external",
            "status": {"last_refresh": true}
        }))
        .unwrap();
        assert_eq!(
            flagged.status.last_refresh.as_ref().map(|v| v.0.clone()),
            Some("true".into())
        );
        assert!(flagged.flow_is_external());
    }

    #[test]
    fn oauth_flow_shapes_decode_into_one_struct() {
        let pkce: OAuthStartResponse = serde_json::from_value(json!({
            "session_id": "s-1", "flow": "pkce",
            "auth_url": "https://auth/x", "expires_in": 900
        }))
        .unwrap();
        assert_eq!(pkce.flow, "pkce");
        assert_eq!(pkce.auth_url.as_deref(), Some("https://auth/x"));
        assert_eq!(pkce.user_code, None);

        let device: OAuthStartResponse = serde_json::from_value(json!({
            "session_id": "s-2", "flow": "device_code",
            "user_code": "WDJB-MJHT", "verification_url": "https://verify",
            "expires_in": 1800, "poll_interval": 5
        }))
        .unwrap();
        assert_eq!(device.user_code.as_deref(), Some("WDJB-MJHT"));
        assert_eq!(device.poll_interval, Some(5));

        let poll: OAuthPollResponse = serde_json::from_value(json!({
            "session_id": "s-2", "status": "approved",
            "expires_at": 1781234567.89
        }))
        .unwrap();
        assert_eq!(poll.status, "approved");
        assert_eq!(poll.expires_at, Some(1781234567.89), "float epoch");
        let bare: OAuthPollResponse = serde_json::from_value(json!({})).unwrap();
        assert_eq!(bare.status, "pending", "Kotlin default");
    }

    #[test]
    fn toolset_rows_decode_snake_case_wire_keys() {
        let config: ToolsetConfigResponse = serde_json::from_value(json!({
            "name": "web", "has_category": true, "active_provider": "serper",
            "active_search_backend": "serper",
            "providers": [{
                "name": "serper", "badge": "b", "tag": "t",
                "env_vars": [{"key": "SERPER_API_KEY", "prompt": "p",
                              "url": "u", "default": "d", "is_set": true}],
                "post_setup": "serper", "requires_nous_auth": false,
                "is_active": true, "status": "ok"
            }]
        }))
        .unwrap();
        assert_eq!(config.name, "web");
        assert!(config.has_category);
        let provider = &config.providers[0];
        assert_eq!(provider.env_vars[0].key, "SERPER_API_KEY");
        assert_eq!(
            provider.env_vars[0].default.as_deref(),
            Some("d"),
            "wire key `default` (Kotlin keyword-free)"
        );
        assert_eq!(provider.post_setup.as_deref(), Some("serper"));
        assert!(provider.is_active);
        assert_eq!(
            config.default_expanded_provider().as_deref(),
            Some("serper")
        );

        let empty: ToolsetConfigResponse = serde_json::from_value(json!({"name": "web"})).unwrap();
        assert_eq!(empty.default_expanded_provider(), None, "no providers");
        assert!(!empty.has_category);
        assert!(empty.providers.is_empty());

        let select: ToolsetProviderSelectResponse = serde_json::from_value(json!({
            "ok": true, "name": "web", "provider": "serper",
            "needs_nous_auth": true, "feature": "search"
        }))
        .unwrap();
        assert!(select.ok);
        assert!(select.needs_nous_auth);

        let env: ToolsetEnvUpdateResponse = serde_json::from_value(json!({
            "ok": true, "name": "web", "saved": ["SERPER_API_KEY"],
            "skipped": [], "is_set": {"SERPER_API_KEY": true}
        }))
        .unwrap();
        assert_eq!(env.saved.len(), 1);
        assert!(env.is_set["SERPER_API_KEY"]);

        // Bare toolset list decode.
        let list: Vec<Toolset> = serde_json::from_value(json!([
            {"name": "search", "enabled": true, "available": true, "configured": false,
             "tools": ["web.search"], "label": "Search", "description": "d"}
        ]))
        .unwrap();
        assert_eq!(list[0].name, "search");
        assert!(list[0].enabled);
        assert_eq!(list[0].configured, Some(false));
        // Required members reject when missing (mobile strictness).
        assert!(serde_json::from_value::<Toolset>(json!({"name": "x"})).is_err());
        assert!(serde_json::from_value::<Toolset>(json!({"enabled": true})).is_err());
    }

    #[test]
    fn request_bodies_carry_only_set_members() {
        assert_eq!(
            serde_json::to_value(ToolsetToggleRequest {
                enabled: true,
                profile: None
            })
            .unwrap(),
            json!({"enabled": true}),
            "mobile call site sends enabled only (ToolsetsViewModel.kt:85)"
        );
        let env: Value = serde_json::to_value(ToolsetEnvUpdateRequest {
            env: BTreeMap::from([("SERPER_API_KEY".to_string(), "v".to_string())]),
            profile: None,
        })
        .unwrap();
        assert_eq!(env, json!({"env": {"SERPER_API_KEY": "v"}}));
        let post_setup: Value = serde_json::to_value(ToolsetPostSetupRequest {
            key: "serper".into(),
            profile: None,
        })
        .unwrap();
        assert_eq!(post_setup, json!({"key": "serper"}));
        let post_spawn: ToolsetPostSetupResponse = serde_json::from_value(json!({
            "ok": true, "pid": 4242, "name": "tools-post-setup", "key": "serper"
        }))
        .unwrap();
        assert_eq!(post_spawn.pid, Some(4242));
        assert_eq!(post_spawn.name.as_deref(), Some("tools-post-setup"));
    }

    #[test]
    fn profile_subset_decodes_and_matches_active_rows() {
        let profiles: ProfilesResponse = serde_json::from_value(json!({
            "profiles": [
                {"name": "work", "provider": "nous", "model": "glm-x",
                 "path": "/p/work", "skill_count": 5},
                {"name": "home"}
            ],
            "bot_mode_protocol": true
        }))
        .unwrap();
        assert_eq!(profiles.profiles.len(), 2);
        assert_eq!(profiles.profiles[0].name, "work");
        assert_eq!(profiles.profiles[0].model.as_deref(), Some("glm-x"));
        assert_eq!(profiles.profiles[1].model, None);
        assert_eq!(profiles.bot_mode_protocol, Some(true));

        let active: ActiveProfileResponse =
            serde_json::from_value(json!({"active": "work", "current": "work"})).unwrap();
        assert_eq!(active.active, "work");
        let row = profiles
            .profiles
            .iter()
            .find(|p| p.name == active.active)
            .expect("active profile row found by name");
        assert_eq!(row.provider.as_deref(), Some("nous"));
    }
}
