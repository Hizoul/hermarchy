//! Qt (cxx-qt) application crate for the rusty-hermes desktop control panel.
//!
//! Placeholder scaffold (card T1). Card T2 adds the QML shell, the cxx-qt
//! bridge types and the offscreen `--selftest` smoke binary. UI stays dumb:
//! Rust owns logic, and cross-boundary types go through the cxx-qt bridge.

/// Self-check constant asserted by the workspace smoke test.
pub const CRATE_NAME: &str = "hermes-app";
