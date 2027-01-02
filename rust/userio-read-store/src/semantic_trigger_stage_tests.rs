use super::*;

fn fixture(db: &mut Connection) {
    {
        let tx = db.transaction().unwrap();
        crate::ordinary_message_base_schema::stage_messages_base(&tx).unwrap();
        tx.commit().unwrap();
    }
    crate::message_read_schema_migration::migrate_existing_message_read_schema(db).unwrap();
    let mut tx = db.transaction().unwrap();
    semantic_v1_base_schema::stage_semantic_v1_base(&mut tx).unwrap();
    semantic_v2_base_schema::stage_semantic_v2_base(&mut tx).unwrap();
    tx.commit().unwrap();
}

fn version(db: &Connection) -> i64 {
    db.query_row("PRAGMA main.schema_version", [], |r| r.get(0))
        .unwrap()
}
fn hints(db: &Connection) -> Vec<(String, String, i64, String, i64)> {
    let mut statement = db
        .prepare(
            "SELECT user_id,fingerprint,message_rowid,operation,revision
        FROM search_vector_queue_v2 ORDER BY user_id,fingerprint,message_rowid",
        )
        .unwrap();
    let mapped = statement
        .query_map([], |r| {
            Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?))
        })
        .unwrap();
    mapped.collect::<rusqlite::Result<Vec<_>>>().unwrap()
}

#[test]
fn empty_install_repeat_and_rollback_only() {
    let mut db = Connection::open_in_memory().unwrap();
    fixture(&mut db);
    let mut tx = db.transaction().unwrap();
    stage_semantic_triggers(&mut tx).unwrap();
    for &(name, ddl) in TRIGGERS {
        assert!(exists_exact(&tx, name, ddl).unwrap());
    }
    assert!(hints(&tx).is_empty());
    let v = version(&tx);
    stage_semantic_triggers(&mut tx).unwrap();
    assert_eq!(version(&tx), v);
    tx.rollback().unwrap();
    for &(name, ddl) in TRIGGERS {
        assert!(!exists_exact(&db, name, ddl).unwrap());
    }
}

#[test]
fn fictional_v2_owner_separation_preserves_exact_known_namespaces() {
    let mut db = Connection::open_in_memory().unwrap();
    fixture(&mut db);
    let mut tx = db.transaction().unwrap();
    stage_semantic_triggers(&mut tx).unwrap();
    tx.execute_batch("INSERT INTO search_vector_namespace_v2(user_id,fingerprint,collection)
      VALUES('fixture-a','ns-a','collection-a'),('fixture-b','ns-b','collection-b'),('fixture-c','ns-c','collection-c');
      INSERT INTO messages(rowid,user_id,source,message_id,conversation_id,sender,body,received_at)
      VALUES(11,'fixture-a','toy','msg','chat','','',1)").unwrap();
    assert_eq!(
        hints(&tx),
        vec![("fixture-a".into(), "ns-a".into(), 11, "upsert".into(), 1)]
    );
    tx.execute_batch("UPDATE messages SET user_id='fixture-b' WHERE rowid=11")
        .unwrap();
    assert_eq!(
        hints(&tx),
        vec![
            ("fixture-a".into(), "ns-a".into(), 11, "delete".into(), 2),
            ("fixture-b".into(), "ns-b".into(), 11, "upsert".into(), 1),
        ]
    );
    tx.rollback().unwrap();
    assert!(hints(&db).is_empty());
}

#[test]
fn partial_v1_or_wrong_trigger_refuses_without_filling() {
    let mut db = Connection::open_in_memory().unwrap();
    fixture(&mut db);
    db.execute_batch(TRIGGERS[0].1).unwrap();
    let mut tx = db.transaction().unwrap();
    let v = version(&tx);
    assert!(matches!(
        stage_semantic_triggers(&mut tx),
        Err(SemanticTriggerStageError::IncompatibleTrigger)
    ));
    assert_eq!(version(&tx), v);
}

#[test]
fn missing_prerequisite_refuses_before_trigger_creation() {
    let mut db = Connection::open_in_memory().unwrap();
    let mut tx = db.transaction().unwrap();
    let v = version(&tx);
    assert!(matches!(
        stage_semantic_triggers(&mut tx),
        Err(SemanticTriggerStageError::IncompatiblePrerequisite)
    ));
    assert_eq!(version(&tx), v);
}
