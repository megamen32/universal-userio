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
fn exact_empty_objects_in_legacy_order_and_rollback() {
    let mut db = Connection::open_in_memory().unwrap();
    let mut tx = db.transaction().unwrap();
    assert_eq!(stage_task_mandate_operations_base(&mut tx).unwrap(), 4);
    let first = catalogue(&tx);
    let order = first
        .iter()
        .filter(|(_, _, sql)| sql.is_some())
        .map(|(name, _, _)| name.as_str())
        .collect::<Vec<_>>();
    assert_eq!(
        order,
        OBJECTS.iter().map(|object| object.name).collect::<Vec<_>>()
    );
    assert!(exact_operation_foreign_key(&tx).unwrap());
    assert_eq!(stage_task_mandate_operations_base(&mut tx).unwrap(), 0);
    assert_eq!(catalogue(&tx), first);
    tx.rollback().unwrap();
    assert!(catalogue(&db).is_empty());
}

#[test]
fn compatible_existing_table_preserved_and_missing_index_added() {
    let mut db = Connection::open_in_memory().unwrap();
    db.execute_batch(OBJECTS[0].ddl).unwrap();
    let before = catalogue(&db);
    let mut tx = db.transaction().unwrap();
    assert_eq!(stage_task_mandate_operations_base(&mut tx).unwrap(), 3);
    for row in &before {
        assert!(catalogue(&tx).contains(row));
    }
    tx.rollback().unwrap();
    assert_eq!(catalogue(&db), before);
}

#[test]
fn malformed_foreign_key_or_conflicting_index_refuses_before_other_creates() {
    for ddl in [
        OBJECTS[2].ddl.replace(
            "FOREIGN KEY(user_id,mandate_id) REFERENCES task_mandates(user_id,id)",
            "FOREIGN KEY(mandate_id) REFERENCES task_mandates(id)",
        ),
        "CREATE TABLE task_mandate_operations_count_idx(v TEXT)".to_owned(),
        "CREATE VIEW task_mandates AS SELECT 1".to_owned(),
    ] {
        let mut db = Connection::open_in_memory().unwrap();
        db.execute_batch(&ddl).unwrap();
        let before = catalogue(&db);
        let mut tx = db.transaction().unwrap();
        assert!(matches!(
            stage_task_mandate_operations_base(&mut tx),
            Err(TaskMandateOperationsBaseError::IncompatibleObject(_))
        ));
        assert_eq!(catalogue(&tx), before);
    }
}

#[test]
fn attached_schema_refuses_before_create() {
    let mut db = Connection::open_in_memory().unwrap();
    db.execute_batch("ATTACH ':memory:' AS toy_extra").unwrap();
    let mut tx = db.transaction().unwrap();
    assert!(matches!(
        stage_task_mandate_operations_base(&mut tx),
        Err(TaskMandateOperationsBaseError::NotIsolated)
    ));
    assert!(catalogue(&tx).is_empty());
}
