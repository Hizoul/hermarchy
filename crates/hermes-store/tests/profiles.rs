//! hermes-store profile-store tests (card T7): TOML roundtrip, permission
//! hardening, validation, and the failing-open refusals. The full
//! save → restart → still-connectable wire roundtrip lives in
//! `profiles_restart.rs`.

use hermes_store::{
    ConnectionProfile, ProfileAuthMode, ProfileSecrets, ProfileStore, Profiles, StoreError,
};
use std::os::unix::fs::PermissionsExt;

mod common;
use common::temp_dir;

fn profile(id: &str, name: &str, base_url: &str, auth: ProfileAuthMode) -> ConnectionProfile {
    ConnectionProfile {
        id: id.to_owned(),
        name: name.to_owned(),
        host: "127.0.0.1".to_owned(),
        port: 9119,
        base_url: base_url.to_owned(),
        auth_mode: auth,
        username: None,
        reprompt_on_expiry: false,
    }
}

fn mode_of(path: &std::path::Path) -> u32 {
    std::fs::metadata(path).unwrap().permissions().mode() & 0o777
}

#[test]
fn open_creates_both_files_with_hard_permissions() {
    let tmp = temp_dir("prof-open");
    let store = ProfileStore::open(tmp.path()).unwrap();
    assert!(store.snapshot().profiles.is_empty());
    assert_eq!(store.snapshot().selected_id, None);
    let profiles_path = tmp.path().join("profiles.toml");
    let secrets_path = tmp.path().join("secrets.toml");
    assert!(profiles_path.exists());
    assert!(secrets_path.exists());
    assert_eq!(mode_of(&profiles_path), 0o600);
    assert_eq!(mode_of(&secrets_path), 0o600);
}

#[test]
fn save_reload_restart_roundtrip_is_lossless() {
    let tmp = temp_dir("prof-roundtrip");

    // Session 1: save a profile + secrets and select it.
    let first = ProfileStore::open(tmp.path()).unwrap();
    let secret = ProfileSecrets {
        token: Some("tok-1".to_owned()),
        session_cookie: None,
    };
    first
        .upsert(
            profile(
                "p-1",
                "Loopback",
                "http://127.0.0.1:9119/",
                ProfileAuthMode::Token,
            ),
            Some(secret),
        )
        .unwrap();
    first.set_selected(Some("p-1")).unwrap();
    drop(first);

    // Session 2 ("restart"): a fresh store reads the same dir.
    let second = ProfileStore::open(tmp.path()).unwrap();
    let snap = second.snapshot();
    assert_eq!(snap.profiles.len(), 1);
    assert_eq!(snap.selected_id.as_deref(), Some("p-1"));
    assert_eq!(snap.by_id("p-1").unwrap().name, "Loopback");
    assert_eq!(
        snap.by_id("p-1").unwrap().base_url,
        "http://127.0.0.1:9119/"
    );
    assert_eq!(snap.by_id("p-1").unwrap().auth_mode, ProfileAuthMode::Token);
    // Secrets survive with the profile id as the key.
    let secret = second.secrets_for("p-1");
    assert_eq!(secret.token.as_deref(), Some("tok-1"));
    assert_eq!(secret.session_cookie, None);
}

#[test]
fn upsert_updates_in_place_without_reordering() {
    let tmp = temp_dir("prof-upsert");
    let store = ProfileStore::open(tmp.path()).unwrap();
    store
        .upsert(
            profile("a", "A", "http://a:1/", ProfileAuthMode::Token),
            None,
        )
        .unwrap();
    store
        .upsert(
            profile("b", "B", "http://b:2/", ProfileAuthMode::Ticket),
            None,
        )
        .unwrap();
    store
        .upsert(
            profile("a", "A2", "http://a:1/", ProfileAuthMode::Token),
            None,
        )
        .unwrap();
    let snap = store.snapshot();
    let ids: Vec<&str> = snap.profiles.iter().map(|p| p.id.as_str()).collect();
    assert_eq!(ids, ["a", "b"]);
    assert_eq!(snap.by_id("a").unwrap().name, "A2");
}

#[test]
fn by_base_url_matches_canonical_urls() {
    let tmp = temp_dir("prof-baseurl");
    let store = ProfileStore::open(tmp.path()).unwrap();
    store
        .upsert(
            profile(
                "l",
                "Loopback",
                "http://127.0.0.1:9119/",
                ProfileAuthMode::Token,
            ),
            None,
        )
        .unwrap();
    assert_eq!(
        store
            .snapshot()
            .by_base_url("http://127.0.0.1:9119/")
            .unwrap()
            .id,
        "l"
    );
    assert!(
        store
            .snapshot()
            .by_base_url("http://127.0.0.1:9999/")
            .is_none()
    );
}

