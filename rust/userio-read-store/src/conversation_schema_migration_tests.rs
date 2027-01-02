use super::*;

const BASE: &str = "CREATE TABLE conversations (
    user_id TEXT NOT NULL,id TEXT NOT NULL,conversation_key TEXT NOT NULL,
    route_id TEXT NOT NULL,source TEXT NOT NULL,sender TEXT NOT NULL,
    identity_id TEXT,response_mode TEXT NOT NULL DEFAULT 'approve',updated_at REAL NOT NULL,
    PRIMARY KEY(user_id,id),UNIQUE(user_id,conversation_key)
);";
const ACCOUNT: &str = "ALTER TABLE conversations ADD COLUMN account_ref TEXT NOT NULL DEFAULT '';";

fn fixture() -> Connection {
    let db = Connection::open_in_memory().unwrap();
    db.execute_batch(BASE).unwrap();
    db.execute_batch(ACCOUNT).unwrap();
    db.execute_batch("INSERT INTO conversations(user_id,id,conversation_key,route_id,source,sender,updated_at,account_ref)
        VALUES ('fictional-a','same','k','r','s','x',1,'opaque'),
               ('fictional-b','same','k','r','s','y',2,'');").unwrap();
    db
}

fn rows(db: &Connection) -> Vec<(String, String, String, String)> {
    let mut statement = db.prepare("SELECT user_id,account_ref,conversation_kind,peer_id FROM conversations ORDER BY user_id").unwrap();
    let mapped = statement
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))
        .unwrap();
    mapped.collect::<rusqlite::Result<_>>().unwrap()
}

#[test]
fn old_shape_adds_defaults_without_classifying_or_binding() {
    let mut db = fixture();
    let mut tx = db.transaction().unwrap();
    assert_eq!(
        migrate_conversation_schema(&mut tx).unwrap().added_columns,
        2
    );
    assert_eq!(
        rows(&tx),
        vec![
            (
                "fictional-a".into(),
                "opaque".into(),
                "unknown".into(),
                "".into()
            ),
            ("fictional-b".into(), "".into(), "unknown".into(), "".into()),
        ]
    );
    assert_eq!(
        migrate_conversation_schema(&mut tx).unwrap().added_columns,
        0
    );
    tx.commit().unwrap();
    assert_eq!(rows(&db).len(), 2);
}

#[test]
fn partial_then_current_retains_existing_values() {
    let mut db = fixture();
    db.execute_batch(ADDITIONS[0].4).unwrap();
    db.execute_batch(
        "UPDATE conversations SET conversation_kind='opaque-existing' WHERE user_id='fictional-a'",
    )
    .unwrap();
    let mut tx = db.transaction().unwrap();
    assert_eq!(
        migrate_conversation_schema(&mut tx).unwrap().added_columns,
        1
    );
    tx.execute_batch(
        "UPDATE conversations SET peer_id='fictional-peer' WHERE user_id='fictional-a'",
    )
    .unwrap();
    let before = rows(&tx);
    assert_eq!(
        migrate_conversation_schema(&mut tx).unwrap().added_columns,
        0
    );
    assert_eq!(rows(&tx), before);
    assert_eq!(before[0].2, "opaque-existing");
    assert_eq!(before[0].3, "fictional-peer");
    tx.rollback().unwrap();
    assert!(column(&db, "peer_id").unwrap().is_none());
}

#[test]
fn malformed_second_column_rolls_back_first_and_keeps_caller_transaction() {
    let mut db = fixture();
    db.execute_batch("ALTER TABLE conversations ADD COLUMN peer_id INTEGER")
        .unwrap();
    let mut tx = db.transaction().unwrap();
    tx.execute_batch("CREATE TABLE fixture_caller(value INTEGER)")
        .unwrap();
    assert!(matches!(
        migrate_conversation_schema(&mut tx),
        Err(ConversationSchemaMigrationError::IncompatibleColumn(
            "peer_id"
        ))
    ));
    assert!(column(&tx, "conversation_kind").unwrap().is_none());
    assert!(!tx.is_autocommit());
    tx.execute_batch("INSERT INTO fixture_caller VALUES(1)")
        .unwrap();
    tx.commit().unwrap();
    assert!(column(&db, "conversation_kind").unwrap().is_none());
}

