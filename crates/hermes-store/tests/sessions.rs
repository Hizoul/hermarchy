//! Session registry semantics (desktop-only table).

mod common;

use common::temp_dir;
use hermes_store::{SessionRecord, Store};

fn record(id: &str, title: &str, created: i64, updated: i64) -> SessionRecord {
    SessionRecord {
        session_id: id.to_string(),
        title: title.to_string(),
        created_at: created,
        updated_at: updated,
    }
}

#[test]
fn empty_registry_lists_nothing() {
    let dir = temp_dir("sessions-empty");
    let store = Store::open(dir.path().join("chat.db")).unwrap();
    assert_eq!(store.list_sessions().unwrap(), Vec::<SessionRecord>::new());
}

#[test]
fn created_at_is_fixed_on_first_upsert() {
    let dir = temp_dir("sessions-created");
    let store = Store::open(dir.path().join("chat.db")).unwrap();

    store
        .upsert_session(record("s-1", "first title", 1_000, 1_000))
        .unwrap();
    store
        .upsert_session(record("s-1", "renamed", 5_000, 2_000))
        .unwrap();

    let sessions = store.list_sessions().unwrap();
    assert_eq!(sessions.len(), 1);
    // created stays 1_000 despite the 5_000 in the second upsert.
    assert_eq!(sessions[0], record("s-1", "renamed", 1_000, 2_000));
}

#[test]
fn list_orders_by_recently_updated_then_id() {
    let dir = temp_dir("sessions-order");
    let store = Store::open(dir.path().join("chat.db")).unwrap();

    store.upsert_session(record("a", "a", 0, 300)).unwrap();
    store.upsert_session(record("z", "z", 0, 100)).unwrap();
    store.upsert_session(record("b", "b", 0, 100)).unwrap();
    store.upsert_session(record("m", "m", 0, 200)).unwrap();

    let order: Vec<String> = store
        .list_sessions()
        .unwrap()
        .into_iter()
        .map(|s| s.session_id)
        .collect();
    assert_eq!(order, ["a", "m", "b", "z"]);
}

#[test]
fn sessions_and_messages_are_independent() {
    let dir = temp_dir("sessions-independent");
    let store = Store::open(dir.path().join("chat.db")).unwrap();
    // Messages may exist for sessions never registered (no FK, mobile parity)
    // and registering a session creates no messages.
    store.upsert_session(record("s-1", "t", 1, 1)).unwrap();
    assert!(store.list_sessions().unwrap().len() == 1);
    assert!(!store.session_exists("s-1".to_string()).unwrap());
}
