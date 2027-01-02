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

// Keep these scenario tests in the same module: isolated_child launches the
// exact original test name in a subprocess. Shared fixtures stay here.
include!("private_path_writer_wal_staged_constructor_tests.rs");
include!("private_path_writer_wal_staged_raw_contact_tests.rs");
include!("private_path_writer_wal_staged_raw_history_tests.rs");
include!("private_path_writer_wal_staged_raw_vk_history_tests.rs");
include!("private_path_writer_wal_staged_raw_max_history_tests.rs");
include!("private_path_writer_wal_staged_raw_yandex_history_tests.rs");
include!("private_path_writer_wal_staged_raw_help_tests.rs");
include!("private_path_writer_wal_staged_raw_account_shell_tests.rs");
include!("private_path_writer_wal_staged_raw_source_cursor_tests.rs");
include!("private_path_writer_wal_staged_voice_download_tests.rs");
