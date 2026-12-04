//! The store itself: a rusqlite `Connection` owned by exactly one dedicated
//! thread (ARCHITECTURE.md process rule), driven through a cheap-clone handle. Setup
//! (pragmas, migrations, permission hardening) happens synchronously at
//! `open()`, before the connection is handed to the thread; every steady-
//! state operation afterwards runs behind the thread's job loop.

use crate::error::StoreError;
use crate::message::{
    MESSAGE_COLUMNS, Message, Provenance, ToolStatus, canonical_message_order, message_from_row,
};
use crate::paths;
use crate::schema;
use crate::sessions::{self, SessionRecord};
use rusqlite::{Connection, params};
use std::fmt;
use std::path::Path;
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::Duration;

/// Cursor marking the row a page must come strictly before, in
/// `(sort_group, sort_order, id)` order — same key as the mobile DAO's
/// `getMessagePage(beforeGroup, beforeOrder, beforeId, limit)`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PageCursor {
    pub sort_group: i32,
    pub sort_order: i64,
    pub id: String,
}

impl PageCursor {
    /// Cursor pointing at a persisted row: pages fetched with it contain the
    /// rows strictly older than `message`.
    pub fn of(message: &Message) -> PageCursor {
        PageCursor {
            sort_group: message.sort_group,
            sort_order: message.sort_order,
            id: message.id.clone(),
        }
    }
}

impl fmt::Display for PageCursor {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "({}, {}, {})", self.sort_group, self.sort_order, self.id)
    }
}

enum Job {
    Task(Box<dyn FnOnce(&mut Connection) + Send>),
    Shutdown,
}

type Task = Box<dyn FnOnce(&mut Connection) + Send>;

/// Handle to the chat history store. Clones share the single owner thread;
/// dropping the last handle shuts the thread down and closes the database.
#[derive(Clone)]
pub struct Store {
    tx: Sender<Job>,
    joiner: Arc<Mutex<Option<JoinHandle<()>>>>,
}

impl Store {
    /// Open (or create) the database at `path`, run pending migrations, and
    /// start the owner thread. The parent directory must already exist —
    /// use [`Store::open_default`] for the XDG-managed default location.
    pub fn open<P: AsRef<Path>>(path: P) -> Result<Store, StoreError> {
        let path = path.as_ref();
        let conn = Connection::open(path)?;
        configure(&conn)?;
        paths::harden_db_file_perms(path)?;

        let (tx, rx) = mpsc::channel::<Job>();
        let joiner = thread::Builder::new()
            .name("hermes-store".to_string())
            .spawn(move || run_actor(conn, rx))?;
        Ok(Store {
            tx,
            joiner: Arc::new(Mutex::new(Some(joiner))),
        })
    }

    /// Open the chat store at
    /// `<XDG_CONFIG_HOME|$HOME/.config>/hermarchy/chat.db`, creating the
    /// config dir (0700) when missing and hardening the db file to 0600.
    pub fn open_default() -> Result<Store, StoreError> {
        let db_path = paths::default_db_path()?;
        let dir = db_path
            .parent()
            .expect("default db path always has a parent")
            .to_owned();
        paths::ensure_config_dir(&dir)?;
        Store::open(db_path)
    }

    /// Run one arbitrary operation against the owning connection on the
    /// dedicated thread. Typed methods below are built on this; it exists so
    /// later cards (T8+) can add store operations without a second channel.
    pub fn call<R, F>(&self, task: F) -> Result<R, StoreError>
    where
        R: Send + 'static,
        F: FnOnce(&mut Connection) -> Result<R, StoreError> + Send + 'static,
    {
        let (reply_tx, reply_rx) = mpsc::channel();
        let job: Task = Box::new(move |conn: &mut Connection| {
            let _ = reply_tx.send(task(conn));
        });
        self.tx
            .send(Job::Task(job))
            .map_err(|_| StoreError::Closed)?;
        reply_rx.recv().map_err(|_| StoreError::Closed)?
    }

