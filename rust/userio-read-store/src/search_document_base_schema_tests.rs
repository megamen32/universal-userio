use super::*;

fn version(db: &Connection) -> i64 {
    db.query_row("PRAGMA main.schema_version", [], |r| r.get(0))
        .unwrap()
}

#[test]
fn fresh_structure_and_repeat_without_outer_commit() {
    let mut db = Connection::open_in_memory().unwrap();
    let mut tx = db.transaction().unwrap();
    create_search_document_base(&mut tx).unwrap();
    validate(&tx).unwrap();
    let v = version(&tx);
    create_search_document_base(&mut tx).unwrap();
    assert_eq!(version(&tx), v);
    assert!(!exists(&tx, "search_index_state").unwrap());
    assert!(!tx.is_autocommit());
    tx.rollback().unwrap();
    assert!(!any_structure(&db).unwrap());
}

#[test]
fn partial_schema_refused_without_repair() {
    let mut db = Connection::open_in_memory().unwrap();
    db.execute_batch(OBJECTS[0].2).unwrap();
    let mut tx = db.transaction().unwrap();
    let v = version(&tx);
    assert!(matches!(
        create_search_document_base(&mut tx),
        Err(SearchDocumentBaseError::Incompatible)
    ));
    assert_eq!(version(&tx), v);
    assert!(!exists(&tx, "search_fts").unwrap());
}

#[test]
fn conflicting_existing_trigger_refused() {
    let mut db = Connection::open_in_memory().unwrap();
    for &(_, _, ddl) in OBJECTS {
        db.execute_batch(ddl).unwrap();
    }
    db.execute_batch("DROP TRIGGER search_doc_update; CREATE TRIGGER search_doc_update AFTER UPDATE OF text ON search_documents BEGIN SELECT 1; END").unwrap();
    let mut tx = db.transaction().unwrap();
    let v = version(&tx);
    assert!(matches!(
        create_search_document_base(&mut tx),
        Err(SearchDocumentBaseError::Incompatible)
    ));
    assert_eq!(version(&tx), v);
    assert!(!tx.is_autocommit());
}

#[test]
fn shadow_conflict_refused_without_creating_relational_structure() {
    let mut db = Connection::open_in_memory().unwrap();
    db.execute_batch("CREATE TABLE search_fts_data(id INTEGER PRIMARY KEY)")
        .unwrap();
    let mut tx = db.transaction().unwrap();
    let v = version(&tx);
    assert!(matches!(
        create_search_document_base(&mut tx),
        Err(SearchDocumentBaseError::Incompatible)
    ));
    assert_eq!(version(&tx), v);
    assert!(!exists(&tx, "search_documents").unwrap());
}
