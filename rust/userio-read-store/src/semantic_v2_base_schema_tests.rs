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
    stage_semantic_v2_base(&mut tx).unwrap();
    let v = version(&tx);
    for &(name, kind, table, ddl) in OBJECTS {
        assert!(compatible_exists(&tx, name, kind, table, ddl).unwrap());
    }
    assert!(!exists(&tx, "search_vector_state"));
    assert!(!exists(&tx, "search_vector_queue_v2_insert"));
    stage_semantic_v2_base(&mut tx).unwrap();
    assert_eq!(version(&tx), v);
    assert!(!tx.is_autocommit());
    tx.rollback().unwrap();
    for &(name, _, _, _) in OBJECTS {
        assert!(!exists(&db, name));
    }
}

#[test]
fn existing_compatible_tables_receive_only_missing_indexes() {
    let mut db = Connection::open_in_memory().unwrap();
    for ddl in [CREATE_NAMESPACE, CREATE_ACTIVE, CREATE_STATE, CREATE_QUEUE] {
        db.execute_batch(ddl).unwrap();
    }
    let mut tx = db.transaction().unwrap();
    let v = version(&tx);
    stage_semantic_v2_base(&mut tx).unwrap();
    assert_eq!(version(&tx), v + 2);
}

#[test]
fn malformed_namespace_uniqueness_refuses_before_other_creations() {
    let mut db = Connection::open_in_memory().unwrap();
    db.execute_batch(&CREATE_NAMESPACE.replace("UNIQUE(user_id,collection)", "UNIQUE(collection)"))
        .unwrap();
    let mut tx = db.transaction().unwrap();
    let v = version(&tx);
    assert!(matches!(
        stage_semantic_v2_base(&mut tx),
        Err(SemanticV2BaseError::Incompatible(NAMESPACE))
    ));
    assert_eq!(version(&tx), v);
    assert!(!exists(&tx, ACTIVE));
    assert!(!exists(&tx, STATE));
}

#[test]
fn malformed_queue_revision_or_last_index_refuses_all_creations() {
    for ddl in [CREATE_QUEUE.replace("DEFAULT 1","DEFAULT 0"),
        "CREATE TABLE unrelated_fixture(value TEXT);CREATE INDEX search_vector_queue_v2_created ON unrelated_fixture(value)".to_owned()] {
        let mut db=Connection::open_in_memory().unwrap();
        db.execute_batch(&ddl).unwrap();
        let mut tx=db.transaction().unwrap();
        let v=version(&tx);
        assert!(stage_semantic_v2_base(&mut tx).is_err());
        assert_eq!(version(&tx),v);
        assert!(!exists(&tx,NAMESPACE));
        assert!(!exists(&tx,ACTIVE));
    }
}
