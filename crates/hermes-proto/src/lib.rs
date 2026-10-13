//! REST + WS protocol layer for the Hermes gateway: REST client surface, WS
//! connection, and typed JSON-RPC methods.
//!
//! Placeholder scaffold (card T1). Card T3 fills in the typed surfaces plus
//! golden-fixture contract tests synced from ../mobile via
//! scripts/sync-contract.sh; traced protocol facts go in docs/protocol-notes.md.

/// Self-check constant asserted by the workspace smoke test.
pub const CRATE_NAME: &str = "hermes-proto";

#[cfg(test)]
mod tests {
    #[test]
    fn crate_is_wired() {
        assert_eq!(super::CRATE_NAME, env!("CARGO_PKG_NAME"));
    }
}
