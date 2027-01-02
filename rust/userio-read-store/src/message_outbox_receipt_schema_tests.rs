use super::*;

const PRE_RECEIPT: &str = "CREATE TABLE messages(
    user_id TEXT NOT NULL,source TEXT NOT NULL,message_id TEXT NOT NULL,
    conversation_id TEXT NOT NULL,sender TEXT NOT NULL,body TEXT NOT NULL,
    direction TEXT NOT NULL DEFAULT 'incoming',received_at REAL NOT NULL,seen_at REAL,
    sender_is_bot INTEGER NOT NULL DEFAULT 0,edited_at REAL,
    provider_reply_to TEXT NOT NULL DEFAULT '',provider_thread_id TEXT NOT NULL DEFAULT '',
    provider_read INTEGER,deleted_at REAL,PRIMARY KEY(user_id,source,message_id))";
const FICTIONAL_ROWS: &str =
    "INSERT INTO messages(user_id,source,message_id,conversation_id,sender,body,received_at)
    VALUES('fixture-a','sms','m','c','fixture-sender','fixture-body',1),
          ('fixture-b','sms','m','c','fixture-sender','fixture-body',2)";

fn version(db: &Connection) -> i64 {
    db.query_row("PRAGMA schema_version", [], |r| r.get(0))
        .unwrap()
}

fn values(db: &Connection) -> Vec<(String, String)> {
    let mut statement = db
        .prepare("SELECT user_id,outbox_receipt FROM messages ORDER BY user_id")
        .unwrap();
    let rows = statement
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
        .unwrap();
    rows.collect::<rusqlite::Result<_>>().unwrap()
}

#[test]
fn old_rows_receive_exact_legacy_default_and_rollback_restores_preceding_phase() {
    let mut db = Connection::open_in_memory().unwrap();
    db.execute_batch(PRE_RECEIPT).unwrap();
    db.execute_batch(FICTIONAL_ROWS).unwrap();
    let before = version(&db);
    let tx = db.transaction().unwrap();
    tx.execute_batch("CREATE TABLE preceding_fixture(name TEXT)")
        .unwrap();
    assert!(stage_message_outbox_receipt(&tx).unwrap());
    assert_eq!(
        values(&tx),
        vec![
            ("fixture-a".to_owned(), "".to_owned()),
            ("fixture-b".to_owned(), "".to_owned())
        ]
    );
    let staged = version(&tx);
    assert!(!stage_message_outbox_receipt(&tx).unwrap());
    assert_eq!(version(&tx), staged);
    tx.rollback().unwrap();
    assert_eq!(version(&db), before);
    assert!(column(&db, "outbox_receipt").unwrap().is_none());
    assert_eq!(
        db.query_row("SELECT count(*) FROM messages", [], |r| r.get::<_, i64>(0))
            .unwrap(),
        2
    );
}

#[test]
fn current_exact_column_preserves_raw_fictional_values_without_schema_change() {
    let mut db = Connection::open_in_memory().unwrap();
    db.execute_batch(PRE_RECEIPT).unwrap();
    db.execute_batch(ADD_RECEIPT).unwrap();
    db.execute_batch(FICTIONAL_ROWS).unwrap();
    db.execute_batch("UPDATE messages SET outbox_receipt='fixture raw' WHERE user_id='fixture-a'")
        .unwrap();
    let expected = values(&db);
    let before = version(&db);
    let tx = db.transaction().unwrap();
    assert!(!stage_message_outbox_receipt(&tx).unwrap());
    assert_eq!(values(&tx), expected);
    assert_eq!(version(&tx), before);
    tx.rollback().unwrap();
    assert_eq!(values(&db), expected);
}

#[test]
fn incompatible_existing_column_refuses_and_caller_rolls_back() {
    for ddl in [
        "ALTER TABLE messages ADD COLUMN outbox_receipt TEXT",
        "ALTER TABLE messages ADD COLUMN outbox_receipt TEXT NOT NULL DEFAULT 'wrong'",
        "ALTER TABLE messages ADD COLUMN outbox_receipt INTEGER NOT NULL DEFAULT 0",
    ] {
        let mut db = Connection::open_in_memory().unwrap();
        db.execute_batch(PRE_RECEIPT).unwrap();
        db.execute_batch(ddl).unwrap();
        let before = version(&db);
        let tx = db.transaction().unwrap();
        tx.execute_batch("CREATE TABLE preceding_fixture(name TEXT)")
            .unwrap();
        assert!(matches!(
            stage_message_outbox_receipt(&tx),
            Err(MessageReceiptSchemaError::IncompatibleColumn(
                "outbox_receipt"
            ))
        ));
        assert!(!tx.is_autocommit());
        tx.rollback().unwrap();
        assert_eq!(version(&db), before);
    }
}

#[test]
fn malformed_identity_or_nonisolated_connection_refuses() {
    let mut db = Connection::open_in_memory().unwrap();
    db.execute_batch(&PRE_RECEIPT.replace(
        "PRIMARY KEY(user_id,source,message_id)",
        "PRIMARY KEY(source,user_id,message_id)",
    ))
    .unwrap();
    let tx = db.transaction().unwrap();
    assert!(matches!(
        stage_message_outbox_receipt(&tx),
        Err(MessageReceiptSchemaError::IncompatibleColumn("user_id"))
    ));
    tx.rollback().unwrap();
    assert!(column(&db, "outbox_receipt").unwrap().is_none());

    db.execute_batch("ATTACH DATABASE ':memory:' AS fixture")
        .unwrap();
    let tx = db.transaction().unwrap();
    assert!(matches!(
        stage_message_outbox_receipt(&tx),
        Err(MessageReceiptSchemaError::NotIsolatedTransaction)
    ));
    tx.rollback().unwrap();
}
