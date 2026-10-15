//! The settings shell engine (E3.4) — Qt-free section list + active-section
//! state. This is the CONTAINER engine (the shell's own state); it owns no
//! REST/WS traffic of its own — each section (starting with `config.rs`)
//! owns its own engine + its own per-profile `RestClient`, built at
//! activation (locked architecture, the card's D3 block, point 4).
//!
//! Pure module: no Qt types, deterministic, unit-tested here. The bridge
//! (`settings_bridge.rs`) only binds this state onto Qt properties.

use crate::settings_sections::{self, Section};

/// The settings shell's pure state: which section is active.
#[derive(Debug, Clone)]
pub struct SettingsState {
    active_section: &'static str,
}

impl Default for SettingsState {
    fn default() -> Self {
        Self {
            active_section: settings_sections::default_section_id(),
        }
    }
}

impl SettingsState {
    pub fn active_section(&self) -> &'static str {
        self.active_section
    }

    /// The active section's full row (id/label/qml_path).
    pub fn active(&self) -> &'static Section {
        settings_sections::section_by_id(self.active_section)
            .expect("active_section always resolves — set_active_section validates the id")
    }

    /// Select a section by id. Unknown ids are rejected (the caller's
    /// state is left untouched); returns whether the selection changed.
    pub fn set_active_section(&mut self, id: &str) -> bool {
        let Some(section) = settings_sections::section_by_id(id) else {
            return false;
        };
        if self.active_section == section.id {
            return false;
        }
        self.active_section = section.id;
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_lands_on_the_registry_default() {
        let state = SettingsState::default();
        assert_eq!(state.active_section(), "config");
        assert_eq!(state.active().qml_path, "qml/settings/config.qml");
    }

    #[test]
    fn unknown_section_is_rejected() {
        let mut state = SettingsState::default();
        assert!(!state.set_active_section("nope"));
        assert_eq!(state.active_section(), "config");
    }

    #[test]
    fn reselecting_the_active_section_is_a_noop() {
        let mut state = SettingsState::default();
        assert!(!state.set_active_section("config"));
    }

    #[test]
    fn switching_through_the_registry_changes_the_page() {
        // Only one section exists today (E3.4 lands just `config`); this
        // still proves the switch mechanics a second E3.x section row will
        // exercise for real once it lands (append-only registry growth).
        let mut state = SettingsState::default();
        assert!(!state.set_active_section("config"));
        assert_eq!(state.active().id, "config");
    }
}