    /// Port of `ChatMessageDao.upsert`: transactional insert-or-update that
    /// derives ordering in the same transaction (see protocol-notes).
    pub fn upsert_message(&self, message: Message) -> Result<(), StoreError> {
        self.call(move |conn| upsert_message(conn, &message))
    }

    /// Port of `upsertAll`: every message derivable inside ONE transaction.
    pub fn upsert_messages(&self, messages: Vec<Message>) -> Result<(), StoreError> {
        self.call(move |conn| {
            let tx = conn.unchecked_transaction()?;
            for message in &messages {
                upsert_in_open_tx(&tx, message)?;
            }
            tx.commit()?;
            Ok(())
        })
    }

    pub fn session_exists(&self, session_id: String) -> Result<bool, StoreError> {
        self.call(move |conn| session_exists(conn, &session_id))
    }

    pub fn get_message(&self, id: String) -> Result<Option<Message>, StoreError> {
        self.call(move |conn| find_message(conn, &id))
    }

    /// All messages of a session, oldest→newest, excluding `COMPRESSED_ALIAS`
    /// rows (port of `getMessagesForSession`).
    pub fn messages_for_session(&self, session_id: String) -> Result<Vec<Message>, StoreError> {
        self.call(move |conn| messages_for_session(conn, &session_id))
    }

    /// Newest `limit` messages of a session, returned oldest→newest (mobile
    /// `getLatestMessagePage` returns DESC; the store flips — see protocol-
    /// notes "API deltas").
    pub fn latest_message_page(
        &self,
        session_id: String,
        limit: usize,
    ) -> Result<Vec<Message>, StoreError> {
        self.call(move |conn| latest_message_page(conn, &session_id, limit))
    }

    /// Page of messages strictly older than `cursor`, oldest→newest (port of
    /// `getMessagePage`).
    pub fn message_page_before(
        &self,
        session_id: String,
        cursor: PageCursor,
        limit: usize,
    ) -> Result<Vec<Message>, StoreError> {
        self.call(move |conn| message_page_before(conn, &session_id, &cursor, limit))
    }

    /// `MAX(rowid) + 1` over ALL rows — the local insertion cursor (port of
    /// `nextLocalOrder`).
    pub fn next_local_order(&self) -> Result<i64, StoreError> {
        self.call(|conn| next_local_order(conn))
    }

    /// `MAX(sort_order)` among canonical (`sort_group = 0`) rows of a session
    /// (port of `latestCanonicalOrder`).
    pub fn latest_canonical_order(&self, session_id: String) -> Result<Option<i64>, StoreError> {
        self.call(move |conn| latest_canonical_order(conn, &session_id))
    }

    pub fn delete_messages_for_session(&self, session_id: String) -> Result<usize, StoreError> {
        self.call(move |conn| {
            Ok(conn.execute(
                "DELETE FROM chat_messages WHERE session_id = ?1",
                params![session_id],
            )?)
        })
    }

    /// Delete a row only while it still has no confirmed identity (port of
    /// `deleteUnconfirmedMessage`); returns whether it was deleted.
    pub fn delete_unconfirmed_message(&self, id: String) -> Result<bool, StoreError> {
        self.call(move |conn| {
            let deleted = conn.execute(
                "DELETE FROM chat_messages WHERE id = ?1 AND rest_id IS NULL",
                params![id],
            )?;
            Ok(deleted > 0)
        })
    }

    /// Move an UNCONFIRMED row to another session key (card T8: rows written
    /// before `session.create` bound the stored id re-key onto it). Returns
    /// whether the row moved. Desktop confirmed identity = a `rest-` id (the
    /// canonical row id IS the row id — replaceCanonicalHistory parity,
    /// `rest_id` stays NULL) AND never re-keys; only local rows move.
    pub fn rekey_message(&self, id: String, to_session: String) -> Result<bool, StoreError> {
        self.call(move |conn| {
            let moved = conn.execute(
                "UPDATE chat_messages SET session_id = ?2
                 WHERE id = ?1 AND rest_id IS NULL AND id NOT LIKE 'rest-%'",
                params![id, to_session],
            )?;
            Ok(moved > 0)
        })
    }

