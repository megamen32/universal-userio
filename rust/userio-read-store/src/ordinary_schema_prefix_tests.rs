use super::*;
use rusqlite::{Connection, TransactionBehavior};

fn fixture() -> Connection {
    let connection = Connection::open_in_memory().unwrap();
    // Exactly the known preceding shapes, not a proof of _data_schema.
    connection.execute_batch(
        "CREATE TABLE message_attachments(
           user_id TEXT NOT NULL,source TEXT NOT NULL,message_id TEXT NOT NULL,
           idx INTEGER NOT NULL,PRIMARY KEY(user_id,source,message_id,idx));
         CREATE TABLE visitor_sessions(visitor_hash BLOB PRIMARY KEY,user_id TEXT UNIQUE NOT NULL);
         CREATE INDEX message_attachments_msg_idx ON message_attachments(user_id,source,message_id);
         CREATE INDEX visitor_sessions_user_idx ON visitor_sessions(user_id);
         CREATE TABLE contact_names(user_id TEXT NOT NULL,source TEXT NOT NULL,sender TEXT NOT NULL,
           name TEXT NOT NULL,updated_at REAL NOT NULL,PRIMARY KEY(user_id,source,sender));
         CREATE TABLE workspace_events(seq INTEGER PRIMARY KEY AUTOINCREMENT,user_id TEXT NOT NULL,message_id TEXT NOT NULL);
         CREATE TABLE conversation_secretary_jobs (
           user_id TEXT NOT NULL,job_id TEXT NOT NULL,conversation_id TEXT NOT NULL,
           event_seq INTEGER NOT NULL,triage_request_id TEXT NOT NULL,actor TEXT NOT NULL,
           status TEXT NOT NULL,worker_id TEXT,session_id TEXT,session_url TEXT,
           result_text TEXT,last_error TEXT,created_at REAL NOT NULL,updated_at REAL NOT NULL,
           PRIMARY KEY(user_id,job_id),UNIQUE(user_id,conversation_id,event_seq));
         ALTER TABLE conversation_secretary_jobs ADD COLUMN source TEXT NOT NULL DEFAULT '';
         ALTER TABLE conversation_secretary_jobs ADD COLUMN account_ref TEXT NOT NULL DEFAULT '';
         ALTER TABLE conversation_secretary_jobs ADD COLUMN peer_id TEXT NOT NULL DEFAULT '';
         ALTER TABLE conversation_secretary_jobs ADD COLUMN message_id TEXT NOT NULL DEFAULT '';
         INSERT INTO contact_names VALUES('fixture-owner','fixture-source','fixture-contact','fictional-label',1);
         INSERT INTO workspace_events(seq,user_id,message_id) VALUES(1,'fixture-owner','fixture-event');
         INSERT INTO conversation_secretary_jobs(user_id,job_id,conversation_id,event_seq,
           triage_request_id,actor,status,created_at,updated_at)
           VALUES('fixture-owner','fixture-job','fixture-chat',1,'fixture-request','fixture-actor','failed',1,2);
         INSERT INTO message_attachments VALUES('fixture-owner','fixture-source','fixture-event',0);
         INSERT INTO visitor_sessions VALUES(X'00','fixture-owner');"
    ).unwrap();
    connection
}

#[derive(Debug, PartialEq, Eq)]
struct Snapshot {
    schema: Vec<(String, String, String, Option<String>)>,
    version: i64,
    marker: i64,
    contact: String,
    jobs: i64,
    attachments: i64,
    visitors: i64,
}

fn snapshot(connection: &Connection) -> Snapshot {
    let schema = {
        let mut statement = connection
            .prepare("SELECT type,name,tbl_name,sql FROM main.sqlite_schema ORDER BY type,name")
            .unwrap();
        let rows = statement
            .query_map([], |row| {
                Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?))
            })
            .unwrap();
        rows.collect::<Result<_, _>>().unwrap()
    };
    let count = |sql| {
        connection
            .query_row(sql, [], |row| row.get::<_, i64>(0))
            .unwrap()
    };
    Snapshot {
        schema,
        version: count("PRAGMA main.schema_version"),
        marker: count("PRAGMA main.user_version"),
        contact: connection
            .query_row(
                "SELECT name FROM contact_names WHERE user_id='fixture-owner'",
                [],
                |row| row.get(0),
            )
            .unwrap(),
        jobs: count("SELECT COUNT(*) FROM conversation_secretary_jobs"),
        attachments: count("SELECT COUNT(*) FROM message_attachments"),
        visitors: count("SELECT COUNT(*) FROM visitor_sessions"),
    }
}

