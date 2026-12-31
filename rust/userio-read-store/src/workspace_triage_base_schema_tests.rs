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
    stage_workspace_triage_base(&mut tx).unwrap();
    validate_tables(&tx).unwrap();
    validate_index(&tx).unwrap();
    let v = version(&tx);
    stage_workspace_triage_base(&mut tx).unwrap();
    assert_eq!(version(&tx), v);
    assert!(!tx.is_autocommit());
    tx.rollback().unwrap();
    for name in [SETTINGS, TRIAGE, INDEX] {
        assert!(!exists(&db, name));
    }
}

#[test]
fn existing_compatible_tables_get_only_missing_index() {
    let mut db = Connection::open_in_memory().unwrap();
    db.execute_batch(CREATE_SETTINGS).unwrap();
    db.execute_batch(CREATE_TRIAGE).unwrap();
    let mut tx = db.transaction().unwrap();
    let v = version(&tx);
    stage_workspace_triage_base(&mut tx).unwrap();
    assert_eq!(version(&tx), v + 1);
    validate_index(&tx).unwrap();
}

#[test]
fn malformed_second_table_rolls_back_first_create() {
    let mut db = Connection::open_in_memory().unwrap();
    db.execute_batch(&CREATE_TRIAGE.replace("UNIQUE(user_id,request_id)", "UNIQUE(request_id)"))
        .unwrap();
    let mut tx = db.transaction().unwrap();
    let v = version(&tx);
    assert!(matches!(
        stage_workspace_triage_base(&mut tx),
        Err(WorkspaceTriageBaseError::Incompatible(TRIAGE))
    ));
    assert_eq!(version(&tx), v);
    assert!(!exists(&tx, SETTINGS));
    assert!(!exists(&tx, INDEX));
}

#[test]
fn conflicting_index_rolls_back_both_table_creations() {
    let mut db = Connection::open_in_memory().unwrap();
    db.execute_batch("CREATE TABLE unrelated_fixture(value TEXT);CREATE INDEX workspace_triage_status_idx ON unrelated_fixture(value)").unwrap();
    let mut tx = db.transaction().unwrap();
    let v = version(&tx);
    assert!(stage_workspace_triage_base(&mut tx).is_err());
    assert_eq!(version(&tx), v);
    assert!(!exists(&tx, SETTINGS));
    assert!(!exists(&tx, TRIAGE));
    assert!(!tx.is_autocommit());
}