    /// Register/update a session in the local registry (`created_at` fixed on
    /// first upsert).
    pub fn upsert_session(&self, record: SessionRecord) -> Result<(), StoreError> {
        self.call(move |conn| sessions::upsert_session(conn, &record))
    }

    /// Local registry contents, most recently active first.
    pub fn list_sessions(&self) -> Result<Vec<SessionRecord>, StoreError> {
        self.call(|conn| sessions::list_sessions(conn))
    }
}

impl fmt::Debug for Store {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        // No thread internals leak here; the handle is opaque.
        f.debug_struct("Store").finish_non_exhaustive()
    }
}

impl Drop for Store {
    fn drop(&mut self) {
        // Only the last living handle shuts the thread down; concurrent
        // drops are arbitrated by the strong count on `joiner`.
        if Arc::strong_count(&self.joiner) == 1 {
            let joiner = self.joiner.lock().unwrap().take();
            if let Some(joiner) = joiner {
                let _ = self.tx.send(Job::Shutdown);
                let _ = joiner.join();
            }
        }
    }
}

fn run_actor(conn: Connection, rx: Receiver<Job>) {
    let mut conn = conn;
    for job in rx.iter() {
        match job {
            Job::Task(task) => task(&mut conn),
            Job::Shutdown => break,
        }
    }
    // Dropping `conn` closes the database (WAL checkpoint on close).
}

/// Order-sensitive connection setup BEFORE migrations: WAL journals,
/// normal synchronous durability for a local UI cache, and a busy timeout
/// so brief cross-process contention (e.g. sqlite3 CLI inspection) waits
/// instead of failing instantly — then the schema is brought to
/// [`crate::schema::LATEST_VERSION`].
fn configure(conn: &Connection) -> Result<(), StoreError> {
    conn.busy_timeout(Duration::from_millis(5_000))?;
    conn.execute_batch("PRAGMA journal_mode = WAL; PRAGMA synchronous = NORMAL;")?;
    schema::migrate(conn)
}

// ---------------------------------------------------------------------------
// Blocking operations (run on the owning thread; take &Connection)
// ---------------------------------------------------------------------------

/// Port of `ChatMessageDao.sessionExists`.
fn session_exists(conn: &Connection, session_id: &str) -> Result<bool, StoreError> {
    let exists: i64 = conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM chat_messages WHERE session_id = ?1)",
        params![session_id],
        |row| row.get(0),
    )?;
    Ok(exists != 0)
}

/// Port of `ChatMessageDao.getMessagesForSession`.
fn messages_for_session(conn: &Connection, session_id: &str) -> Result<Vec<Message>, StoreError> {
    let mut stmt = conn.prepare(&format!(
        "SELECT {MESSAGE_COLUMNS}
         FROM chat_messages
         WHERE session_id = ?1 AND message_provenance != 'COMPRESSED_ALIAS'
         ORDER BY sort_group, sort_order, id"
    ))?;
    let mut out = Vec::new();
    let rows = stmt.query_map(params![session_id], message_from_row)?;
    for row in rows {
        out.push(row?);
    }
    Ok(out)
}

/// Newest-anchored page, DESC inside, reversed at the boundary.
fn latest_message_page(
    conn: &Connection,
    session_id: &str,
    limit: usize,
) -> Result<Vec<Message>, StoreError> {
    let limit = i64::try_from(limit).unwrap_or(i64::MAX);
    page(conn, session_id, None, limit)
}

