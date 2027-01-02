use super::*;
use crate::private_stored_token::tests::{fixture, insert};

fn prefs(db: &Connection) {
    db.execute_batch("CREATE TABLE user_preferences(user_id TEXT NOT NULL,key TEXT NOT NULL,value TEXT NOT NULL,updated_at REAL NOT NULL,PRIMARY KEY(user_id,key)); INSERT INTO user_preferences VALUES('other','capability:read','off',0),('fictional-owner','send_enabled','off',0); PRAGMA query_only=ON;").unwrap();
}
#[test]
fn actual_same_receipt_full_identity_and_exact_read_preference() {
    let db = fixture();
    insert(
        &db,
        "id",
        "fixture-private-full",
        "personal",
        "access",
        Some("full_access"),
        None,
        None,
    );
    prefs(&db);
    let receipt = match_stored_bearer(&db, "fixture-private-full", 10.0)
        .unwrap()
        .unwrap();
    assert_eq!(
        receipt.observe_self_display(&db, 10.0).unwrap(),
        SelfDisplay::Metadata(
            json!({"user_id":"fictional-owner","username":"fixture","can_manage":true})
        )
    );
    db.execute_batch("PRAGMA query_only=OFF; INSERT INTO user_preferences VALUES('fictional-owner','capability:read','off',0); PRAGMA query_only=ON;").unwrap();
    assert_eq!(
        receipt.observe_self_display(&db, 10.0).unwrap(),
        SelfDisplay::Metadata(
            json!({"user_id":"fictional-owner","username":"fixture","can_manage":false})
        )
    );
    let other = fixture();
    assert_eq!(
        receipt.observe_self_display(&other, 10.0).unwrap(),
        SelfDisplay::Unavailable
    );
    db.execute_batch("PRAGMA query_only=OFF; UPDATE users SET username='changed' WHERE id='fictional-owner'; PRAGMA query_only=ON;").unwrap();
    assert_eq!(
        receipt.observe_self_display(&db, 10.0).unwrap(),
        SelfDisplay::Unavailable
    );
}
#[test]
fn exact_legacy_scope_refusal_before_preferences_and_malformed_schema_unavailable() {
    let db = fixture();
    for (name, kind, scope, refs, expected) in [
        (
            "read",
            "personal",
            Some("read_only"),
            None,
            "read_only_token",
        ),
        (
            "meeting",
            "personal",
            Some("meeting_recording"),
            None,
            "meeting_recording_scope_only",
        ),
        (
            "scope",
            "personal",
            Some("scoped_messenger"),
            Some("[]"),
            "messenger_scope_only",
        ),
    ] {
        insert(&db, name, name, kind, "access", scope, refs, None);
        let receipt = match_stored_bearer(&db, name, 10.0).unwrap().unwrap();
        db.execute_batch("PRAGMA query_only=ON;").unwrap();
        assert_eq!(
            receipt.observe_self_display(&db, 10.0).unwrap(),
            SelfDisplay::Refused(expected)
        );
        db.execute_batch("PRAGMA query_only=OFF;").unwrap();
    }
    insert(
        &db,
        "full",
        "fixture-full",
        "personal",
        "access",
        None,
        None,
        None,
    );
    db.execute_batch(
        "CREATE TABLE user_preferences(user_id TEXT,key TEXT,value TEXT); PRAGMA query_only=ON;",
    )
    .unwrap();
    let receipt = match_stored_bearer(&db, "fixture-full", 10.0)
        .unwrap()
        .unwrap();
    assert_eq!(
        receipt.observe_self_display(&db, 10.0).unwrap(),
        SelfDisplay::Unavailable
    );
}
