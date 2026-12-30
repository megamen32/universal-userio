use super::*;

const OLD_READ: &str = "CREATE TABLE telegram_read_state(
    user_id TEXT NOT NULL, account_ref TEXT NOT NULL, peer_id TEXT NOT NULL,
    inbox_max INTEGER NOT NULL DEFAULT 0, outbox_max INTEGER NOT NULL DEFAULT 0,
    PRIMARY KEY(user_id,account_ref,peer_id))";

fn version(db: &Connection) -> i64 {
    db.query_row("PRAGMA main.schema_version", [], |r| r.get(0))
        .unwrap()
}

#[test]
fn missing_tables_created_and_current_schema_no_change() {
    let mut db = Connection::open_in_memory().unwrap();
    migrate_telegram_state_schema(&mut db).unwrap();
    let v = version(&db);
    migrate_telegram_state_schema(&mut db).unwrap();
    assert_eq!(version(&db), v);
    for table in ["telegram_read_state", "telegram_history_state"] {
        let count: i64 = db
            .query_row(&format!("SELECT count(*) FROM {table}"), [], |r| r.get(0))
            .unwrap();
        assert_eq!(count, 0);
    }
}

#[test]
fn old_and_partial_rows_preserved() {
    for partial in [false, true] {
        let mut db = Connection::open_in_memory().unwrap();
        db.execute_batch(OLD_READ).unwrap();
        db.execute_batch("INSERT INTO telegram_read_state VALUES ('fixture-a','local-a','peer-a',5,4),('fixture-b','local-a','peer-a',7,8)").unwrap();
        if partial {
            db.execute_batch(
                "ALTER TABLE telegram_read_state ADD COLUMN unread_count INTEGER;
              UPDATE telegram_read_state SET unread_count=3 WHERE user_id='fixture-a'",
            )
            .unwrap();
        }
        migrate_telegram_state_schema(&mut db).unwrap();
        let mut s = db.prepare("SELECT inbox_max,outbox_max,unread_count,unread_observed_at FROM telegram_read_state ORDER BY user_id").unwrap();
        let rows = s
            .query_map([], |r| {
                Ok((
                    r.get::<_, i64>(0)?,
                    r.get::<_, i64>(1)?,
                    r.get::<_, Option<i64>>(2)?,
                    r.get::<_, Option<f64>>(3)?,
                ))
            })
            .unwrap()
            .collect::<rusqlite::Result<Vec<_>>>()
            .unwrap();
        assert_eq!(
            rows,
            vec![
                (5, 4, if partial { Some(3) } else { None }, None),
                (7, 8, None, None)
            ]
        );
    }
}

#[test]
fn malformed_late_history_rolls_back_read_additions() {
    let mut db = Connection::open_in_memory().unwrap();
    db.execute_batch(OLD_READ).unwrap();
    db.execute_batch("CREATE TABLE telegram_history_state(user_id TEXT PRIMARY KEY)")
        .unwrap();
    let v = version(&db);
    assert!(matches!(
        migrate_telegram_state_schema(&mut db),
        Err(TelegramStateSchemaError::Incompatible(
            "telegram_history_state"
        ))
    ));
    assert_eq!(columns(&db, "telegram_read_state").unwrap().len(), 5);
    assert_eq!(version(&db), v);
    assert!(db.is_autocommit());
}

#[test]
fn malformed_unread_column_refuses_and_rolls_back() {
    let mut db = Connection::open_in_memory().unwrap();
    db.execute_batch(OLD_READ).unwrap();
    db.execute_batch("ALTER TABLE telegram_read_state ADD COLUMN unread_observed_at TEXT")
        .unwrap();
    let v = version(&db);
    assert!(matches!(
        migrate_telegram_state_schema(&mut db),
        Err(TelegramStateSchemaError::Incompatible(
            "telegram_read_state"
        ))
    ));
    assert!(!columns(&db, "telegram_read_state")
        .unwrap()
        .iter()
        .any(|c| c.name == "unread_count"));
    assert_eq!(version(&db), v);
}
