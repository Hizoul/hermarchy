//! Chat model and reasoning pickers (QoL card Q23): the pure rules. No Qt,
//! no tokio. The engine publishes a [`ReasoningView`] in every snapshot; the
//! bridge serves the picker rows from the catalog and the reasoning levels
//! from the view's rule.
//!
//! Mobile sources (read-only `../hermes_mobile`): `ui/chat/components/ComposerToolbar.kt`
//! (the pill, the level menu, `buildReasoningLabel`), `ui/chat/ChatViewModel.kt`
//! (`REASONING_EFFORT_LEVELS`, `handleReasoningSlashCommand`) and
//! `ui/kanban/KanbanModelOverride.kt` (`supportedKanbanReasoningEfforts`, the
//! same supported / can-disable rule). The level names and labels are mobile's.

use hermes_proto::rest::{ModelCapabilities, ModelOptionsResponse, ModelProvider};
use serde_json::{Value, json};

use crate::model::capability_cues;

/// Wire level names in mobile's order, with the composer label (mobile
/// `buildReasoningLabel`: "Med" for medium, "XHigh", ...).
pub const REASONING_LEVELS: [(&str, &str); 8] = [
    ("none", "None"),
    ("minimal", "Minimal"),
    ("low", "Low"),
    ("medium", "Med"),
    ("high", "High"),
    ("xhigh", "XHigh"),
    ("max", "Max"),
    ("ultra", "Ultra"),
];

/// True when `value` (any case) is one of the wire level names.
pub fn is_reasoning_level(value: &str) -> bool {
    REASONING_LEVELS
        .iter()
        .any(|(wire, _)| wire.eq_ignore_ascii_case(value))
}

/// What the model allows: mobile `supportedKanbanReasoningEfforts` with
/// `reasoningSupport` (absent = supported) and `can_disable_reasoning`
/// (absent = can disable). Unknown capabilities give the full scale.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReasoningRule {
    pub supported: bool,
    pub can_disable: bool,
    /// The offered wire levels, in order. Empty when reasoning is unsupported.
    pub levels: Vec<&'static str>,
}

pub fn reasoning_rule(caps: Option<&ModelCapabilities>) -> ReasoningRule {
    let supported = caps.and_then(ModelCapabilities::reasoning_support) != Some(false);
    let can_disable = caps.and_then(|c| c.can_disable_reasoning) != Some(false);
    let levels = REASONING_LEVELS
        .iter()
        .map(|(wire, _)| *wire)
        .filter(|wire| supported && (can_disable || *wire != "none"))
        .collect();
    ReasoningRule {
        supported,
        can_disable,
        levels,
    }
}

/// The picker's one-line hint (mobile ComposerToolbar's level-menu notes).
pub fn reasoning_hint(rule: &ReasoningRule) -> &'static str {
    if !rule.supported {
        "no reasoning parameter for this model"
    } else if !rule.can_disable {
        "reasoning always on"
    } else {
        ""
    }
}

/// The composer label for a wire level (mobile `buildReasoningLabel`). An
/// unknown level shows as typed.
pub fn level_label(level: &str) -> String {
    REASONING_LEVELS
        .iter()
        .find(|(wire, _)| wire.eq_ignore_ascii_case(level))
        .map(|(_, label)| (*label).to_owned())
        .unwrap_or_else(|| level.to_owned())
}

/// The reasoning side of the composer pill and the state it reads.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReasoningView {
    /// The session's effort as the gateway last reported it.
    pub level: Option<String>,
    /// A `config.set` for this level is in flight (mobile `pendingReasoningLevel`).
    pub pending: Option<String>,
    pub rule: ReasoningRule,
}

impl Default for ReasoningView {
    fn default() -> Self {
        Self {
            level: None,
            pending: None,
            rule: reasoning_rule(None),
        }
    }
}

