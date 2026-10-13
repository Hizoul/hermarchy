//! Chat message semantics: ordering derivation, upsert rules, pagination.

mod common;

use common::{TempDirGuard, msg, rest_id, temp_dir};
use hermes_store::{PageCursor, Provenance, Role, Store};

const S: &str = "sess-1";

fn canonical(session: &str, key: i64, content: &str, ts: i64) -> hermes_store::Message {
    msg(
        &rest_id(session, key),
        session,
        Role::Assistant,
        content,
        ts,
    )
}

fn ids(messages: &[hermes_store::Message]) -> Vec<&str> {
    messages.iter().map(|m| m.id.as_str()).collect()
}

#[test]
fn ordering_and_compressed_alias_exclusion() {
    let dir = temp_dir("order");
    let store = Store::open(dir.path().join("chat.db")).unwrap();

    let mut batch = vec![
        canonical(S, 3, "third", 103),
        canonical(S, 1, "first", 101),
        msg("u-1", S, Role::User, "hello", 104),
        msg("u-2", S, Role::User, "/do", 105),
        msg("mk", S, Role::System, "Session created", 100),
    ];
    // Aliased rows keep the sticky COMPRESSED_ALIAS provenance and are
    // excluded from every read path (port of the mobile WHERE clauses).
    let mut alias = msg("uuid-alias", S, Role::Tool, "aliased away", 106);
    alias.provenance = Provenance::CompressedAlias;
    batch.push(alias);
    store.upsert_messages(batch).unwrap();

    let messages = store.messages_for_session(S.to_string()).unwrap();
    // Canonical first (marker -1 < 1 < 3), then locals by insertion cursor.
    assert_eq!(
        ids(&messages),
        ["mk", "rest-sess-1-1", "rest-sess-1-3", "u-1", "u-2"]
    );
    assert_eq!(
        messages
            .iter()
            .map(|m| (m.sort_group, m.sort_order))
            .collect::<Vec<_>>(),
        [(0, -1), (0, 1), (0, 3), (1, 3), (1, 4)]
    );

    // The COMPRESSED_ALIAS row exists (get_message finds it) but every read
    // path excludes it (port of the mobile WHERE clauses).
    assert!(
        store
            .get_message("uuid-alias".to_string())
            .unwrap()
            .is_some()
    );
    assert!(!ids(&messages).contains(&"uuid-alias"));

    // Other sessions stay invisible.
    assert!(!store.session_exists("sess-2".to_string()).unwrap());
    assert!(
        store
            .messages_for_session("sess-2".to_string())
            .unwrap()
            .is_empty()
    );
}

