use super::*;
use rusqlite::Connection;

fn fixture() -> Connection {
    let c = Connection::open_in_memory().unwrap();
    c.execute_batch(
        "PRAGMA user_version=7;
         CREATE TABLE conversations(user_id TEXT,id TEXT,source TEXT,account_ref TEXT,PRIMARY KEY(user_id,id));
         CREATE TABLE provider_accounts(user_id TEXT,id TEXT,provider TEXT,enabled INTEGER,PRIMARY KEY(user_id,id));
         INSERT INTO provider_accounts VALUES('a','sms','sms',1),('a','sms-other','sms',1),
          ('a','chatgpt:x','chatgpt',0),('a','g','chatgpt',1),('b','other','chatgpt',1),
          ('b','other2','chatgpt',1),('b','s','sms',0);
         INSERT INTO conversations VALUES('a','one','sms',''),('a','two','chatgpt:x',''),
          ('a','three','chatgpt',''),('a','existing','sms','old'),('a','foreign','chatgpt:other',''),
          ('b','one','chatgpt',''),('b','two','sms',''),('b','three','matrix','');"
    ).unwrap();
    c
}

fn rows(c: &Connection) -> Vec<(String, String, String)> {
    let mut q = c
        .prepare("SELECT user_id,id,account_ref FROM conversations ORDER BY user_id,id")
        .unwrap();
    let mapped = q
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
        .unwrap();
    mapped.collect::<Result<_, _>>().unwrap()
}

#[test]
fn actual_legacy_candidates_are_staged_and_read_back_then_rolled_back() {
    let mut c = fixture();
    let before = rows(&c);
    let tx = c.transaction().unwrap();
    assert_eq!(stage_isolated_legacy_account_ref_backfill(&tx).unwrap(), 3);
    let after = rows(&tx);
    let expected = [
        ("a", "existing", "old"),
        ("a", "foreign", ""),
        ("a", "one", "sms"),
        ("a", "three", "g"),
        ("a", "two", "chatgpt:x"),
        ("b", "one", ""),
        ("b", "three", ""),
        ("b", "two", ""),
    ]
    .map(|(a, b, c)| (a.to_owned(), b.to_owned(), c.to_owned()))
    .to_vec();
    assert_eq!(after, expected);
    assert_eq!(stage_isolated_legacy_account_ref_backfill(&tx).unwrap(), 0);
    tx.rollback().unwrap();
    assert_eq!(rows(&c), before);
    assert_eq!(
        c.query_row("PRAGMA user_version", [], |r| r.get::<_, i64>(0))
            .unwrap(),
        7
    );
}

#[test]
fn ignored_or_foreign_changed_write_refuses_then_entire_tx_rolls_back() {
    let mut c = fixture();
    let before = rows(&c);
    c.execute_batch("CREATE TRIGGER suppress BEFORE UPDATE OF account_ref ON conversations WHEN NEW.user_id='a' AND NEW.id='two' BEGIN SELECT RAISE(IGNORE); END;").unwrap();
    let tx = c.transaction().unwrap();
    assert!(matches!(
        stage_isolated_legacy_account_ref_backfill(&tx),
        Err(LegacyAccountRefEffectError::Changed)
    ));
    tx.rollback().unwrap();
    assert_eq!(rows(&c), before);
    c.execute_batch("DROP TRIGGER suppress; CREATE TRIGGER cross_owner AFTER UPDATE OF account_ref ON conversations WHEN NEW.user_id='a' AND NEW.id='one' BEGIN UPDATE conversations SET account_ref='altered' WHERE user_id='b' AND id='one'; END;").unwrap();
    let tx = c.transaction().unwrap();
    assert!(stage_isolated_legacy_account_ref_backfill(&tx).is_err());
    tx.rollback().unwrap();
    assert_eq!(rows(&c), before);
}

#[test]
fn attached_schema_refuses_before_mutation() {
    let mut c = fixture();
    let before = rows(&c);
    c.execute_batch("ATTACH ':memory:' AS other;").unwrap();
    let tx = c.transaction().unwrap();
    assert!(matches!(
        stage_isolated_legacy_account_ref_backfill(&tx),
        Err(LegacyAccountRefEffectError::Isolation(_))
    ));
    assert_eq!(rows(&tx), before);
    tx.rollback().unwrap();
}