impl ReasoningView {
    /// The pill text: "No reasoning" when the model takes no reasoning
    /// parameter, the target level while a write is in flight, else the
    /// current level ("Default" when none is known).
    pub fn pill_label(&self) -> String {
        if !self.rule.supported {
            return "No reasoning".to_owned();
        }
        if let Some(pending) = &self.pending {
            return level_label(pending);
        }
        match &self.level {
            Some(level) => level_label(level),
            None => "Default".to_owned(),
        }
    }
}

/// The capabilities of the session's model. `session_model` is the label the
/// engine shows: `provider/model`, or a bare model name when the provider is
/// unknown. None when the catalog does not list the model (full scale).
pub fn find_caps<'a>(
    providers: &'a [ModelProvider],
    session_model: Option<&str>,
) -> Option<&'a ModelCapabilities> {
    let label = session_model?.trim();
    if label.is_empty() {
        return None;
    }
    if let Some((slug, model)) = label.split_once('/')
        && let Some(provider) = providers.iter().find(|p| p.slug.eq_ignore_ascii_case(slug))
        && let Some(caps) = provider.capabilities.as_ref().and_then(|m| m.get(model))
    {
        return Some(caps);
    }
    providers
        .iter()
        .find_map(|p| p.capabilities.as_ref().and_then(|m| m.get(label)))
}

/// The session model label after a switch (mobile `"$provider/$model"`).
pub fn session_label(provider: &str, model: &str) -> String {
    format!("{provider}/{model}")
}

/// The `config.set` key `model` value for a picker choice. The gateway reads
/// the flags from the value (mobile `sendSlashModel` builds the same line).
pub fn model_set_value(provider: &str, model: &str) -> String {
    format!("{model} --provider {provider} --session")
}

/// The configured default as a session label (`provider/model`, the same
/// form as a switch), from `model.options`' top-level `provider` / `model`
/// (contract `ModelOptionsResult`). None when the gateway names no model.
pub fn default_label(catalog: &ModelOptionsResponse) -> Option<String> {
    let model = catalog
        .model
        .as_deref()
        .map(str::trim)
        .filter(|m| !m.is_empty())?;
    match catalog
        .provider
        .as_deref()
        .map(str::trim)
        .filter(|p| !p.is_empty())
    {
        Some(provider) => Some(session_label(provider, model)),
        None => Some(model.to_owned()),
    }
}

/// Does the header label name this catalog model? The label is `provider/model`
/// (a bare model name also matches, as the usage report may send one).
fn label_names_model(label: Option<&str>, slug: &str, model: &str) -> bool {
    let Some(label) = label.map(str::trim).filter(|l| !l.is_empty()) else {
        return false;
    };
    label == session_label(slug, model) || label == model
}

/// Catalog rows for the picker (mobile `ModelPickerDialog` filter: the query
/// matches the provider name, the slug or the model; blank matches all).
/// Each row: `provider`, `provider_name`, `model`, `cues`, and `current`
/// (true for the model the header shows, so the picker can highlight it).
pub fn model_rows(providers: &[ModelProvider], query: &str, current: Option<&str>) -> Vec<Value> {
    let needle = query.trim().to_lowercase();
    let mut rows = Vec::new();
    for provider in providers {
        for model in provider.models.iter().flatten() {
            let hit = needle.is_empty()
                || provider.name.to_lowercase().contains(&needle)
                || provider.slug.to_lowercase().contains(&needle)
                || model.to_lowercase().contains(&needle);
            if !hit {
                continue;
            }
            let caps = provider.capabilities.as_ref().and_then(|c| c.get(model));
            rows.push(json!({
                "provider": provider.slug,
                "provider_name": provider.name,
                "model": model,
                "cues": capability_cues(caps),
                "current": label_names_model(current, &provider.slug, model),
            }));
        }
    }
    rows
}

