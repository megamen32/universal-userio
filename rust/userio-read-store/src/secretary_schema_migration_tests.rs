use super::*;

const PRE_RETRY: &str = r#"
CREATE TABLE conversation_secretary_jobs (
 user_id TEXT NOT NULL,job_id TEXT NOT NULL,conversation_id TEXT NOT NULL,
 event_seq INTEGER NOT NULL,triage_request_id TEXT NOT NULL,actor TEXT NOT NULL,
 status TEXT NOT NULL,worker_id TEXT,session_id TEXT,session_url TEXT,
 result_text TEXT,last_error TEXT,created_at REAL NOT NULL,updated_at REAL NOT NULL,
 PRIMARY KEY(user_id,job_id),UNIQUE(user_id,conversation_id,event_seq)
)"#;
const INTERMEDIATE_DDL: &str = r#"
CREATE TABLE conversation_secretary_jobs (
 user_id TEXT NOT NULL,job_id TEXT NOT NULL,conversation_id TEXT NOT NULL,
 event_seq INTEGER NOT NULL,triage_request_id TEXT NOT NULL,actor TEXT NOT NULL,
 source TEXT NOT NULL,account_ref TEXT NOT NULL,peer_id TEXT NOT NULL,
 attempt INTEGER NOT NULL,status TEXT NOT NULL,worker_id TEXT,session_id TEXT,
 session_url TEXT,result_text TEXT,last_error TEXT,created_at REAL NOT NULL,
 updated_at REAL NOT NULL,PRIMARY KEY(user_id,job_id),
 UNIQUE(user_id,conversation_id,event_seq,attempt)
)"#;

fn fixture(ddl: &str) -> Connection {
    let connection = Connection::open_in_memory().unwrap();
    connection
        .execute_batch(
            "CREATE TABLE workspace_events (
           seq INTEGER PRIMARY KEY AUTOINCREMENT,user_id TEXT NOT NULL,
           source TEXT NOT NULL,message_id TEXT NOT NULL,conversation_id TEXT NOT NULL,
           eligible INTEGER NOT NULL DEFAULT 0,reconciled INTEGER NOT NULL DEFAULT 0,
           UNIQUE(user_id,source,message_id));
         INSERT INTO workspace_events(seq,user_id,source,message_id,conversation_id)
           VALUES(1,'fixture-owner','fixture-source','fixture-event','fixture-chat'),
                 (2,'fixture-other-owner','fixture-source','fixture-foreign','fixture-chat');",
        )
        .unwrap();
    connection.execute(ddl, []).unwrap();
    connection
}

fn schema_version(connection: &Connection) -> i64 {
    connection
        .query_row("PRAGMA schema_version", [], |row| row.get(0))
        .unwrap()
}

fn sqlite_schema(connection: &Connection) -> Vec<(String, String, String, Option<String>)> {
    let mut statement = connection
        .prepare("SELECT type,name,tbl_name,sql FROM main.sqlite_schema ORDER BY type,name")
        .unwrap();
    let rows = statement
        .query_map([], |row| {
            Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?))
        })
        .unwrap();
    rows.collect::<Result<_, _>>().unwrap()
}

fn has_legacy_table(connection: &Connection) -> bool {
    connection.query_row(
        "SELECT EXISTS(SELECT 1 FROM main.sqlite_schema WHERE name='legacy_conversation_secretary_jobs')",
        [], |row| row.get(0),
    ).unwrap()
}

fn assert_current(connection: &Connection) {
    let (shape, indexes) = inspect(connection).unwrap();
    assert_eq!(shape, Shape::Current);
    assert!(indexes.status && indexes.root && indexes.attempts && indexes.parent);
    assert!(!indexes.old_event && !has_legacy_table(connection));
}