/// Cursor-anchored older page.
fn message_page_before(
    conn: &Connection,
    session_id: &str,
    cursor: &PageCursor,
    limit: usize,
) -> Result<Vec<Message>, StoreError> {
    let limit = i64::try_from(limit).unwrap_or(i64::MAX);
    page(conn, session_id, Some(cursor), limit)
}

fn page(
    conn: &Connection,
    session_id: &str,
    before: Option<&PageCursor>,
    limit: i64,
) -> Result<Vec<Message>, StoreError> {
    let sql = format!(
        "SELECT {MESSAGE_COLUMNS}
         FROM chat_messages
         WHERE session_id = ?1 AND message_provenance != 'COMPRESSED_ALIAS'
         {}
         ORDER BY sort_group DESC, sort_order DESC, id DESC
         LIMIT ?2",
        if before.is_some() {
            " AND (sort_group, sort_order, id) < (?3, ?4, ?5)"
        } else {
            ""
        }
    );
    let mut stmt = conn.prepare(&sql)?;
    let mut out = Vec::new();
    match before {
        None => {
            for row in stmt.query_map(params![session_id, limit], message_from_row)? {
                out.push(row?);
            }
        }
        Some(cursor) => {
            for row in stmt.query_map(
                params![
                    session_id,
                    limit,
                    cursor.sort_group,
                    cursor.sort_order,
                    cursor.id
                ],
                message_from_row,
            )? {
                out.push(row?);
            }
        }
    }
    out.reverse(); // store convention: pages come back oldest→newest
    Ok(out)
}

/// Port of `ChatMessageDao.getMessage`.
fn find_message(conn: &Connection, id: &str) -> Result<Option<Message>, StoreError> {
    let sql = format!("SELECT {MESSAGE_COLUMNS} FROM chat_messages WHERE id = ?1");
    match conn.query_row(&sql, params![id], message_from_row) {
        Ok(message) => Ok(Some(message)),
        Err(rusqlite::Error::QueryReturnedNoRows) => Ok(None),
        Err(e) => Err(e.into()),
    }
}

/// Port of `ChatMessageDao.nextLocalOrder`. Includes every physically
/// present row (aliases included) so confirmation can never reuse a local
/// cursor key.
fn next_local_order(conn: &Connection) -> Result<i64, StoreError> {
    Ok(conn.query_row(
        "SELECT COALESCE(MAX(rowid), 0) + 1 FROM chat_messages",
        [],
        |row| row.get(0),
    )?)
}

/// Port of `ChatMessageDao.latestCanonicalOrder`. `MAX()` over an empty
/// set returns a single NULL row, decoded as `None`.
fn latest_canonical_order(conn: &Connection, session_id: &str) -> Result<Option<i64>, StoreError> {
    let max: Option<i64> = conn.query_row(
        "SELECT MAX(sort_order) FROM chat_messages WHERE session_id = ?1 AND sort_group = 0",
        params![session_id],
        |row| row.get(0),
    )?;
    Ok(max)
}

/// Port of `ChatMessageDao.upsert` — derive the final row state, then write.
/// Transactional: existing-row lookup, cursor allocation and the write all
/// see one consistent snapshot.
fn upsert_message(conn: &Connection, message: &Message) -> Result<(), StoreError> {
    let tx = conn.unchecked_transaction()?;
    upsert_in_open_tx(&tx, message)?;
    tx.commit()?;
    Ok(())
}

