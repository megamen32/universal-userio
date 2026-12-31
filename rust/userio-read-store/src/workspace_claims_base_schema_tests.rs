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
fn fresh_exact_objects_then_repeat_without_outer_commit() {
    let mut db = Connection::open_in_memory().unwrap();
    let mut tx = db.transaction().unwrap();
    stage_workspace_claims_base(&mut tx).unwrap();
    let v = version(&tx);
    for &(name, kind, table, ddl) in OBJECTS {
        assert!(compatible_exists(&tx, name, kind, table, ddl).unwrap());
    }
    stage_workspace_claims_base(&mut tx).unwrap();
    assert_eq!(version(&tx), v);
    assert!(!tx.is_autocommit());
    tx.rollback().unwrap();
    for &(name, _, _, _) in OBJECTS {
        assert!(!exists(&db, name));
    }
}

#[test]
fn compatible_existing_tables_receive_only_missing_indexes() {
    let mut db = Connection::open_in_memory().unwrap();
    db.execute_batch(CREATE_CLAIMS).unwrap();
    db.execute_batch(CREATE_LOG).unwrap();
    let mut tx = db.transaction().unwrap();
    let v = version(&tx);
    stage_workspace_claims_base(&mut tx).unwrap();
    assert_eq!(version(&tx), v + 2);
}

#[test]
fn malformed_log_autoincrement_preflight_refuses_before_claims() {
    let mut db = Connection::open_in_memory().unwrap();
    db.execute_batch(&CREATE_LOG.replace(" AUTOINCREMENT", ""))
        .unwrap();
    let mut tx = db.transaction().unwrap();
    let v = version(&tx);
    assert!(matches!(
        stage_workspace_claims_base(&mut tx),
        Err(WorkspaceClaimsBaseError::Incompatible(LOG))
    ));
    assert_eq!(version(&tx), v);
    assert!(!exists(&tx, CLAIMS));
    assert!(!exists(&tx, CLAIMS_INDEX));
}

#[test]
fn conflicting_last_index_preflight_refuses_all_creations() {
    let mut db = Connection::open_in_memory().unwrap();
    db.execute_batch("CREATE TABLE unrelated_fixture(value TEXT);CREATE INDEX workspace_claim_log_event_idx ON unrelated_fixture(value)").unwrap();
    let mut tx = db.transaction().unwrap();
    let v = version(&tx);
    assert!(matches!(
        stage_workspace_claims_base(&mut tx),
        Err(WorkspaceClaimsBaseError::Incompatible(LOG_INDEX))
    ));
    assert_eq!(version(&tx), v);
    assert!(!exists(&tx, CLAIMS));
    assert!(!exists(&tx, LOG));
    assert!(!tx.is_autocommit());
}