#[test]
fn upsert_derives_ordering_and_backfills_identity() {
    let dir = temp_dir("upsert");
    let store = Store::open(dir.path().join("chat.db")).unwrap();

    store
        .upsert_message(canonical("s-2", 10, "canonical", 10))
        .unwrap();

    // Permanent local (slash command): anchors on the current canonical tail.
    let mut u1 = msg("u-1", "s-2", Role::User, "/compact", 20);
    u1.provenance = Provenance::LocalPending;
    store.upsert_message(u1.clone()).unwrap();
    let stored = store.get_message("u-1".to_string()).unwrap().unwrap();
    assert_eq!((stored.sort_group, stored.sort_order), (1, 2));
    assert_eq!(stored.local_anchor_order, Some(10));
    assert_eq!(stored.provenance, Provenance::LocalPending);

    // A later payload update must not move the row nor re-anchor it.
    let mut u1b = msg("u-1", "s-2", Role::User, "/compact now", 21);
    u1b.local_anchor_order = Some(999);
    store.upsert_message(u1b).unwrap();
    let stored = store.get_message("u-1".to_string()).unwrap().unwrap();
    assert_eq!((stored.sort_group, stored.sort_order), (1, 2));
    assert_eq!(stored.local_anchor_order, Some(10));
    assert_eq!(stored.timestamp, 21);

    // Plain local user message: local order, no anchor (mobile else-branch).
    store
        .upsert_message(msg("u-2", "s-2", Role::User, "plain hello", 22))
        .unwrap();
    let stored = store.get_message("u-2".to_string()).unwrap().unwrap();
    assert_eq!((stored.sort_group, stored.sort_order), (1, 3));
    assert_eq!(stored.local_anchor_order, None);

    // localPredecessorId: first non-null sticks.
    let mut u2b = msg("u-2", "s-2", Role::User, "plain hello", 23);
    u2b.local_predecessor_id = Some("x".to_string());
    store.upsert_message(u2b).unwrap();
    assert_eq!(
        store
            .get_message("u-2".to_string())
            .unwrap()
            .unwrap()
            .local_predecessor_id,
        Some("x".to_string())
    );
    let mut u2c = msg("u-2", "s-2", Role::User, "plain hello", 24);
    u2c.local_predecessor_id = Some("y".to_string());
    store.upsert_message(u2c).unwrap();
    assert_eq!(
        store
            .get_message("u-2".to_string())
            .unwrap()
            .unwrap()
            .local_predecessor_id,
        Some("x".to_string())
    );

    // Confirmation backfill: a local row gains its rest id and reorders into
    // the canonical group while KEEPING its row id (mobile #859 semantics).
    store
        .upsert_message(msg("u-3", "s-2", Role::User, "later", 25))
        .unwrap();
    let mut u3 = msg("u-3", "s-2", Role::User, "later", 25);
    u3.rest_id = Some(rest_id("s-2", 4));
    store.upsert_message(u3).unwrap();
    let stored = store.get_message("u-3".to_string()).unwrap().unwrap();
    assert_eq!((stored.sort_group, stored.sort_order), (0, 4));
    assert_eq!(stored.rest_id, Some(rest_id("s-2", 4)));

    // completionId: incoming wins while present, existing is kept otherwise.
    let mut u1c = msg("u-1", "s-2", Role::User, "/compact now", 21);
    u1c.completion_id = Some("c-2".to_string());
    store.upsert_message(u1c).unwrap();
    let mut u1d = msg("u-1", "s-2", Role::User, "/compact now", 21);
    u1d.completion_id = None;
    store.upsert_message(u1d).unwrap();
    assert_eq!(
        store
            .get_message("u-1".to_string())
            .unwrap()
            .unwrap()
            .completion_id,
        Some("c-2".to_string())
    );

    // Provenance: COMPRESSED_ALIAS sticks forever; LOCAL_PENDING can be
    // overwritten (byte-parity with the Kotlin upsert expression).
    let mut alias = msg("uuid-alias", "s-2", Role::Tool, "alias row", 30);
    alias.provenance = Provenance::CompressedAlias;
    store.upsert_message(alias).unwrap();
    store
        .upsert_message(msg("uuid-alias", "s-2", Role::Tool, "alias row", 31))
        .unwrap();
    assert_eq!(
        store
            .get_message("uuid-alias".to_string())
            .unwrap()
            .unwrap()
            .provenance,
        Provenance::CompressedAlias
    );

    store
        .upsert_message(msg("u-4", "s-2", Role::User, "pending", 32))
        .unwrap();
    store
        .upsert_message(msg("u-4", "s-2", Role::User, "pending", 33))
        .unwrap();
    let stored = store.get_message("u-4".to_string()).unwrap().unwrap();
    assert_eq!(stored.provenance, Provenance::Unknown);

    // Full ordering: canonical group by key, then locals by cursor. The alias
    // row (rowid 5) consumes a physical cursor slot — u-4 took cursor 6, the
    // mobile MAX(rowid) semantics that keep confirmation from reusing a key.
    let messages = store.messages_for_session("s-2".to_string()).unwrap();
    assert_eq!(ids(&messages), ["u-3", "rest-s-2-10", "u-1", "u-2", "u-4"]);
    assert_eq!(
        messages
            .iter()
            .map(|m| (m.sort_group, m.sort_order))
            .collect::<Vec<_>>(),
        [(0, 4), (0, 10), (1, 2), (1, 3), (1, 6)]
    );
}

#[test]
fn pages_walk_backwards_with_ascending_content() {
    let dir = temp_dir("pages");
    let store = Store::open(dir.path().join("chat.db")).unwrap();

    let mut batch = Vec::new();
    for key in 1..=25 {
        batch.push(canonical(S, key, &format!("msg {key}"), key * 1_000));
    }
    batch.push(msg("u-last", S, Role::User, "newest local", 26_000));
    store.upsert_messages(batch).unwrap();

    // Newest page = last 10 rows, oldest→newest: the local tail lands last.
    let page1 = store.latest_message_page(S.to_string(), 10).unwrap();
    assert_eq!(
        ids(&page1),
        [
            "rest-sess-1-17",
            "rest-sess-1-18",
            "rest-sess-1-19",
            "rest-sess-1-20",
            "rest-sess-1-21",
            "rest-sess-1-22",
            "rest-sess-1-23",
            "rest-sess-1-24",
            "rest-sess-1-25",
            "u-last"
        ]
    );
    assert!(
        page1
            .windows(2)
            .all(|w| (w[0].sort_group, w[0].sort_order) < (w[1].sort_group, w[1].sort_order))
    );

    let page2 = store
        .message_page_before(S.to_string(), PageCursor::of(&page1[0]), 10)
        .unwrap();
    assert_eq!(
        ids(&page2),
        [
            "rest-sess-1-7",
            "rest-sess-1-8",
            "rest-sess-1-9",
            "rest-sess-1-10",
            "rest-sess-1-11",
            "rest-sess-1-12",
            "rest-sess-1-13",
            "rest-sess-1-14",
            "rest-sess-1-15",
            "rest-sess-1-16"
        ]
    );

    let page3 = store
        .message_page_before(S.to_string(), PageCursor::of(&page2[0]), 10)
        .unwrap();
    assert_eq!(
        ids(&page3),
        [
            "rest-sess-1-1",
            "rest-sess-1-2",
            "rest-sess-1-3",
            "rest-sess-1-4",
            "rest-sess-1-5",
            "rest-sess-1-6"
        ]
    );
    assert_eq!(
        store
            .message_page_before(S.to_string(), PageCursor::of(&page3[0]), 10)
            .unwrap()
            .len(),
        0
    );

    // Full listing matches all pages concatenated.
    let everything = store.messages_for_session(S.to_string()).unwrap();
    assert_eq!(everything.len(), 26);

    // Cursor of the absolute oldest canonical row still returns locals that
    // sort "after" it in the (group, order, id) tuple — but nothing else.
    let marker = msg("mk", S, Role::System, "Session created", 0);
    store.upsert_message(marker).unwrap();
    let after_marker = store
        .message_page_before(
            S.to_string(),
            PageCursor {
                sort_group: 0,
                sort_order: -1,
                id: "mk".to_string(),
            },
            10,
        )
        .unwrap();
    assert!(after_marker.is_empty());
}

