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
fn exact_legacy_hidden_chats_suffix_is_compatible_but_unknown_shapes_are_refused() {
    for (suffix, compatible) in [
        ("", true),
        ("ALTER TABLE api_tokens ADD COLUMN hidden_chats TEXT;", true),
        ("ALTER TABLE api_tokens ADD COLUMN hidden_chats INTEGER;", false),
        ("ALTER TABLE api_tokens ADD COLUMN hidden_chats TEXT NOT NULL DEFAULT '';", false),
        ("ALTER TABLE api_tokens ADD COLUMN hidden_chats TEXT;
          ALTER TABLE api_tokens ADD COLUMN unknown_extra TEXT;", false),
    ] {
        let mut db = Connection::open_in_memory().unwrap();
        let mut tx = db.transaction().unwrap();
        stage_auth_base_schema(&mut tx).unwrap();
        tx.execute_batch(
            "ALTER TABLE api_tokens ADD COLUMN account_refs TEXT;
             ALTER TABLE api_tokens ADD COLUMN mandate_id TEXT;",
        )
        .unwrap();
        tx.execute_batch(suffix).unwrap();
        let before = catalogue(&tx);
        let outcome = stage_auth_base_schema(&mut tx);
        if compatible {
            assert_eq!(outcome.unwrap(), 0);
        } else {
            assert!(matches!(
                outcome,
                Err(AuthBaseSchemaError::IncompatibleObject("api_tokens"))
            ));
        }
        assert_eq!(catalogue(&tx), before);
        assert!(!tx.is_autocommit());
        tx.rollback().unwrap();
        assert!(catalogue(&db).is_empty());
    }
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

#[test]
fn grouped_auth_schema_is_real_base_then_additions_and_outer_rollback() {
    let mut db = Connection::open_in_memory().unwrap();
    let mut tx = db.transaction().unwrap();
    assert_eq!(
        stage_auth_schema(&mut tx).unwrap(),
        AuthSchemaOutcome {
            base_objects_created: 16,
            additive: additive::AuthAdditiveSchemaOutcome {
                columns_added: 3,
                index_created: true
            }
        }
    );
    let first = catalogue(&tx);
    let actual = first
        .iter()
        .filter(|(_, _, sql)| sql.is_some())
        .map(|(name, _, _)| name.as_str())
        .collect::<Vec<_>>();
    let mut expected = OBJECTS.iter().map(|object| object.name).collect::<Vec<_>>();
    expected.push("api_tokens_task_mandate_idx");
    assert_eq!(actual, expected);
    assert_eq!(
        stage_auth_schema(&mut tx).unwrap(),
        AuthSchemaOutcome {
            base_objects_created: 0,
            additive: additive::AuthAdditiveSchemaOutcome {
                columns_added: 0,
                index_created: false
            }
        }
    );
    assert_eq!(catalogue(&tx), first);
    assert!(!tx.is_autocommit());
    tx.rollback().unwrap();
    assert!(catalogue(&db).is_empty());
}

#[test]
fn additive_conflict_rolls_back_even_new_base_objects_and_preserves_caller() {
    let mut db = Connection::open_in_memory().unwrap();
    db.execute_batch("CREATE TABLE api_tokens_task_mandate_idx(v TEXT)")
        .unwrap();
    let before = catalogue(&db);
    let mut tx = db.transaction().unwrap();
    tx.execute_batch("CREATE TABLE toy_caller(v TEXT)").unwrap();
    let staged = catalogue(&tx);
    assert!(matches!(
        stage_auth_schema(&mut tx),
        Err(AuthBaseSchemaError::IncompatibleObject(
            "api_tokens_task_mandate_idx"
        ))
    ));
    assert_eq!(catalogue(&tx), staged);
    assert!(!tx.is_autocommit());
    tx.rollback().unwrap();
    assert_eq!(catalogue(&db), before);
}

#[test]
fn grouped_preadditive_schema_preserves_original_tables_without_rebuild() {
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
    let roots = |db: &Connection| {
        let mut stmt=db.prepare("SELECT name,rootpage FROM sqlite_schema WHERE name IN ('users','api_tokens') ORDER BY name").unwrap();
        let rows = stmt
            .query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?)))
            .unwrap();
        rows.collect::<rusqlite::Result<Vec<_>>>().unwrap()
    };
    let old_roots = roots(&db);
    let mut tx = db.transaction().unwrap();
    assert_eq!(
        stage_auth_schema(&mut tx).unwrap(),
        AuthSchemaOutcome {
            base_objects_created: 14,
            additive: additive::AuthAdditiveSchemaOutcome {
                columns_added: 9,
                index_created: true
            }
        }
    );
    assert_eq!(roots(&tx), old_roots);
    tx.rollback().unwrap();
    assert_eq!(catalogue(&db), before);
}
