use super::*;

const MESSAGES: &str =
    "CREATE TABLE messages(user_id TEXT NOT NULL,source TEXT NOT NULL,message_id TEXT NOT NULL,
    conversation_id TEXT NOT NULL,sender TEXT NOT NULL,body TEXT NOT NULL,
    direction TEXT NOT NULL DEFAULT 'incoming',received_at REAL NOT NULL,seen_at REAL,
    sender_is_bot INTEGER NOT NULL DEFAULT 0,edited_at REAL,
    PRIMARY KEY(user_id,source,message_id));";

fn fixture() -> Connection {
    let db = Connection::open_in_memory().unwrap();
    db.execute_batch(MESSAGES).unwrap();
    db
}
fn has_poll(db: &Connection) -> bool {
    db.query_row(
        "SELECT EXISTS(SELECT 1 FROM main.sqlite_schema WHERE name='poll_observations_v1')",
        [],
        |r| r.get(0),
    )
    .unwrap()
}
fn version(db: &Connection) -> i64 {
    db.query_row("PRAGMA schema_version", [], |r| r.get(0))
        .unwrap()
}

#[test]
fn fresh_definition_matches_existing_reference_schema_and_is_idempotent() {
    // The existing fixture contains effects too. Compare only its explicitly
    // delimited DDL, never execute the fixture's upsert or read statements.
    let reference = include_str!("../tests/fixtures/poll_observations_v1.sql");
    let schema = reference
        .split_once("-- schema\n")
        .unwrap()
        .1
        .split_once("-- upsert\n")
        .unwrap()
        .0;
    assert_eq!(
        normalized(schema),
        normalized(CREATE).replace("ifnotexistsmain.", "ifnotexists")
    );
    let mut db = fixture();
    let mut tx = db.transaction().unwrap();
    stage_poll_observation_base_schema(&mut tx).unwrap();
    assert!(has_poll(&tx));
    assert_eq!(columns(&tx, "poll_observations_v1").unwrap().len(), 10);
    let count: i64 = tx
        .query_row("SELECT count(*) FROM poll_observations_v1", [], |r| {
            r.get(0)
        })
        .unwrap();
    assert_eq!(count, 0);
    let before = version(&tx);
    stage_poll_observation_base_schema(&mut tx).unwrap();
    assert_eq!(version(&tx), before);
    tx.rollback().unwrap();
    assert!(!has_poll(&db));
}

#[test]
fn existing_compatible_table_and_fictional_rows_are_unchanged() {
    let mut db = fixture();
    db.execute_batch(CREATE).unwrap();
    db.execute_batch("INSERT INTO messages(user_id,source,message_id,conversation_id,sender,body,received_at)
        VALUES('fictional-owner','fixture-channel','m','c','s','b',1);
        INSERT INTO poll_observations_v1 VALUES('fictional-owner','fixture-channel','m','c','a','p','pm',1,2,'{}')").unwrap();
    let mut tx = db.transaction().unwrap();
    let before = version(&tx);
    stage_poll_observation_base_schema(&mut tx).unwrap();
    assert_eq!(version(&tx), before);
    let row:(String,String,i64,i64)=tx.query_row("SELECT user_id,aggregate_json,CAST(message_at AS INTEGER),CAST(observed_at AS INTEGER) FROM poll_observations_v1",
        [],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?))).unwrap();
    assert_eq!(row, ("fictional-owner".into(), "{}".into(), 1, 2));
    tx.rollback().unwrap();
}

#[test]
fn missing_or_incompatible_parent_composite_key_refused() {
    for ddl in [
        String::new(),
        MESSAGES.replace(
            "PRIMARY KEY(user_id,source,message_id)",
            "PRIMARY KEY(source,message_id)",
        ),
        MESSAGES.replace(
            "source TEXT NOT NULL",
            "source TEXT COLLATE NOCASE NOT NULL",
        ),
    ] {
        let mut db = Connection::open_in_memory().unwrap();
        db.execute_batch(&ddl).unwrap();
        let mut tx = db.transaction().unwrap();
        assert!(matches!(
            stage_poll_observation_base_schema(&mut tx),
            Err(PollObservationBaseError::IncompatibleMessages)
        ));
        assert!(!has_poll(&tx));
    }
}

#[test]
fn malformed_existing_checks_fk_or_pk_are_not_rebuilt() {
    for ddl in [
        CREATE.replace("CHECK (json_valid(aggregate_json))", ""),
        CREATE.replace("ON DELETE CASCADE", "ON DELETE RESTRICT"),
        CREATE.replace("message_at > 0", "message_at >= 0"),
        CREATE.replace(
            "PRIMARY KEY (user_id, channel, message_id)",
            "PRIMARY KEY (channel,message_id)",
        ),
        CREATE.replace(
            "provider_message_id TEXT NOT NULL",
            "provider_message_id TEXT NOT NULL DEFAULT ''",
        ),
    ] {
        let mut db = fixture();
        db.execute_batch(&ddl).unwrap();
        let mut tx = db.transaction().unwrap();
        tx.execute_batch("CREATE TABLE fixture_caller(v INTEGER)")
            .unwrap();
        let before = version(&tx);
        assert!(matches!(
            stage_poll_observation_base_schema(&mut tx),
            Err(PollObservationBaseError::IncompatibleObservationTable)
        ));
        assert_eq!(version(&tx), before);
        assert!(!tx.is_autocommit());
        tx.commit().unwrap();
        assert!(has_poll(&db));
    }
}

#[test]
fn attached_schema_refused_before_any_creation() {
    let mut db = fixture();
    db.execute_batch("ATTACH DATABASE ':memory:' AS fictional_extra")
        .unwrap();
    let mut tx = db.transaction().unwrap();
    assert!(matches!(
        stage_poll_observation_base_schema(&mut tx),
        Err(PollObservationBaseError::NotIsolatedTransaction)
    ));
    assert!(!has_poll(&tx));
}
