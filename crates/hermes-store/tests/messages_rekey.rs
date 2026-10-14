//! Card T8: late session binding — `Store::rekey_message` moves an
//! UNCONFIRMED row to its created session key and refuses confirmed rows.

mod common;

use common::{msg, temp_dir};
use hermes_store::{Provenance, Role, Store};

const S: &str = "sess-1";

#[test]
fn rekey_moves_unconfirmed_and_refuses_confirmed() {
    let dir = temp_dir("rekey");
    let store = Store::open(dir.path().join("chat.db")).unwrap();

    // A pre-session row (persist-then-send, no rest id) and a confirmed
    // canonical row in the WRONG session (mimicking a late binding).
    let mut pre = msg("u-1", "unbound", Role::User, "hello", 101);
    pre.provenance = Provenance::LocalPending;
    let confirmed = msg("rest-elsewhere-1", "elsewhere", Role::User, "bound", 102);
    store
        .upsert_messages(vec![pre.clone(), confirmed.clone()])
        .unwrap();

    // The unconfirmed row moves.
    assert!(
        store
            .rekey_message("u-1".to_string(), S.to_string())
            .unwrap()
    );
    let moved = store.get_message("u-1".to_string()).unwrap().unwrap();
    assert_eq!(moved.session_id, S);

    // The confirmed row (rest_id set) is a no-op move.
    let mut bound = confirmed.clone();
    bound.session_id = "unbound".to_string();
    store.upsert_message(bound).unwrap();
    assert!(
        !store
            .rekey_message("rest-elsewhere-1".to_string(), S.to_string())
            .unwrap()
    );
    let stays = store
        .get_message("rest-elsewhere-1".to_string())
        .unwrap()
        .unwrap();
    assert_eq!(stays.session_id, "unbound");

    // Unknown ids are a false, harmless no-op.
    assert!(
        !store
            .rekey_message("missing".to_string(), S.to_string())
            .unwrap()
    );
}
