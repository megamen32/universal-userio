use super::*;

fn version(db: &Connection) -> i64 {
    db.query_row("PRAGMA main.schema_version", [], |r| r.get(0))
        .unwrap()
}

#[test]
fn fresh_defaults_and_exact_composite_keys_without_rows() {
    let mut db = Connection::open_in_memory().unwrap();
    let mut tx = db.transaction().unwrap();
    create_account_preference_base(&mut tx).unwrap();
    for (table, expected) in [
        ("provider_accounts", ACCOUNTS),
        ("user_preferences", PREFERENCES),
    ] {
        validate(&tx, table, expected).unwrap();
        let fields = columns(&tx, table).unwrap();
        assert_eq!(fields.iter().filter(|c| c.pk > 0).count(), 2);
    }
    let v = version(&tx);
    create_account_preference_base(&mut tx).unwrap();
    assert_eq!(version(&tx), v);
    assert!(!tx.is_autocommit());
    tx.rollback().unwrap();
    assert!(columns(&db, "provider_accounts").unwrap().is_empty());
}

#[test]
fn existing_compatible_first_table_kept_exactly() {
    let mut db = Connection::open_in_memory().unwrap();
    db.execute_batch(CREATE_ACCOUNTS).unwrap();
    let mut tx = db.transaction().unwrap();
    let v = version(&tx);
    create_account_preference_base(&mut tx).unwrap();
    assert_eq!(version(&tx), v + 1);
    validate(&tx, "provider_accounts", ACCOUNTS).unwrap();
}

#[test]
fn incompatible_first_table_refuses() {
    let mut db = Connection::open_in_memory().unwrap();
    db.execute_batch(
        "CREATE TABLE provider_accounts(user_id TEXT,id TEXT,PRIMARY KEY(id,user_id))",
    )
    .unwrap();
    let mut tx = db.transaction().unwrap();
    let v = version(&tx);
    assert!(matches!(
        create_account_preference_base(&mut tx),
        Err(AccountPreferenceBaseError::Incompatible(
            "provider_accounts"
        ))
    ));
    assert_eq!(version(&tx), v);
    assert!(columns(&tx, "user_preferences").unwrap().is_empty());
}

#[test]
fn late_incompatible_table_rolls_back_first_create() {
    let mut db = Connection::open_in_memory().unwrap();
    db.execute_batch("CREATE TABLE user_preferences(user_id TEXT NOT NULL,key TEXT NOT NULL,value TEXT NOT NULL,updated_at REAL NOT NULL,PRIMARY KEY(key,user_id))").unwrap();
    let mut tx = db.transaction().unwrap();
    let v = version(&tx);
    assert!(matches!(
        create_account_preference_base(&mut tx),
        Err(AccountPreferenceBaseError::Incompatible("user_preferences"))
    ));
    assert_eq!(version(&tx), v);
    assert!(columns(&tx, "provider_accounts").unwrap().is_empty());
    assert!(!tx.is_autocommit());
}

fn catalogue(db: &Connection) -> Vec<(String, Option<String>)> {
    let mut statement = db
        .prepare("SELECT name,sql FROM main.sqlite_schema ORDER BY name")
        .unwrap();
    let rows = statement
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
        .unwrap();
    rows.collect::<rusqlite::Result<Vec<_>>>().unwrap()
}

#[test]
fn separate_stages_match_grouped_and_never_own_outer_commit() {
    let mut separate = Connection::open_in_memory().unwrap();
    let mut combined = Connection::open_in_memory().unwrap();
    let mut a = separate.transaction().unwrap();
    let mut b = combined.transaction().unwrap();
    stage_provider_accounts_base(&mut a).unwrap();
    assert!(columns(&a, "user_preferences").unwrap().is_empty());
    let v = version(&a);
    stage_provider_accounts_base(&mut a).unwrap();
    assert_eq!(version(&a), v);
    stage_user_preferences_base(&mut a).unwrap();
    let v = version(&a);
    stage_user_preferences_base(&mut a).unwrap();
    assert_eq!(version(&a), v);
    create_account_preference_base(&mut b).unwrap();
    assert_eq!(catalogue(&a), catalogue(&b));
    a.rollback().unwrap();
    b.rollback().unwrap();
    assert!(catalogue(&separate).is_empty());
    assert!(catalogue(&combined).is_empty());
}

#[test]
fn late_single_object_conflict_preserves_earlier_stage_until_outer_rollback() {
    let mut db = Connection::open_in_memory().unwrap();
    db.execute_batch("CREATE TABLE user_preferences(user_id TEXT,key TEXT)")
        .unwrap();
    let before = catalogue(&db);
    let mut tx = db.transaction().unwrap();
    stage_provider_accounts_base(&mut tx).unwrap();
    let v = version(&tx);
    assert!(matches!(
        stage_user_preferences_base(&mut tx),
        Err(AccountPreferenceBaseError::Incompatible("user_preferences"))
    ));
    assert_eq!(version(&tx), v);
    assert!(!columns(&tx, "provider_accounts").unwrap().is_empty());
    tx.rollback().unwrap();
    assert_eq!(catalogue(&db), before);
}
