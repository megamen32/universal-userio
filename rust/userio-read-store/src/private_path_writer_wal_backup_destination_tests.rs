use super::destination::*;
use rusqlite::{Connection, OpenFlags};
use std::{
    fs,
    os::unix::fs::{MetadataExt, PermissionsExt},
    path::PathBuf,
    sync::atomic::{AtomicU64, Ordering},
};

struct Fixture(PathBuf);
impl Fixture {
    fn new() -> Self {
        static N: AtomicU64 = AtomicU64::new(0);
        let root = std::env::temp_dir().canonicalize().unwrap().join(format!(
            "userio-durable-snapshot-{}-{}",
            std::process::id(),
            N.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&root).unwrap();
        fs::set_permissions(&root, fs::Permissions::from_mode(0o700)).unwrap();
        Self(root)
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[test]
fn actual_file_snapshot_receipt_survives_reopen_and_restore() {
    let source_dir = Fixture::new();
    let dest_dir = Fixture::new();
    let source = Connection::open(source_dir.0.join("source.sqlite3")).unwrap();
    source.execute_batch("PRAGMA page_size=1024; CREATE TABLE fixture(owner TEXT, body BLOB); INSERT INTO fixture VALUES('fixture-owner',zeroblob(196608));").unwrap();
    let mut checks = 0;
    let result = write_durable_candidate(&source, &dest_dir.0, 123, 1024 * 1024, || {
        checks += 1;
        Ok(())
    })
    .unwrap();
    assert!(checks >= 2);
    assert_eq!(
        result.evidence(),
        (
            "backup-123.sqlite3",
            "receipt-123.json",
            result.bytes,
            &*result.digest
        )
    );
    let backup = dest_dir.0.join("backup-123.sqlite3");
    let receipt = dest_dir.0.join("receipt-123.json");
    assert_eq!(result.bytes, fs::metadata(&backup).unwrap().len());
    assert_eq!(fs::metadata(&backup).unwrap().mode() & 0o7777, 0o600);
    assert_eq!(fs::metadata(&backup).unwrap().nlink(), 1);
    assert_eq!(fs::metadata(&receipt).unwrap().mode() & 0o7777, 0o600);
    let raw = fs::read_to_string(&receipt).unwrap();
    assert!(raw.contains(&format!("\"backup_sha256\":\"{}\"", result.digest)));
    assert!(raw.contains("\"quick_check\":[\"ok\"]"));
    source.execute("DELETE FROM fixture", []).unwrap();
    let reopened = Connection::open_with_flags(&backup, OpenFlags::SQLITE_OPEN_READ_ONLY).unwrap();
    let restored = super::copy_bounded_snapshot(&reopened, 1024 * 1024).unwrap();
    assert_eq!(
        restored
            .query_row("SELECT length(body) FROM fixture", [], |r| r
                .get::<_, i64>(0))
            .unwrap(),
        196608
    );
    assert_eq!(
        source
            .query_row("SELECT count(*) FROM fixture", [], |r| r.get::<_, i64>(0))
            .unwrap(),
        0
    );
    assert_eq!(fs::read_dir(&dest_dir.0).unwrap().count(), 2);
}

#[test]
fn refuses_insecure_destination_collision_overlimit_and_failed_source_recheck() {
    let source = Connection::open_in_memory().unwrap();
    source
        .execute_batch("CREATE TABLE fixture(value TEXT); INSERT INTO fixture VALUES('unchanged');")
        .unwrap();
    let insecure = Fixture::new();
    fs::set_permissions(&insecure.0, fs::Permissions::from_mode(0o755)).unwrap();
    assert!(write_durable_candidate(&source, &insecure.0, 123, 1024 * 1024, || Ok(())).is_err());
    assert_eq!(fs::read_dir(&insecure.0).unwrap().count(), 0);
    let dest = Fixture::new();
    let collision = dest.0.join("backup-123.sqlite3");
    fs::write(&collision, b"existing").unwrap();
    assert!(write_durable_candidate(&source, &dest.0, 123, 1024 * 1024, || Ok(())).is_err());
    assert_eq!(fs::read(&collision).unwrap(), b"existing");
    assert!(!dest.0.join("receipt-123.json").exists());
    assert!(write_durable_candidate(&source, &dest.0, 124, 1, || Ok(())).is_err());
    assert!(!dest.0.join("backup-124.sqlite3").exists());
    let mut checks = 0;
    assert!(
        write_durable_candidate(&source, &dest.0, 125, 1024 * 1024, || {
            checks += 1;
            if checks == 1 {
                Ok(())
            } else {
                Err(DurableSnapshotError::SourceChanged)
            }
        })
        .is_err()
    );
    assert!(!dest.0.join("receipt-125.json").exists());
    assert!(!dest.0.join("backup-125.sqlite3").exists());
    assert_eq!(
        source
            .query_row("SELECT value FROM fixture", [], |r| r.get::<_, String>(0))
            .unwrap(),
        "unchanged"
    );
}