fn upsert_in_open_tx(conn: &Connection, message: &Message) -> Result<(), StoreError> {
    let existing = find_message(conn, &message.id)?;

    // restId: first sighting wins (message.restId ?: existing?.restId).
    let rest_id = message
        .rest_id
        .to_owned()
        .or_else(|| existing.as_ref().and_then(|e| e.rest_id.to_owned()));
    let canonical = if message.is_session_start_marker() {
        Some(-1)
    } else {
        canonical_message_order(
            rest_id.as_deref().unwrap_or(&message.id),
            &message.session_id,
        )
    };

    // localAnchorOrder: capture once, transactionally — a later payload
    // update can never move an old local event (existing keeps its anchor).
    let local_anchor_order = match &existing {
        Some(existing) => existing.local_anchor_order.or(message.local_anchor_order),
        None if canonical.is_none() && message.is_permanently_local() => {
            match message.local_anchor_order {
                Some(anchor) => Some(anchor),
                None => {
                    let latest = latest_canonical_order(conn, &message.session_id)?;
                    // latestCanonicalOrder(...) ?: -1L
                    Some(latest.unwrap_or(-1))
                }
            }
        }
        None => message.local_anchor_order,
    };

    // sortOrder: canonicalOrder ?: existing?.sortOrder ?: nextLocalOrder().
    let sort_order = match canonical {
        Some(order) => order,
        None => match &existing {
            Some(existing) => existing.sort_order,
            None => next_local_order(conn)?,
        },
    };
    let sort_group = if canonical.is_some() { 0 } else { 1 };

    // COMPRESSED_ALIAS provenance only ever sticks (mobile parity); a
    // LOCAL_PENDING row CAN be overwritten by UNKNOWN, exactly as the Kotlin
    // upsert does.
    let provenance = match existing.as_ref().map(|e| e.provenance) {
        Some(Provenance::CompressedAlias) => Provenance::CompressedAlias,
        _ => message.provenance,
    };

    // completionId: message.completionId ?: existing?.completionId.
    let completion_id = message
        .completion_id
        .to_owned()
        .or_else(|| existing.as_ref().and_then(|e| e.completion_id.to_owned()));

    // localPredecessorId: existing?.localPredecessorId ?: message.
    let local_predecessor_id = existing
        .as_ref()
        .and_then(|e| e.local_predecessor_id.to_owned())
        .or_else(|| message.local_predecessor_id.to_owned());

    let final_row = Message {
        id: message.id.clone(),
        session_id: message.session_id.clone(),
        role: message.role,
        content: message.content.clone(),
        reasoning_text: message.reasoning_text.clone(),
        timestamp: message.timestamp,
        tool_name: message.tool_name.clone(),
        tool_call_id: message.tool_call_id.clone(),
        tool_status: message.tool_status,
        is_streaming: message.is_streaming,
        display_kind: message.display_kind.clone(),
        token_count: message.token_count,
        tps: message.tps,
        completion_id,
        rest_id: rest_id.clone(),
        sort_group,
        sort_order,
        provenance,
        local_anchor_order,
        local_predecessor_id,
    };
    write_message(conn, &final_row)
}

const MESSAGE_PARAM_COUNT: usize = 20;

fn write_message(conn: &Connection, message: &Message) -> Result<(), StoreError> {
    let placeholders: Vec<String> = (1..=MESSAGE_PARAM_COUNT).map(|i| format!("?{i}")).collect();
    let set_clause: Vec<String> = MESSAGE_COLUMNS
        .split(", ")
        .filter(|col| *col != "id")
        .map(|col| format!("{col} = excluded.{col}"))
        .collect();
    let sql = format!(
        "INSERT INTO chat_messages ({MESSAGE_COLUMNS})
         VALUES ({})
         ON CONFLICT(id) DO UPDATE SET {}",
        placeholders.join(", "),
        set_clause.join(", ")
    );
    conn.execute(
        &sql,
        params![
            message.id,
            message.session_id,
            message.role.as_str(),
            message.content,
            message.reasoning_text,
            message.timestamp,
            message.tool_name,
            message.tool_call_id,
            message.tool_status.map(ToolStatus::as_str),
            message.is_streaming,
            message.display_kind,
            message.token_count,
            message.tps,
            message.completion_id,
            message.rest_id,
            message.sort_group,
            message.sort_order,
            message.provenance.as_str(),
            message.local_anchor_order,
            message.local_predecessor_id,
        ],
    )?;
    Ok(())
}
