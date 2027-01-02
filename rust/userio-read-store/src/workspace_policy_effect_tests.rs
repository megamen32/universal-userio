use super::super::stage_workspace_event_flags;
use super::*;
use rusqlite::Connection;

fn fixture() -> Connection {
    let c = Connection::open_in_memory().unwrap();
    c.execute_batch(
        "PRAGMA user_version=7;
         CREATE TABLE settings(key TEXT PRIMARY KEY,value TEXT NOT NULL);
         CREATE TABLE conversations(user_id TEXT,id TEXT,conversation_key TEXT,source TEXT,account_ref TEXT,peer_id TEXT,sender TEXT,conversation_kind TEXT,PRIMARY KEY(user_id,id),UNIQUE(user_id,conversation_key));
         CREATE TABLE messages(user_id TEXT,conversation_id TEXT,source TEXT,message_id TEXT,received_at REAL,PRIMARY KEY(user_id,source,message_id));
         CREATE TABLE workspace_events(seq INTEGER PRIMARY KEY AUTOINCREMENT,user_id TEXT NOT NULL,source TEXT NOT NULL,message_id TEXT NOT NULL,conversation_id TEXT NOT NULL,reconciled INTEGER NOT NULL DEFAULT 0,UNIQUE(user_id,source,message_id));
         CREATE TABLE workspace_exclusions(user_id TEXT,conversation_id TEXT,source TEXT,reason TEXT,created_at REAL,updated_at REAL,PRIMARY KEY(user_id,conversation_id));
         CREATE TABLE workspace_chat_rules(user_id TEXT,conversation_id TEXT,action TEXT,PRIMARY KEY(user_id,conversation_id));
         CREATE TABLE workspace_policy_defaults(user_id TEXT,conversation_kind TEXT,enabled INTEGER,PRIMARY KEY(user_id,conversation_kind));
         INSERT INTO conversations VALUES
           ('a','tg1','old7','telegram','acc','','sender','unknown'),
           ('a','tg2','old8a','telegram','acc','8','sender','direct'),
           ('a','tg3','old8b','telegram','acc','8','sender','direct'),
           ('a','tg4','old9','telegram','acc','9','sender','unknown'),
           ('a','occ','telegram:acc:9','sms','','','sender','direct'),
           ('b','tg2','old8a','telegram','acc','8','sender','unknown'),
           ('a','wa','wa','whatsapp','','','x@g.us','unknown'),
           ('a','sms','sms','sms','','','sender','unknown');
         INSERT INTO messages VALUES('a','tg1','telegram','7:event',1);
         INSERT INTO workspace_events(user_id,source,message_id,conversation_id)
           VALUES('a','telegram','e1','tg1'),('a','telegram','e2','tg2'),('a','whatsapp','e3','wa'),('a','sms','e4','sms'),('b','telegram','e5','tg2');
         INSERT INTO workspace_chat_rules VALUES('a','tg2','allow');"
    ).unwrap();
    c
}
fn marker(c: &Connection) -> bool {
    c.query_row("SELECT EXISTS(SELECT 1 FROM settings WHERE key='workspace_conversation_kind_backfilled_v1')",[],|r|r.get(0)).unwrap()
}

#[test]
fn actual_legacy_policy_rows_collisions_eligibility_marker_then_whole_rollback() {
    let mut c = fixture();
    let mut tx = c.transaction().unwrap();
    let flags = stage_workspace_event_flags(&mut tx).unwrap();
    assert!(flags.eligible_added);
    let status = stage_isolated_workspace_policy(&tx, &flags, || Ok(12.5)).unwrap();
    assert_eq!(status, WorkspacePolicyEffectOutcome::Applied);
    assert!(marker(&tx));
    let first:(String,String,String)=tx.query_row("SELECT peer_id,conversation_kind,conversation_key FROM conversations WHERE user_id='a' AND id='tg1'",[],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?))).unwrap();
    assert_eq!(
        first,
        ("7".into(), "direct".into(), "telegram:acc:7".into())
    );
    assert_eq!(
        tx.query_row(
            "SELECT COUNT(*) FROM workspace_exclusions WHERE user_id='a'",
            [],
            |r| r.get::<_, i64>(0)
        )
        .unwrap(),
        4
    );
    assert_eq!(
        tx.query_row(
            "SELECT conversation_key FROM conversations WHERE user_id='b' AND id='tg2'",
            [],
            |r| r.get::<_, String>(0)
        )
        .unwrap(),
        "telegram:acc:8"
    );
    let values: Vec<i64> = {
        let mut q = tx
            .prepare("SELECT eligible FROM workspace_events ORDER BY seq")
            .unwrap();
        let m = q.query_map([], |r| r.get::<_, i64>(0)).unwrap();
        m.collect::<Result<_, _>>().unwrap()
    };
    assert_eq!(values, vec![1, 0, 0, 1, 1]);
    assert_eq!(
        stage_isolated_workspace_policy(&tx, &flags, || panic!(
            "already marked should not sample time"
        ))
        .unwrap(),
        WorkspacePolicyEffectOutcome::ExistingMarker
    );
    tx.rollback().unwrap();
    assert!(!marker(&c));
    assert_eq!(
        c.query_row("SELECT COUNT(*) FROM workspace_exclusions", [], |r| r
            .get::<_, i64>(0))
            .unwrap(),
        0
    );
    assert_eq!(
        c.query_row(
            "SELECT peer_id FROM conversations WHERE user_id='a' AND id='tg1'",
            [],
            |r| r.get::<_, String>(0)
        )
        .unwrap(),
        ""
    );
    assert_eq!(
        c.query_row("PRAGMA user_version", [], |r| r.get::<_, i64>(0))
            .unwrap(),
        7
    );
}

#[test]
fn tied_earliest_or_replaced_marker_refuses_then_entire_tx_rolls_back() {
    let mut c = fixture();
    c.execute(
        "INSERT INTO messages VALUES('a','tg1','telegram','8:event',1)",
        [],
    )
    .unwrap();
    let mut tx = c.transaction().unwrap();
    let flags = stage_workspace_event_flags(&mut tx).unwrap();
    assert!(matches!(
        stage_isolated_workspace_policy(&tx, &flags, || Ok(1.0)),
        Err(WorkspacePolicyEffectError::AmbiguousPeer)
    ));
    tx.rollback().unwrap();
    assert!(!marker(&c));
    c.execute("DELETE FROM messages WHERE message_id='8:event'", [])
        .unwrap();
    c.execute_batch("CREATE TRIGGER marker_replace AFTER INSERT ON settings WHEN NEW.key='workspace_conversation_kind_backfilled_v1' BEGIN UPDATE settings SET value='wrong' WHERE key=NEW.key; END;").unwrap();
    let mut tx = c.transaction().unwrap();
    let flags = stage_workspace_event_flags(&mut tx).unwrap();
    assert!(stage_isolated_workspace_policy(&tx, &flags, || Ok(1.0)).is_err());
    tx.rollback().unwrap();
    assert!(!marker(&c));
    assert_eq!(
        c.query_row("SELECT COUNT(*) FROM workspace_exclusions", [], |r| r
            .get::<_, i64>(0))
            .unwrap(),
        0
    );
}
