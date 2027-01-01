use super::super::stage_auth_base_schema;
use super::*;

const OLD_TABLES: &str = "CREATE TABLE users (
    id TEXT PRIMARY KEY,username TEXT UNIQUE NOT NULL COLLATE NOCASE,
    password_salt BLOB NOT NULL,password_hash BLOB NOT NULL,password_iterations INTEGER NOT NULL,
    role TEXT NOT NULL,created_at REAL NOT NULL,updated_at REAL NOT NULL);
    CREATE TABLE api_tokens (
    id TEXT PRIMARY KEY,user_id TEXT NOT NULL,token_hash BLOB UNIQUE NOT NULL,
    created_at REAL NOT NULL,revoked_at REAL);";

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
fn old_empty_schema_additions_are_exact_idempotent_and_rollbackable() {
    let mut db = Connection::open_in_memory().unwrap();
    db.execute_batch(OLD_TABLES).unwrap();
    let before = catalogue(&db);
    let mut tx = db.transaction().unwrap();
    stage_auth_base_schema(&mut tx).unwrap();
    assert_eq!(
        stage_auth_additive_schema(&mut tx).unwrap(),
        AuthAdditiveSchemaOutcome {
            columns_added: 9,
            index_created: true
        }
    );
    for column in COLUMNS {
        assert!(column_exists(&tx, column).unwrap());
    }
    let first = catalogue(&tx);
    assert_eq!(
        stage_auth_additive_schema(&mut tx).unwrap(),
        AuthAdditiveSchemaOutcome {
            columns_added: 0,
            index_created: false
        }
    );
    assert_eq!(catalogue(&tx), first);
    tx.rollback().unwrap();
    assert_eq!(catalogue(&db), before);
}

#[test]
fn fresh_base_adds_only_three_later_columns_and_index() {
    let mut db = Connection::open_in_memory().unwrap();
    let mut tx = db.transaction().unwrap();
    stage_auth_base_schema(&mut tx).unwrap();
    assert_eq!(
        stage_auth_additive_schema(&mut tx).unwrap(),
        AuthAdditiveSchemaOutcome {
            columns_added: 3,
            index_created: true
        }
    );
    for column in COLUMNS {
        assert!(column_exists(&tx, column).unwrap());
    }
    tx.rollback().unwrap();
    assert!(catalogue(&db).is_empty());
}

#[test]
fn conflicting_index_or_malformed_column_refuses_before_other_addition() {
    for conflict in [
        "CREATE TABLE api_tokens_task_mandate_idx(v TEXT)",
        "ALTER TABLE api_tokens ADD COLUMN kind TEXT NOT NULL DEFAULT 'invalid'",
        "ALTER TABLE api_tokens ADD COLUMN hidden_chats INTEGER",
    ] {
        let mut db = Connection::open_in_memory().unwrap();
        db.execute_batch(OLD_TABLES).unwrap();
        let mut tx = db.transaction().unwrap();
        stage_auth_base_schema(&mut tx).unwrap();
        tx.execute_batch(conflict).unwrap();
        let before = catalogue(&tx);
        assert!(matches!(
            stage_auth_additive_schema(&mut tx),
            Err(AuthBaseSchemaError::IncompatibleObject(_))
        ));
        assert_eq!(catalogue(&tx), before);
        assert!(!column_exists(&tx, &COLUMNS[0]).unwrap());
    }
}

#[test]
fn missing_base_is_refused_without_creating_any_object() {
    let mut db = Connection::open_in_memory().unwrap();
    let mut tx = db.transaction().unwrap();
    assert!(matches!(
        stage_auth_additive_schema(&mut tx),
        Err(AuthBaseSchemaError::IncompatibleObject(_))
    ));
    assert!(catalogue(&tx).is_empty());
}
