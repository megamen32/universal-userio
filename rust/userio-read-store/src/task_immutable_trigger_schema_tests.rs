use super::super::super::stage_task_mandate_operations_base;
use super::super::{stage_task_endpoint_metadata, stage_task_mandate_qualification_claims_base};
use super::*;

fn fixture(db: &mut Connection) -> Transaction<'_> {
    let mut tx = db.transaction().unwrap();
    stage_task_mandate_operations_base(&mut tx).unwrap();
    stage_task_mandate_qualification_claims_base(&mut tx).unwrap();
    stage_task_endpoint_metadata(&mut tx).unwrap();
    tx
}
fn count_triggers(db: &Connection) -> i64 {
    db.query_row(
        "SELECT count(*) FROM main.sqlite_schema WHERE type='trigger'",
        [],
        |r| r.get(0),
    )
    .unwrap()
}

#[test]
fn exact_trigger_schema_idempotent_and_outer_rollbackable() {
    let mut db = Connection::open_in_memory().unwrap();
    let mut tx = fixture(&mut db);
    assert_eq!(stage_task_immutable_triggers(&mut tx).unwrap(), 12);
    assert_eq!(count_triggers(&tx), 12);
    assert_eq!(stage_task_immutable_triggers(&mut tx).unwrap(), 0);
    for trigger in TRIGGERS {
        assert!(trigger_exists(&tx, trigger).unwrap());
    }
    tx.rollback().unwrap();
    assert_eq!(count_triggers(&db), 0);
}

#[test]
fn fictional_mandate_and_operation_immutable_predicates_and_revocation() {
    let mut db = Connection::open_in_memory().unwrap();
    let mut tx = fixture(&mut db);
    stage_task_immutable_triggers(&mut tx).unwrap();
    tx.execute_batch(
        "INSERT INTO task_mandates VALUES
      ('toy-owner','toy-id','toy-issuer','toy-task','toy-actor','toy-account',
       'toy-channel','[]','toy-purpose',1,1,'toy-hash',1,2,NULL);
      INSERT INTO task_mandate_operations VALUES
      ('toy-owner','toy-id','toy-op',1,'toy-hash','{}','toy-status',1);",
    )
    .unwrap();
    for sql in [
        "UPDATE task_mandates SET purpose='changed'",
        "UPDATE task_mandates SET user_id='other-toy'",
        "UPDATE task_mandates SET version=2",
        "DELETE FROM task_mandates",
        "UPDATE task_mandate_operations SET status='changed'",
        "DELETE FROM task_mandate_operations",
    ] {
        assert!(tx.execute_batch(sql).is_err());
    }
    tx.execute_batch(
        "UPDATE task_mandates SET purpose=purpose;
        UPDATE task_mandates SET revoked_at=3,version=2",
    )
    .unwrap();
    assert!(tx
        .execute_batch("UPDATE task_mandates SET revoked_at=NULL")
        .is_err());
    let result: (String, String, i64, f64) = tx
        .query_row(
            "SELECT user_id,purpose,version,revoked_at FROM task_mandates",
            [],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
        )
        .unwrap();
    assert_eq!(result, ("toy-owner".into(), "toy-purpose".into(), 2, 3.0));
    let status: String = tx
        .query_row("SELECT status FROM task_mandate_operations", [], |r| {
            r.get(0)
        })
        .unwrap();
    assert_eq!(status, "toy-status");
    tx.rollback().unwrap();
}

#[test]
fn compatible_partial_trigger_block_added_but_conflict_not_replaced() {
    let mut db = Connection::open_in_memory().unwrap();
    let mut tx = fixture(&mut db);
    tx.execute_batch(TRIGGERS[0].ddl).unwrap();
    assert_eq!(stage_task_immutable_triggers(&mut tx).unwrap(), 11);
    tx.rollback().unwrap();
    let mut tx = fixture(&mut db);
    tx.execute_batch("CREATE TRIGGER task_mandates_immutable_update BEFORE UPDATE ON task_mandates BEGIN SELECT 1; END").unwrap();
    assert!(matches!(
        stage_task_immutable_triggers(&mut tx),
        Err(TaskMandateOperationsBaseError::IncompatibleObject(
            "task_mandates_immutable_update"
        ))
    ));
    assert_eq!(count_triggers(&tx), 1);
}

#[test]
fn prior_endpoint_metadata_missing_refuses_no_trigger_creation() {
    let mut db = Connection::open_in_memory().unwrap();
    let mut tx = db.transaction().unwrap();
    stage_task_mandate_operations_base(&mut tx).unwrap();
    for object in [&OBJECTS[0], &OBJECTS[1]] {
        tx.execute_batch(&object.ddl.replace("endpoint_id TEXT NOT NULL,", ""))
            .unwrap();
    }
    stage_task_mandate_qualification_claims_base(&mut tx).unwrap();
    assert!(matches!(
        stage_task_immutable_triggers(&mut tx),
        Err(TaskMandateOperationsBaseError::IncompatibleObject(
            "task_contact_identity_bindings"
        ))
    ));
    assert_eq!(count_triggers(&tx), 0);
}
