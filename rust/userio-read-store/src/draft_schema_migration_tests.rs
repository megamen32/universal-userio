use super::*;
use rusqlite::types::Value;

const OLD_DDL: &str = "CREATE TABLE drafts (
        user_id TEXT NOT NULL,id TEXT NOT NULL,conversation_id TEXT NOT NULL,
        body TEXT NOT NULL,status TEXT NOT NULL,created_at REAL NOT NULL,
        approved_at REAL,outbox_receipt TEXT,PRIMARY KEY(user_id,id)
    );";

const FRESH_DDL: &str = "CREATE TABLE drafts (
        user_id TEXT NOT NULL,id TEXT NOT NULL,conversation_id TEXT NOT NULL,
        body TEXT NOT NULL,status TEXT NOT NULL,created_at REAL NOT NULL,
        approved_at REAL,outbox_receipt TEXT,browser_notified_at REAL,
        sending_at REAL,delivery_state TEXT NOT NULL DEFAULT '',
        delivery_attempt_generation INTEGER NOT NULL DEFAULT 0,
        delivery_attempts INTEGER NOT NULL DEFAULT 0,
        delivery_next_check_at REAL,delivery_last_checked_at REAL,
        delivery_reason TEXT NOT NULL DEFAULT '',
        delivery_evidence_json TEXT NOT NULL DEFAULT '{}',
        PRIMARY KEY(user_id,id)
    );";

fn fixture(schema: &str) -> Connection {
    let connection = Connection::open_in_memory().unwrap();
    connection.execute_batch(schema).unwrap();
    connection.execute_batch(
        "INSERT INTO drafts(user_id,id,conversation_id,body,status,created_at,approved_at,outbox_receipt)
         VALUES('fictional-owner-a','fixture-draft','fixture-conversation','fictional-body',
                'delivery_unknown',10.0,11.0,'fictional-opaque-receipt'),
               ('fictional-owner-b','fixture-draft','fixture-conversation','fictional-other-body',
                'fictional-unrecognized-status',20.5,NULL,NULL);",
    ).unwrap();
    connection
}

fn raw_base(db: &Connection) -> Vec<Vec<Value>> {
    let mut stmt = db
        .prepare(
            "SELECT user_id,id,conversation_id,body,status,created_at,approved_at,outbox_receipt
         FROM drafts ORDER BY user_id,id",
        )
        .unwrap();
    let rows = stmt
        .query_map([], |row| {
            (0..8)
                .map(|i| row.get::<_, Value>(i))
                .collect::<rusqlite::Result<Vec<_>>>()
        })
        .unwrap();
    rows.collect::<rusqlite::Result<Vec<_>>>().unwrap()
}

fn metadata(db: &Connection, owner: &str) -> Vec<Value> {
    db.query_row(
        "SELECT browser_notified_at,sending_at,delivery_state,delivery_attempt_generation,
                schedule_date,media_ids,delivery_attempts,delivery_next_check_at,
                delivery_last_checked_at,delivery_reason,delivery_evidence_json
         FROM drafts WHERE user_id=?1 AND id='fixture-draft'",
        [owner],
        |row| {
            (0..ADDITIONS.len())
                .map(|i| row.get::<_, Value>(i))
                .collect::<rusqlite::Result<Vec<_>>>()
        },
    )
    .unwrap()
}

fn defaults() -> Vec<Value> {
    vec![
        Value::Null,
        Value::Null,
        Value::Text(String::new()),
        Value::Integer(0),
        Value::Null,
        Value::Text("[]".to_owned()),
        Value::Integer(0),
        Value::Null,
        Value::Null,
        Value::Text(String::new()),
        Value::Text("{}".to_owned()),
    ]
}

fn version(db: &Connection) -> i64 {
    db.query_row("PRAGMA main.schema_version", [], |row| row.get(0))
        .unwrap()
}

#[test]
fn old_draft_rows_keep_exact_base_status_receipts_and_new_defaults() {
    let mut db = fixture(OLD_DDL);
    let before = raw_base(&db);
    let mut tx = db.transaction().unwrap();
    assert_eq!(
        migrate_draft_schema(&mut tx).unwrap(),
        DraftSchemaMigrationOutcome { added_columns: 11 },
    );
    assert_eq!(raw_base(&tx), before);
    for owner in ["fictional-owner-a", "fictional-owner-b"] {
        assert_eq!(metadata(&tx, owner), defaults());
    }
    tx.commit().unwrap();
    let current_version = version(&db);
    let mut next = db.transaction().unwrap();
    assert_eq!(migrate_draft_schema(&mut next).unwrap().added_columns, 0);
    next.commit().unwrap();
    assert_eq!(version(&db), current_version);
    assert_eq!(raw_base(&db), before);
}

#[test]
fn fresh_base_only_adds_legacy_schedule_and_media_columns() {
    let mut db = fixture(FRESH_DDL);
    let before = raw_base(&db);
    let mut tx = db.transaction().unwrap();
    assert_eq!(migrate_draft_schema(&mut tx).unwrap().added_columns, 2);
    assert_eq!(metadata(&tx, "fictional-owner-a"), defaults());
    assert_eq!(raw_base(&tx), before);
    tx.commit().unwrap();
}

