//! Keyring-backed password vault for gated (ticket-mode) connections
//! (QoL card t_c7c241a5, owner decision 2026-11-15).
//!
//! The login password is stored in the desktop Secret Service (GNOME Keyring
//! on Omarchy; KWallet also speaks the API) so a session that expired can be
//! re-established without asking again. The keyring file itself is cleartext
//! on the owner's machine (Default_keyring.keyring) — an accepted risk.
//!
//! Rules enforced here:
//! - Only the password is stored. Tokens and cookies stay in `secrets.toml`.
//! - [`guard_secret`] rejects any value containing `\n` or `\r`. Those
//!   characters are not escaped: the known gnome-keyring writer/reader bug
//!   (gnome-keyring MR !111) truncates or corrupts such secrets. A rejected
//!   password is never stored; the profile is marked re-prompt-on-expiry.
//! - Secret values never appear in error text or logs.
//!
//! The trait is the seam: the app uses [`SecretServiceVault`] in production
//! and an in-memory fake in tests. The real keyring cannot run inside the
//! podman dev container (no Secret Service), so the adapter has no unit test
//! against a live bus; that round-trip is a host check.

use std::collections::HashMap;
use std::fmt;
use std::future::Future;
use std::pin::Pin;

/// Boxed `Send` future used by the vault seam (no extra crate dependency).
pub type VaultFuture<T> = Pin<Box<dyn Future<Output = Result<T, VaultError>> + Send + 'static>>;

/// Secret Service `application` attribute value for every item we write.
pub const KEYRING_APPLICATION: &str = "rusty-hermes";
/// Secret Service attribute key holding the profile id.
pub const KEYRING_PROFILE_ATTR: &str = "profile";

/// Why a vault operation failed. Messages never carry the secret.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum VaultError {
    /// No Secret Service on the session bus (or the call could not reach it).
    Unavailable(String),
    /// The collection is locked and was not unlocked by this call.
    Locked,
    /// Any other keyring failure, class description only.
    Failed(String),
}

impl fmt::Display for VaultError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Unavailable(m) => write!(f, "keyring unavailable: {m}"),
            Self::Locked => write!(f, "keyring is locked"),
            Self::Failed(m) => write!(f, "keyring operation failed: {m}"),
        }
    }
}

impl std::error::Error for VaultError {}

/// Newline guard rejection. Carries no part of the rejected value.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NewlineRejected;

impl fmt::Display for NewlineRejected {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "the password contains a line break, which the system keyring cannot store reliably"
        )
    }
}

impl std::error::Error for NewlineRejected {}

/// Reject any secret containing `\n` or `\r`. The caller must not store it
/// and must mark the profile re-prompt-on-expiry.
pub fn guard_secret(value: &str) -> Result<(), NewlineRejected> {
    if value.contains('\n') || value.contains('\r') {
        Err(NewlineRejected)
    } else {
        Ok(())
    }
}

/// Per-profile password storage. Methods take owned arguments so the futures
/// are `'static` (same rule as `CredentialSource`).
pub trait PasswordVault: Send + Sync + 'static {
    /// Store (or replace) the password for `profile_id`. Callers must run
    /// [`guard_secret`] first; implementations may assume it passed.
    fn save(&self, profile_id: String, password: String) -> VaultFuture<()>;
    /// Read the password for `profile_id`. `Ok(None)` = nothing stored.
    /// Never prompts: a locked collection yields [`VaultError::Locked`].
    fn load(&self, profile_id: String) -> VaultFuture<Option<String>>;
    /// Remove the stored password for `profile_id`; no-op when absent.
    fn delete(&self, profile_id: String) -> VaultFuture<()>;
}

/// Attributes that identify one profile's item.
fn item_attributes(profile_id: &str) -> HashMap<&str, &str> {
    HashMap::from([
        ("application", KEYRING_APPLICATION),
        (KEYRING_PROFILE_ATTR, profile_id),
    ])
}

