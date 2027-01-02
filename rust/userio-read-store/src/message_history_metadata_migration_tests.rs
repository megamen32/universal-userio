use super::super::{column, READ_COLUMNS};
use super::*;
use rusqlite::Connection;

fn fixture() -> Connection {
    let db = Connection::open_in_memory().unwrap();
    db.execute_batch(include_str!(
        "../tests/fixtures/message_read_schema_legacy.sql"
    ))
    .unwrap();
    db
}

fn legacy_rows(db: &Connection) -> Vec<(String, String, String, Option<f64>)> {
    let mut stmt = db
        .prepare("SELECT user_id,message_id,body,seen_at FROM messages ORDER BY user_id")
        .unwrap();
    let rows = stmt
        .query_map([], |row| {
            Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?))
        })
        .unwrap();
    rows.collect::<rusqlite::Result<Vec<_>>>().unwrap()
}

fn metadata(db: &Connection, owner: &str) -> (Option<f64>, String, String) {
    db.query_row(
        "SELECT edited_at,provider_reply_to,provider_thread_id
         FROM messages WHERE user_id=?1",
        [owner],
        |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
    )
    .unwrap()
}

fn schema_version(db: &Connection) -> i64 {
    db.query_row("PRAGMA main.schema_version", [], |row| row.get(0))
        .unwrap()
}

#[test]
fn old_base_metadata_defaults_preserve_rows_without_adding_read_phase_columns() {
    let mut db = fixture();
    let before = legacy_rows(&db);
    let mut transaction = db.transaction().unwrap();
    assert_eq!(
        migrate_message_history_metadata(&mut transaction).unwrap(),
        MessageHistoryMetadataOutcome { added_columns: 3 }
    );
    assert_eq!(legacy_rows(&transaction), before);
    for owner in ["fictional-owner-a", "fictional-owner-b"] {
        assert_eq!(
            metadata(&transaction, owner),
            (None, String::new(), String::new())
        );
    }
    for &(name, _, _, _, _) in READ_COLUMNS {
        assert!(column(&transaction, name).unwrap().is_none());
    }
    transaction.commit().unwrap();

    let version = schema_version(&db);
    let mut next = db.transaction().unwrap();
    assert_eq!(
        migrate_message_history_metadata(&mut next).unwrap(),
        MessageHistoryMetadataOutcome { added_columns: 0 }
    );
    next.commit().unwrap();
    assert_eq!(schema_version(&db), version);
    assert_eq!(legacy_rows(&db), before);
}

#[test]
fn partially_upgraded_metadata_keeps_existing_timestamp_and_labels() {
    let mut db = fixture();
    db.execute_batch(
        "ALTER TABLE messages ADD COLUMN edited_at REAL;
         ALTER TABLE messages ADD COLUMN provider_thread_id TEXT NOT NULL DEFAULT '';
         UPDATE messages SET edited_at=21.5,provider_thread_id='fictional-thread-label'
         WHERE user_id='fictional-owner-a';",
    )
    .unwrap();
    let before = legacy_rows(&db);
    let mut transaction = db.transaction().unwrap();
    assert_eq!(
        migrate_message_history_metadata(&mut transaction).unwrap(),
        MessageHistoryMetadataOutcome { added_columns: 1 }
    );
    assert_eq!(
        metadata(&transaction, "fictional-owner-a"),
        (
            Some(21.5),
            String::new(),
            "fictional-thread-label".to_owned()
        )
    );
    assert_eq!(
        metadata(&transaction, "fictional-owner-b"),
        (None, String::new(), String::new())
    );
    transaction
        .execute(
            "UPDATE messages SET provider_reply_to='fictional-parent-label'
         WHERE user_id='fictional-owner-a'",
            [],
        )
        .unwrap();
    transaction.commit().unwrap();

    let version = schema_version(&db);
    let mut current = db.transaction().unwrap();
    assert_eq!(
        migrate_message_history_metadata(&mut current).unwrap(),
        MessageHistoryMetadataOutcome { added_columns: 0 }
    );
    current.commit().unwrap();
    assert_eq!(schema_version(&db), version);
    assert_eq!(legacy_rows(&db), before);
    assert_eq!(
        metadata(&db, "fictional-owner-a"),
        (
            Some(21.5),
            "fictional-parent-label".to_owned(),
            "fictional-thread-label".to_owned()
        )
    );
}

#[test]
fn outer_owner_rollback_reverts_all_metadata_additions_and_preserves_rows() {
    let mut db = fixture();
    let before = legacy_rows(&db);
    let version = schema_version(&db);
    let mut transaction = db.transaction().unwrap();
    assert_eq!(
        migrate_message_history_metadata(&mut transaction).unwrap(),
        MessageHistoryMetadataOutcome { added_columns: 3 }
    );
    assert!(!transaction.is_autocommit());
    transaction.rollback().unwrap();
    for &(name, _, _, _, _) in HISTORY_COLUMNS {
        assert!(column(&db, name).unwrap().is_none());
    }
    assert_eq!(schema_version(&db), version);
    assert_eq!(legacy_rows(&db), before);
}

#[test]
fn malformed_later_column_rolls_back_this_phase_without_committing_the_caller() {
    let mut db = fixture();
    db.execute_batch("ALTER TABLE messages ADD COLUMN provider_thread_id INTEGER;")
        .unwrap();
    let mut transaction = db.transaction().unwrap();
    // An unrelated synthetic caller-owned change must survive only within
    // this transaction until the caller chooses its own rollback.
    transaction
        .execute(
            "UPDATE messages SET body='fictional-caller-change' WHERE user_id='fictional-owner-a'",
            [],
        )
        .unwrap();
    let rows_after_caller = legacy_rows(&transaction);
    let version = schema_version(&transaction);
    assert!(matches!(
        migrate_message_history_metadata(&mut transaction),
        Err(MessageHistoryMetadataError::ExistingSchema(
            MessageReadSchemaError::IncompatibleColumn("provider_thread_id")
        ))
    ));
    assert!(column(&transaction, "edited_at").unwrap().is_none());
    assert!(column(&transaction, "provider_reply_to").unwrap().is_none());
    assert_eq!(legacy_rows(&transaction), rows_after_caller);
    assert_eq!(schema_version(&transaction), version);
    assert!(!transaction.is_autocommit());
    transaction.rollback().unwrap();
    assert_ne!(legacy_rows(&db), rows_after_caller);
}

#[test]
fn incompatible_base_and_nonisolated_schema_refused_without_additions() {
    let mut wrong = Connection::open_in_memory().unwrap();
    wrong
        .execute_batch("CREATE TABLE messages(user_id TEXT,message_id TEXT);")
        .unwrap();
    let mut transaction = wrong.transaction().unwrap();
    assert!(matches!(
        migrate_message_history_metadata(&mut transaction),
        Err(MessageHistoryMetadataError::ExistingSchema(_))
    ));
    assert!(column(&transaction, "edited_at").unwrap().is_none());
    transaction.rollback().unwrap();

    let mut attached = fixture();
    attached
        .execute_batch("ATTACH DATABASE ':memory:' AS fictional_extra")
        .unwrap();
    let mut transaction = attached.transaction().unwrap();
    assert!(matches!(
        migrate_message_history_metadata(&mut transaction),
        Err(MessageHistoryMetadataError::NotIsolatedTransaction)
    ));
    assert!(column(&transaction, "edited_at").unwrap().is_none());
    transaction.rollback().unwrap();
}
