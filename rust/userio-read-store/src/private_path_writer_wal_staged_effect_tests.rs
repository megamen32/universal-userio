use super::staged_wal::*;
use crate::writer_connection_policy::select;
use rusqlite::{Connection, OpenFlags};
use std::{
    fs,
    os::unix::fs::{OpenOptionsExt, PermissionsExt},
    path::PathBuf,
    sync::atomic::{AtomicU64, Ordering},
    time::Duration,
};

// Only this child runs the actual file transition, so unrelated parallel
// unit-test threads cannot close procfs descriptors mid-observation.
fn isolated_child(test: &str) -> bool {
    const KEY: &str = "USERIO_WAL_STAGE_FIXTURE_CHILD";
    if std::env::var(KEY).ok().as_deref() == Some(test) {
        return true;
    }
    let (_, module) = module_path!()
        .split_once("::")
        .expect("fixture module path");
    let name = format!("{module}::{test}");
    let output = std::process::Command::new(std::env::current_exe().unwrap())
        .args(["--exact", &name, "--test-threads=1", "--nocapture"])
        .env(KEY, test)
        .output()
        .unwrap();
    assert!(
        output.status.success() && String::from_utf8_lossy(&output.stdout).contains("1 passed"),
        "{}
{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    false
}

struct Fixture(PathBuf);
impl Fixture {
    fn new() -> Self {
        static N: AtomicU64 = AtomicU64::new(0);
        let root = std::env::temp_dir().canonicalize().unwrap().join(format!(
            "userio-staged-wal-{}-{}",
            std::process::id(),
            N.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&root).unwrap();
        fs::set_permissions(&root, fs::Permissions::from_mode(0o700)).unwrap();
        Self(root)
    }
    fn connection(&self) -> Connection {
        let path = self.0.join("candidate.sqlite3");
        drop(
            fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .mode(0o600)
                .open(&path)
                .unwrap(),
        );
        let db = Connection::open_with_flags_and_vfs(
            path,
            OpenFlags::SQLITE_OPEN_READ_WRITE
                | OpenFlags::SQLITE_OPEN_NOFOLLOW
                | OpenFlags::SQLITE_OPEN_PRIVATE_CACHE,
            "unix",
        )
        .unwrap();
        db.execute_batch(
            "CREATE TABLE fixture(value TEXT); INSERT INTO fixture VALUES('preserved');",
        )
        .unwrap();
        db.busy_timeout(Duration::from_millis(9_991)).unwrap();
        db
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[test]
fn exact_audited_wal_policy_on_stage_uses_same_connection_and_durable_backup() {
    if !isolated_child("exact_audited_wal_policy_on_stage_uses_same_connection_and_durable_backup")
    {
        return;
    }
    let source = Fixture::new();
    let backup = Fixture::new();
    let path = source.0.join("candidate.sqlite3");
    let db = source.connection();
    let policy = select(Some("9_991"), Some("321"), Some("2097152"));
    let staged = stage_fixture_wal(db, &path, &backup.0, 123, policy).unwrap();
    let value = |name| {
        staged
            .connection
            .pragma_query_value(None, name, |r| r.get::<_, i64>(0))
            .unwrap()
    };
    assert_eq!(
        staged
            .connection
            .pragma_query_value(None, "journal_mode", |r| r.get::<_, String>(0))
            .unwrap(),
        "wal"
    );
    assert_eq!(
        (
            value("busy_timeout"),
            value("synchronous"),
            value("wal_autocheckpoint"),
            value("journal_size_limit")
        ),
        (9_991, 1, 321, 2097152)
    );
    assert_eq!(
        fs::metadata(source.0.join("candidate.sqlite3-wal"))
            .unwrap()
            .len(),
        0
    );
    assert_eq!(
        fs::metadata(source.0.join("candidate.sqlite3-shm"))
            .unwrap()
            .len(),
        32768
    );
    let (name, receipt, _, _) = staged.backup.evidence();
    assert!(backup.0.join(receipt).is_file());
    staged
        .connection
        .execute("INSERT INTO fixture VALUES('new stage only')", [])
        .unwrap();
    let old =
        Connection::open_with_flags(backup.0.join(name), OpenFlags::SQLITE_OPEN_READ_ONLY).unwrap();
    assert_eq!(
        old.query_row("SELECT count(*) FROM fixture", [], |r| r.get::<_, i64>(0))
            .unwrap(),
        1
    );
    assert_eq!(
        staged
            .connection
            .query_row("SELECT count(*) FROM fixture", [], |r| r.get::<_, i64>(0))
            .unwrap(),
        2
    );
}

#[test]
fn refuses_active_stage_before_mode_or_backup() {
    if !isolated_child("refuses_active_stage_before_mode_or_backup") {
        return;
    }
    let source = Fixture::new();
    let backup = Fixture::new();
    let path = source.0.join("candidate.sqlite3");
    let db = source.connection();
    db.execute_batch("BEGIN IMMEDIATE; INSERT INTO fixture VALUES('uncommitted');")
        .unwrap();
    assert!(matches!(
        stage_fixture_wal(db, &path, &backup.0, 123, select(Some("9_991"), None, None)),
        Err(StagedWalError::BeforeRefused)
    ));
    assert_eq!(fs::read_dir(&backup.0).unwrap().count(), 0);
    let db = Connection::open_with_flags(&path, OpenFlags::SQLITE_OPEN_READ_ONLY).unwrap();
    assert_eq!(
        db.pragma_query_value(None, "journal_mode", |r| r.get::<_, String>(0))
            .unwrap(),
        "delete"
    );
    assert_eq!(
        db.query_row("SELECT count(*) FROM fixture", [], |r| r.get::<_, i64>(0))
            .unwrap(),
        1
    );
}