#[test]
fn partial_metadata_values_even_unrecognized_are_preserved_opaque() {
    let mut db = fixture(OLD_DDL);
    db.execute_batch(
        "ALTER TABLE drafts ADD COLUMN browser_notified_at REAL;
         ALTER TABLE drafts ADD COLUMN delivery_state TEXT NOT NULL DEFAULT '';
         ALTER TABLE drafts ADD COLUMN delivery_attempt_generation INTEGER NOT NULL DEFAULT 0;
         ALTER TABLE drafts ADD COLUMN media_ids TEXT NOT NULL DEFAULT '[]';
         ALTER TABLE drafts ADD COLUMN delivery_evidence_json TEXT NOT NULL DEFAULT '{}';
         UPDATE drafts SET browser_notified_at=42.5,delivery_state='fictional-opaque-state',
             delivery_attempt_generation=7,media_ids='fictional-opaque-media',
             delivery_evidence_json='fictional-opaque-evidence'
         WHERE user_id='fictional-owner-a';",
    )
    .unwrap();
    let before = raw_base(&db);
    let mut tx = db.transaction().unwrap();
    assert_eq!(migrate_draft_schema(&mut tx).unwrap().added_columns, 6);
    let mut expected = defaults();
    expected[0] = Value::Real(42.5);
    expected[2] = Value::Text("fictional-opaque-state".to_owned());
    expected[3] = Value::Integer(7);
    expected[5] = Value::Text("fictional-opaque-media".to_owned());
    expected[10] = Value::Text("fictional-opaque-evidence".to_owned());
    assert_eq!(metadata(&tx, "fictional-owner-a"), expected);
    assert_eq!(metadata(&tx, "fictional-owner-b"), defaults());
    assert_eq!(raw_base(&tx), before);
    tx.commit().unwrap();

    let current_version = version(&db);
    let mut next = db.transaction().unwrap();
    assert_eq!(migrate_draft_schema(&mut next).unwrap().added_columns, 0);
    next.commit().unwrap();
    assert_eq!(version(&db), current_version);
    assert_eq!(metadata(&db, "fictional-owner-a"), expected);
    assert_eq!(raw_base(&db), before);
}

#[test]
fn caller_owned_outer_rollback_preserves_existing_base() {
    let mut db = fixture(OLD_DDL);
    let before = raw_base(&db);
    let initial_version = version(&db);
    let mut tx = db.transaction().unwrap();
    assert_eq!(migrate_draft_schema(&mut tx).unwrap().added_columns, 11);
    assert!(!tx.is_autocommit());
    tx.rollback().unwrap();
    for &(name, _, _, _, _) in ADDITIONS {
        assert!(column(&db, name).unwrap().is_none());
    }
    assert_eq!(version(&db), initial_version);
    assert_eq!(raw_base(&db), before);
}

#[test]
fn malformed_late_field_rolls_back_only_phase_and_does_not_commit_outer() {
    let mut db = fixture(OLD_DDL);
    db.execute_batch("ALTER TABLE drafts ADD COLUMN delivery_evidence_json INTEGER;")
        .unwrap();
    let before = raw_base(&db);
    let mut tx = db.transaction().unwrap();
    // Fictional unrelated caller-owned change stays within the outer
    // transaction; this tests savepoint ownership, never a draft operation.
    tx.execute_batch("CREATE TABLE fixture_caller(value INTEGER);")
        .unwrap();
    let before_phase = version(&tx);
    assert!(matches!(
        migrate_draft_schema(&mut tx),
        Err(DraftSchemaMigrationError::IncompatibleColumn(
            "delivery_evidence_json"
        ))
    ));
    for &(name, _, _, _, _) in &ADDITIONS[..10] {
        assert!(column(&tx, name).unwrap().is_none());
    }
    assert_eq!(version(&tx), before_phase);
    assert_eq!(raw_base(&tx), before);
    assert!(!tx.is_autocommit());
    tx.rollback().unwrap();
    let caller_table: bool = db
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM sqlite_schema WHERE name='fixture_caller')",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert!(!caller_table);
    assert_eq!(raw_base(&db), before);
}

#[test]
fn incompatible_base_or_attached_schema_are_refused() {
    let mut bad = Connection::open_in_memory().unwrap();
    bad.execute_batch("CREATE TABLE drafts(user_id TEXT,id TEXT);")
        .unwrap();
    let mut tx = bad.transaction().unwrap();
    assert!(matches!(
        migrate_draft_schema(&mut tx),
        Err(DraftSchemaMigrationError::IncompatibleTable)
    ));
    assert!(column(&tx, "browser_notified_at").unwrap().is_none());
    tx.rollback().unwrap();

    let mut attached = fixture(OLD_DDL);
    attached
        .execute_batch("ATTACH DATABASE ':memory:' AS fictional_extra")
        .unwrap();
    let mut tx = attached.transaction().unwrap();
    assert!(matches!(
        migrate_draft_schema(&mut tx),
        Err(DraftSchemaMigrationError::NotIsolatedTransaction)
    ));
    assert!(column(&tx, "browser_notified_at").unwrap().is_none());
    tx.rollback().unwrap();
}
