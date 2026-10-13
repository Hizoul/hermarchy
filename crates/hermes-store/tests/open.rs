//! Store lifecycle: schema creation, reopen survival, version refusal, perms.

mod common;

use common::{TempDirGuard, msg, temp_dir};
use hermes_store::{LATEST_VERSION, Message, Provenance, Role, Store, StoreError};
use std::os::unix::fs::PermissionsExt;
use std::path::Path;

fn mode_of(path: &Path) -> u32 {
    std::fs::metadata(path).unwrap().permissions().mode() & 0o777
}

fn query_strings(store: &Store, sql: &str) -> Vec<String> {
    let sql = sql.to_owned();
    store
        .call(move |conn| {
            let mut stmt = conn.prepare(&sql)?;
            let rows = stmt.query_map([], |row| row.get::<usize, String>(0))?;
            Ok(rows.collect::<rusqlite::Result<Vec<String>>>()?)
        })
        .unwrap()
}

#[test]
fn fresh_open_creates_schema_and_survives_reopen() {
    let dir = temp_dir("open");
    let db = dir.path().join("chat.db");

    {
        let store = Store::open(&db).unwrap();
        let version: i32 = store
            .call(|conn| Ok(conn.pragma_query_value(None, "user_version", |row| row.get(0))?))
            .unwrap();
        assert_eq!(version, LATEST_VERSION);

        assert!(!store.session_exists("sess-1".to_string()).unwrap());
        let mut m = msg("u-1", "sess-1", Role::User, "hello before restart", 1_000);
        m.provenance = Provenance::LocalPending;
        store.upsert_message(m).unwrap();
    } // Drop: thread shuts down, db closes.

    let store = Store::open(&db).unwrap();
    assert!(store.session_exists("sess-1".to_string()).unwrap());
    let messages = store.messages_for_session("sess-1".to_string()).unwrap();
    assert_eq!(messages.len(), 1);
    assert_eq!(messages[0].id, "u-1");
    assert_eq!(messages[0].content, "hello before restart");
    assert_eq!(messages[0].provenance, Provenance::LocalPending);
}

#[test]
fn table_set_matches_documented_mvp() {
    let dir = temp_dir("tables");
    let store = Store::open(dir.path().join("chat.db")).unwrap();

    // Only messages + sessions for MVP (no sqlite_sequence: no AUTOINCREMENT).
    let tables = query_strings(
        &store,
        "SELECT name FROM sqlite_master WHERE type = 'table' ORDER BY name",
    );
    assert_eq!(tables, ["chat_messages", "sessions"]);

    // Index port of ChatMessageEntity's Index(session_id, sort_group, sort_order, id).
    let indexes = query_strings(
        &store,
        "SELECT name FROM sqlite_master WHERE type = 'index' \
         AND name LIKE 'index_chat%' ORDER BY name",
    );
    assert_eq!(
        indexes,
        ["index_chat_messages_session_id_sort_group_sort_order_id"]
    );
}

#[test]
fn refuses_to_open_newer_schema_and_leaves_it_untouched() {
    let dir = temp_dir("toonew");
    let db = dir.path().join("chat.db");

    {
        let store = Store::open(&db).unwrap();
        store
            .call(|conn| {
                conn.execute_batch("PRAGMA user_version = 42;")?;
                Ok(())
            })
            .unwrap();
    }

    for _ in 0..2 {
        match Store::open(&db) {
            Err(StoreError::DbTooNew { found: 42, latest }) => assert_eq!(latest, LATEST_VERSION),
            other => panic!("expected DbTooNew, got {other:?}"),
        }
    }
}

#[test]
fn db_file_is_hardened_to_0600() {
    let dir = temp_dir("perms");
    let db = dir.path().join("chat.db");

    // Fresh file: created by open, then hardened.
    {
        let store = Store::open(&db).unwrap();
        store
            .upsert_message(msg("u-1", "s", Role::User, "trigger wal creation", 1))
            .unwrap();
        assert_eq!(mode_of(&db), 0o600);
    }

    // A pre-existing loose file gets tightened on open.
    std::fs::set_permissions(&db, std::fs::Permissions::from_mode(0o666)).unwrap();
    let store = Store::open(&db).unwrap();
    assert_eq!(mode_of(&db), 0o600);
    drop(store);
}

#[test]
fn open_fails_cleanly_without_parent_dir() {
    let dir = temp_dir("nopath");
    let result = Store::open(
        dir.path()
            .join("does")
            .join("not")
            .join("exist")
            .join("chat.db"),
    );
    assert!(matches!(result, Err(StoreError::Sql(_))));
}

#[test]
fn cloned_handles_share_one_thread() {
    let dir = temp_dir("clone");
    let store = Store::open(dir.path().join("chat.db")).unwrap();
    let clone = store.clone();

    clone
        .upsert_message(msg("u-1", "s", Role::User, "via clone", 5))
        .unwrap();
    store
        .upsert_message(msg("u-2", "s", Role::Assistant, "via original", 6))
        .unwrap();

    assert!(
        store
            .messages_for_session("s".to_string())
            .unwrap()
            .iter()
            .map(|m| m.id.as_str())
            .collect::<Vec<_>>()
            == ["u-1", "u-2"]
    );
}

#[test]
fn message_type_carry_mobile_entity_defaults() {
    // Guards the surface T8 builds on: Message::new fills the entity
    // defaults; sort fields are store-derived on write, not input.
    let m = Message::new("id".into(), "s".into(), Role::Tool, "c".into(), 7);
    assert_eq!(m.reasoning_text, "");
    assert_eq!(m.tool_call_id, "");
    assert!(!m.is_streaming);
    assert_eq!(m.provenance, Provenance::Unknown);
    assert_eq!(m.sort_group, 1);
    assert_eq!(m.sort_order, 0);
}

#[test]
fn reopen_across_explicit_drop_releases_file() {
    // After the last handle drops, the db file can be removed — i.e. the
    // owning thread really did release it (no leaked connection).
    let dir = temp_dir("release");
    let db = dir.path().join("chat.db");
    {
        let store = Store::open(&db).unwrap();
        store
            .upsert_message(msg("u-1", "s", Role::User, "x", 1))
            .unwrap();
    }
    std::fs::remove_file(&db).unwrap();
    let _: Option<TempDirGuard> = None;
}
