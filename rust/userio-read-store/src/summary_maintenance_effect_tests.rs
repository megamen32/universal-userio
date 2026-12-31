use super::*;
use rusqlite::Connection;

#[test]
fn isolated_global_summary_trim_expiry_and_rollback() {
    let mut db = Connection::open_in_memory().unwrap();
    db.execute_batch("CREATE TABLE conversation_summaries(user_id TEXT,conversation_id TEXT,summary TEXT,updated_at REAL,through_message_rowid INTEGER NOT NULL DEFAULT 0,through_message_id TEXT NOT NULL DEFAULT '',summarized_message_count INTEGER NOT NULL DEFAULT 0,PRIMARY KEY(user_id,conversation_id));CREATE TABLE conversations(user_id TEXT,id TEXT,source TEXT,conversation_kind TEXT,PRIMARY KEY(user_id,id));CREATE TABLE user_preferences(user_id TEXT,key TEXT,value TEXT,PRIMARY KEY(user_id,key));INSERT INTO conversations VALUES('a','c','telegram','direct'),('b','c','telegram','direct'),('a','d','telegram','group'),('a','expired','telegram','direct');INSERT INTO conversation_summaries(user_id,conversation_id,summary,updated_at) VALUES('a','c',' old ',10000000),('b','c','untouched',10000000),('a','d','stale',10000000),('a','missing','gone',10000000),('a','expired','old',1);").unwrap();
    let tx = db.transaction().unwrap();
    stage_isolated_summary_maintenance(&tx, || Ok(10000000.0)).unwrap();
    let after: Vec<(String, String, String)> = {
        let mut stmt = tx
            .prepare(
                "SELECT user_id,conversation_id,summary FROM conversation_summaries ORDER BY 1,2",
            )
            .unwrap();
        let rows = stmt
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
            .unwrap();
        rows.collect::<Result<_, _>>().unwrap()
    };
    assert_eq!(
        after,
        vec![
            ("a".to_owned(), "c".to_owned(), "old".to_owned()),
            ("b".to_owned(), "c".to_owned(), "untouched".to_owned())
        ]
    );
    tx.rollback().unwrap();
    assert_eq!(
        db.query_row("SELECT COUNT(*) FROM conversation_summaries", [], |r| r
            .get::<_, i64>(0))
            .unwrap(),
        5
    );
}

#[test]
fn attached_db_refuses_without_effect() {
    let mut db = Connection::open_in_memory().unwrap();
    db.execute_batch("ATTACH ':memory:' AS other;").unwrap();
    let tx = db.transaction().unwrap();
    assert!(stage_isolated_summary_maintenance(&tx, || Ok(1.0)).is_err());
    tx.rollback().unwrap();
}