#[test]
fn pre_retry_preserves_fields_same_owner_fallback_and_reopen_no_ddl() {
    let mut connection = fixture(PRE_RETRY);
    connection
        .execute_batch(
            "INSERT INTO conversation_secretary_jobs
         (user_id,job_id,conversation_id,event_seq,triage_request_id,actor,status,
          worker_id,session_id,session_url,result_text,last_error,created_at,updated_at)
         VALUES('fixture-owner','fixture-first','fixture-chat',1,'fixture-request',
          'fixture-actor','failed','fixture-worker','fixture-session','fixture-url',
          'fixture-result','fixture-error',10.5,11.5),
         ('fixture-owner','fixture-no-owner-event','fixture-chat',2,'fixture-request-two',
          'fixture-actor','accepted',NULL,NULL,NULL,NULL,NULL,12,12);",
        )
        .unwrap();

    assert_eq!(
        migrate_secretary_schema(&mut connection).unwrap(),
        SecretaryMigrationOutcome::Rebuilt
    );
    assert_current(&connection);
    let first = connection
        .query_row(
            "SELECT source,account_ref,peer_id,message_id,parent_job_id,attempt,status,
         worker_id,session_id,session_url,result_text,last_error,created_at,updated_at,
         triage_request_id,actor FROM conversation_secretary_jobs WHERE job_id='fixture-first'",
            [],
            |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, String>(2)?,
                    row.get::<_, String>(3)?,
                    row.get::<_, Option<String>>(4)?,
                    row.get::<_, i64>(5)?,
                    row.get::<_, String>(6)?,
                    row.get::<_, String>(7)?,
                    row.get::<_, String>(8)?,
                    row.get::<_, String>(9)?,
                    row.get::<_, String>(10)?,
                    row.get::<_, String>(11)?,
                    row.get::<_, f64>(12)?,
                    row.get::<_, f64>(13)?,
                    row.get::<_, String>(14)?,
                    row.get::<_, String>(15)?,
                ))
            },
        )
        .unwrap();
    assert_eq!(
        (
            first.0.as_str(),
            first.1.as_str(),
            first.2.as_str(),
            first.3.as_str(),
            first.4.as_deref(),
            first.5
        ),
        ("", "", "", "fixture-event", None, 1)
    );
    assert_eq!(
        (
            first.6.as_str(),
            first.7.as_str(),
            first.8.as_str(),
            first.9.as_str(),
            first.10.as_str(),
            first.11.as_str()
        ),
        (
            "failed",
            "fixture-worker",
            "fixture-session",
            "fixture-url",
            "fixture-result",
            "fixture-error"
        )
    );
    assert_eq!(
        (first.12, first.13, first.14.as_str(), first.15.as_str()),
        (10.5, 11.5, "fixture-request", "fixture-actor")
    );
    let fallback: String = connection.query_row(
        "SELECT message_id FROM conversation_secretary_jobs WHERE job_id='fixture-no-owner-event'",
        [], |row| row.get(0),
    ).unwrap();
    assert!(fallback.is_empty());
    let schema = sqlite_schema(&connection);
    let version = schema_version(&connection);
    assert_eq!(
        migrate_secretary_schema(&mut connection).unwrap(),
        SecretaryMigrationOutcome::Unchanged
    );
    assert_eq!(schema_version(&connection), version);
    assert_eq!(sqlite_schema(&connection), schema);
}

fn insert_intermediate(connection: &Connection, user: &str, id: &str, attempt: i64) {
    connection.execute(
        "INSERT INTO conversation_secretary_jobs
         (user_id,job_id,conversation_id,event_seq,triage_request_id,actor,
          source,account_ref,peer_id,attempt,status,worker_id,last_error,created_at,updated_at)
         VALUES(?1,?2,'fixture-chat',1,'fixture-request','fixture-actor',
           'fixture-source','fixture-account','fixture-peer',?3,'failed','fixture-worker','fixture-error',?3,?3)",
        rusqlite::params![user,id,attempt],
    ).unwrap();
}