#[test]
fn normal_prefix_observes_three_stages_but_rolls_back_without_marker_or_completion() {
    let mut connection = fixture();
    let before = snapshot(&connection);
    let tx = connection
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .unwrap();
    let result = observe_ordinary_prefix(tx).unwrap();
    assert_eq!(
        result.blocker,
        OrdinaryPrefixBlocker::BaseAndWorkspacePolicyProofMissing
    );
    assert_eq!(
        result.index,
        IndexCleanupStage::PendingSchemaMarker {
            observed_version: 0,
            target_version: 1
        }
    );
    assert_eq!(result.contacts, ContactNamesMigration::AddedSyncedDefault);
    assert_eq!(result.secretary, SecretaryMigrationOutcome::Rebuilt);
    assert_eq!(result.unchanged_marker, 0);
    assert_eq!(snapshot(&connection), before);
}

#[test]
fn index_failure_precedes_later_phases_and_preserves_everything() {
    let mut connection = fixture();
    connection
        .execute_batch(
            "DROP INDEX visitor_sessions_user_idx;
         CREATE UNIQUE INDEX visitor_sessions_user_idx ON visitor_sessions(user_id);",
        )
        .unwrap();
    // The later contact phase would independently refuse this unknown extra
    // column. The observed failure must still be the first legacy phase.
    connection
        .execute("ALTER TABLE contact_names ADD COLUMN unexpected TEXT", [])
        .unwrap();
    let before = snapshot(&connection);
    let tx = connection
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .unwrap();
    assert!(matches!(
        observe_ordinary_prefix(tx),
        Err(OrdinaryPrefixError::Index(_))
    ));
    assert_eq!(snapshot(&connection), before);
}

#[test]
fn contact_failure_after_index_cleanup_rolls_back_the_dropped_indexes() {
    let mut connection = fixture();
    connection
        .execute("ALTER TABLE contact_names ADD COLUMN unexpected TEXT", [])
        .unwrap();
    let before = snapshot(&connection);
    let tx = connection
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .unwrap();
    assert!(matches!(
        observe_ordinary_prefix(tx),
        Err(OrdinaryPrefixError::Contacts(_))
    ));
    assert_eq!(snapshot(&connection), before);
}

#[test]
fn late_secretary_constraint_failure_rolls_back_every_prior_stage_and_copy() {
    let mut connection = fixture();
    connection
        .execute_batch(
            "DROP TABLE conversation_secretary_jobs;
         CREATE TABLE conversation_secretary_jobs (
           user_id TEXT NOT NULL,job_id TEXT NOT NULL,conversation_id TEXT NOT NULL,
           event_seq INTEGER NOT NULL,triage_request_id TEXT NOT NULL,actor TEXT NOT NULL,
           source TEXT NOT NULL,account_ref TEXT NOT NULL,peer_id TEXT NOT NULL,
           attempt INTEGER NOT NULL,status TEXT NOT NULL,worker_id TEXT,session_id TEXT,
           session_url TEXT,result_text TEXT,last_error TEXT,created_at REAL NOT NULL,
           updated_at REAL NOT NULL,PRIMARY KEY(user_id,job_id),
           UNIQUE(user_id,conversation_id,event_seq,attempt));
         ALTER TABLE conversation_secretary_jobs ADD COLUMN message_id TEXT NOT NULL DEFAULT '';
         INSERT INTO conversation_secretary_jobs
         (user_id,job_id,conversation_id,event_seq,triage_request_id,actor,
          source,account_ref,peer_id,attempt,status,created_at,updated_at)
         VALUES('fixture-owner','fixture-root','fixture-chat',1,'fixture-request','fixture-actor',
           'fixture-source','fixture-account','fixture-peer',1,'failed',1,2),
           ('fixture-owner','fixture-gap','fixture-chat',1,'fixture-request','fixture-actor',
           'fixture-source','fixture-account','fixture-peer',3,'failed',1,2);",
        )
        .unwrap();
    // Gap 3 with no attempt 2 would yield a duplicate root in the final
    // unique index, after the old table has been copied and dropped.
    let before = snapshot(&connection);
    let tx = connection
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .unwrap();
    assert!(matches!(
        observe_ordinary_prefix(tx),
        Err(OrdinaryPrefixError::Secretary(
            SecretaryMigrationError::Storage(_)
        ))
    ));
    assert_eq!(snapshot(&connection), before);
}

#[test]
fn attached_fixture_is_not_eligible_for_even_the_first_index_stage() {
    let mut connection = fixture();
    connection
        .execute("ATTACH DATABASE ':memory:' AS fixture_attached", [])
        .unwrap();
    let before = snapshot(&connection);
    let tx = connection
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .unwrap();
    assert!(matches!(
        observe_ordinary_prefix(tx),
        Err(OrdinaryPrefixError::NotIsolatedTransaction)
    ));
    assert_eq!(snapshot(&connection), before);
}