/// The reasoning picker's rows: the offered levels with their labels.
pub fn level_rows(rule: &ReasoningRule) -> Vec<Value> {
    rule.levels
        .iter()
        .map(|wire| json!({ "level": wire, "label": level_label(wire) }))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use hermes_proto::rest::{ModelCapabilities, ModelProvider};
    use std::collections::BTreeMap;

    fn caps(reasoning: Option<bool>, can_disable: Option<bool>) -> ModelCapabilities {
        ModelCapabilities {
            supports_reasoning: reasoning,
            can_disable_reasoning: can_disable,
            ..Default::default()
        }
    }

    fn provider(slug: &str, models: &[(&str, Option<ModelCapabilities>)]) -> ModelProvider {
        let mut map = BTreeMap::new();
        let mut names = Vec::new();
        for (name, c) in models {
            names.push((*name).to_owned());
            if let Some(c) = c {
                map.insert((*name).to_owned(), c.clone());
            }
        }
        ModelProvider {
            slug: slug.to_owned(),
            name: format!("{slug} name"),
            models: Some(names),
            capabilities: Some(map),
            ..Default::default()
        }
    }

    fn levels(rule: &ReasoningRule) -> Vec<&'static str> {
        rule.levels.clone()
    }

    #[test]
    fn unknown_capabilities_give_the_full_scale() {
        let rule = reasoning_rule(None);
        assert!(rule.supported && rule.can_disable);
        assert_eq!(levels(&rule).len(), 8);
        assert_eq!(levels(&rule)[0], "none");
        assert_eq!(levels(&rule)[7], "ultra");
    }

    #[test]
    fn reasoning_that_cannot_be_disabled_drops_none() {
        let c = caps(Some(true), Some(false));
        let rule = reasoning_rule(Some(&c));
        assert!(rule.supported);
        assert!(!rule.can_disable);
        assert_eq!(
            levels(&rule),
            ["minimal", "low", "medium", "high", "xhigh", "max", "ultra"]
        );
        assert_eq!(reasoning_hint(&rule), "reasoning always on");
    }

    #[test]
    fn a_model_without_reasoning_offers_no_level() {
        let c = caps(Some(false), None);
        let rule = reasoning_rule(Some(&c));
        assert!(!rule.supported);
        assert!(rule.levels.is_empty());
        assert_eq!(
            reasoning_hint(&rule),
            "no reasoning parameter for this model"
        );
    }

    #[test]
    fn the_legacy_reasoning_flag_is_the_fallback() {
        let legacy = ModelCapabilities {
            reasoning: Some(false),
            ..Default::default()
        };
        assert!(!reasoning_rule(Some(&legacy)).supported);
        // The newer spelling wins over the legacy flag.
        let newer = ModelCapabilities {
            reasoning: Some(false),
            supports_reasoning: Some(true),
            ..Default::default()
        };
        assert!(reasoning_rule(Some(&newer)).supported);
    }

    #[test]
    fn a_supported_disableable_model_keeps_every_level() {
        let c = caps(Some(true), Some(true));
        let rule = reasoning_rule(Some(&c));
        assert!(rule.supported && rule.can_disable);
        assert_eq!(levels(&rule).len(), 8);
        assert_eq!(reasoning_hint(&rule), "");
    }

    #[test]
    fn level_labels_follow_mobile() {
        assert_eq!(level_label("medium"), "Med");
        assert_eq!(level_label("xhigh"), "XHigh");
        assert_eq!(level_label("HIGH"), "High");
        assert_eq!(level_label("show"), "show");
        assert!(is_reasoning_level("Ultra"));
        assert!(!is_reasoning_level("show"));
    }

    #[test]
    fn pill_label_covers_unsupported_pending_set_and_default() {
        let unsupported = ReasoningView {
            level: Some("high".into()),
            pending: None,
            rule: reasoning_rule(Some(&caps(Some(false), None))),
        };
        assert_eq!(unsupported.pill_label(), "No reasoning");

        let rule = reasoning_rule(None);
        let none = ReasoningView {
            level: None,
            pending: None,
            rule: rule.clone(),
        };
        assert_eq!(none.pill_label(), "Default");

        let pending = ReasoningView {
            level: Some("low".into()),
            pending: Some("high".into()),
            rule: rule.clone(),
        };
        assert_eq!(pending.pill_label(), "High");

        let set = ReasoningView {
            level: Some("medium".into()),
            pending: None,
            rule,
        };
        assert_eq!(set.pill_label(), "Med");
    }

    #[test]
    fn find_caps_matches_provider_slash_model_then_a_bare_name() {
        let c = caps(Some(true), Some(false));
        let providers = [
            provider("openai", &[("gpt-x", None)]),
            provider("nous", &[("glm-x", Some(c.clone()))]),
        ];
        assert_eq!(find_caps(&providers, Some("nous/glm-x")), Some(&c));
        assert_eq!(find_caps(&providers, Some("glm-x")), Some(&c));
        assert_eq!(find_caps(&providers, Some("NOUS/glm-x")), Some(&c));
        // Listed without capabilities: no caps (full scale).
        assert_eq!(find_caps(&providers, Some("openai/gpt-x")), None);
        assert_eq!(find_caps(&providers, Some("unknown/none")), None);
        assert_eq!(find_caps(&providers, Some("  ")), None);
        assert_eq!(find_caps(&providers, None), None);
    }

    #[test]
    fn session_label_and_set_value_match_mobile() {
        assert_eq!(session_label("nous", "glm-x"), "nous/glm-x");
        assert_eq!(
            model_set_value("nous", "glm-x"),
            "glm-x --provider nous --session"
        );
    }

    /// The configured default is `provider/model` from the top-level fields; a
    /// bare model when no provider is named; None when no model is named. The
    /// picker row the header names is the one flagged `current`.
    #[test]
    fn default_label_and_current_row_follow_the_header_label() {
        let catalog = |provider: Option<&str>, model: Option<&str>| ModelOptionsResponse {
            providers: Vec::new(),
            provider: provider.map(str::to_owned),
            model: model.map(str::to_owned),
        };
        assert_eq!(
            default_label(&catalog(Some("nous"), Some("glm-x"))).as_deref(),
            Some("nous/glm-x")
        );
        assert_eq!(
            default_label(&catalog(None, Some("glm-x"))).as_deref(),
            Some("glm-x")
        );
        assert_eq!(default_label(&catalog(Some("nous"), Some("  "))), None);
        assert_eq!(default_label(&catalog(Some("nous"), None)), None);

        let providers = [
            provider("openai", &[("gpt-x", None)]),
            provider("nous", &[("glm-x", None), ("glm-y", None)]),
        ];
        let current = |label: Option<&str>| -> Vec<String> {
            model_rows(&providers, "", label)
                .iter()
                .filter(|row| row["current"] == true)
                .map(|row| {
                    format!(
                        "{}/{}",
                        row["provider"].as_str().unwrap_or_default(),
                        row["model"].as_str().unwrap_or_default()
                    )
                })
                .collect()
        };
        assert_eq!(current(Some("nous/glm-x")), ["nous/glm-x"]);
        assert_eq!(
            current(Some("glm-y")),
            ["nous/glm-y"],
            "bare label names the model"
        );
        assert!(current(None).is_empty());
        assert!(current(Some("nous/glm-z")).is_empty());
    }

    #[test]
    fn model_rows_filter_like_the_mobile_picker() {
        let providers = [
            provider("openai", &[("gpt-x", None), ("gpt-mini", None)]),
            provider("nous", &[("glm-x", None)]),
        ];
        let all = model_rows(&providers, "", None);
        assert_eq!(all.len(), 3);
        assert_eq!(all[0]["provider"], "openai");
        assert_eq!(all[0]["provider_name"], "openai name");
        assert_eq!(model_rows(&providers, "MINI", None).len(), 1);
        // The provider slug and name match too.
        assert_eq!(model_rows(&providers, "nous", None).len(), 1);
        assert!(model_rows(&providers, "zzz", None).is_empty());
    }

    #[test]
    fn level_rows_list_only_the_offered_levels() {
        let rule = reasoning_rule(Some(&caps(Some(true), Some(false))));
        let rows = level_rows(&rule);
        assert_eq!(rows.len(), 7);
        assert_eq!(rows[0]["level"], "minimal");
        assert_eq!(rows[2]["label"], "Med");
        assert!(level_rows(&reasoning_rule(Some(&caps(Some(false), None)))).is_empty());
    }
}
