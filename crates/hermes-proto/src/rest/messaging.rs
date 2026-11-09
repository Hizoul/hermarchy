//! Messaging-platform relay flags (Team Gateway, mobile issue #461).
//!
//! Field-for-field port of the three relay flags mobile added to
//! `data/model/MessagingPlatform.kt` (hermes-agent v0.23.0 on
//! `GET api/messaging/platforms`), plus the `RelayChip` mapping from
//! `ui/channels/components/RelayChip.kt`. Source commit: mobile `aa9014a3`.
//!
//! The flags are absent on older backends and must decode as `false`.
//! No UI consumes this module yet; it is the pure model a future Channels
//! screen binds to.

use serde::{Deserialize, Serialize};

/// One messaging platform row. Only the relay-related fields are typed here;
/// the rest of the row is ignored by design until the Channels screen lands.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct MessagingPlatform {
    pub id: String,
    pub name: String,
    pub enabled: bool,
    pub configured: bool,
    pub state: Option<String>,
    /// The gateway switched this platform's direct adapter off at its last start.
    pub disabled_by_relay: bool,
    /// The relay fronts this platform (it is reachable through Team Gateway).
    pub relay_fronted: bool,
    /// The relay owns this platform outright; the direct adapter never runs.
    pub relay_exclusive: bool,
}

/// Response envelope for `GET api/messaging/platforms`.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct MessagingPlatformResponse {
    pub env_path: Option<String>,
    pub gateway_start_command: Option<String>,
    pub platforms: Vec<MessagingPlatform>,
}

/// Which Team Gateway chip a channel row carries (mobile `RelayChip`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RelayChip {
    /// The relay owns the platform outright: the direct adapter never runs.
    ViaRelay,
    /// The relay turns this platform's direct connection off at every start.
    ManagedByRelay,
    /// The direct connection still applies, and the shared bot carries it too.
    SharedBotOnly,
    /// No Team Gateway involvement on this row.
    None,
}

/// Relay flags win over the platform's own state, in the order the backend
/// sets them: exclusivity implies "disabled by relay", which implies fronted.
pub fn relay_chip_for(platform: &MessagingPlatform) -> RelayChip {
    if platform.relay_exclusive {
        RelayChip::ViaRelay
    } else if platform.disabled_by_relay {
        RelayChip::ManagedByRelay
    } else if platform.relay_fronted {
        RelayChip::SharedBotOnly
    } else {
        RelayChip::None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn platform(
        disabled_by_relay: bool,
        relay_fronted: bool,
        relay_exclusive: bool,
    ) -> MessagingPlatform {
        MessagingPlatform {
            id: "telegram".to_owned(),
            name: "Telegram".to_owned(),
            configured: true,
            disabled_by_relay,
            relay_fronted,
            relay_exclusive,
            ..MessagingPlatform::default()
        }
    }

    #[test]
    fn relay_flags_decode_from_a_relay_fronted_row() {
        let row: MessagingPlatform = serde_json::from_str(
            r#"{
                "id": "telegram", "name": "Telegram", "description": "Telegram bot",
                "enabled": false, "configured": true, "state": "disabled",
                "disabled_by_relay": true, "relay_fronted": true, "relay_exclusive": true
            }"#,
        )
        .unwrap();
        assert!(row.disabled_by_relay);
        assert!(row.relay_fronted);
        assert!(row.relay_exclusive);
        assert_eq!(row.state.as_deref(), Some("disabled"));
    }

    #[test]
    fn relay_flags_default_to_false_on_an_older_backend() {
        let row: MessagingPlatform = serde_json::from_str(
            r#"{"id": "telegram", "name": "Telegram", "enabled": true, "configured": true}"#,
        )
        .unwrap();
        assert!(!row.disabled_by_relay);
        assert!(!row.relay_fronted);
        assert!(!row.relay_exclusive);
    }

    #[test]
    fn relay_flags_decode_inside_the_platforms_response() {
        let response: MessagingPlatformResponse = serde_json::from_str(
            r#"{
                "env_path": "~/.hermes/.env",
                "gateway_start_command": "hermes gateway start",
                "platforms": [{
                    "id": "slack", "name": "Slack", "enabled": false, "configured": false,
                    "disabled_by_relay": false, "relay_fronted": true, "relay_exclusive": false
                }]
            }"#,
        )
        .unwrap();
        assert_eq!(response.platforms.len(), 1);
        let row = &response.platforms[0];
        assert!(row.relay_fronted);
        assert!(!row.relay_exclusive);
        assert!(!row.disabled_by_relay);
    }

    #[test]
    fn exclusive_relay_wins_over_managed_and_fronted() {
        assert_eq!(
            relay_chip_for(&platform(true, true, true)),
            RelayChip::ViaRelay
        );
    }

    #[test]
    fn disabled_by_relay_without_exclusivity_is_managed_by_relay() {
        assert_eq!(
            relay_chip_for(&platform(true, true, false)),
            RelayChip::ManagedByRelay
        );
    }

    #[test]
    fn relay_fronted_platform_adds_the_shared_bot_chip() {
        assert_eq!(
            relay_chip_for(&platform(false, true, false)),
            RelayChip::SharedBotOnly
        );
    }

    #[test]
    fn platform_without_relay_flags_has_no_chip() {
        assert_eq!(
            relay_chip_for(&platform(false, false, false)),
            RelayChip::None
        );
    }
}