#[test]
fn intermediate_history_reconstructs_only_previous_same_owner_attempt() {
    let mut connection = fixture(INTERMEDIATE_DDL);
    insert_intermediate(&connection, "fixture-owner", "fixture-root", 1);
    insert_intermediate(&connection, "fixture-owner", "fixture-child", 2);
    insert_intermediate(&connection, "fixture-other-owner", "fixture-other-root", 1);
    insert_intermediate(&connection, "fixture-other-owner", "fixture-other-child", 2);

    assert_eq!(
        migrate_secretary_schema(&mut connection).unwrap(),
        SecretaryMigrationOutcome::Rebuilt
    );
    assert_current(&connection);
    let rows = {
        let mut statement = connection
            .prepare(
                "SELECT user_id,job_id,parent_job_id,attempt,message_id,account_ref,last_error
             FROM conversation_secretary_jobs ORDER BY user_id,attempt",
            )
            .unwrap();
        let rows = statement
            .query_map([], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, Option<String>>(2)?,
                    row.get::<_, i64>(3)?,
                    row.get::<_, String>(4)?,
                    row.get::<_, String>(5)?,
                    row.get::<_, String>(6)?,
                ))
            })
            .unwrap();
        rows.collect::<Result<Vec<_>, _>>().unwrap()
    };
    assert_eq!(rows.len(), 4);
    for (_, id, parent, attempt, message, account, error) in rows {
        let (expected, expected_message) = match id.as_str() {
            "fixture-root" => (None, "fixture-event"),
            "fixture-child" => (Some("fixture-root"), "fixture-event"),
            "fixture-other-root" => (None, ""),
            "fixture-other-child" => (Some("fixture-other-root"), ""),
            _ => panic!("unexpected fictional row"),
        };
        assert_eq!(parent.as_deref(), expected);
        assert_eq!(attempt, if expected.is_some() { 2 } else { 1 });
        assert_eq!(message, expected_message);
        assert_eq!(account, "fixture-account");
        assert_eq!(error, "fixture-error");
    }
    // Existing retry-chain uniqueness is retained: no second child of the
    // same parent and no duplicate attempt are admitted by the migrated DDL.
    let duplicate = connection.execute(
        "INSERT INTO conversation_secretary_jobs(user_id,job_id,conversation_id,event_seq,
           triage_request_id,actor,source,account_ref,peer_id,message_id,parent_job_id,attempt,
           status,created_at,updated_at)
         VALUES('fixture-owner','fixture-fork','fixture-chat',1,'fixture-request','fixture-actor',
           'fixture-source','fixture-account','fixture-peer','fixture-event','fixture-root',3,'failed',3,3)",
        [],
    );
    assert!(duplicate.is_err());
}

#[test]
fn current_schema_only_ensures_missing_indexes_then_leaves_version_unchanged() {
    let mut connection = fixture(CREATE_TABLE);
    connection.execute(CREATE_STATUS, []).unwrap();
    let before = schema_version(&connection);
    assert_eq!(
        migrate_secretary_schema(&mut connection).unwrap(),
        SecretaryMigrationOutcome::IndexesEnsured
    );
    assert!(schema_version(&connection) > before);
    assert_current(&connection);
    let after = schema_version(&connection);
    assert_eq!(
        migrate_secretary_schema(&mut connection).unwrap(),
        SecretaryMigrationOutcome::Unchanged
    );
    assert_eq!(schema_version(&connection), after);
}

#[test]
fn current_columns_with_legacy_event_uniqueness_rebuild_preserves_existing_message() {
    let mut connection = fixture(CREATE_TABLE);
    connection
        .execute(
            "CREATE UNIQUE INDEX old_event_unique_fixture
         ON conversation_secretary_jobs(user_id,conversation_id,event_seq)",
            [],
        )
        .unwrap();
    connection.execute(
        "INSERT INTO conversation_secretary_jobs(user_id,job_id,conversation_id,event_seq,
           triage_request_id,actor,source,account_ref,peer_id,message_id,attempt,status,created_at,updated_at)
         VALUES('fixture-owner','fixture-root','fixture-chat',1,'fixture-request','fixture-actor',
           'fixture-source','fixture-account','fixture-peer','fixture-original-message',1,'failed',1,1)", [],
    ).unwrap();
    assert_eq!(
        migrate_secretary_schema(&mut connection).unwrap(),
        SecretaryMigrationOutcome::Rebuilt
    );
    assert_current(&connection);
    let message: String = connection
        .query_row(
            "SELECT message_id FROM conversation_secretary_jobs WHERE job_id='fixture-root'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(message, "fixture-original-message");
}

