use super::*;
const OLD_WORKSPACE: &str = "CREATE TABLE workspace_events (
    seq INTEGER PRIMARY KEY AUTOINCREMENT,user_id TEXT NOT NULL,source TEXT NOT NULL,
    message_id TEXT NOT NULL,conversation_id TEXT NOT NULL,
    UNIQUE(user_id,source,message_id));";
const OLD_SECRETARY: &str = "CREATE TABLE conversation_secretary_jobs (
    user_id TEXT NOT NULL,job_id TEXT NOT NULL,conversation_id TEXT NOT NULL,
    event_seq INTEGER NOT NULL,triage_request_id TEXT NOT NULL,actor TEXT NOT NULL,
    status TEXT NOT NULL,worker_id TEXT,session_id TEXT,session_url TEXT,
    result_text TEXT,last_error TEXT,created_at REAL NOT NULL,updated_at REAL NOT NULL,
    PRIMARY KEY(user_id,job_id),UNIQUE(user_id,conversation_id,event_seq));";

fn exists(db: &Connection, name: &str) -> bool {
    db.query_row(
        "SELECT EXISTS(SELECT 1 FROM main.sqlite_schema WHERE name=?1)",
        [name],
        |r| r.get(0),
    )
    .unwrap()
}
fn default(db: &Connection, table: &str, column: &str) -> Option<String> {
    db.query_row(
        "SELECT dflt_value FROM pragma_table_xinfo(?1,'main') WHERE name=?2",
        [table, column],
        |r| r.get(0),
    )
    .unwrap()
}
fn schema(db: &Connection) -> Vec<(String, String, Option<String>)> {
    let mut statement = db
        .prepare("SELECT name,type,sql FROM main.sqlite_schema ORDER BY name")
        .unwrap();
    let mapped = statement
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
        .unwrap();
    mapped.collect::<rusqlite::Result<_>>().unwrap()
}

#[test]
fn fresh_exact_empty_tables_and_only_base_indexes() {
    let mut db = Connection::open_in_memory().unwrap();
    let mut tx = db.transaction().unwrap();
    stage_workspace_secretary_base_schema(&mut tx).unwrap();
    assert!(exists(&tx, "workspace_events_user_seq_idx"));
    assert!(exists(&tx, "conversation_secretary_jobs_status_idx"));
    assert!(!exists(&tx, "conversation_secretary_jobs_root_idx"));
    assert_eq!(
        default(&tx, "workspace_events", "eligible").as_deref(),
        Some("0")
    );
    assert_eq!(
        default(&tx, "workspace_events", "reconciled").as_deref(),
        Some("0")
    );
    assert_eq!(
        default(&tx, "conversation_secretary_jobs", "attempt").as_deref(),
        Some("1")
    );
    assert_eq!(
        default(&tx, "conversation_secretary_jobs", "status").as_deref(),
        Some("'accepted'")
    );
    let count:i64=tx.query_row("SELECT (SELECT count(*) FROM workspace_events)+(SELECT count(*) FROM conversation_secretary_jobs)",[],|r|r.get(0)).unwrap();
    assert_eq!(count, 0);
    let before = schema(&tx);
    stage_workspace_secretary_base_schema(&mut tx).unwrap();
    assert_eq!(schema(&tx), before);
    tx.rollback().unwrap();
    assert!(!exists(&db, "workspace_events"));
    assert!(!exists(&db, "conversation_secretary_jobs"));
}

