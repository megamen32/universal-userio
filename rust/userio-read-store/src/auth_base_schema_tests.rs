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
fn exact_initial_schema_stages_idempotently_without_outer_commit() {
    let mut db = Connection::open_in_memory().unwrap();
    let mut tx = db.transaction().unwrap();
    assert_eq!(stage_auth_base_schema(&mut tx).unwrap(), 16);
    let first = catalogue(&tx);
    let actual = first
        .iter()
        .filter(|(_, _, sql)| sql.is_some())
        .map(|(name, _, _)| name.as_str())
        .collect::<Vec<_>>();
    assert_eq!(
        actual,
        OBJECTS.iter().map(|object| object.name).collect::<Vec<_>>()
    );
    assert_eq!(stage_auth_base_schema(&mut tx).unwrap(), 0);
    assert_eq!(catalogue(&tx), first);
    assert!(!first
        .iter()
        .any(|(name, _, _)| name == "api_tokens_task_mandate_idx"));
    tx.rollback().unwrap();
    assert!(catalogue(&db).is_empty());
}

#[test]
fn known_preadditive_tables_are_left_unchanged() {
    let mut db = Connection::open_in_memory().unwrap();
    db.execute_batch(
        "CREATE TABLE users (
       id TEXT PRIMARY KEY,username TEXT UNIQUE NOT NULL COLLATE NOCASE,
       password_salt BLOB NOT NULL,password_hash BLOB NOT NULL,password_iterations INTEGER NOT NULL,
       role TEXT NOT NULL,created_at REAL NOT NULL,updated_at REAL NOT NULL);
       CREATE TABLE api_tokens (
       id TEXT PRIMARY KEY,user_id TEXT NOT NULL,token_hash BLOB UNIQUE NOT NULL,
       created_at REAL NOT NULL,revoked_at REAL);",
    )
    .unwrap();
    let before = catalogue(&db);
    let mut tx = db.transaction().unwrap();
    assert_eq!(stage_auth_base_schema(&mut tx).unwrap(), 14);
    for row in &before {
        assert!(catalogue(&tx).contains(row));
    }
    tx.rollback().unwrap();
    assert_eq!(catalogue(&db), before);
}

#[test]
fn malformed_or_conflicting_metadata_refuses_without_changes() {
    for ddl in [
       "CREATE TABLE users(id TEXT PRIMARY KEY)",
       "CREATE VIEW oauth_sessions AS SELECT 1",
       "CREATE TABLE api_tokens_user_idx(v TEXT)",
       "CREATE TABLE users(id TEXT PRIMARY KEY,username TEXT UNIQUE NOT NULL,
        password_salt BLOB NOT NULL,password_hash BLOB NOT NULL,password_iterations INTEGER NOT NULL,
        role TEXT NOT NULL,created_at REAL NOT NULL,updated_at REAL NOT NULL)",
    ] {
        let mut db=Connection::open_in_memory().unwrap();
        db.execute_batch(ddl).unwrap();
        let before=catalogue(&db);
        let mut tx=db.transaction().unwrap();
        assert!(matches!(stage_auth_base_schema(&mut tx),Err(AuthBaseSchemaError::IncompatibleObject(_))));
        assert_eq!(catalogue(&tx),before);
    }
}

#[test]
fn attached_schema_refuses_before_creates() {
    let mut db = Connection::open_in_memory().unwrap();
    db.execute_batch("ATTACH ':memory:' AS toy_extra").unwrap();
    let mut tx = db.transaction().unwrap();
    assert!(matches!(
        stage_auth_base_schema(&mut tx),
        Err(AuthBaseSchemaError::NotIsolated)
    ));
    assert!(catalogue(&tx).is_empty());
}