#[test]
fn cursors_deletes_and_monotonic_local_cursor() {
    let dir = temp_dir("cursor");
    let store = Store::open(dir.path().join("chat.db")).unwrap();

    // Empty db: first local cursor is 1; it only ever moves forward.
    assert_eq!(store.next_local_order().unwrap(), 1);
    assert_eq!(
        store.latest_canonical_order("s-9".to_string()).unwrap(),
        None
    );

    store.upsert_message(canonical("s-9", 1, "c1", 10)).unwrap();
    assert_eq!(store.next_local_order().unwrap(), 2);
    assert_eq!(
        store.latest_canonical_order("s-9".to_string()).unwrap(),
        Some(1)
    );

    let mut u2 = msg("u-2", "s-9", Role::User, "confirmed later", 11);
    u2.rest_id = Some(rest_id("s-9", 7));
    store.upsert_message(u2).unwrap();

    // deleteUnconfirmedMessage touches only rows without a confirmed identity.
    store
        .upsert_message(msg("u-1", "s-9", Role::User, "unconfirmed", 12))
        .unwrap();
    assert!(store.delete_unconfirmed_message("u-1".to_string()).unwrap());
    assert!(!store.delete_unconfirmed_message("u-2".to_string()).unwrap());
    assert!(
        !store
            .delete_unconfirmed_message("missing".to_string())
            .unwrap()
    );

    // Full-session delete counts every physical row (confirmed included).
    assert_eq!(
        store
            .delete_messages_for_session("s-9".to_string())
            .unwrap(),
        2
    );
    assert!(
        store
            .messages_for_session("s-9".to_string())
            .unwrap()
            .is_empty()
    );
    assert!(!store.session_exists("s-9".to_string()).unwrap());
    assert_eq!(
        store.latest_canonical_order("s-9".to_string()).unwrap(),
        None
    );
    // Physical sequence restarts once the table is fully empty.
    assert_eq!(store.next_local_order().unwrap(), 1);
}

#[test]
fn stored_ordering_survives_reopen() {
    let dir = temp_dir("reopen");
    let db = dir.path().join("chat.db");
    let expected: Vec<(String, i32, i64)>;

    {
        let store = Store::open(&db).unwrap();
        let mut batch = vec![
            canonical(S, 7, "seven", 7),
            msg("u-a", S, Role::User, "first local", 8),
            msg("mk", S, Role::System, "Session branched", 0),
            canonical(S, 2, "two", 2),
        ];
        let mut slash = msg("u-b", S, Role::User, "/cmd", 9);
        slash.provenance = Provenance::LocalPending;
        batch.push(slash);
        store.upsert_messages(batch).unwrap();
        expected = store
            .messages_for_session(S.to_string())
            .unwrap()
            .into_iter()
            .map(|m| (m.id, m.sort_group, m.sort_order))
            .collect();
        assert_eq!(expected.len(), 5);
    }

    let store = Store::open(&db).unwrap();
    let reopened: Vec<(String, i32, i64)> = store
        .messages_for_session(S.to_string())
        .unwrap()
        .into_iter()
        .map(|m| (m.id, m.sort_group, m.sort_order))
        .collect();
    assert_eq!(reopened, expected);
    // Sanity on the expected shape itself: marker first, then canonical
    // keys ascending, then locals by cursor — no re-derivation on reopen.
    assert_eq!(
        reopened
            .iter()
            .map(|(id, _, _)| id.as_str())
            .collect::<Vec<_>>(),
        ["mk", "rest-sess-1-2", "rest-sess-1-7", "u-a", "u-b"]
    );
    assert_eq!(
        reopened
            .iter()
            .map(|(_, g, o)| (*g, *o))
            .collect::<Vec<_>>(),
        [(0, -1), (0, 2), (0, 7), (1, 2), (1, 5)]
    );
    let _: Option<TempDirGuard> = None;
}