#[test]
fn old_tables_preserved_without_additive_or_retry_stage() {
    let mut db = Connection::open_in_memory().unwrap();
    db.execute_batch(OLD_WORKSPACE).unwrap();
    db.execute_batch(OLD_SECRETARY).unwrap();
    db.execute_batch("INSERT INTO workspace_events(user_id,source,message_id,conversation_id) VALUES('fictional-a','s','m','c');").unwrap();
    let mut tx = db.transaction().unwrap();
    let old_tables = schema(&tx);
    stage_workspace_secretary_base_schema(&mut tx).unwrap();
    let current = schema(&tx);
    for row in old_tables {
        assert!(current.contains(&row));
    }
    let columns: i64 = tx
        .query_row(
            "SELECT count(*) FROM pragma_table_xinfo('conversation_secretary_jobs','main')",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(columns, 14);
    let columns: i64 = tx
        .query_row(
            "SELECT count(*) FROM pragma_table_xinfo('workspace_events','main')",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(columns, 5);
    let row: String = tx
        .query_row("SELECT user_id FROM workspace_events", [], |r| r.get(0))
        .unwrap();
    assert_eq!(row, "fictional-a");
    tx.commit().unwrap();
}

#[test]
fn older_workspace_flag_order_is_preserved() {
    let mut db = Connection::open_in_memory().unwrap();
    db.execute_batch(OLD_WORKSPACE).unwrap();
    db.execute_batch(
        "ALTER TABLE workspace_events ADD COLUMN reconciled INTEGER NOT NULL DEFAULT 0;
        ALTER TABLE workspace_events ADD COLUMN eligible INTEGER NOT NULL DEFAULT 0;",
    )
    .unwrap();
    let mut tx = db.transaction().unwrap();
    stage_workspace_secretary_base_schema(&mut tx).unwrap();
    let before = schema(&tx);
    stage_workspace_secretary_base_schema(&mut tx).unwrap();
    assert_eq!(schema(&tx), before);
}

#[test]
fn malformed_secretary_rolls_back_workspace_creation_and_preserves_caller() {
    let mut db = Connection::open_in_memory().unwrap();
    db.execute_batch(
        "CREATE TABLE conversation_secretary_jobs(user_id TEXT, status TEXT, created_at REAL);",
    )
    .unwrap();
    let mut tx = db.transaction().unwrap();
    tx.execute_batch("CREATE TABLE fixture_caller(v INTEGER)")
        .unwrap();
    assert!(stage_workspace_secretary_base_schema(&mut tx).is_err());
    assert!(!exists(&tx, "workspace_events"));
    assert!(!exists(&tx, "workspace_events_user_seq_idx"));
    assert!(!exists(&tx, "conversation_secretary_jobs_status_idx"));
    assert!(exists(&tx, "fixture_caller"));
    assert!(!tx.is_autocommit());
    tx.commit().unwrap();
}

#[test]
fn conflicting_workspace_index_or_malformed_base_never_creates_secretary() {
    for ddl in [
        OLD_WORKSPACE.replace("AUTOINCREMENT", ""),
        format!(
            "{OLD_WORKSPACE}
        CREATE INDEX workspace_events_user_seq_idx ON workspace_events(source,seq);"
        ),
    ] {
        let mut db = Connection::open_in_memory().unwrap();
        db.execute_batch(&ddl).unwrap();
        let mut tx = db.transaction().unwrap();
        let before = schema(&tx);
        assert!(stage_workspace_secretary_base_schema(&mut tx).is_err());
        assert_eq!(schema(&tx), before);
        assert!(!exists(&tx, "conversation_secretary_jobs"));
    }
}

#[test]
fn attached_schema_refused_before_any_creation() {
    let mut db = Connection::open_in_memory().unwrap();
    db.execute_batch("ATTACH DATABASE ':memory:' AS fictional_extra")
        .unwrap();
    let mut tx = db.transaction().unwrap();
    assert!(matches!(
        stage_workspace_secretary_base_schema(&mut tx),
        Err(BaseSchemaError::NotIsolatedTransaction)
    ));
    assert!(!exists(&tx, "workspace_events"));
}

#[test]
fn separate_stages_support_intervening_legacy_objects_and_outer_rollback() {
    let mut db = Connection::open_in_memory().unwrap();
    let mut tx = db.transaction().unwrap();
    stage_workspace_events_base_schema(&mut tx).unwrap();
    assert!(exists(&tx, "workspace_events_user_seq_idx"));
    assert!(!exists(&tx, "conversation_secretary_jobs"));
    tx.execute_batch("CREATE TABLE toy_intervening(v TEXT)")
        .unwrap();
    stage_secretary_jobs_base_schema(&mut tx).unwrap();
    assert!(exists(&tx, "conversation_secretary_jobs_status_idx"));
    assert!(exists(&tx, "toy_intervening"));
    assert!(!exists(&tx, "conversation_secretary_jobs_root_idx"));
    let before = schema(&tx);
    stage_workspace_events_base_schema(&mut tx).unwrap();
    stage_secretary_jobs_base_schema(&mut tx).unwrap();
    assert_eq!(schema(&tx), before);
    assert!(!tx.is_autocommit());
    tx.rollback().unwrap();
    assert!(!exists(&db, "workspace_events"));
    assert!(!exists(&db, "conversation_secretary_jobs"));
    assert!(!exists(&db, "toy_intervening"));
}

#[test]
fn separate_secretary_error_rolls_back_its_stage_only_in_caller_transaction() {
    let mut db = Connection::open_in_memory().unwrap();
    db.execute_batch(
        "CREATE TABLE conversation_secretary_jobs(user_id TEXT,status TEXT,created_at REAL)",
    )
    .unwrap();
    let mut tx = db.transaction().unwrap();
    stage_workspace_events_base_schema(&mut tx).unwrap();
    tx.execute_batch("CREATE TABLE toy_intervening(v TEXT)")
        .unwrap();
    let before = schema(&tx);
    assert!(stage_secretary_jobs_base_schema(&mut tx).is_err());
    assert_eq!(schema(&tx), before);
    assert!(exists(&tx, "workspace_events"));
    assert!(!exists(&tx, "conversation_secretary_jobs_status_idx"));
    tx.rollback().unwrap();
    assert!(!exists(&db, "workspace_events"));
    assert!(exists(&db, "conversation_secretary_jobs"));
}

#[test]
fn separate_stages_refuse_foreign_schema_and_workspace_conflict() {
    let mut db = Connection::open_in_memory().unwrap();
    db.execute_batch("ATTACH ':memory:' AS toy_foreign")
        .unwrap();
    let mut tx = db.transaction().unwrap();
    assert!(matches!(
        stage_workspace_events_base_schema(&mut tx),
        Err(BaseSchemaError::NotIsolatedTransaction)
    ));
    assert!(matches!(
        stage_secretary_jobs_base_schema(&mut tx),
        Err(BaseSchemaError::NotIsolatedTransaction)
    ));
    assert!(!exists(&tx, "workspace_events"));
    assert!(!exists(&tx, "conversation_secretary_jobs"));
    tx.rollback().unwrap();
    db.execute_batch("DETACH toy_foreign; CREATE TABLE workspace_events_user_seq_idx(v INTEGER)")
        .unwrap();
    let mut tx = db.transaction().unwrap();
    let before = schema(&tx);
    assert!(stage_workspace_events_base_schema(&mut tx).is_err());
    assert_eq!(schema(&tx), before);
}