#[test]
fn late_root_constraint_failure_rolls_back_copy_ddl_and_indexes() {
    let mut connection = fixture(INTERMEDIATE_DDL);
    connection.execute(CREATE_STATUS, []).unwrap();
    insert_intermediate(&connection, "fixture-owner", "fixture-root", 1);
    // Missing attempt 2 would yield a second root during the legacy copy.
    // The final unique root index fails AFTER the old table has been copied
    // and dropped. Roll back the complete transaction, not just the index.
    insert_intermediate(&connection, "fixture-owner", "fixture-gap", 3);
    let schema = sqlite_schema(&connection);
    let version = schema_version(&connection);
    assert!(matches!(
        migrate_secretary_schema(&mut connection),
        Err(SecretaryMigrationError::Storage(_))
    ));
    assert_eq!(sqlite_schema(&connection), schema);
    assert_eq!(schema_version(&connection), version);
    assert!(!has_legacy_table(&connection));
    let jobs: i64 = connection
        .query_row(
            "SELECT COUNT(*) FROM conversation_secretary_jobs",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(jobs, 2);
    let gap: i64 = connection
        .query_row(
            "SELECT attempt FROM conversation_secretary_jobs WHERE job_id='fixture-gap'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(gap, 3);
}

#[test]
fn unknown_column_or_partial_root_predicate_is_not_destructively_reinterpreted() {
    let mut unknown = fixture(PRE_RETRY);
    unknown
        .execute(
            "ALTER TABLE conversation_secretary_jobs ADD COLUMN unexpected TEXT",
            [],
        )
        .unwrap();
    let before = sqlite_schema(&unknown);
    assert!(matches!(
        migrate_secretary_schema(&mut unknown),
        Err(SecretaryMigrationError::UnsupportedSchema)
    ));
    assert_eq!(sqlite_schema(&unknown), before);

    let mut malformed = fixture(CREATE_TABLE);
    malformed.execute(
        "CREATE UNIQUE INDEX conversation_secretary_jobs_root_idx
         ON conversation_secretary_jobs(user_id,conversation_id,event_seq) WHERE parent_job_id IS NOT NULL", [],
    ).unwrap();
    let before = sqlite_schema(&malformed);
    assert!(matches!(
        migrate_secretary_schema(&mut malformed),
        Err(SecretaryMigrationError::UnsupportedSchema)
    ));
    assert_eq!(sqlite_schema(&malformed), before);
}

#[test]
fn unknown_referencing_table_or_additional_constraint_cannot_be_dropped() {
    let mut referenced = fixture(PRE_RETRY);
    referenced
        .execute_batch(
            "CREATE TABLE fixture_reference(user_id TEXT,job_id TEXT,
         FOREIGN KEY(user_id,job_id) REFERENCES conversation_secretary_jobs(user_id,job_id)
         ON DELETE CASCADE);",
        )
        .unwrap();
    let before = sqlite_schema(&referenced);
    assert!(matches!(
        migrate_secretary_schema(&mut referenced),
        Err(SecretaryMigrationError::UnsupportedSchema)
    ));
    assert_eq!(sqlite_schema(&referenced), before);

    let with_check = PRE_RETRY.replace(
        "status TEXT NOT NULL",
        "status TEXT NOT NULL CHECK(status <> '')",
    );
    let mut extra = fixture(&with_check);
    let before = sqlite_schema(&extra);
    assert!(matches!(
        migrate_secretary_schema(&mut extra),
        Err(SecretaryMigrationError::UnsupportedSchema)
    ));
    assert_eq!(sqlite_schema(&extra), before);
}

#[test]
fn actual_pre_retry_after_data_schema_additions_preserves_empty_and_known_metadata() {
    let mut connection = fixture(PRE_RETRY);
    connection.execute_batch(
        "INSERT INTO conversation_secretary_jobs(user_id,job_id,conversation_id,event_seq,
           triage_request_id,actor,status,created_at,updated_at)
         VALUES('fixture-owner','fixture-root','fixture-chat',1,'fixture-request','fixture-actor','failed',1,2),
           ('fixture-owner','fixture-unmatched','fixture-chat',2,'fixture-request2','fixture-actor','accepted',1,2);
         ALTER TABLE conversation_secretary_jobs ADD COLUMN source TEXT NOT NULL DEFAULT '';
         ALTER TABLE conversation_secretary_jobs ADD COLUMN account_ref TEXT NOT NULL DEFAULT '';
         ALTER TABLE conversation_secretary_jobs ADD COLUMN peer_id TEXT NOT NULL DEFAULT '';
         ALTER TABLE conversation_secretary_jobs ADD COLUMN message_id TEXT NOT NULL DEFAULT '';
         UPDATE conversation_secretary_jobs SET source='fixture-source',account_ref='fixture-account',
           peer_id='fixture-peer' WHERE job_id='fixture-root';",
    ).unwrap();
    assert_eq!(
        inspect(&connection).unwrap().0,
        Shape::PreRetryAfterAdditive
    );
    let version = schema_version(&connection);
    let before = sqlite_schema(&connection);
    {
        let tx = connection
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .unwrap();
        assert_eq!(
            stage_secretary_schema(&tx).unwrap(),
            SecretaryMigrationOutcome::Rebuilt
        );
        assert_current(&tx);
        // Caller can still roll back the completed private stage.
        tx.rollback().unwrap();
    }
    assert_eq!(sqlite_schema(&connection), before);
    assert_eq!(schema_version(&connection), version);
    assert_eq!(
        migrate_secretary_schema(&mut connection).unwrap(),
        SecretaryMigrationOutcome::Rebuilt
    );
    let root = connection.query_row(
        "SELECT source,account_ref,peer_id,message_id,attempt,parent_job_id FROM conversation_secretary_jobs WHERE job_id='fixture-root'",
        [], |r| Ok((r.get::<_,String>(0)?,r.get::<_,String>(1)?,r.get::<_,String>(2)?,
            r.get::<_,String>(3)?,r.get::<_,i64>(4)?,r.get::<_,Option<String>>(5)?)),
    ).unwrap();
    assert_eq!(
        (
            root.0.as_str(),
            root.1.as_str(),
            root.2.as_str(),
            root.3.as_str(),
            root.4,
            root.5.as_deref()
        ),
        (
            "fixture-source",
            "fixture-account",
            "fixture-peer",
            "fixture-event",
            1,
            None
        )
    );
    let unmatched = connection.query_row(
        "SELECT source,account_ref,peer_id,message_id FROM conversation_secretary_jobs WHERE job_id='fixture-unmatched'",
        [], |r| Ok((r.get::<_,String>(0)?,r.get::<_,String>(1)?,r.get::<_,String>(2)?,r.get::<_,String>(3)?)),
    ).unwrap();
    assert_eq!(
        (
            unmatched.0.as_str(),
            unmatched.1.as_str(),
            unmatched.2.as_str(),
            unmatched.3.as_str()
        ),
        ("", "", "", "")
    );
    let version = schema_version(&connection);
    assert_eq!(
        migrate_secretary_schema(&mut connection).unwrap(),
        SecretaryMigrationOutcome::Unchanged
    );
    assert_eq!(schema_version(&connection), version);
}

