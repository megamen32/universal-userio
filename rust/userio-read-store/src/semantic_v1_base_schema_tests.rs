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
    stage_semantic_v1_base(&mut tx).unwrap();
    let v = version(&tx);
    for &(name, kind, table, ddl) in OBJECTS {
        assert!(compatible_exists(&tx, name, kind, table, ddl).unwrap());
    }
    assert!(!exists(&tx, "search_vector_namespace_v2"));
    assert!(!exists(&tx, "search_vector_queue_insert"));
    stage_semantic_v1_base(&mut tx).unwrap();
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
    for ddl in [CREATE_STATE, CREATE_QUEUE, CREATE_META] {
        db.execute_batch(ddl).unwrap();
    }
    let mut tx = db.transaction().unwrap();
    let v = version(&tx);
    stage_semantic_v1_base(&mut tx).unwrap();
    assert_eq!(version(&tx), v + 2);
}

#[test]
fn malformed_queue_default_preflight_refuses_before_state_creation() {
    let mut db = Connection::open_in_memory().unwrap();
    db.execute_batch(&CREATE_QUEUE.replace("DEFAULT 'upsert'", "DEFAULT 'invalid'"))
        .unwrap();
    let mut tx = db.transaction().unwrap();
    let v = version(&tx);
    assert!(matches!(
        stage_semantic_v1_base(&mut tx),
        Err(SemanticV1BaseError::Incompatible(QUEUE))
    ));
    assert_eq!(version(&tx), v);
    assert!(!exists(&tx, STATE));
}

#[test]
fn conflicting_index_preflight_refuses_other_creations() {
    let mut db = Connection::open_in_memory().unwrap();
    db.execute_batch("CREATE TABLE unrelated_fixture(value TEXT);CREATE INDEX search_vector_queue_created ON unrelated_fixture(value)").unwrap();
    let mut tx = db.transaction().unwrap();
    let v = version(&tx);
    assert!(matches!(
        stage_semantic_v1_base(&mut tx),
        Err(SemanticV1BaseError::Incompatible(QUEUE_INDEX))
    ));
    assert_eq!(version(&tx), v);
    assert!(!exists(&tx, STATE));
    assert!(!exists(&tx, QUEUE));
}