/// Production adapter: the freedesktop Secret Service over the session bus.
#[derive(Debug, Default, Clone, Copy)]
pub struct SecretServiceVault;

fn map_ss_error(error: secret_service::Error) -> VaultError {
    // The crate's Display text is a D-Bus/class description; it does not
    // include item secrets.
    match error {
        secret_service::Error::Zbus(_) | secret_service::Error::ZbusFdo(_) => {
            VaultError::Unavailable("no Secret Service reachable on the session bus".to_owned())
        }
        other => VaultError::Failed(other.to_string()),
    }
}

impl PasswordVault for SecretServiceVault {
    fn save(&self, profile_id: String, password: String) -> VaultFuture<()> {
        Box::pin(async move {
            use secret_service::{EncryptionType, SecretService};
            let ss = SecretService::connect(EncryptionType::Dh)
                .await
                .map_err(map_ss_error)?;
            let collection = ss.get_default_collection().await.map_err(map_ss_error)?;
            if collection.is_locked().await.map_err(map_ss_error)? {
                // Saving happens during an explicit sign-in, so an unlock
                // prompt is expected here (not on the silent path).
                collection.unlock().await.map_err(map_ss_error)?;
            }
            let label = format!("{KEYRING_APPLICATION}: {profile_id}");
            collection
                .create_item(
                    &label,
                    item_attributes(&profile_id),
                    password.as_bytes(),
                    true,
                    "text/plain",
                )
                .await
                .map_err(map_ss_error)?;
            Ok(())
        })
    }

    fn load(&self, profile_id: String) -> VaultFuture<Option<String>> {
        Box::pin(async move {
            use secret_service::{EncryptionType, SecretService};
            let ss = SecretService::connect(EncryptionType::Dh)
                .await
                .map_err(map_ss_error)?;
            let found = ss
                .search_items(item_attributes(&profile_id))
                .await
                .map_err(map_ss_error)?;
            // Silent path: never unlock. A locked item means the caller must
            // fall back to asking for the password.
            let item = match found.unlocked.into_iter().next() {
                Some(item) => item,
                None if !found.locked.is_empty() => return Err(VaultError::Locked),
                None => return Ok(None),
            };
            let secret = item.get_secret().await.map_err(map_ss_error)?;
            let text = String::from_utf8(secret)
                .map_err(|_| VaultError::Failed("stored secret is not UTF-8".to_owned()))?;
            Ok(Some(text))
        })
    }

    fn delete(&self, profile_id: String) -> VaultFuture<()> {
        Box::pin(async move {
            use secret_service::{EncryptionType, SecretService};
            let ss = SecretService::connect(EncryptionType::Dh)
                .await
                .map_err(map_ss_error)?;
            let found = ss
                .search_items(item_attributes(&profile_id))
                .await
                .map_err(map_ss_error)?;
            for item in found.unlocked.iter().chain(found.locked.iter()) {
                item.delete().await.map_err(map_ss_error)?;
            }
            Ok(())
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn guard_rejects_lf_and_cr() {
        assert_eq!(guard_secret("ab\ncd"), Err(NewlineRejected));
        assert_eq!(guard_secret("ab\rcd"), Err(NewlineRejected));
        assert_eq!(guard_secret("trailing\n"), Err(NewlineRejected));
        assert_eq!(guard_secret("\r\n"), Err(NewlineRejected));
    }

    #[test]
    fn guard_accepts_ordinary_secrets() {
        assert_eq!(guard_secret(""), Ok(()));
        assert_eq!(guard_secret("hunter2 with spaces & symbols !@#"), Ok(()));
        assert_eq!(guard_secret("tab\tis fine"), Ok(()));
    }

    #[test]
    fn rejection_message_does_not_echo_the_value() {
        let message = NewlineRejected.to_string();
        assert!(!message.contains("hunter2"));
        assert!(message.contains("line break"));
    }
}
