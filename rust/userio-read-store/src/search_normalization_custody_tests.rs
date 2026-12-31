use super::*;
use rusqlite::functions::FunctionFlags;

fn registered(db: &Connection) -> bool {
    db.query_row("SELECT EXISTS(SELECT 1 FROM pragma_function_list WHERE name='userio_search_text' COLLATE NOCASE)",
        [],|row|row.get(0)).unwrap()
}

fn exists(db: &Connection, name: &str) -> bool {
    db.query_row(
        "SELECT EXISTS(SELECT 1 FROM main.sqlite_schema WHERE name=?1)",
        [name],
        |row| row.get(0),
    )
    .unwrap()
}

#[test]
fn actual_registration_uses_existing_normalization_and_close_rolls_back() {
    let mut db = Connection::open_in_memory().unwrap();
    let custody = begin_search_normalization_custody(&mut db).unwrap();
    // Only the private test child sees this field, not a production getter.
    let tx = custody.transaction.as_ref().unwrap();
    assert!(!tx.is_autocommit());
    assert!(registered(tx));
    let actual: (String, String) = tx
        .query_row(
            "SELECT userio_search_text(NULL),userio_search_text('Straße ＴＥＳＴ ЁЖ')",
            [],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .unwrap();
    assert_eq!(actual, (String::new(), "strasse test еж".into()));
    tx.execute_batch("CREATE TABLE fixture_caller(v INTEGER)")
        .unwrap();
    custody.close().unwrap();
    // The exclusive connection borrow ends only when custody is consumed.
    assert!(db.is_autocommit());
    assert!(!registered(&db));
    assert!(!exists(&db, "fixture_caller"));
}

#[test]
fn scope_drop_removes_own_registration_and_rolls_back_then_can_reacquire() {
    let mut db = Connection::open_in_memory().unwrap();
    {
        let custody = begin_search_normalization_custody(&mut db).unwrap();
        custody
            .transaction
            .as_ref()
            .unwrap()
            .execute_batch("CREATE TABLE fixture_caller(v INTEGER)")
            .unwrap();
    }
    assert!(db.is_autocommit());
    assert!(!registered(&db));
    assert!(!exists(&db, "fixture_caller"));
    begin_search_normalization_custody(&mut db)
        .unwrap()
        .close()
        .unwrap();
    assert!(!registered(&db));
}

#[test]
fn prior_name_is_refused_without_replacing_callback_or_arity() {
    for arity in [1, 2] {
        let mut db = Connection::open_in_memory().unwrap();
        db.create_scalar_function(
            "USERIO_SEARCH_TEXT",
            arity,
            FunctionFlags::SQLITE_UTF8,
            |_| Ok("fixture-original"),
        )
        .unwrap();
        assert!(matches!(
            begin_search_normalization_custody(&mut db),
            Err(NormalizationCustodyError::PriorRegistration)
        ));
        let sql = if arity == 1 {
            "SELECT USERIO_SEARCH_TEXT('x')"
        } else {
            "SELECT USERIO_SEARCH_TEXT('x','y')"
        };
        let actual: String = db.query_row(sql, [], |r| r.get(0)).unwrap();
        assert_eq!(actual, "fixture-original");
        assert!(db.is_autocommit());
        assert!(registered(&db));
    }
}

#[test]
fn existing_exact_registration_is_not_assumed_to_be_our_custody() {
    let mut db = Connection::open_in_memory().unwrap();
    register_search_text_udf(&db).unwrap();
    assert!(matches!(
        begin_search_normalization_custody(&mut db),
        Err(NormalizationCustodyError::PriorRegistration)
    ));
    assert!(registered(&db));
    assert!(db.is_autocommit());
}

#[test]
fn attached_or_active_connection_refused_without_touching_existing_transaction() {
    let mut attached = Connection::open_in_memory().unwrap();
    attached
        .execute_batch("ATTACH DATABASE ':memory:' AS fictional_extra")
        .unwrap();
    assert!(matches!(
        begin_search_normalization_custody(&mut attached),
        Err(NormalizationCustodyError::NotIsolatedIdleConnection)
    ));
    assert!(!registered(&attached));

    let mut active = Connection::open_in_memory().unwrap();
    active
        .execute_batch("BEGIN; CREATE TABLE fixture_caller(v INTEGER)")
        .unwrap();
    assert!(matches!(
        begin_search_normalization_custody(&mut active),
        Err(NormalizationCustodyError::NotIsolatedIdleConnection)
    ));
    assert!(!active.is_autocommit());
    assert!(exists(&active, "fixture_caller"));
    assert!(!registered(&active));
    active.execute_batch("ROLLBACK").unwrap();
}
