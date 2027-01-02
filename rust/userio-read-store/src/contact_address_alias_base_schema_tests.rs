use super::*;

fn version(db: &Connection) -> i64 {
    db.query_row("PRAGMA main.schema_version", [], |r| r.get(0))
        .unwrap()
}
fn exists(db: &Connection) -> bool {
    db.query_row(
        "SELECT EXISTS(SELECT 1 FROM main.sqlite_schema WHERE name=?1)",
        [NAME],
        |r| r.get(0),
    )
    .unwrap()
}

#[test]
fn fresh_exact_owner_shape_and_repeat_without_outer_commit() {
    let mut db = Connection::open_in_memory().unwrap();
    let mut tx = db.transaction().unwrap();
    stage_contact_address_alias_base(&mut tx).unwrap();
    validate(&tx).unwrap();
    let v = version(&tx);
    stage_contact_address_alias_base(&mut tx).unwrap();
    assert_eq!(version(&tx), v);
    assert!(!tx.is_autocommit());
    tx.rollback().unwrap();
    assert!(!exists(&db));
}

#[test]
fn compatible_existing_shape_is_unchanged() {
    let mut db = Connection::open_in_memory().unwrap();
    db.execute_batch(CREATE_ALIAS).unwrap();
    let mut tx = db.transaction().unwrap();
    let v = version(&tx);
    stage_contact_address_alias_base(&mut tx).unwrap();
    assert_eq!(version(&tx), v);
}

#[test]
fn conflicting_shape_or_key_refused_without_rebuild() {
    for wrong in [
        CREATE_ALIAS.replace(
            "PRIMARY KEY(user_id,address)",
            "PRIMARY KEY(address,user_id)",
        ),
        CREATE_ALIAS.replace("address TEXT NOT NULL", "address TEXT"),
        CREATE_ALIAS.replace(
            "address TEXT NOT NULL",
            "address TEXT NOT NULL COLLATE NOCASE",
        ),
    ] {
        let mut db = Connection::open_in_memory().unwrap();
        db.execute_batch(&wrong).unwrap();
        let mut tx = db.transaction().unwrap();
        let v = version(&tx);
        assert!(matches!(
            stage_contact_address_alias_base(&mut tx),
            Err(ContactAddressAliasBaseError::Incompatible)
        ));
        assert_eq!(version(&tx), v);
        assert!(!tx.is_autocommit());
    }
}
