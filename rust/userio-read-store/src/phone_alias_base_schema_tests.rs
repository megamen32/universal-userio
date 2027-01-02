use super::*;

fn schema_version(db: &Connection) -> i64 {
    db.query_row("PRAGMA main.schema_version", [], |r| r.get(0))
        .unwrap()
}

#[test]
fn fixed_empty_create_is_repeatable_and_rollbackable() {
    let mut db = Connection::open_in_memory().unwrap();
    let mut tx = db.transaction().unwrap();
    assert!(stage_phone_alias_base(&mut tx).unwrap());
    assert!(compatible_exists(&tx).unwrap());
    let version = schema_version(&tx);
    assert!(!stage_phone_alias_base(&mut tx).unwrap());
    assert_eq!(schema_version(&tx), version);
    tx.rollback().unwrap();
    assert!(!compatible_exists(&db).unwrap());
}

#[test]
fn compatible_existing_shape_is_not_recreated() {
    let mut db = Connection::open_in_memory().unwrap();
    db.execute_batch(
        "CREATE TABLE phone_conversation_aliases (
      user_id TEXT NOT NULL,old_id TEXT NOT NULL,canonical_id TEXT NOT NULL,
      PRIMARY KEY(user_id,old_id))",
    )
    .unwrap();
    let version = schema_version(&db);
    let mut tx = db.transaction().unwrap();
    assert!(!stage_phone_alias_base(&mut tx).unwrap());
    assert_eq!(schema_version(&tx), version);
    tx.rollback().unwrap();
    assert!(compatible_exists(&db).unwrap());
}

#[test]
fn conflicting_shapes_refused_without_change() {
    for ddl in [
        "CREATE TABLE phone_conversation_aliases(old_id TEXT PRIMARY KEY,canonical_id TEXT)",
        "CREATE TABLE phone_conversation_aliases(user_id TEXT NOT NULL,old_id TEXT NOT NULL,
           canonical_id TEXT NOT NULL,PRIMARY KEY(old_id,user_id))",
        "CREATE TABLE phone_conversation_aliases(user_id TEXT NOT NULL,old_id TEXT NOT NULL,
           canonical_id TEXT NOT NULL,PRIMARY KEY(user_id,old_id)) WITHOUT ROWID",
        "CREATE TABLE phone_conversation_aliases(user_id TEXT NOT NULL COLLATE NOCASE,old_id TEXT NOT NULL,
           canonical_id TEXT NOT NULL,PRIMARY KEY(user_id,old_id))",
        "CREATE VIEW phone_conversation_aliases AS SELECT 1",
    ] {
        let mut db=Connection::open_in_memory().unwrap();
        db.execute_batch(ddl).unwrap();
        let v=schema_version(&db);
        let mut tx=db.transaction().unwrap();
        assert!(matches!(stage_phone_alias_base(&mut tx),Err(PhoneAliasBaseError::Incompatible)));
        assert_eq!(schema_version(&tx),v);
    }
}

#[test]
fn attached_schema_refused_without_creation() {
    let mut db = Connection::open_in_memory().unwrap();
    db.execute_batch("ATTACH ':memory:' AS other").unwrap();
    let mut tx = db.transaction().unwrap();
    assert!(matches!(
        stage_phone_alias_base(&mut tx),
        Err(PhoneAliasBaseError::NotIsolated)
    ));
    assert!(!compatible_exists(&tx).unwrap());
}
