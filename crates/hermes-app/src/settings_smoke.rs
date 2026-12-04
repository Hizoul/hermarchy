//! Settings smoke check table (card E3.4) — APPEND-ONLY: every E3.5–E3.10
//! section card appends exactly one row (a check-fn + a `SmokeCheck` entry)
//! when it lands its section. This card registers the table itself and the
//! first (config) row; no later card may add a new `--settingssmoke` argv
//! leg or touch `container/run.sh` again (locked architecture).
//!
//! The table runs twice: as a plain `#[test]` here (CI-cheap, no Qt, no
//! tokio) and from the `--settingssmoke` QML driver
//! (`qml/SettingsSmoke.qml`) via [`run_all`], whose report lines are
//! folded into the driver's own UI-level checks (section load, the
//! changed-keys-only PUT, raw roundtrip, invalid raw keeps content,
//! section switch through the registry).

use crate::config;
use crate::keys;
use crate::mcp;
use crate::model;
use crate::plugins;
use crate::providers;
use crate::skills;
use crate::toolsets;

/// One named, deterministic, Qt-free check.
pub struct SmokeCheck {
    pub name: &'static str,
    pub run: fn() -> Result<(), String>,
}

/// The whole table — one row per settings section, append-only.
pub const CHECKS: &[SmokeCheck] = &[
    SmokeCheck {
        name: "config section: flatten + changed-keys-only diff",
        run: config::smoke_check,
    },
    SmokeCheck {
        name: "model section: exact REST write descriptors + Kotlin-default MoA body",
        run: model::smoke_check,
    },
    SmokeCheck {
        name: "toolsets section: request bodies + blank-skip + poll terminal + list filter",
        run: toolsets::smoke_check,
    },
    SmokeCheck {
        name: "providers section: exact REST paths, poll terminal, pool wire key",
        run: providers::smoke_check,
    },
    SmokeCheck {
        name: "keys section: exact env REST bodies + confirm gates + reveal/restart",
        run: keys::smoke_check,
    },
    SmokeCheck {
        name: "skills section: request bodies, filters, uninstall gate, scan view",
        run: skills::smoke_check,
    },
    SmokeCheck {
        name: "plugins section: derivations, REST/WS bodies, consent + remove gates",
        run: plugins::smoke_check,
    },
    SmokeCheck {
        name: "mcp section: runtime evidence rule, config/runtime merge, card wire row",
        run: mcp::smoke_check,
    },
];

/// Run every check, returning one report line per check plus a summary
/// line (chatsmoke/cronsmoke report-line discipline).
pub fn run_all() -> (Vec<String>, usize) {
    let mut lines = Vec::new();
    let mut failures = 0usize;
    for check in CHECKS {
        match (check.run)() {
            Ok(()) => lines.push(format!("ok   {}", check.name)),
            Err(err) => {
                failures += 1;
                lines.push(format!("FAIL {} — {err}", check.name));
            }
        }
    }
    (lines, failures)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_registry_table_runs_clean() {
        let (lines, failures) = run_all();
        assert_eq!(failures, 0, "{}", lines.join("\n"));
        assert_eq!(lines.len(), CHECKS.len());
        assert!(!CHECKS.is_empty(), "the config row must be registered");
        assert!(
            CHECKS
                .iter()
                .any(|c| c.name.starts_with("toolsets section")),
            "the toolsets row must be registered"
        );
    }

    #[test]
    fn section_registry_math_matches_settings_sections() {
        // Card step 5: "Engine unit tests (section registry math + …)" —
        // the registry's rows must resolve through the SAME lookup the
        // bridge uses.
        use crate::settings_sections;
        assert_eq!(settings_sections::default_section_id(), "config");
        assert!(settings_sections::section_by_id("providers").is_some());
        // keys lands before the Q8 desktop row; the t_dbe4f8c9 kanban row is last.
        assert_eq!(
            settings_sections::sections().last().map(|s| s.id),
            Some("kanban")
        );
        assert_eq!(
            settings_sections::sections()
                .iter()
                .rev()
                .nth(1)
                .map(|s| s.id),
            Some("desktop")
        );
    }
}
