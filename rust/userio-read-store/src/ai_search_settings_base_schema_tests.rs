use super::*;

fn version(db: &Connection) -> i64 {
    db.query_row("PRAGMA main.schema_version", [], |r| r.get(0))
        .unwrap()
}
fn exists(db: &Connection, name: &str) -> bool {
    db.query_row(
        "SELECT EXISTS(SELECT 1 FROM main.sqlite_schema WHERE name=?1)",
        [name],
        |r| r.get(0),
    )
    .unwrap()
}
fn limits_exists(db: &Connection) -> bool {
    db.query_row("SELECT EXISTS(SELECT 1 FROM pragma_table_xinfo('user_search_settings','main') WHERE name='limits_json')",[],|r|r.get(0)).unwrap()
}
#[test]
fn fresh_exact_schema_and_repeat_without_outer_commit() {
    let mut db = Connection::open_in_memory().unwrap();
    let mut tx = db.transaction().unwrap();
    stage_ai_search_settings_base(&mut tx).unwrap();
    validate(&tx, AI).unwrap();
    validate(&tx, SEARCH).unwrap();
    assert!(limits_exists(&tx));
    let v = version(&tx);
    stage_ai_search_settings_base(&mut tx).unwrap();
    assert_eq!(version(&tx), v);
    tx.rollback().unwrap();
    assert!(!exists(&db, AI));
    assert!(!exists(&db, SEARCH));
}

#[test]
fn old_and_additively_upgraded_search_shapes_remain_unchanged() {
    for upgraded in [false, true] {
        let mut db = Connection::open_in_memory().unwrap();
        db.execute_batch(CREATE_AI).unwrap();
        db.execute_batch(&CREATE_SEARCH.replace("    limits_json TEXT NOT NULL DEFAULT '',\n", ""))
            .unwrap();
        if upgraded {
            db.execute_batch(
                "ALTER TABLE user_search_settings ADD COLUMN limits_json TEXT NOT NULL DEFAULT ''",
            )
            .unwrap();
        }
        let mut tx = db.transaction().unwrap();
        let v = version(&tx);
        stage_ai_search_settings_base(&mut tx).unwrap();
        assert_eq!(version(&tx), v);
        assert_eq!(limits_exists(&tx), upgraded);
    }
}

#[test]
fn malformed_second_table_rolls_back_first_create() {
    let mut db = Connection::open_in_memory().unwrap();
    db.execute_batch(&CREATE_SEARCH.replace("DEFAULT 2048", "DEFAULT 1024"))
        .unwrap();
    let mut tx = db.transaction().unwrap();
    let v = version(&tx);
    assert!(matches!(
        stage_ai_search_settings_base(&mut tx),
        Err(SettingsBaseSchemaError::Incompatible(SEARCH))
    ));
    assert_eq!(version(&tx), v);
    assert!(!exists(&tx, AI));
    assert!(!tx.is_autocommit());
}

#[test]
fn malformed_first_table_refuses_without_second() {
    let mut db = Connection::open_in_memory().unwrap();
    db.execute_batch("CREATE TABLE user_ai_settings(user_id TEXT)")
        .unwrap();
    let mut tx = db.transaction().unwrap();
    let v = version(&tx);
    assert!(matches!(
        stage_ai_search_settings_base(&mut tx),
        Err(SettingsBaseSchemaError::Incompatible(AI))
    ));
    assert_eq!(version(&tx), v);
    assert!(!exists(&tx, SEARCH));
}