#[test]
fn missing_prior_phase_or_wrong_owner_key_refused() {
    let mut db = Connection::open_in_memory().unwrap();
    db.execute_batch(BASE).unwrap();
    let mut tx = db.transaction().unwrap();
    assert!(matches!(
        migrate_conversation_schema(&mut tx),
        Err(ConversationSchemaMigrationError::IncompatibleColumn(
            "account_ref"
        ))
    ));
    assert!(column(&tx, "conversation_kind").unwrap().is_none());
    tx.rollback().unwrap();

    let mut db = Connection::open_in_memory().unwrap();
    db.execute_batch(&BASE.replace("PRIMARY KEY(user_id,id)", "PRIMARY KEY(id)"))
        .unwrap();
    db.execute_batch(ACCOUNT).unwrap();
    let mut tx = db.transaction().unwrap();
    assert!(matches!(
        migrate_conversation_schema(&mut tx),
        Err(ConversationSchemaMigrationError::IncompatibleTable)
    ));
    assert!(column(&tx, "peer_id").unwrap().is_none());
}

#[test]
fn attached_schema_refused_without_changes() {
    let mut db = fixture();
    db.execute_batch("ATTACH DATABASE ':memory:' AS fictional_extra")
        .unwrap();
    let mut tx = db.transaction().unwrap();
    assert!(matches!(
        migrate_conversation_schema(&mut tx),
        Err(ConversationSchemaMigrationError::NotIsolatedTransaction)
    ));
    assert!(column(&tx, "conversation_kind").unwrap().is_none());
}

#[test]
fn prior_account_ref_step_keeps_existing_rows_unbound_and_is_idempotent() {
    let mut db = Connection::open_in_memory().unwrap();
    db.execute_batch(BASE).unwrap();
    db.execute_batch(
        "INSERT INTO conversations(user_id,id,conversation_key,route_id,source,sender,updated_at)
        VALUES ('fictional-a','same','k','r','s','x',1),('fictional-b','same','k','r','s','y',2)",
    )
    .unwrap();
    let mut tx = db.transaction().unwrap();
    assert_eq!(
        migrate_conversation_account_ref_schema(&mut tx)
            .unwrap()
            .added_columns,
        1
    );
    let unbound: i64 = tx
        .query_row(
            "SELECT count(*) FROM conversations WHERE account_ref=''",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(unbound, 2);
    assert!(column(&tx, "conversation_kind").unwrap().is_none());
    tx.execute_batch(
        "UPDATE conversations SET account_ref='opaque-existing' WHERE user_id='fictional-a'",
    )
    .unwrap();
    assert_eq!(
        migrate_conversation_account_ref_schema(&mut tx)
            .unwrap()
            .added_columns,
        0
    );
    let existing: String = tx
        .query_row(
            "SELECT account_ref FROM conversations WHERE user_id='fictional-a'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(existing, "opaque-existing");
    assert_eq!(
        migrate_conversation_schema(&mut tx).unwrap().added_columns,
        2
    );
    assert_eq!(rows(&tx)[0].1, "opaque-existing");
    tx.rollback().unwrap();
    assert!(column(&db, "account_ref").unwrap().is_none());
    assert!(column(&db, "peer_id").unwrap().is_none());
}

#[test]
fn prior_account_ref_step_rejects_malformed_declaration() {
    let mut db = Connection::open_in_memory().unwrap();
    db.execute_batch(BASE).unwrap();
    db.execute_batch("ALTER TABLE conversations ADD COLUMN account_ref TEXT")
        .unwrap();
    let mut tx = db.transaction().unwrap();
    assert!(matches!(
        migrate_conversation_account_ref_schema(&mut tx),
        Err(ConversationSchemaMigrationError::IncompatibleColumn(
            "account_ref"
        ))
    ));
    assert!(matches!(
        migrate_conversation_schema(&mut tx),
        Err(ConversationSchemaMigrationError::IncompatibleColumn(
            "account_ref"
        ))
    ));
    assert!(column(&tx, "conversation_kind").unwrap().is_none());
    assert!(!tx.is_autocommit());
    tx.rollback().unwrap();
}

#[test]
fn prior_account_ref_step_rejects_wrong_owner_primary_key() {
    let mut db = Connection::open_in_memory().unwrap();
    db.execute_batch(&BASE.replace("PRIMARY KEY(user_id,id)", "PRIMARY KEY(id)"))
        .unwrap();
    let mut tx = db.transaction().unwrap();
    assert!(matches!(
        migrate_conversation_account_ref_schema(&mut tx),
        Err(ConversationSchemaMigrationError::IncompatibleTable)
    ));
    assert!(column(&tx, "account_ref").unwrap().is_none());
}
