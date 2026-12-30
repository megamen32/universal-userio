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
