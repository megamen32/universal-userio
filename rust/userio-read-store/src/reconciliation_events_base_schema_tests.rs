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
fn fresh_exact_schema_and_repeat_without_outer_commit() {
    let mut db = Connection::open_in_memory().unwrap();
    let mut tx = db.transaction().unwrap();
    create_reconciliation_events_base(&mut tx).unwrap();
    validate_table(&tx).unwrap();
    validate_index(&tx).unwrap();
    let v = version(&tx);
    create_reconciliation_events_base(&mut tx).unwrap();
    assert_eq!(version(&tx), v);
    assert!(!tx.is_autocommit());
    tx.rollback().unwrap();
    assert!(!exists(&db, TABLE));
    assert!(!exists(&db, INDEX));
}

#[test]
fn compatible_existing_table_gets_index_only() {
    let mut db = Connection::open_in_memory().unwrap();
    db.execute_batch(CREATE_TABLE).unwrap();
    let mut tx = db.transaction().unwrap();
    let v = version(&tx);
    create_reconciliation_events_base(&mut tx).unwrap();
    assert_eq!(version(&tx), v + 1);
    validate_index(&tx).unwrap();
}

#[test]
fn incompatible_missing_autoincrement_refuses() {
    let mut db = Connection::open_in_memory().unwrap();
    db.execute_batch(&CREATE_TABLE.replace(" AUTOINCREMENT", ""))
        .unwrap();
    let mut tx = db.transaction().unwrap();
    let v = version(&tx);
    assert!(matches!(
        create_reconciliation_events_base(&mut tx),
        Err(ReconciliationEventsBaseError::Incompatible(TABLE))
    ));
    assert_eq!(version(&tx), v);
    assert!(!exists(&tx, INDEX));
}

#[test]
fn wrong_existing_index_rolls_back_first_create() {
    let mut db = Connection::open_in_memory().unwrap();
    db.execute_batch("CREATE TABLE unrelated_fixture(value TEXT); CREATE INDEX draft_delivery_reconciliation_events_idx ON unrelated_fixture(value)").unwrap();
    let mut tx = db.transaction().unwrap();
    let v = version(&tx);
    assert!(create_reconciliation_events_base(&mut tx).is_err());
    assert_eq!(version(&tx), v);
    assert!(!exists(&tx, TABLE));
    assert!(exists(&tx, INDEX));
    assert!(!tx.is_autocommit());
}
