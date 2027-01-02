use super::*;

#[test]
fn legacy_golden_text_and_null_through_registered_sqlite_scalar() {
    let db = Connection::open_in_memory().unwrap();
    register_search_text_udf(&db).unwrap();
    let cases: serde_json::Value =
        serde_json::from_str(include_str!("../tests/fixtures/search_text_udf.json")).unwrap();
    for case in cases.as_array().unwrap() {
        let input = case["input"].as_str();
        let actual: String = db
            .query_row("SELECT userio_search_text(?1)", [input], |r| r.get(0))
            .unwrap();
        assert_eq!(actual, case["expected"].as_str().unwrap());
    }
    let flags: i64 = db
        .query_row(
            "SELECT flags FROM pragma_function_list WHERE name='userio_search_text' AND narg=1",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_ne!(flags & 0x800, 0);
}

#[test]
fn fictional_trigger_calls_scalar_and_persists_exact_text() {
    let mut db = Connection::open_in_memory().unwrap();
    register_search_text_udf(&db).unwrap();
    let tx = db.transaction().unwrap();
    tx.execute_batch(
        "CREATE TABLE toy_input(body TEXT,sender TEXT);
      CREATE TABLE toy_result(normalized TEXT);
      CREATE TRIGGER toy_index AFTER INSERT ON toy_input BEGIN
        INSERT INTO toy_result VALUES(userio_search_text(new.body||' '||new.sender)); END;",
    )
    .unwrap();
    tx.execute(
        "INSERT INTO toy_input VALUES(?1,?2)",
        ["Straße ＴＥＳＴ", "ЁЖ"],
    )
    .unwrap();
    tx.execute(
        "INSERT INTO toy_input VALUES(?1,?2)",
        [None, Some("not read")],
    )
    .unwrap();
    let mut statement = tx
        .prepare("SELECT normalized FROM toy_result ORDER BY rowid")
        .unwrap();
    let results = statement
        .query_map([], |r| r.get::<_, String>(0))
        .unwrap()
        .collect::<Result<Vec<_>, _>>()
        .unwrap();
    assert_eq!(results, vec!["strasse test еж".to_owned(), String::new()]);
    drop(statement);
    tx.rollback().unwrap();
}

#[test]
fn unsupported_storage_classes_and_invalid_utf8_fail_closed() {
    let db = Connection::open_in_memory().unwrap();
    register_search_text_udf(&db).unwrap();
    for sql in [
        "SELECT userio_search_text(123)",
        "SELECT userio_search_text(1.25)",
        "SELECT userio_search_text(x'61')",
        "SELECT userio_search_text(CAST(x'ff' AS TEXT))",
    ] {
        assert!(db.query_row(sql, [], |r| r.get::<_, String>(0)).is_err());
    }
}

#[test]
fn attached_schema_refuses_registration() {
    let db = Connection::open_in_memory().unwrap();
    db.execute_batch("ATTACH ':memory:' AS other").unwrap();
    assert!(register_search_text_udf(&db).is_err());
    assert!(db
        .query_row("SELECT userio_search_text('toy')", [], |r| r
            .get::<_, String>(0))
        .is_err());
}
