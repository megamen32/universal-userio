use super::*;

fn catalogue(db: &Connection) -> Vec<(String, String, Option<String>)> {
    let mut statement = db
        .prepare("SELECT name,type,sql FROM main.sqlite_schema ORDER BY rowid")
        .unwrap();
    let rows = statement
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
        .unwrap();
    rows.collect::<rusqlite::Result<_>>().unwrap()
}

#[test]
fn fixed_empty_create_is_repeatable_and_rollbackable() {
    let mut db = Connection::open_in_memory().unwrap();
    let mut tx = db.transaction().unwrap();
    assert!(stage_reconciliation_lease_base(&mut tx).unwrap());
    assert!(compatible_exists(&tx).unwrap());
    let first = catalogue(&tx);
    assert!(!stage_reconciliation_lease_base(&mut tx).unwrap());
    assert_eq!(catalogue(&tx), first);
    tx.rollback().unwrap();
    assert!(catalogue(&db).is_empty());
}

#[test]
fn compatible_existing_shape_is_not_recreated() {
    let mut db = Connection::open_in_memory().unwrap();
    db.execute_batch(
        "CREATE TABLE draft_delivery_reconciliation_leases(
      user_id TEXT NOT NULL,draft_id TEXT NOT NULL,worker_id TEXT NOT NULL,
      lease_until REAL NOT NULL,PRIMARY KEY(user_id,draft_id))",
    )
    .unwrap();
    let before = catalogue(&db);
    let mut tx = db.transaction().unwrap();
    assert!(!stage_reconciliation_lease_base(&mut tx).unwrap());
    assert_eq!(catalogue(&tx), before);
    tx.rollback().unwrap();
    assert_eq!(catalogue(&db), before);
}

#[test]
fn malformed_key_or_shape_refused_without_change() {
    for ddl in [
       "CREATE TABLE draft_delivery_reconciliation_leases(user_id TEXT NOT NULL,draft_id TEXT NOT NULL,
        worker_id TEXT NOT NULL,lease_until REAL NOT NULL,PRIMARY KEY(draft_id,user_id))",
       "CREATE TABLE draft_delivery_reconciliation_leases(user_id TEXT NOT NULL,draft_id TEXT NOT NULL,
        worker_id TEXT NOT NULL,lease_until REAL,PRIMARY KEY(user_id,draft_id))",
       "CREATE VIEW draft_delivery_reconciliation_leases AS SELECT 1",
    ] {
        let mut db=Connection::open_in_memory().unwrap();
        db.execute_batch(ddl).unwrap();
        let before=catalogue(&db);
        let mut tx=db.transaction().unwrap();
        assert!(matches!(stage_reconciliation_lease_base(&mut tx),Err(ReconciliationLeaseBaseError::Incompatible)));
        assert_eq!(catalogue(&tx),before);
    }
}

#[test]
fn attached_schema_refuses_before_create() {
    let mut db = Connection::open_in_memory().unwrap();
    db.execute_batch("ATTACH ':memory:' AS toy_extra").unwrap();
    let mut tx = db.transaction().unwrap();
    assert!(matches!(
        stage_reconciliation_lease_base(&mut tx),
        Err(ReconciliationLeaseBaseError::NotIsolated)
    ));
    assert!(catalogue(&tx).is_empty());
}
