//! Local persistence for the desktop app: connection profiles and chat
//! history in SQLite (rusqlite).
//!
//! Placeholder scaffold (card T1). Card T9 introduces the schema ported from
//! the mobile Room database and the migration policy; store access stays on a
//! dedicated thread.

/// Self-check constant asserted by the workspace smoke test.
pub const CRATE_NAME: &str = "hermes-store";

#[cfg(test)]
mod tests {
    #[test]
    fn crate_is_wired() {
        assert_eq!(super::CRATE_NAME, env!("CARGO_PKG_NAME"));
    }
}
