use super::*;

fn schema(db: &Connection) -> Vec<(String, String, Option<String>)> {
    let mut statement = db
        .prepare("SELECT name,type,sql FROM main.sqlite_schema ORDER BY name")
        .unwrap();
    let mapped = statement
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
        .unwrap();
    mapped.collect::<rusqlite::Result<_>>().unwrap()
}

fn exists(db: &Connection, name: &str) -> bool {
    db.query_row(
        "SELECT EXISTS(SELECT 1 FROM main.sqlite_schema WHERE name=?1)",
        [name],
        |r| r.get(0),
    )
    .unwrap()
}

fn version(db: &Connection) -> i64 {
    db.query_row("PRAGMA schema_version", [], |r| r.get(0))
        .unwrap()
}

#[test]
fn fresh_relational_schema_is_empty_and_never_creates_marker_or_fts() {
    let mut db = Connection::open_in_memory().unwrap();
    let mut tx = db.transaction().unwrap();
    stage_search_relational_base_schema(&mut tx).unwrap();
    for &(name, ddl, columns) in TABLES {
        assert!(exists(&tx, name));
        validate(&tx, name, ddl, columns).unwrap();
    }
    let count:i64=tx.query_row("SELECT (SELECT count(*) FROM search_profiles)+(SELECT count(*) FROM search_index_state)
        +(SELECT count(*) FROM attachment_search_text)+(SELECT count(*) FROM attachment_search_revision)",[],|r|r.get(0)).unwrap();
    assert_eq!(count, 0);
    assert!(!exists(&tx, "attachment_search_fts"));
    assert!(!exists(&tx, "search_fts"));
    assert!(!exists(&tx, "search_documents"));
    let trigger_count: i64 = tx
        .query_row(
            "SELECT count(*) FROM main.sqlite_schema WHERE type='trigger'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(trigger_count, 0);
    let before = version(&tx);
    stage_search_relational_base_schema(&mut tx).unwrap();
    assert_eq!(version(&tx), before);
    tx.rollback().unwrap();
    for &(name, _, _) in TABLES {
        assert!(!exists(&db, name));
    }
}

#[test]
fn existing_partial_schema_and_fictional_values_unchanged() {
    let mut db = Connection::open_in_memory().unwrap();
    db.execute_batch(INDEX_STATE).unwrap();
    db.execute_batch(ATTACHMENT_REVISION).unwrap();
    db.execute_batch(
        "INSERT INTO search_index_state VALUES('fixture-unrelated','opaque');
        INSERT INTO attachment_search_revision VALUES('fictional-a','s','m',0,7),
            ('fictional-b','s','m',0,9)",
    )
    .unwrap();
    let mut tx = db.transaction().unwrap();
    let before = schema(&tx);
    stage_search_relational_base_schema(&mut tx).unwrap();
    let after = schema(&tx);
    assert!(before.iter().all(|row| after.contains(row)));
    let state: (i64, String) = tx
        .query_row(
            "SELECT count(*),max(value) FROM search_index_state",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .unwrap();
    assert_eq!(state, (1, "opaque".into()));
    let revisions: (i64, i64) = tx
        .query_row(
            "SELECT count(*),sum(revision) FROM attachment_search_revision",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .unwrap();
    assert_eq!(revisions, (2, 16));
    let before = version(&tx);
    stage_search_relational_base_schema(&mut tx).unwrap();
    assert_eq!(version(&tx), before);
    tx.rollback().unwrap();
    assert!(!exists(&db, "search_profiles"));
    assert!(exists(&db, "search_index_state"));
}

#[test]
fn malformed_last_table_rolls_back_prior_tables_and_retains_caller_transaction() {
    let mut db = Connection::open_in_memory().unwrap();
    db.execute_batch(&ATTACHMENT_REVISION.replace(
        "revision INTEGER NOT NULL DEFAULT 0",
        "revision INTEGER NOT NULL DEFAULT 1",
    ))
    .unwrap();
    let mut tx = db.transaction().unwrap();
    tx.execute_batch("CREATE TABLE fixture_caller(v INTEGER)")
        .unwrap();
    let before = schema(&tx);
    assert!(matches!(
        stage_search_relational_base_schema(&mut tx),
        Err(SearchRelationalBaseError::IncompatibleTable(
            "attachment_search_revision"
        ))
    ));
    assert_eq!(schema(&tx), before);
    assert!(!tx.is_autocommit());
    tx.commit().unwrap();
    assert!(exists(&db, "fixture_caller"));
    assert!(!exists(&db, "search_profiles"));
}

#[test]
fn wrong_owner_key_or_profile_default_or_state_nullability_refused() {
    for ddl in [
        PROFILES.replace(
            "PRIMARY KEY(user_id,conversation_id)",
            "PRIMARY KEY(conversation_id)",
        ),
        PROFILES.replace("username TEXT NOT NULL DEFAULT ''", "username TEXT"),
        INDEX_STATE.replace("key TEXT PRIMARY KEY", "key TEXT NOT NULL PRIMARY KEY"),
    ] {
        let mut db = Connection::open_in_memory().unwrap();
        db.execute_batch(&ddl).unwrap();
        let mut tx = db.transaction().unwrap();
        let before = schema(&tx);
        assert!(stage_search_relational_base_schema(&mut tx).is_err());
        assert_eq!(schema(&tx), before);
    }
}

#[test]
fn attached_schema_refused_before_any_creation() {
    let mut db = Connection::open_in_memory().unwrap();
    db.execute_batch("ATTACH DATABASE ':memory:' AS fictional_extra")
        .unwrap();
    let mut tx = db.transaction().unwrap();
    assert!(matches!(
        stage_search_relational_base_schema(&mut tx),
        Err(SearchRelationalBaseError::NotIsolatedTransaction)
    ));
    assert!(!exists(&tx, "search_profiles"));
}
