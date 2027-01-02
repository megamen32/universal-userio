use super::*;
use rusqlite::{params, Connection};

fn fixture() -> ReadStore {
    let connection = Connection::open_in_memory().unwrap();
    connection
        .execute_batch(include_str!("../tests/fixtures/owner_ai_preference.sql"))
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
fn fixed_pause_write_preserves_owner_isolation_and_exact_legacy_words() {
    let mut store = fixture();
    let a = AdmittedOwner::from_admission("fixture-a").unwrap();
    let b = AdmittedOwner::from_admission("fixture-b").unwrap();
    let c = AdmittedOwner::from_admission("fixture-c").unwrap();
    assert!(read_paused(&store, &a).unwrap());
    assert!(!read_paused(&store, &c).unwrap());

    assert!(!write_paused(&mut store.connection, &a, false, 12.0).unwrap());
    assert!(!read_paused(&store, &a).unwrap());
    assert_eq!(
        stored(&store, "fixture-a", "automatic_ai_paused"),
        Some(("0".into(), 12.0))
    );

    assert!(write_paused(&mut store.connection, &a, true, 13.0).unwrap());
    assert!(read_paused(&store, &a).unwrap());
    assert_eq!(
        stored(&store, "fixture-a", "automatic_ai_paused"),
        Some(("1".into(), 13.0))
    );

    assert!(write_paused(&mut store.connection, &c, true, 14.0).unwrap());
    assert!(read_paused(&store, &c).unwrap());
    assert_eq!(
        stored(&store, "fixture-c", "automatic_ai_paused"),
        Some(("1".into(), 14.0))
    );
    assert_eq!(
        stored(&store, "fixture-c", "auto_read"),
        Some(("1".into(), 0.0))
    );
    assert!(!read_paused(&store, &b).unwrap());
    assert_eq!(
        stored(&store, "fixture-b", "automatic_ai_paused"),
        Some(("0".into(), 0.0))
    );
}

#[test]
fn paused_write_rejects_bad_clock_readonly_and_mismatched_readback() {
    let mut store = fixture();
    let a = AdmittedOwner::from_admission("fixture-a").unwrap();
    let before = stored(&store, "fixture-a", "automatic_ai_paused");
    assert!(write_paused(&mut store.connection, &a, false, f64::INFINITY).is_err());
    assert_eq!(stored(&store, "fixture-a", "automatic_ai_paused"), before);
    store.connection.execute_batch(
        "CREATE TRIGGER sabotage_pause AFTER INSERT ON user_preferences
         WHEN NEW.user_id='fixture-a' AND NEW.key='automatic_ai_paused'
         BEGIN UPDATE user_preferences SET value='wrong' WHERE user_id=NEW.user_id AND key=NEW.key; END;",
    ).unwrap();
    assert!(write_paused(&mut store.connection, &a, false, 15.0).is_err());
    assert_eq!(stored(&store, "fixture-a", "automatic_ai_paused"), before);
    store
        .connection
        .execute_batch("DROP TRIGGER sabotage_pause; PRAGMA query_only=ON;")
        .unwrap();
    assert!(write_paused(&mut store.connection, &a, false, 16.0).is_err());
    assert_eq!(stored(&store, "fixture-a", "automatic_ai_paused"), before);
}