#[test]
fn delete_drops_profile_secrets_and_selection() {
    let tmp = temp_dir("prof-delete");
    let store = ProfileStore::open(tmp.path()).unwrap();
    store
        .upsert(
            profile("a", "A", "http://a:1/", ProfileAuthMode::Token),
            None,
        )
        .unwrap();
    store
        .upsert(
            profile("b", "B", "http://b:2/", ProfileAuthMode::Token),
            None,
        )
        .unwrap();
    store.set_selected(Some("a")).unwrap();
    store.delete("a").unwrap();
    let snap = store.snapshot();
    assert!(snap.by_id("a").is_none());
    assert_eq!(snap.selected_id, None);
    let secret = store.secrets_for("a");
    assert_eq!(secret, ProfileSecrets::default());
    // Deleting a non-selected profile keeps the selection.
    store.set_selected(Some("b")).unwrap();
    store.delete("nope").unwrap();
    assert_eq!(store.snapshot().selected_id.as_deref(), Some("b"));
}

#[test]
fn set_selected_rejects_unknown_ids() {
    let tmp = temp_dir("prof-select");
    let store = ProfileStore::open(tmp.path()).unwrap();
    let err = store.set_selected(Some("ghost")).unwrap_err();
    assert!(matches!(err, StoreError::InvalidProfile(_)));
}

#[test]
fn validation_rejects_empty_fields() {
    let tmp = temp_dir("prof-validate");
    let store = ProfileStore::open(tmp.path()).unwrap();
    let mut zero_port = profile("id", "name", "http://x/", ProfileAuthMode::Token);
    zero_port.port = 0;
    for bad in [
        profile("", "n", "http://x/", ProfileAuthMode::Token),
        profile("id", "  ", "http://x/", ProfileAuthMode::Token),
        profile("id", "name", "", ProfileAuthMode::Token),
        zero_port,
    ] {
        let err = store.upsert(bad, None).unwrap_err();
        assert!(matches!(err, StoreError::InvalidProfile(_)));
    }
}

#[test]
fn too_new_profiles_file_is_refused_not_wiped() {
    let tmp = temp_dir("prof-toonew");
    let store = ProfileStore::open(tmp.path()).unwrap();
    store
        .upsert(
            profile("a", "A", "http://a:1/", ProfileAuthMode::Token),
            None,
        )
        .unwrap();
    drop(store);
    let path = tmp.path().join("profiles.toml");
    let original = std::fs::read_to_string(&path).unwrap();
    let forged = original.replace("version = 1", "version = 7");
    assert_ne!(forged, original);
    std::fs::write(&path, forged).unwrap();

    let err = ProfileStore::open(tmp.path()).unwrap_err();
    match err {
        StoreError::ProfilesTooNew {
            file,
            found,
            latest,
        } => {
            assert_eq!(file, "profiles.toml");
            assert_eq!(found, 7);
            assert_eq!(latest, 1);
        }
        other => panic!("expected ProfilesTooNew, got {other:?}"),
    }
    // The file survived untouched.
    assert!(
        std::fs::read_to_string(&path)
            .unwrap()
            .contains("version = 7")
    );
}

#[test]
fn unparsable_profiles_file_is_refused_not_wiped() {
    let tmp = temp_dir("prof-badtoml");
    let store = ProfileStore::open(tmp.path()).unwrap();
    drop(store);
    let path = tmp.path().join("profiles.toml");
    std::fs::write(&path, "not = [valid").unwrap();
    let err = ProfileStore::open(tmp.path()).unwrap_err();
    match err {
        StoreError::ProfileFile { file, .. } => assert_eq!(file, "profiles.toml"),
        other => panic!("expected ProfileFile, got {other:?}"),
    }
    // Nothing was wiped or rewritten.
    assert_eq!(std::fs::read_to_string(&path).unwrap(), "not = [valid");
}

#[test]
fn loose_permissions_are_hardened_at_open() {
    let tmp = temp_dir("prof-perms");
    let store = ProfileStore::open(tmp.path()).unwrap();
    store
        .upsert(
            profile("a", "A", "http://a:1/", ProfileAuthMode::Token),
            None,
        )
        .unwrap();
    drop(store);
    for name in ["profiles.toml", "secrets.toml"] {
        let path = tmp.path().join(name);
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o644)).unwrap();
    }
    let _again = ProfileStore::open(tmp.path()).unwrap();
    for name in ["profiles.toml", "secrets.toml"] {
        assert_eq!(mode_of(&tmp.path().join(name)), 0o600, "{name}");
    }
}

#[test]
fn temp_files_do_not_leak() {
    let tmp = temp_dir("prof-atomic");
    let store = ProfileStore::open(tmp.path()).unwrap();
    store
        .upsert(
            profile("a", "A", "http://a:1/", ProfileAuthMode::Token),
            None,
        )
        .unwrap();
    let entries: Vec<String> = std::fs::read_dir(tmp.path())
        .unwrap()
        .filter_map(|e| e.ok())
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .collect();
    for name in entries {
        assert!(
            !name.contains("tmp"),
            "temp file {name} leaked into the config dir"
        );
    }
}

