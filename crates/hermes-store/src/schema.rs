//! Schema definition and migration runner.
//!
//! Policy (decided before code, recorded in docs/protocol-notes.md § Store):
//! schema version lives in `PRAGMA user_version`; desktop starts at version 1
//! (mobile's Room v11 numbering is intentionally not inherited); the pending
//! migration range runs in ONE transaction with the version bump last, and a
//! database newer than this build refuses to open instead of being wiped
//! (parity with mobile's `fallbackToDestructiveMigration(false)`).

use crate::error::StoreError;
use rusqlite::Connection;

/// Ordered migration batches: `MIGRATIONS[i]` upgrades version `i` to `i+1`.
pub(crate) const MIGRATIONS: &[&str] = &[
    // 0 -> 1: initial desktop schema — mobile's `chat_messages` table (port of
    // ChatMessageEntity incl. the session/sort index) plus the desktop-only
    // `sessions` registry (see protocol-notes for why sessions differ from
    // mobile's SharedPreferences cache).
    "CREATE TABLE sessions (
         session_id TEXT PRIMARY KEY NOT NULL,
         title      TEXT NOT NULL DEFAULT '',
         created_at INTEGER NOT NULL,
         updated_at INTEGER NOT NULL
     );

     CREATE TABLE chat_messages (
         id                   TEXT PRIMARY KEY NOT NULL,
         session_id           TEXT NOT NULL,
         role                 TEXT NOT NULL,
         content              TEXT NOT NULL,
         reasoning_text       TEXT NOT NULL DEFAULT '',
         timestamp            INTEGER NOT NULL,
         tool_name            TEXT,
         tool_call_id         TEXT NOT NULL DEFAULT '',
         tool_status          TEXT,
         is_streaming         INTEGER NOT NULL DEFAULT 0,
         display_kind         TEXT,
         token_count          INTEGER,
         tps                  REAL,
         completion_id        TEXT,
         rest_id              TEXT,
         sort_group           INTEGER NOT NULL DEFAULT 1,
         sort_order           INTEGER NOT NULL DEFAULT 0,
         message_provenance   TEXT NOT NULL DEFAULT 'UNKNOWN',
         local_anchor_order   INTEGER,
         local_predecessor_id TEXT
     );

     CREATE INDEX index_chat_messages_session_id_sort_group_sort_order_id
         ON chat_messages (session_id, sort_group, sort_order, id);",
];

/// Newest schema version this build knows how to migrate to.
pub const LATEST_VERSION: i32 = MIGRATIONS.len() as i32;

/// Bring the database at `conn` up to [`LATEST_VERSION`].
pub(crate) fn migrate(conn: &Connection) -> Result<(), StoreError> {
    let current: i32 = conn.pragma_query_value(None, "user_version", |row| row.get(0))?;
    if current > LATEST_VERSION {
        return Err(StoreError::DbTooNew {
            found: current,
            latest: LATEST_VERSION,
        });
    }
    if current < 0 {
        return Err(StoreError::Sql(rusqlite::Error::InvalidParameterName(
            format!("corrupt user_version {current}"),
        )));
    }
    if current == LATEST_VERSION {
        return Ok(());
    }

    let tx = conn.unchecked_transaction()?;
    for migration in &MIGRATIONS[current as usize..LATEST_VERSION as usize] {
        tx.execute_batch(migration)?;
    }
    tx.execute_batch(&format!("PRAGMA user_version = {LATEST_VERSION};"))?;
    tx.commit()?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn version(conn: &Connection) -> i32 {
        conn.pragma_query_value(None, "user_version", |row| row.get(0))
            .unwrap()
    }

    #[test]
    fn fresh_database_migrates_to_latest() {
        let conn = Connection::open(":memory:").unwrap();
        assert_eq!(version(&conn), 0);
        migrate(&conn).unwrap();
        assert_eq!(version(&conn), LATEST_VERSION);
        let tables: Vec<String> = {
            let mut stmt = conn
                .prepare("SELECT name FROM sqlite_master WHERE type = 'table' ORDER BY name")
                .unwrap();
            stmt.query_map([], |row| row.get(0))
                .unwrap()
                .map(|r| r.unwrap())
                .collect()
        };
        assert_eq!(tables, ["chat_messages", "sessions"]);
    }

    #[test]
    fn migrate_is_idempotent_and_refuses_unknown_versions() {
        let conn = Connection::open(":memory:").unwrap();
        migrate(&conn).unwrap();
        migrate(&conn).unwrap(); // already latest: no-op
        assert_eq!(version(&conn), LATEST_VERSION);

        // A future build's schema must not be touched by this build.
        conn.execute_batch("PRAGMA user_version = 999;").unwrap();
        match migrate(&conn) {
            Err(StoreError::DbTooNew { found: 999, latest }) => assert_eq!(latest, LATEST_VERSION),
            other => panic!("expected DbTooNew, got {other:?}"),
        }
        assert_eq!(version(&conn), 999);
    }
}
