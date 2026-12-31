use super::super::workspace_queued_at_migration::stage_workspace_queued_at_metadata;
use super::*;
use rusqlite::Connection;

fn fixture() -> Connection {
    let c = Connection::open_in_memory().unwrap();
    c.execute_batch(
        "PRAGMA user_version=7;
         CREATE TABLE settings(key TEXT PRIMARY KEY,value TEXT NOT NULL);
         CREATE TABLE conversations(user_id TEXT,id TEXT,conversation_kind TEXT,PRIMARY KEY(user_id,id));
         CREATE TABLE messages(user_id TEXT,source TEXT,message_id TEXT,conversation_id TEXT,direction TEXT,received_at REAL,PRIMARY KEY(user_id,source,message_id));
         CREATE TABLE workspace_exclusions(user_id TEXT,conversation_id TEXT,PRIMARY KEY(user_id,conversation_id));
         CREATE TABLE workspace_chat_rules(user_id TEXT,conversation_id TEXT,action TEXT,PRIMARY KEY(user_id,conversation_id));
         CREATE TABLE workspace_policy_defaults(user_id TEXT,conversation_kind TEXT,enabled INTEGER,PRIMARY KEY(user_id,conversation_kind));
         CREATE TABLE workspace_events(seq INTEGER PRIMARY KEY AUTOINCREMENT,user_id TEXT NOT NULL,source TEXT NOT NULL,message_id TEXT NOT NULL,conversation_id TEXT NOT NULL,eligible INTEGER NOT NULL DEFAULT 0,reconciled INTEGER NOT NULL DEFAULT 0,UNIQUE(user_id,source,message_id));
         CREATE INDEX workspace_events_user_seq_idx ON workspace_events(user_id,seq);
         INSERT INTO conversations VALUES('a','direct','direct'),('a','group','group'),('a','allow','group'),('a','exclude','direct'),('b','direct','direct');
         INSERT INTO workspace_chat_rules VALUES('a','allow','allow'),('a','exclude','allow'),('b','direct','ignore');
         INSERT INTO workspace_exclusions VALUES('a','exclude');
         INSERT INTO messages VALUES('a','fixture','direct-1','direct','incoming',1),('a','fixture','group-1','group','incoming',2),
           ('a','fixture','allow-1','allow','incoming',3),('a','fixture','exclude-1','exclude','incoming',4),
           ('b','fixture','direct-1','direct','incoming',5),('a','fixture','outgoing','direct','outgoing',6);
         INSERT INTO workspace_events(user_id,source,message_id,conversation_id,eligible,reconciled)
           VALUES('a','fixture','direct-1','direct',0,1);"
    ).unwrap();
    c
}
fn count(c: &Connection) -> i64 {
    c.query_row("SELECT COUNT(*) FROM workspace_events", [], |r| r.get(0))
        .unwrap()
}
fn marker(c: &Connection) -> bool {
    c.query_row(
        "SELECT EXISTS(SELECT 1 FROM settings WHERE key='workspace_events_backfilled_v1')",
        [],
        |r| r.get(0),
    )
    .unwrap()
}

