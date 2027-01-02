use super::super::stage_task_mandate_operations_base;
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
fn exact_six_empty_objects_staged_after_prior_and_rolled_back() {
    let mut db = Connection::open_in_memory().unwrap();
    let mut tx = db.transaction().unwrap();
    stage_task_mandate_operations_base(&mut tx).unwrap();
    assert_eq!(
        stage_task_mandate_qualification_claims_base(&mut tx).unwrap(),
        6
    );
    let first = catalogue(&tx);
    let order = first
        .iter()
        .filter(|(_, _, sql)| sql.is_some())
        .map(|(name, _, _)| name.as_str())
        .collect::<Vec<_>>();
    let expected = PRIOR_OBJECTS
        .iter()
        .chain(OBJECTS)
        .map(|object| object.name)
        .collect::<Vec<_>>();
    assert_eq!(order, expected);
    for o in OBJECTS {
        if o.kind == "table" {
            assert!(exact_foreign_keys(&tx, o.name).unwrap());
        }
    }
    assert_eq!(
        stage_task_mandate_qualification_claims_base(&mut tx).unwrap(),
        0
    );
    assert_eq!(catalogue(&tx), first);
    tx.rollback().unwrap();
    assert!(catalogue(&db).is_empty());
}

#[test]
fn missing_prior_exact_metadata_refuses_without_creates() {
    let mut db = Connection::open_in_memory().unwrap();
    let mut tx = db.transaction().unwrap();
    assert!(matches!(
        stage_task_mandate_qualification_claims_base(&mut tx),
        Err(TaskMandateOperationsBaseError::IncompatibleObject(
            "task_mandates"
        ))
    ));
    assert!(catalogue(&tx).is_empty());
}

#[test]
fn malformed_foreign_key_or_conflicting_index_refuses_entire_group() {
    for ddl in [
        OBJECTS[1]
            .ddl
            .replace(
                "FOREIGN KEY(user_id,identity_binding_id)",
                "FOREIGN KEY(identity_binding_id)",
            )
            .replace(
                "REFERENCES task_contact_identity_bindings(user_id,id)",
                "REFERENCES task_contact_identity_bindings(id)",
            ),
        "CREATE TABLE task_mandate_draft_claim_operation_idx(v TEXT)".to_owned(),
    ] {
        let mut db = Connection::open_in_memory().unwrap();
        let mut tx = db.transaction().unwrap();
        stage_task_mandate_operations_base(&mut tx).unwrap();
        tx.execute_batch(&ddl).unwrap();
        let before = catalogue(&tx);
        assert!(matches!(
            stage_task_mandate_qualification_claims_base(&mut tx),
            Err(TaskMandateOperationsBaseError::IncompatibleObject(_))
        ));
        assert_eq!(catalogue(&tx), before);
        tx.rollback().unwrap();
        assert!(catalogue(&db).is_empty());
    }
}

#[test]
fn compatible_existing_binding_not_rebuilt_and_attached_schema_refused() {
    let mut db = Connection::open_in_memory().unwrap();
    let mut tx = db.transaction().unwrap();
    stage_task_mandate_operations_base(&mut tx).unwrap();
    tx.execute_batch(OBJECTS[0].ddl).unwrap();
    let before = catalogue(&tx);
    assert_eq!(
        stage_task_mandate_qualification_claims_base(&mut tx).unwrap(),
        5
    );
    for row in &before {
        assert!(catalogue(&tx).contains(row));
    }
    tx.rollback().unwrap();
    db.execute_batch("ATTACH ':memory:' AS toy_extra").unwrap();
    let mut tx = db.transaction().unwrap();
    assert!(matches!(
        stage_task_mandate_qualification_claims_base(&mut tx),
        Err(TaskMandateOperationsBaseError::NotIsolated)
    ));
}

#[test]
fn old_endpoint_metadata_additions_preserve_exact_keys_and_outer_rollback() {
    let mut db = Connection::open_in_memory().unwrap();
    let mut tx = db.transaction().unwrap();
    stage_task_mandate_operations_base(&mut tx).unwrap();
    for object in [&OBJECTS[0], &OBJECTS[1]] {
        tx.execute_batch(&object.ddl.replace("endpoint_id TEXT NOT NULL,", ""))
            .unwrap();
    }
    assert_eq!(
        stage_task_mandate_qualification_claims_base(&mut tx).unwrap(),
        4
    );
    for object in [&OBJECTS[0], &OBJECTS[1]] {
        assert_eq!(
            endpoint_shape(&tx, object).unwrap(),
            Some(EndpointShape::LegacyAbsent)
        );
    }
    assert_eq!(stage_task_endpoint_metadata(&mut tx).unwrap(), 2);
    for object in [&OBJECTS[0], &OBJECTS[1]] {
        assert_eq!(
            endpoint_shape(&tx, object).unwrap(),
            Some(EndpointShape::LegacyAddedEmptyDefault)
        );
        assert!(existing_checked(&tx, object).unwrap());
    }
    let first = catalogue(&tx);
    assert_eq!(stage_task_endpoint_metadata(&mut tx).unwrap(), 0);
    assert_eq!(
        stage_task_mandate_qualification_claims_base(&mut tx).unwrap(),
        0
    );
    assert_eq!(catalogue(&tx), first);
    tx.rollback().unwrap();
    assert!(catalogue(&db).is_empty());
}

#[test]
fn fresh_required_endpoint_has_no_default_and_is_never_rewritten() {
    let mut db = Connection::open_in_memory().unwrap();
    let mut tx = db.transaction().unwrap();
    stage_task_mandate_operations_base(&mut tx).unwrap();
    stage_task_mandate_qualification_claims_base(&mut tx).unwrap();
    let before = catalogue(&tx);
    assert_eq!(stage_task_endpoint_metadata(&mut tx).unwrap(), 0);
    for object in [&OBJECTS[0], &OBJECTS[1]] {
        assert_eq!(
            endpoint_shape(&tx, object).unwrap(),
            Some(EndpointShape::CurrentRequired)
        );
    }
    assert_eq!(catalogue(&tx), before);
}

#[test]
fn nonempty_default_metadata_refuses_without_adding_other_endpoint() {
    let mut db = Connection::open_in_memory().unwrap();
    let mut tx = db.transaction().unwrap();
    stage_task_mandate_operations_base(&mut tx).unwrap();
    tx.execute_batch(&OBJECTS[0].ddl.replace("endpoint_id TEXT NOT NULL,", ""))
        .unwrap();
    let malformed = OBJECTS[1]
        .ddl
        .replace("endpoint_id TEXT NOT NULL,", "")
        .replace(
            "created_at REAL NOT NULL,",
            "created_at REAL NOT NULL, endpoint_id TEXT NOT NULL DEFAULT ' ',",
        );
    tx.execute_batch(&malformed).unwrap();
    for object in &OBJECTS[2..] {
        tx.execute_batch(object.ddl).unwrap();
    }
    let before = catalogue(&tx);
    assert!(matches!(
        stage_task_endpoint_metadata(&mut tx),
        Err(TaskMandateOperationsBaseError::IncompatibleObject(
            "task_contact_qualifications"
        ))
    ));
    assert_eq!(catalogue(&tx), before);
    assert_eq!(
        endpoint_shape(&tx, &OBJECTS[0]).unwrap(),
        Some(EndpointShape::LegacyAbsent)
    );
}
