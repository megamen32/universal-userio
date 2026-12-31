use super::*;
use rusqlite::{params, Connection};

fn fixture() -> Connection {
    let db = Connection::open_in_memory().unwrap();
    db.execute_batch(include_str!("../tests/fixtures/local_mark_seen_store.sql"))
        .unwrap();
    db
}

fn state(db: &Connection, user: &str, source: &str, key: &str) -> Option<f64> {
    db.query_row(
        "SELECT seen_at FROM messages WHERE user_id=?1 AND source=?2 AND message_id=?3",
        params![user, source, key],
        |r| r.get(0),
    )
    .unwrap()
}

fn selection<'a>(
    source: &'a str,
    message_id: &'a str,
    chat: Option<&'a str>,
) -> MarkSeenSelection<'a> {
    MarkSeenSelection {
        source,
        message_id,
        expected_conversation: chat,
    }
}

#[test]
fn actual_local_mark_seen_is_owner_scoped_idempotent_and_preserves_legacy_rows() {
    let mut db = fixture();
    let owner = AdmittedOwner::from_admission("owner-a").unwrap();
    assert!(mark_seen(
        &mut db,
        &owner,
        selection("telegram", "ordinary", Some("chat-a")),
        17.0
    )
    .unwrap());
    assert!(!mark_seen(
        &mut db,
        &owner,
        selection("telegram", "ordinary", Some("chat-a")),
        18.0
    )
    .unwrap());
    assert_eq!(state(&db, "owner-a", "telegram", "ordinary"), Some(17.0));
    assert_eq!(state(&db, "owner-b", "telegram", "ordinary"), None);
    assert_eq!(state(&db, "owner-a", "local", "ordinary"), None);
    assert!(!mark_seen(
        &mut db,
        &owner,
        selection("telegram", "foreign-only", None),
        19.0
    )
    .unwrap());
    for key in ["outgoing", "deleted"] {
        assert!(mark_seen(
            &mut db,
            &owner,
            selection("telegram", key, Some("chat-a")),
            20.0
        )
        .unwrap());
        assert_eq!(state(&db, "owner-a", "telegram", key), Some(20.0));
    }
    assert_eq!(state(&db, "owner-a", "telegram", "already"), Some(5.0));
    assert_eq!(db.query_row("SELECT provider_read FROM messages WHERE user_id='owner-a' AND source='telegram' AND message_id='ordinary'", [], |r| r.get::<_,i64>(0)).unwrap(), 0);
}

#[test]
fn invalid_chat_clock_and_failed_write_never_commit() {
    let mut db = fixture();
    let owner = AdmittedOwner::from_admission("owner-a").unwrap();
    assert!(mark_seen(
        &mut db,
        &owner,
        selection("telegram", "ordinary", Some("chat-b")),
        17.0
    )
    .is_err());
    assert!(mark_seen(
        &mut db,
        &owner,
        selection("telegram", "ordinary", Some("chat-a")),
        f64::NAN
    )
    .is_err());
    db.execute_batch(
        "CREATE TRIGGER sabotage_seen AFTER UPDATE ON messages
         WHEN NEW.user_id='owner-a' AND NEW.source='telegram' AND NEW.message_id='ordinary'
         BEGIN UPDATE messages SET seen_at=NULL WHERE user_id=NEW.user_id AND source=NEW.source AND message_id=NEW.message_id; END;"
    ).unwrap();
    assert!(mark_seen(
        &mut db,
        &owner,
        selection("telegram", "ordinary", Some("chat-a")),
        17.0
    )
    .is_err());
    assert_eq!(state(&db, "owner-a", "telegram", "ordinary"), None);
    db.execute_batch("DROP TRIGGER sabotage_seen; PRAGMA query_only=ON;")
        .unwrap();
    assert!(mark_seen(
        &mut db,
        &owner,
        selection("telegram", "ordinary", Some("chat-a")),
        17.0
    )
    .is_err());
    assert_eq!(state(&db, "owner-a", "telegram", "ordinary"), None);
}

#[test]
fn duplicate_untrusted_rows_are_refused_before_any_mutation() {
    let mut db = Connection::open_in_memory().unwrap();
    db.execute_batch(
        "CREATE TABLE messages(user_id TEXT,source TEXT,message_id TEXT,conversation_id TEXT,seen_at REAL);
         INSERT INTO messages VALUES ('owner-a','local','k','chat-a',NULL),
            ('owner-a','local','k','other-chat',NULL);"
    ).unwrap();
    let owner = AdmittedOwner::from_admission("owner-a").unwrap();
    assert!(mark_seen(&mut db, &owner, selection("local", "k", None), 17.0).is_err());
    assert_eq!(
        db.query_row(
            "SELECT COUNT(*) FROM messages WHERE seen_at IS NOT NULL",
            [],
            |r| r.get::<_, i64>(0)
        )
        .unwrap(),
        0
    );
}
