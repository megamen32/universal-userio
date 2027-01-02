use super::*;

fn version(db: &Connection) -> i64 {
    db.query_row("PRAGMA main.schema_version", [], |r| r.get(0))
        .unwrap()
}
fn exists(db: &Connection, name: &str) -> bool {
    db.query_row(
        "SELECT EXISTS(SELECT 1 FROM main.sqlite_schema WHERE name=?1)",
        [name],
        |r| r.get(0),
    )
    .unwrap()
}

#[test]
fn fresh_defaults_and_exact_keys_then_repeat_without_outer_commit() {
    let mut db = Connection::open_in_memory().unwrap();
    let mut tx = db.transaction().unwrap();
    stage_conversation_summary_base(&mut tx).unwrap();
    validate_table(&tx).unwrap();
    validate_index(&tx).unwrap();
    let v = version(&tx);
    stage_conversation_summary_base(&mut tx).unwrap();
    assert_eq!(version(&tx), v);
    assert!(!tx.is_autocommit());
    tx.rollback().unwrap();
    assert!(!exists(&db, TABLE));
    assert!(!exists(&db, INDEX));
}

#[test]
fn existing_compatible_table_gets_index_only() {
    let mut db = Connection::open_in_memory().unwrap();
    db.execute_batch(CREATE_TABLE).unwrap();
    let mut tx = db.transaction().unwrap();
    let v = version(&tx);
    stage_conversation_summary_base(&mut tx).unwrap();
    assert_eq!(version(&tx), v + 1);
    validate_index(&tx).unwrap();
}

#[test]
fn incompatible_default_or_wrong_key_refuses() {
    for wrong in [
        CREATE_TABLE.replace("DEFAULT 0", "DEFAULT 1"),
        CREATE_TABLE.replace(
            "PRIMARY KEY(user_id,conversation_id)",
            "PRIMARY KEY(conversation_id,user_id)",
        ),
    ] {
        let mut db = Connection::open_in_memory().unwrap();
        db.execute_batch(&wrong).unwrap();
        let mut tx = db.transaction().unwrap();
        let v = version(&tx);
        assert!(matches!(
            stage_conversation_summary_base(&mut tx),
            Err(ConversationSummaryBaseError::Incompatible(TABLE))
        ));
        assert_eq!(version(&tx), v);
        assert!(!exists(&tx, INDEX));
    }
}

#[test]
fn conflicting_index_rolls_back_table_create() {
    let mut db = Connection::open_in_memory().unwrap();
    db.execute_batch("CREATE TABLE unrelated_fixture(value TEXT);CREATE INDEX conversation_summaries_updated_idx ON unrelated_fixture(value)").unwrap();
    let mut tx = db.transaction().unwrap();
    let v = version(&tx);
    assert!(stage_conversation_summary_base(&mut tx).is_err());
    assert_eq!(version(&tx), v);
    assert!(!exists(&tx, TABLE));
    assert!(!tx.is_autocommit());
}