#[test]
fn new_ids_are_unique_and_hex() {
    let mut ids = std::collections::HashSet::new();
    for _ in 0..100 {
        let id = ProfileStore::new_id();
        assert!(id.starts_with("p-"));
        assert_eq!(id.len(), 18); // p- + 16 hex chars
        assert!(id[2..].chars().all(|c| c.is_ascii_hexdigit()));
        assert!(ids.insert(id));
    }
}

#[test]
fn auth_mode_wire_values_match_mobile_wsauthparam() {
    assert_eq!(ProfileAuthMode::Token.as_str(), "token");
    assert_eq!(ProfileAuthMode::Ticket.as_str(), "ticket");
    assert_eq!(
        ProfileAuthMode::parse("token").unwrap(),
        ProfileAuthMode::Token
    );
    assert_eq!(
        ProfileAuthMode::parse("ticket").unwrap(),
        ProfileAuthMode::Ticket
    );
    assert!(ProfileAuthMode::parse("basic").is_err());
    assert!(ProfileAuthMode::parse("").is_err());
}

#[test]
fn profiles_lookup_helpers() {
    let snap = Profiles {
        selected_id: Some("a".into()),
        default_id: None,
        profiles: vec![profile("a", "A", "http://a:1/", ProfileAuthMode::Token)],
    };
    assert!(snap.selected().is_some());
    assert_eq!(snap.selected().unwrap().id, "a");
    assert!(snap.by_id("b").is_none());
}

#[test]
fn default_is_separate_from_selection_and_survives_restart() {
    let tmp = temp_dir("prof-default");
    let first = ProfileStore::open(tmp.path()).unwrap();
    first
        .upsert(
            profile("a", "A", "http://a:1/", ProfileAuthMode::Token),
            None,
        )
        .unwrap();
    first
        .upsert(
            profile("b", "B", "http://b:2/", ProfileAuthMode::Token),
            None,
        )
        .unwrap();
    first.set_default(Some("a")).unwrap();
    first.set_selected(Some("b")).unwrap();
    drop(first);

    let second = ProfileStore::open(tmp.path()).unwrap();
    let snap = second.snapshot();
    assert_eq!(snap.default_id.as_deref(), Some("a"));
    assert_eq!(snap.default().unwrap().id, "a");
    assert_eq!(snap.selected_id.as_deref(), Some("b"));

    // Selecting another profile (last used) never moves the default.
    second.set_selected(Some("a")).unwrap();
    assert_eq!(second.snapshot().default_id.as_deref(), Some("a"));

    // Clearing the default leaves the selection alone.
    second.set_default(None).unwrap();
    let snap = second.snapshot();
    assert_eq!(snap.default_id, None);
    assert_eq!(snap.selected_id.as_deref(), Some("a"));
}

#[test]
fn set_default_rejects_unknown_ids() {
    let tmp = temp_dir("prof-default-unknown");
    let store = ProfileStore::open(tmp.path()).unwrap();
    assert!(store.set_default(Some("ghost")).is_err());
    assert_eq!(store.snapshot().default_id, None);
}

#[test]
fn delete_clears_default_but_not_other_profiles() {
    let tmp = temp_dir("prof-default-delete");
    let store = ProfileStore::open(tmp.path()).unwrap();
    store
        .upsert(
            profile("a", "A", "http://a:1/", ProfileAuthMode::Token),
            None,
        )
        .unwrap();
    store
        .upsert(
            profile("b", "B", "http://b:2/", ProfileAuthMode::Token),
            None,
        )
        .unwrap();
    store.set_default(Some("a")).unwrap();
    store.delete("a").unwrap();
    let snap = store.snapshot();
    assert_eq!(snap.default_id, None);
    assert!(snap.default().is_none());

    // Deleting a non-default keeps the default.
    store.set_default(Some("b")).unwrap();
    store
        .upsert(
            profile("c", "C", "http://c:3/", ProfileAuthMode::Token),
            None,
        )
        .unwrap();
    store.delete("c").unwrap();
    assert_eq!(store.snapshot().default_id.as_deref(), Some("b"));
}

#[test]
fn file_without_default_field_loads_with_no_default() {
    let tmp = temp_dir("prof-default-legacy");
    std::fs::write(
        tmp.path().join("profiles.toml"),
        "version = 1\nselected_id = \"a\"\n\n[[profiles]]\nid = \"a\"\nname = \"A\"\nhost = \"127.0.0.1\"\nport = 9119\nbase_url = \"http://127.0.0.1:9119/\"\nauth_mode = \"token\"\n",
    )
    .unwrap();
    let store = ProfileStore::open(tmp.path()).unwrap();
    let snap = store.snapshot();
    assert_eq!(snap.default_id, None);
    assert_eq!(snap.selected_id.as_deref(), Some("a"));
    assert_eq!(snap.profiles.len(), 1);
}
