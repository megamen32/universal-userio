use super::*;

fn count(db: &Connection, name: &str) -> i64 {
    db.query_row(
        "SELECT count(*) FROM main.sqlite_schema WHERE name=?1 COLLATE BINARY",
        [name],
        |r| r.get(0),
    )
    .unwrap()
}

#[test]
fn empty_fixed_schema_staged_idempotently_and_rolled_back() {
    let mut db = Connection::open_in_memory().unwrap();
    let tx = db.transaction().unwrap();
    assert_eq!(
        stage_workspace_policy_base(&tx).unwrap(),
        WorkspacePolicyBaseOutcome {
            tables_created: 3,
            index_created: true
        }
    );
    assert_eq!(
        stage_workspace_policy_base(&tx).unwrap(),
        WorkspacePolicyBaseOutcome {
            tables_created: 0,
            index_created: false
        }
    );
    for sql in [
        "SELECT count(*) FROM workspace_exclusions",
        "SELECT count(*) FROM workspace_policy_defaults",
        "SELECT count(*) FROM workspace_chat_rules",
    ] {
        let n: i64 = tx.query_row(sql, [], |r| r.get(0)).unwrap();
        assert_eq!(n, 0);
    }
    tx.rollback().unwrap();
    for name in [TABLES[0].name, TABLES[1].name, TABLES[2].name, INDEX_NAME] {
        assert_eq!(count(&db, name), 0);
    }
}

#[test]
fn compatible_existing_table_is_not_rebuilt_and_others_are_rollbackable() {
    let mut db = Connection::open_in_memory().unwrap();
    db.execute_batch(TABLES[0].ddl).unwrap();
    let before: i64 = db
        .query_row(
            "SELECT rootpage FROM main.sqlite_schema WHERE name=?1",
            [TABLES[0].name],
            |r| r.get(0),
        )
        .unwrap();
    let tx = db.transaction().unwrap();
    assert_eq!(
        stage_workspace_policy_base(&tx).unwrap(),
        WorkspacePolicyBaseOutcome {
            tables_created: 2,
            index_created: true
        }
    );
    let after: i64 = tx
        .query_row(
            "SELECT rootpage FROM main.sqlite_schema WHERE name=?1",
            [TABLES[0].name],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(after, before);
    tx.rollback().unwrap();
    assert_eq!(count(&db, TABLES[0].name), 1);
    assert_eq!(count(&db, TABLES[1].name), 0);
    assert_eq!(count(&db, INDEX_NAME), 0);
}

#[test]
fn malformed_existing_tables_and_conflicting_objects_refuse_before_creation() {
    for ddl in [
        "CREATE TABLE workspace_policy_defaults(user_id TEXT PRIMARY KEY)",
        "CREATE VIEW workspace_chat_rules AS SELECT 1",
        "CREATE TABLE workspace_exclusions_user_source_idx(dummy INTEGER)",
    ] {
        let mut db = Connection::open_in_memory().unwrap();
        db.execute_batch(ddl).unwrap();
        let tx = db.transaction().unwrap();
        assert!(matches!(
            stage_workspace_policy_base(&tx),
            Err(WorkspacePolicyBaseError::IncompatibleObject(_))
        ));
        assert_eq!(count(&tx, TABLES[0].name), 0);
        tx.rollback().unwrap();
    }
}

#[test]
fn incompatible_index_refuses_before_creating_other_tables() {
    let mut db = Connection::open_in_memory().unwrap();
    db.execute_batch(TABLES[0].ddl).unwrap();
    db.execute_batch(
        "CREATE INDEX workspace_exclusions_user_source_idx ON
        workspace_exclusions(user_id,conversation_id,source)",
    )
    .unwrap();
    let tx = db.transaction().unwrap();
    assert!(matches!(
        stage_workspace_policy_base(&tx),
        Err(WorkspacePolicyBaseError::IncompatibleObject(INDEX_NAME))
    ));
    assert_eq!(count(&tx, TABLES[1].name), 0);
}

#[test]
fn attached_schema_refuses_before_any_creation() {
    let mut db = Connection::open_in_memory().unwrap();
    db.execute_batch("ATTACH ':memory:' AS other").unwrap();
    let tx = db.transaction().unwrap();
    assert!(matches!(
        stage_workspace_policy_base(&tx),
        Err(WorkspacePolicyBaseError::NotIsolatedTransaction)
    ));
    assert_eq!(count(&tx, TABLES[0].name), 0);
}

fn explicit_schema_order(db: &Connection) -> Vec<String> {
    let mut statement = db
        .prepare("SELECT name FROM main.sqlite_schema WHERE sql IS NOT NULL ORDER BY rowid")
        .unwrap();
    let rows = statement.query_map([], |r| r.get(0)).unwrap();
    rows.collect::<rusqlite::Result<_>>().unwrap()
}

#[test]
fn legacy_exclusion_index_precedes_defaults_and_chat_rules() {
    for existing_exclusion in [false, true] {
        let mut db = Connection::open_in_memory().unwrap();
        if existing_exclusion {
            db.execute_batch(TABLES[0].ddl).unwrap();
        }
        let before = explicit_schema_order(&db);
        let tx = db.transaction().unwrap();
        stage_workspace_policy_base(&tx).unwrap();
        let actual = explicit_schema_order(&tx);
        assert_eq!(
            actual,
            [
                "workspace_exclusions",
                "workspace_exclusions_user_source_idx",
                "workspace_policy_defaults",
                "workspace_chat_rules"
            ]
        );
        stage_workspace_policy_base(&tx).unwrap();
        assert_eq!(explicit_schema_order(&tx), actual);
        tx.rollback().unwrap();
        assert_eq!(explicit_schema_order(&db), before);
    }
}
