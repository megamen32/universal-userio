use super::*;
use std::path::PathBuf;
struct Fixture(PathBuf);
impl Fixture {
    fn new() -> Self {
        let path = std::env::temp_dir().join(format!(
            "userio-busy-toy-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir(&path).unwrap();
        Self(path)
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

#[test]
fn legacy_timeout_selection_and_nonrollback_refusal() {
    assert_eq!(select_busy_timeout(None), 30000);
    assert_eq!(select_busy_timeout(Some("15_000")), 15000);
    assert_eq!(select_busy_timeout(Some("9")), 1000);
    assert_eq!(select_busy_timeout(Some("999999")), 120000);
    let db = Connection::open_in_memory().unwrap();
    assert_eq!(
        apply_busy_timeout(&db, 15000),
        Err(BusyPolicyError::UnexpectedJournalMode)
    );
}

#[test]
fn fictional_existing_rollback_connection_busy_only_effect() {
    let fixture = Fixture::new();
    let path = fixture.0.join("fictional-busy");
    let db = Connection::open(&path).unwrap();
    db.execute_batch("CREATE TABLE toy(x)").unwrap();
    drop(db);
    let before = std::fs::read(&path).unwrap();
    let db =
        Connection::open_with_flags(&path, rusqlite::OpenFlags::SQLITE_OPEN_READ_WRITE).unwrap();
    let synchronous: i64 = db
        .pragma_query_value(None, "synchronous", |r| r.get(0))
        .unwrap();
    apply_busy_timeout(&db, 15000).unwrap();
    assert_eq!(
        db.pragma_query_value(None, "busy_timeout", |r| r.get::<_, i64>(0))
            .unwrap(),
        15000
    );
    assert_eq!(
        db.pragma_query_value(None, "synchronous", |r| r.get::<_, i64>(0))
            .unwrap(),
        synchronous
    );
    drop(db);
    assert_eq!(std::fs::read(&path).unwrap(), before);
    for suffix in ["-wal", "-shm", "-journal"] {
        assert!(!fixture.0.join(format!("fictional-busy{suffix}")).exists());
    }
}
