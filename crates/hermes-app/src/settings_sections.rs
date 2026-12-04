//! Settings section registry (card E3.4) — the Rust-owned table the
//! Settings shell's two-pane list + page `Loader` both derive from. This
//! file grows APPEND-ONLY: every E3.5–E3.10 section card appends exactly
//! ONE row when it lands its section (locked architecture, the card's D3
//! block); no other file in those cards touches the shell wiring.
//!
//! Locked final order (decided at E3 decomposition, do not re-decide):
//! config, model, toolsets, skills, plugins, providers, keys. This card
//! (E3.4) lands ONLY the first row (`config`).
//!
//! Pure module: no Qt types, deterministic, unit-tested here. The QML
//! `Loader.source` binds directly to [`Section::qml_path`] (bridge-side
//! lookup in `settings_bridge.rs`) so the shell stays dumb — it never
//! hardcodes a per-section page name.

/// One settings section: its rail-list identity + the qrc-relative page
/// path the shell `Loader` instantiates (`qml/settings/<id>.qml`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Section {
    /// Stable id surfaced to QML (the list selection key).
    pub id: &'static str,
    /// Human label shown in the section list.
    pub label: &'static str,
    /// qrc-relative QML page path (under the module's `qml/` root; the
    /// bridge composes the full `qrc:/qt/qml/<uri>/<path>` URL — see
    /// `settings_bridge.rs::section_page`).
    pub qml_path: &'static str,
}

/// The whole registry, append-only. E3.4 landed `config`; E3.6 appends
/// `model` right after it (the locked order: config, model, toolsets,
/// skills, plugins, providers, keys).
/// E3.8 appends `providers`. E3.5–E3.7 (model, toolsets, skills, plugins)
/// must insert BEFORE `providers` to keep the locked order.
pub const SETTINGS_SECTIONS: [Section; 10] = [
    Section {
        id: "config",
        label: "Config",
        qml_path: "qml/settings/config.qml",
    },
    // Card E3.6: the model section, directly after config (locked order).
    Section {
        id: "model",
        label: "Model",
        qml_path: "qml/settings/model.qml",
    },
    // Card E3.7: the locked order places `toolsets` after `model` (E3.5,
    // not yet landed) and before `providers`.
    Section {
        id: "toolsets",
        label: "Toolsets",
        qml_path: "qml/settings/toolsets.qml",
    },
    // Card E3.9: `skills` sits after toolsets and before providers (the
    // locked order config, model, toolsets, skills, plugins, providers, keys).
    Section {
        id: "skills",
        label: "Skills",
        qml_path: "qml/settings/skills.qml",
    },
    // Card E3.10: plugins sits after skills and before providers (locked order).
    Section {
        id: "plugins",
        label: "Plugins",
        qml_path: "qml/settings/plugins.qml",
    },
    // Mobile #419 (t_48ed3eb9): the MCP servers section sits after plugins and
    // before providers (locked order, owner decision A).
    Section {
        id: "mcp",
        label: "MCP",
        qml_path: "qml/settings/mcp.qml",
    },
    Section {
        id: "providers",
        label: "Providers",
        qml_path: "qml/settings/providers.qml",
    },
    Section {
        id: "keys",
        label: "Keys",
        qml_path: "qml/settings/keys.qml",
    },
    // Card Q8: the app-local "Desktop" row (desktop notifications). It is NOT
    // gateway config; it persists in window.json. Appended last by design.
    Section {
        id: "desktop",
        label: "Desktop",
        qml_path: "qml/settings/desktop.qml",
    },
    // Card t_dbe4f8c9: the app-local "Kanban" row (the launch view switch).
    // Like Desktop it persists in window.json, so it is appended last.
    Section {
        id: "kanban",
        label: "Kanban",
        qml_path: "qml/settings/kanban.qml",
    },
];

/// The registry as a slice.
pub fn sections() -> &'static [Section] {
    &SETTINGS_SECTIONS
}

/// Look up a registered section by its stable id.
pub fn section_by_id(id: &str) -> Option<&'static Section> {
    sections().iter().find(|s| s.id == id)
}

/// The default landing section (the first registry row).
pub fn default_section_id() -> &'static str {
    SETTINGS_SECTIONS[0].id
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn table_integrity() {
        let mut ids = std::collections::HashSet::new();
        for s in sections() {
            assert!(!s.id.is_empty() && !s.label.is_empty() && !s.qml_path.is_empty());
            assert!(
                s.qml_path.starts_with("qml/settings/"),
                "{} must live under qml/settings/ (locked shell convention)",
                s.id
            );
            assert!(ids.insert(s.id), "duplicate section id {}", s.id);
        }
    }

    #[test]
    fn config_is_the_first_and_default_section() {
        assert_eq!(SETTINGS_SECTIONS[0].id, "config");
        assert_eq!(default_section_id(), "config");
        assert_eq!(
            section_by_id("config").map(|s| s.qml_path),
            Some("qml/settings/config.qml")
        );
    }

    #[test]
    fn plugins_sits_between_skills_and_mcp() {
        let pos = |id: &str| sections().iter().position(|s| s.id == id).unwrap();
        assert_eq!(pos("plugins"), pos("skills") + 1);
        assert_eq!(pos("mcp"), pos("plugins") + 1);
        assert_eq!(
            section_by_id("plugins").map(|s| s.qml_path),
            Some("qml/settings/plugins.qml")
        );
    }

    #[test]
    fn skills_sits_between_toolsets_and_providers() {
        let pos = |id: &str| sections().iter().position(|s| s.id == id).unwrap();
        assert_eq!(pos("skills"), pos("toolsets") + 1);
        assert!(
            pos("providers") > pos("skills"),
            "plugins/providers follow skills"
        );
        assert_eq!(
            section_by_id("skills").map(|s| s.qml_path),
            Some("qml/settings/skills.qml")
        );
    }

    #[test]
    fn mcp_sits_between_plugins_and_providers() {
        let pos = |id: &str| sections().iter().position(|s| s.id == id).unwrap();
        assert_eq!(pos("mcp"), pos("plugins") + 1);
        assert_eq!(pos("providers"), pos("mcp") + 1);
        assert_eq!(
            section_by_id("mcp").map(|s| s.qml_path),
            Some("qml/settings/mcp.qml")
        );
    }

    #[test]
    fn unknown_id_resolves_to_none() {
        assert!(section_by_id("nope").is_none());
    }
}
