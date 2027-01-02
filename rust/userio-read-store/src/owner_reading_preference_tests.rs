use super::*;
use rusqlite::{params, Connection};

fn fixture() -> ReadStore {
    let connection = Connection::open_in_memory().unwrap();
    connection
        .execute_batch(include_str!(
            "../tests/fixtures/owner_reading_preference.sql"
        ))
        .unwrap();
    ReadStore { connection }
}

fn stored(store: &ReadStore, owner: &str, key: &str) -> Option<(String, f64)> {
    store
        .connection
        .query_row(
            "SELECT value,updated_at FROM user_preferences WHERE user_id=?1 AND key=?2",
            params![owner, key],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()
        .unwrap()
}

#[test]
fn fixed_reading_preference_write_then_read_is_owner_scoped() {
    let mut store = fixture();
    let a = AdmittedOwner::from_admission("fixture-a").unwrap();
    let c = AdmittedOwner::from_admission("fixture-c").unwrap();
    let b = AdmittedOwner::from_admission("fixture-b").unwrap();
    assert!(!read_auto_read(&store, &a).unwrap());
    assert!(read_auto_read(&store, &c).unwrap());

    assert!(write_auto_read(&mut store.connection, &a, true, 12.0).unwrap());
    assert!(read_auto_read(&store, &a).unwrap());
    assert_eq!(
        stored(&store, "fixture-a", "auto_read"),
        Some(("true".into(), 12.0))
    );

    assert!(!write_auto_read(&mut store.connection, &a, false, 13.0).unwrap());
    assert!(!read_auto_read(&store, &a).unwrap());
    assert_eq!(
        stored(&store, "fixture-a", "auto_read"),
        Some(("false".into(), 13.0))
    );

    assert!(!write_auto_read(&mut store.connection, &c, false, 14.0).unwrap());
    assert!(!read_auto_read(&store, &c).unwrap());
    assert_eq!(
        stored(&store, "fixture-c", "auto_read"),
        Some(("false".into(), 14.0))
    );
    assert_eq!(
        stored(&store, "fixture-c", "unrelated"),
        Some(("false".into(), 0.0))
    );
    assert!(read_auto_read(&store, &b).unwrap());
    assert_eq!(
        stored(&store, "fixture-b", "auto_read"),
        Some(("true".into(), 0.0))
    );
}

#[test]
fn preference_write_refuses_readonly_and_invalid_clock() {
    let mut store = fixture();
    let a = AdmittedOwner::from_admission("fixture-a").unwrap();
    let before = stored(&store, "fixture-a", "auto_read");
    assert!(write_auto_read(&mut store.connection, &a, true, f64::NAN).is_err());
    assert_eq!(stored(&store, "fixture-a", "auto_read"), before);
    store
        .connection
        .execute_batch("PRAGMA query_only=ON")
        .unwrap();
    assert!(write_auto_read(&mut store.connection, &a, true, 15.0).is_err());
    assert_eq!(stored(&store, "fixture-a", "auto_read"), before);
}

#[test]
fn unexpected_row_readback_rolls_back() {
    let mut store = fixture();
    let a = AdmittedOwner::from_admission("fixture-a").unwrap();
    let before = stored(&store, "fixture-a", "auto_read");
    store.connection.execute_batch(
        "CREATE TRIGGER sabotage_write AFTER INSERT ON user_preferences
        WHEN NEW.user_id='fixture-a' AND NEW.key='auto_read'
        BEGIN UPDATE user_preferences SET value='wrong' WHERE user_id=NEW.user_id AND key=NEW.key; END;",
    ).unwrap();
    assert!(write_auto_read(&mut store.connection, &a, true, 16.0).is_err());
    assert_eq!(stored(&store, "fixture-a", "auto_read"), before);
}
