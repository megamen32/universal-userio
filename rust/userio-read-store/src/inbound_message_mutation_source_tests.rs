use super::*;
use rusqlite::{params, Connection};

const SCHEMA: &str = "CREATE TABLE messages(user_id TEXT NOT NULL,source TEXT NOT NULL,message_id TEXT NOT NULL,
    conversation_id TEXT NOT NULL,sender TEXT NOT NULL,body TEXT NOT NULL,direction TEXT NOT NULL,received_at REAL NOT NULL,
    sender_is_bot INTEGER NOT NULL,edited_at REAL,provider_read INTEGER,outbox_receipt TEXT NOT NULL,
    provider_reply_to TEXT,provider_thread_id TEXT,PRIMARY KEY(user_id,source,message_id))";

#[test]
fn fictional_exact_insert_update_scope_and_rollback() {
    let mut db = Connection::open_in_memory().unwrap();
    db.execute_batch(SCHEMA).unwrap();
    let tx = db.transaction().unwrap();
    let insert = |owner: &str, source: &str, id: &str, conversation: &str| {
        tx.execute(
            INSERT_MESSAGE,
            params![
                owner,
                source,
                id,
                conversation,
                "fictional-sender",
                "",
                "incoming",
                10.0,
                0,
                Option::<f64>::None,
                Option::<i64>::None,
                "",
                Option::<&str>::None,
                Option::<&str>::None
            ],
        )
        .unwrap()
    };
    assert_eq!(
        insert("fictional-owner-a", "local", "fictional-key", "first"),
        1
    );
    assert_eq!(
        insert("fictional-owner-a", "local", "fictional-key", "first"),
        0
    );
    assert_eq!(
        insert("fictional-owner-a", "local", "fictional-key", "unrelated"),
        0
    );
    assert_eq!(
        insert("fictional-owner-b", "local", "fictional-key", "first"),
        1
    );
    assert_eq!(
        insert("fictional-owner-a", "other", "fictional-key", "first"),
        1
    );
    let update = |owner: &str, source: &str, id: &str, conversation: &str| {
        tx.execute(
            UPDATE_MESSAGE_METADATA,
            params![
                "outgoing",
                12.5,
                1,
                1,
                13.0,
                "fictional-reply",
                "fictional-thread",
                owner,
                source,
                id,
                conversation
            ],
        )
        .unwrap()
    };
    assert_eq!(
        update("fictional-owner-a", "local", "fictional-key", "unrelated"),
        0
    );
    assert_eq!(
        update("fictional-owner-a", "local", "fictional-key", "first"),
        1
    );
    let read = |owner: &str, source: &str| {
        tx.query_row(
        "SELECT conversation_id,direction,received_at,provider_read,sender_is_bot,edited_at,provider_reply_to,provider_thread_id FROM messages WHERE user_id=? AND source=? AND message_id='fictional-key'",
        params![owner,source],|r|Ok((r.get::<_,String>(0)?,r.get::<_,String>(1)?,r.get::<_,f64>(2)?,r.get::<_,Option<i64>>(3)?,
        r.get::<_,i64>(4)?,r.get::<_,Option<f64>>(5)?,r.get::<_,Option<String>>(6)?,r.get::<_,Option<String>>(7)?))).unwrap()
    };
    assert_eq!(
        read("fictional-owner-a", "local"),
        (
            "first".into(),
            "outgoing".into(),
            12.5,
            Some(1),
            1,
            Some(13.0),
            Some("fictional-reply".into()),
            Some("fictional-thread".into())
        )
    );
    for (owner, source) in [
        ("fictional-owner-b", "local"),
        ("fictional-owner-a", "other"),
    ] {
        assert_eq!(
            read(owner, source),
            (
                "first".into(),
                "incoming".into(),
                10.0,
                None,
                0,
                None,
                None,
                None
            )
        );
    }
    tx.rollback().unwrap();
    assert_eq!(
        db.query_row("SELECT COUNT(*) FROM messages", [], |r| r.get::<_, i64>(0))
            .unwrap(),
        0
    );
}