#[test]
fn actual_intermediate_after_data_schema_message_addition_preserves_retry_and_message() {
    let mut connection = fixture(INTERMEDIATE_DDL);
    insert_intermediate(&connection, "fixture-owner", "fixture-root", 1);
    insert_intermediate(&connection, "fixture-owner", "fixture-child", 2);
    connection.execute("ALTER TABLE conversation_secretary_jobs ADD COLUMN message_id TEXT NOT NULL DEFAULT ''", []).unwrap();
    connection.execute("UPDATE conversation_secretary_jobs SET message_id='fixture-exact' WHERE job_id='fixture-child'", []).unwrap();
    assert_eq!(
        inspect(&connection).unwrap().0,
        Shape::IntermediateAfterAdditive
    );
    assert_eq!(
        migrate_secretary_schema(&mut connection).unwrap(),
        SecretaryMigrationOutcome::Rebuilt
    );
    let child = connection.query_row(
        "SELECT parent_job_id,attempt,message_id,account_ref FROM conversation_secretary_jobs WHERE job_id='fixture-child'",
        [], |r| Ok((r.get::<_,String>(0)?,r.get::<_,i64>(1)?,r.get::<_,String>(2)?,r.get::<_,String>(3)?)),
    ).unwrap();
    assert_eq!(
        (
            child.0.as_str(),
            child.1,
            child.2.as_str(),
            child.3.as_str()
        ),
        ("fixture-root", 2, "fixture-exact", "fixture-account")
    );
    let root: String = connection
        .query_row(
            "SELECT message_id FROM conversation_secretary_jobs WHERE job_id='fixture-root'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(root, "fixture-event");
    assert_current(&connection);
}

#[test]
fn failed_additive_stage_is_rolled_back_by_owning_transaction() {
    let mut connection = fixture(INTERMEDIATE_DDL);
    insert_intermediate(&connection, "fixture-owner", "fixture-root", 1);
    insert_intermediate(&connection, "fixture-owner", "fixture-gap", 3);
    connection.execute("ALTER TABLE conversation_secretary_jobs ADD COLUMN message_id TEXT NOT NULL DEFAULT ''", []).unwrap();
    let version = schema_version(&connection);
    let before = sqlite_schema(&connection);
    {
        let tx = connection
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .unwrap();
        assert!(matches!(
            stage_secretary_schema(&tx),
            Err(SecretaryMigrationError::Storage(_))
        ));
        // The stage never owns commit, including a late failure.
        tx.rollback().unwrap();
    }
    assert_eq!(sqlite_schema(&connection), before);
    assert_eq!(schema_version(&connection), version);
    assert_eq!(
        inspect(&connection).unwrap().0,
        Shape::IntermediateAfterAdditive
    );
}

#[test]
fn empty_internal_temp_after_ddl_is_isolated_but_user_temp_and_attachment_refuse() {
    let mut connection = fixture(PRE_RETRY);
    // Exact SQLite effect of a previous ALTER TABLE: reserved TEMP exists
    // even though no caller has created any temporary objects.
    connection.execute_batch("CREATE TABLE fixture_rename(x); ALTER TABLE fixture_rename RENAME TO fixture_renamed; DROP TABLE fixture_renamed;").unwrap();
    let temp: bool = connection
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM pragma_database_list WHERE name='temp')",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert!(temp);
    assert_eq!(
        migrate_secretary_schema(&mut connection).unwrap(),
        SecretaryMigrationOutcome::Rebuilt
    );
    let before = sqlite_schema(&connection);
    let version = schema_version(&connection);
    assert_eq!(
        migrate_secretary_schema(&mut connection).unwrap(),
        SecretaryMigrationOutcome::Unchanged
    );
    assert_eq!(sqlite_schema(&connection), before);
    assert_eq!(schema_version(&connection), version);
    connection
        .execute_batch("CREATE TEMP TABLE fixture_temp(x);")
        .unwrap();
    assert!(matches!(
        migrate_secretary_schema(&mut connection),
        Err(SecretaryMigrationError::NotIsolatedTransaction)
    ));
    assert_eq!(sqlite_schema(&connection), before);
    connection
        .execute_batch(
            "DROP TABLE temp.fixture_temp; ATTACH DATABASE ':memory:' AS fixture_attached;",
        )
        .unwrap();
    assert!(matches!(
        migrate_secretary_schema(&mut connection),
        Err(SecretaryMigrationError::NotIsolatedTransaction)
    ));
    assert_eq!(sqlite_schema(&connection), before);
    connection
        .execute_batch("DETACH DATABASE fixture_attached;")
        .unwrap();
    assert_eq!(
        migrate_secretary_schema(&mut connection).unwrap(),
        SecretaryMigrationOutcome::Unchanged
    );
}
