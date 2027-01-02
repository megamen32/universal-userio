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
fn fresh_exact_schema_and_outer_rollback() {
    let mut db = Connection::open_in_memory().unwrap();
    let mut tx = db.transaction().unwrap();
    stage_draft_context_base_schema(&mut tx).unwrap();
    validate(&tx, CONTEXT, CREATE_CONTEXT, 4).unwrap();
    validate(&tx, ORIGIN, CREATE_ORIGIN, 8).unwrap();
    let v = version(&tx);
    stage_draft_context_base_schema(&mut tx).unwrap();
    assert_eq!(version(&tx), v);
    assert!(!tx.is_autocommit());
    tx.rollback().unwrap();
    assert!(!exists(&db, CONTEXT));
    assert!(!exists(&db, ORIGIN));
}

#[test]
fn compatible_existing_table_is_preserved() {
    let mut db = Connection::open_in_memory().unwrap();
    db.execute_batch(CREATE_CONTEXT).unwrap();
    let mut tx = db.transaction().unwrap();
    let v = version(&tx);
    stage_draft_context_base_schema(&mut tx).unwrap();
    assert_eq!(version(&tx), v + 1);
    assert!(exists(&tx, ORIGIN));
}

#[test]
fn late_schema_conflict_rolls_back_first_create() {
    let mut db = Connection::open_in_memory().unwrap();
    db.execute_batch(&CREATE_ORIGIN.replace(
        "PRIMARY KEY(user_id,draft_id)",
        "PRIMARY KEY(draft_id,user_id)",
    ))
    .unwrap();
    let mut tx = db.transaction().unwrap();
    let v = version(&tx);
    assert!(matches!(
        stage_draft_context_base_schema(&mut tx),
        Err(DraftContextBaseError::Incompatible(ORIGIN))
    ));
    assert_eq!(version(&tx), v);
    assert!(!exists(&tx, CONTEXT));
    assert!(exists(&tx, ORIGIN));
}

#[test]
fn incompatible_default_or_attached_schema_refuses() {
    let mut db = Connection::open_in_memory().unwrap();
    db.execute_batch(&CREATE_CONTEXT.replace(
        "context_json TEXT NOT NULL",
        "context_json TEXT NOT NULL DEFAULT ''",
    ))
    .unwrap();
    let mut tx = db.transaction().unwrap();
    assert!(stage_draft_context_base_schema(&mut tx).is_err());
    assert!(!exists(&tx, ORIGIN));
    tx.rollback().unwrap();
    db.execute_batch("ATTACH ':memory:' AS other").unwrap();
    let mut tx = db.transaction().unwrap();
    assert!(matches!(
        stage_draft_context_base_schema(&mut tx),
        Err(DraftContextBaseError::NotIsolated)
    ));
}
