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

#[test]
fn actual_primary_mark_seen_uses_exact_owner_read_capability_not_send() {
    let setup = || {
        let db = fixture();
        db.execute_batch("CREATE TABLE users(id TEXT PRIMARY KEY,username TEXT NOT NULL,role TEXT NOT NULL); INSERT INTO users VALUES('owner-a','fixture','owner'),('owner-b','foreign','user'); CREATE TABLE api_tokens(id TEXT PRIMARY KEY,user_id TEXT NOT NULL,token_hash BLOB UNIQUE NOT NULL,revoked_at REAL,kind TEXT NOT NULL,token_type TEXT NOT NULL,expires_at REAL,scope TEXT,account_refs TEXT);
            CREATE TABLE user_preferences(user_id TEXT NOT NULL,key TEXT NOT NULL,value TEXT NOT NULL,updated_at REAL,PRIMARY KEY(user_id,key));
            INSERT INTO user_preferences VALUES('owner-a','capability:send','0',1);").unwrap();
        for (id, bearer, owner, scope) in [
            ("full", "synthetic-full", "owner-a", "full_access"),
            ("ro", "synthetic-ro", "owner-a", "read_only"),
            ("other", "synthetic-other", "owner-b", "full_access"),
        ] {
            db.execute("INSERT INTO api_tokens(id,user_id,token_hash,kind,token_type,scope,expires_at) VALUES(?1,?2,?3,'personal','access',?4,50)",
            params![id,owner,crate::private_token_digest::credential_digest(bearer).as_slice(),scope]).unwrap();
        }
        db
    };
    let read = setup();
    let outer = crate::private_stored_token::match_stored_bearer(&read, "synthetic-full", 10.)
        .unwrap()
        .unwrap();
    let inner = crate::private_stored_token::match_stored_bearer(&read, "synthetic-full", 10.)
        .unwrap()
        .unwrap();
    let ro = crate::private_stored_token::match_stored_bearer(&read, "synthetic-ro", 10.)
        .unwrap()
        .unwrap();
    let mut writer = setup();
    let args = serde_json::json!({"source":"telegram","message_id":"ordinary"});
    writer
        .execute_batch("INSERT INTO user_preferences VALUES('owner-a','capability:read','0',1)")
        .unwrap();
    assert!(apply_primary_stored_mark_seen(
        &mut writer,
        "synthetic-full",
        &outer,
        &inner,
        &args,
        || 10.
    )
    .is_err());
    assert_eq!(state(&writer, "owner-a", "telegram", "ordinary"), None);
    writer
        .execute_batch("UPDATE user_preferences SET value='1' WHERE key='capability:read'")
        .unwrap();

    assert!(
        apply_primary_stored_mark_seen(&mut writer, "synthetic-ro", &ro, &ro, &args, || 10.)
            .is_err()
    );
    assert!(apply_primary_stored_mark_seen(
        &mut writer,
        "synthetic-other",
        &outer,
        &inner,
        &args,
        || 10.
    )
    .is_err());
    assert_eq!(
        apply_primary_stored_mark_seen(
            &mut writer,
            "synthetic-full",
            &outer,
            &inner,
            &args,
            || 10.
        )
        .unwrap(),
        serde_json::json!({"ok":true,"changed":true})
    );
    assert_eq!(
        apply_primary_stored_mark_seen(
            &mut writer,
            "synthetic-full",
            &outer,
            &inner,
            &args,
            || 11.
        )
        .unwrap(),
        serde_json::json!({"ok":true,"changed":false})
    );
    assert_eq!(state(&writer, "owner-a", "telegram", "ordinary"), Some(10.));
    assert_eq!(state(&writer, "owner-b", "telegram", "ordinary"), None);
    assert_eq!(state(&writer, "owner-a", "local", "ordinary"), None);
    assert_eq!(
        apply_primary_stored_mark_seen(
            &mut writer,
            "synthetic-full",
            &outer,
            &inner,
            &serde_json::json!({"source":"telegram","message_id":"foreign-only"}),
            || 11.
        )
        .unwrap(),
        serde_json::json!({"ok":true,"changed":false})
    );
    writer.execute_batch("CREATE TRIGGER sabotage AFTER UPDATE ON messages WHEN NEW.message_id='outgoing' BEGIN UPDATE messages SET seen_at=NULL WHERE user_id=NEW.user_id AND source=NEW.source AND message_id=NEW.message_id; END;").unwrap();
    assert!(apply_primary_stored_mark_seen(
        &mut writer,
        "synthetic-full",
        &outer,
        &inner,
        &serde_json::json!({"source":"telegram","message_id":"outgoing"}),
        || 11.
    )
    .is_err());
    assert_eq!(state(&writer, "owner-a", "telegram", "outgoing"), None);
    assert!(apply_primary_stored_mark_seen(
        &mut writer,
        "synthetic-full",
        &outer,
        &inner,
        &serde_json::json!({"source":"telegram","message_id":"deleted","user_id":"owner-b"}),
        || 11.
    )
    .is_err());
}
