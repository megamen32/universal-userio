use super::*;

fn fixture() -> Connection {
    let db = Connection::open_in_memory().unwrap();
    db.execute_batch(include_str!(
        "../tests/fixtures/message_read_schema_legacy.sql"
    ))
    .unwrap();
    db
}

fn schema_version(db: &Connection) -> i64 {
    db.query_row("PRAGMA main.schema_version", [], |r| r.get(0))
        .unwrap()
}

fn ordinary_rows(db: &Connection) -> Vec<(String, String, String, Option<f64>)> {
    let mut statement = db
        .prepare("SELECT user_id,message_id,body,seen_at FROM messages ORDER BY user_id")
        .unwrap();
    let rows = statement
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))
        .unwrap();
    rows.collect::<rusqlite::Result<Vec<_>>>().unwrap()
}

#[test]
fn legacy_rows_and_exact_defaults_preserved_and_current_schema_no_change() {
    let mut db = fixture();
    let before = ordinary_rows(&db);
    assert_eq!(
        migrate_existing_message_read_schema(&mut db).unwrap(),
        MessageReadSchemaOutcome {
            added_columns: 4,
            index_created: true
        }
    );
    assert_eq!(ordinary_rows(&db), before);
    let defaults: (String,i64,Option<i64>,Option<f64>) = db.query_row(
        "SELECT direction,sender_is_bot,provider_read,deleted_at FROM messages WHERE user_id='fictional-owner-a'",
        [], |r| Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?)),
    ).unwrap();
    assert_eq!(defaults, ("incoming".into(), 0, None, None));
    let version = schema_version(&db);
    assert_eq!(
        migrate_existing_message_read_schema(&mut db).unwrap(),
        MessageReadSchemaOutcome {
            added_columns: 0,
            index_created: false
        }
    );
    assert_eq!(schema_version(&db), version);
    assert_eq!(ordinary_rows(&db), before);
}

#[test]
fn partially_upgraded_store_preserves_existing_metadata() {
    let mut db = fixture();
    db.execute_batch("ALTER TABLE messages ADD COLUMN direction TEXT NOT NULL DEFAULT 'incoming'; UPDATE messages SET direction='outgoing' WHERE user_id='fictional-owner-a';").unwrap();
    assert_eq!(
        migrate_existing_message_read_schema(&mut db).unwrap(),
        MessageReadSchemaOutcome {
            added_columns: 3,
            index_created: true
        }
    );
    let direction: String = db
        .query_row(
            "SELECT direction FROM messages WHERE user_id='fictional-owner-a'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(direction, "outgoing");
}

#[test]
fn malformed_existing_column_rolls_back_earlier_addition() {
    let mut db = fixture();
    db.execute_batch("ALTER TABLE messages ADD COLUMN sender_is_bot TEXT NOT NULL DEFAULT '0';")
        .unwrap();
    let v = schema_version(&db);
    assert!(matches!(
        migrate_existing_message_read_schema(&mut db),
        Err(MessageReadSchemaError::IncompatibleColumn("sender_is_bot"))
    ));
    assert!(column(&db, "direction").unwrap().is_none());
    assert_eq!(schema_version(&db), v);
    assert!(db.is_autocommit());
}

#[test]
fn invalid_index_on_other_table_rolls_back_all_columns() {
    let mut db = fixture();
    db.execute_batch("CREATE TABLE fixture_other(value TEXT); CREATE INDEX messages_unread_conversation_idx ON fixture_other(value);").unwrap();
    let v = schema_version(&db);
    let before = ordinary_rows(&db);
    assert!(matches!(
        migrate_existing_message_read_schema(&mut db),
        Err(MessageReadSchemaError::IncompatibleIndex)
    ));
    for &(name, _, _, _, _) in READ_COLUMNS {
        assert!(column(&db, name).unwrap().is_none());
    }
    assert_eq!(schema_version(&db), v);
    assert_eq!(ordinary_rows(&db), before);
    assert!(db.is_autocommit());
}