#[test]
fn actual_ordered_rows_marker_and_global_time_rollback_on_historical_policy_marker() {
    let mut c = fixture();
    c.execute(
        "INSERT INTO settings VALUES('workspace_conversation_kind_backfilled_v1','1')",
        [],
    )
    .unwrap();
    let mut tx = c.transaction().unwrap();
    let outcome = stage_isolated_workspace_event_backfill(&tx).unwrap();
    assert_eq!(outcome, WorkspaceEventBackfillOutcome::Backfilled(4));
    assert!(marker(&tx));
    let observed: Vec<(String, String, i64, i64)> = {
        let mut q = tx
            .prepare(
                "SELECT user_id,message_id,eligible,reconciled FROM workspace_events ORDER BY seq",
            )
            .unwrap();
        let m = q
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))
            .unwrap();
        m.collect::<Result<_, _>>().unwrap()
    };
    assert_eq!(
        observed,
        [
            ("a", "direct-1", 0, 1),
            ("a", "group-1", 0, 0),
            ("a", "allow-1", 1, 0),
            ("a", "exclude-1", 0, 0),
            ("b", "direct-1", 0, 0)
        ]
        .map(|(a, b, c, d)| (a.to_owned(), b.to_owned(), c, d))
        .to_vec()
    );
    let metadata = stage_workspace_queued_at_metadata(&mut tx).unwrap();
    assert!(metadata.added());
    assert_eq!(
        stage_isolated_workspace_queue_time(&tx, &metadata, outcome, Some(12.5)).unwrap(),
        WorkspaceQueueTimeOutcome::Assigned(5)
    );
    assert_eq!(
        tx.query_row(
            "SELECT COUNT(*) FROM workspace_events WHERE queued_at=12.5",
            [],
            |r| r.get::<_, i64>(0)
        )
        .unwrap(),
        5
    );
    assert_eq!(
        stage_isolated_workspace_event_backfill(&tx).unwrap(),
        WorkspaceEventBackfillOutcome::ExistingMarker
    );
    tx.rollback().unwrap();
    assert_eq!(count(&c), 1);
    assert!(!marker(&c));
    assert_eq!(
        c.query_row("PRAGMA user_version", [], |r| r.get::<_, i64>(0))
            .unwrap(),
        7
    );
    assert!(!c.query_row("SELECT EXISTS(SELECT 1 FROM pragma_table_info('workspace_events') WHERE name='queued_at')",[],|r|r.get::<_,bool>(0)).unwrap());
}

#[test]
fn missing_policy_marker_defers_no_event_or_queue_write() {
    let mut c = fixture();
    let mut tx = c.transaction().unwrap();
    let outcome = stage_isolated_workspace_event_backfill(&tx).unwrap();
    assert_eq!(outcome, WorkspaceEventBackfillOutcome::DeferredByPolicy);
    assert!(!marker(&tx));
    assert_eq!(count(&tx), 1);
    let metadata = stage_workspace_queued_at_metadata(&mut tx).unwrap();
    assert_eq!(
        stage_isolated_workspace_queue_time(&tx, &metadata, outcome, None).unwrap(),
        WorkspaceQueueTimeOutcome::Deferred
    );
    assert_eq!(
        tx.query_row("SELECT queued_at FROM workspace_events", [], |r| r
            .get::<_, f64>(0))
            .unwrap(),
        0.0
    );
    tx.rollback().unwrap();
}

#[test]
fn ignored_event_or_replaced_marker_refuses_and_rolls_back() {
    let mut c = fixture();
    c.execute_batch("INSERT INTO settings VALUES('workspace_conversation_kind_backfilled_v1','1');
      CREATE TRIGGER suppress BEFORE INSERT ON workspace_events WHEN NEW.message_id='group-1' BEGIN SELECT RAISE(IGNORE); END;").unwrap();
    let tx = c.transaction().unwrap();
    assert!(matches!(
        stage_isolated_workspace_event_backfill(&tx),
        Err(WorkspaceBackfillEffectError::Changed)
    ));
    tx.rollback().unwrap();
    assert_eq!(count(&c), 1);
    assert!(!marker(&c));
    c.execute_batch("DROP TRIGGER suppress; CREATE TRIGGER marker_replace AFTER INSERT ON settings WHEN NEW.key='workspace_events_backfilled_v1' BEGIN UPDATE settings SET value='wrong' WHERE key=NEW.key; END;").unwrap();
    let tx = c.transaction().unwrap();
    assert!(matches!(
        stage_isolated_workspace_event_backfill(&tx),
        Err(WorkspaceBackfillEffectError::Changed)
    ));
    tx.rollback().unwrap();
    assert_eq!(count(&c), 1);
    assert!(!marker(&c));
}
