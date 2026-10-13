//! Desktop-only session registry (`sessions` table).
//!
//! NOT a mobile port: mobile caches the session list as JSON in
//! SharedPreferences (`SessionListCacheStore.kt`) and the gateway stays the
//! authoritative source. The registry lets the desktop sidebar render
//! history it has already seen even while the gateway is unreachable.

use crate::error::StoreError;
use rusqlite::{Connection, params};

/// One known session. `created_at` is fixed on first sight, `updated_at` on
/// every upsert; both are epoch milliseconds supplied by the caller.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionRecord {
    pub session_id: String,
    pub title: String,
    pub created_at: i64,
    pub updated_at: i64,
}

pub(crate) fn upsert_session(conn: &Connection, record: &SessionRecord) -> Result<(), StoreError> {
    // created_at deliberately NOT updated on conflict (protocol-notes).
    conn.execute(
        "INSERT INTO sessions (session_id, title, created_at, updated_at)
         VALUES (?1, ?2, ?3, ?4)
         ON CONFLICT(session_id) DO UPDATE SET
             title = excluded.title,
             updated_at = excluded.updated_at",
        params![
            record.session_id,
            record.title,
            record.created_at,
            record.updated_at
        ],
    )?;
    Ok(())
}

pub(crate) fn list_sessions(conn: &Connection) -> Result<Vec<SessionRecord>, StoreError> {
    let mut stmt = conn.prepare(
        "SELECT session_id, title, created_at, updated_at
         FROM sessions
         ORDER BY updated_at DESC, session_id ASC",
    )?;
    let mut out = Vec::new();
    let rows = stmt.query_map([], |row| {
        Ok(SessionRecord {
            session_id: row.get(0)?,
            title: row.get(1)?,
            created_at: row.get(2)?,
            updated_at: row.get(3)?,
        })
    })?;
    for row in rows {
        out.push(row?);
    }
    Ok(out)
}
