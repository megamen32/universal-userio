use super::*;

const PRE_RETRY: &str = "CREATE TABLE conversation_secretary_jobs (
 user_id TEXT NOT NULL,job_id TEXT NOT NULL,conversation_id TEXT NOT NULL,
 event_seq INTEGER NOT NULL,triage_request_id TEXT NOT NULL,actor TEXT NOT NULL,
 status TEXT NOT NULL,worker_id TEXT,session_id TEXT,session_url TEXT,
 result_text TEXT,last_error TEXT,created_at REAL NOT NULL,updated_at REAL NOT NULL,
 PRIMARY KEY(user_id,job_id),UNIQUE(user_id,conversation_id,event_seq)
)";
const INTERMEDIATE: &str = "CREATE TABLE conversation_secretary_jobs (
 user_id TEXT NOT NULL,job_id TEXT NOT NULL,conversation_id TEXT NOT NULL,
 event_seq INTEGER NOT NULL,triage_request_id TEXT NOT NULL,actor TEXT NOT NULL,
 source TEXT NOT NULL,account_ref TEXT NOT NULL,peer_id TEXT NOT NULL,
 attempt INTEGER NOT NULL,status TEXT NOT NULL,worker_id TEXT,session_id TEXT,
 session_url TEXT,result_text TEXT,last_error TEXT,created_at REAL NOT NULL,
 updated_at REAL NOT NULL,PRIMARY KEY(user_id,job_id),
 UNIQUE(user_id,conversation_id,event_seq,attempt)
)";

fn version(db: &Connection) -> i64 {
    db.query_row("PRAGMA main.schema_version", [], |r| r.get(0))
        .unwrap()
}

#[test]
fn old_and_partially_upgraded_shapes_add_only_missing_columns_then_rollback() {
    for already in 0..4 {
        let mut db = Connection::open_in_memory().unwrap();
        db.execute_batch(PRE_RETRY).unwrap();
        for &(_, ddl) in &ADDITIONS[..already] {
            db.execute_batch(ddl).unwrap();
        }
        let v = version(&db);
        let mut tx = db.transaction().unwrap();
        assert_eq!(
            stage_secretary_additive_metadata(&mut tx).unwrap(),
            4 - already
        );
        assert_eq!(inspect(&tx).unwrap().0, Shape::PreRetryAfterAdditive);
        let current = version(&tx);
        assert_eq!(stage_secretary_additive_metadata(&mut tx).unwrap(), 0);
        assert_eq!(version(&tx), current);
        tx.rollback().unwrap();
        assert_eq!(version(&db), v);
        assert_eq!(columns(&db, TABLE).unwrap().len(), BASE.len() + already);
    }
}

#[test]
fn intermediate_adds_only_missing_message_id_and_preserves_known_constraints() {
    let mut db = Connection::open_in_memory().unwrap();
    db.execute_batch(INTERMEDIATE).unwrap();
    let mut tx = db.transaction().unwrap();
    assert_eq!(stage_secretary_additive_metadata(&mut tx).unwrap(), 1);
    assert_eq!(inspect(&tx).unwrap().0, Shape::IntermediateAfterAdditive);
}

#[test]
fn current_schema_is_unchanged() {
    let mut db = Connection::open_in_memory().unwrap();
    db.execute_batch(super::super::CREATE_TABLE).unwrap();
    let mut tx = db.transaction().unwrap();
    let v = version(&tx);
    assert_eq!(stage_secretary_additive_metadata(&mut tx).unwrap(), 0);
    assert_eq!(version(&tx), v);
    assert_eq!(inspect(&tx).unwrap().0, Shape::Current);
}

#[test]
fn malformed_partial_defaults_refused_without_other_additions() {
    let mut db = Connection::open_in_memory().unwrap();
    db.execute_batch(PRE_RETRY).unwrap();
    db.execute_batch("ALTER TABLE conversation_secretary_jobs ADD COLUMN message_id TEXT NOT NULL DEFAULT 'invalid'").unwrap();
    let mut tx = db.transaction().unwrap();
    let v = version(&tx);
    assert!(matches!(
        stage_secretary_additive_metadata(&mut tx),
        Err(SecretaryMigrationError::UnsupportedSchema)
    ));
    assert_eq!(version(&tx), v);
    assert_eq!(columns(&tx, TABLE).unwrap().len(), BASE.len() + 1);
    assert!(!tx.is_autocommit());
}
