use super::*;

#[test]
fn fictional_legacy_digest_and_names_exact() {
    let observed = digest_chunks([b"a".as_slice(), b"bc".as_slice()]).unwrap();
    assert_eq!(observed.bytes, 3);
    assert_eq!(
        observed.sha256,
        digest_receipt("ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad").unwrap()
    );
    assert_eq!(
        digest_receipt("BA7816BF8F01CFEA414140DE5DAE2223B00361A396177A9CB410FF61F20015AD").err(),
        Some(BackupProjectionError::InvalidDigest)
    );
    assert!(exact_names("backup-123.sqlite3", "receipt-123.json"));
    for (backup, receipt) in [
        ("../backup-123.sqlite3", "receipt-123.json"),
        ("backup-123.sqlite3", "receipt-124.json"),
        ("backup-0123.sqlite3", "receipt-0123.json"),
    ] {
        assert!(!exact_names(backup, receipt));
    }
}

fn meta(inode: u64, mode: u32, size: u64) -> ArtifactMetadata {
    ArtifactMetadata {
        device: 2,
        inode,
        mount: 3,
        uid: 123,
        gid: 456,
        mode,
        links: 1,
        size,
        mtime_ns: 1,
        ctime_ns: 1,
    }
}
#[test]
fn fictional_protected_projection_never_global_recovery() {
    let dir = meta(10, libc::S_IFDIR as u32 | 0o700, 0);
    let backup = meta(11, libc::S_IFREG as u32 | 0o600, 3);
    let receipt = meta(12, libc::S_IFREG as u32 | 0o600, 1);
    let changed = meta(11, libc::S_IFREG as u32 | 0o600, 4);
    let digest = digest_chunks([b"abc".as_slice()]).unwrap();
    let mut p = ProjectedBackup {
        backup_name: "backup-123.sqlite3",
        receipt_name: "receipt-123.json",
        directory_before: &dir,
        directory_after: &dir,
        backup_before: &backup,
        backup_after: &backup,
        receipt_before: &receipt,
        receipt_after: &receipt,
        backup_sha256: "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad",
        digest: &digest,
        quick_check: &[&["ok"]],
    };
    let v = |p: &ProjectedBackup<'_>| verify_projection(p, 123, 456, (1, 1));
    assert_eq!(v(&p), Ok(ScopedBackupOutcome::ScopedBackupShapeUnverified));
    p.backup_after = &changed;
    assert_eq!(
        v(&p),
        Err(BackupProjectionError::UnprotectedOrChangedMetadata)
    );
    p.backup_after = &backup;
    p.quick_check = &[&["ok"], &["extra"]];
    assert_eq!(v(&p), Err(BackupProjectionError::InvalidQuickCheck));
    p.quick_check = &[&["ok"]];
    p.backup_sha256 = "0000000000000000000000000000000000000000000000000000000000000000";
    assert_eq!(v(&p), Err(BackupProjectionError::DigestMismatch));
}

#[test]
fn actual_same_connection_snapshot_copies_complete_fixture_and_is_read_only() {
    let source = rusqlite::Connection::open_in_memory().unwrap();
    source.execute_batch("CREATE TABLE fixture(owner TEXT NOT NULL, row_id INTEGER NOT NULL, body BLOB NOT NULL, PRIMARY KEY(owner,row_id));
        INSERT INTO fixture VALUES('fixture-owner',1,X'0102'),('fixture-other',1,X'03');").unwrap();
    let copied = copy_bounded_snapshot(&source, 1024 * 1024).unwrap();
    let rows = |db: &rusqlite::Connection| {
        let mut stmt = db
            .prepare("SELECT owner,row_id,body FROM fixture ORDER BY owner,row_id")
            .unwrap();
        let rows = stmt
            .query_map([], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, i64>(1)?,
                    row.get::<_, Vec<u8>>(2)?,
                ))
            })
            .unwrap();
        rows.collect::<rusqlite::Result<Vec<_>>>().unwrap()
    };
    assert_eq!(rows(&copied), rows(&source));
    assert!(copied.execute("DELETE FROM fixture", []).is_err());
    source
        .execute("DELETE FROM fixture WHERE owner='fixture-other'", [])
        .unwrap();
    assert_eq!(rows(&copied).len(), 2);
    assert_eq!(rows(&source).len(), 1);
}

#[test]
fn actual_snapshot_refuses_active_source_transaction_and_excess_bytes() {
    let source = rusqlite::Connection::open_in_memory().unwrap();
    source
        .execute_batch("CREATE TABLE fixture(value TEXT); INSERT INTO fixture VALUES('unchanged');")
        .unwrap();
    assert!(matches!(
        copy_bounded_snapshot(&source, 1),
        Err(SnapshotError::TooLarge)
    ));
    source
        .execute_batch("BEGIN IMMEDIATE; INSERT INTO fixture VALUES('not committed');")
        .unwrap();
    assert!(matches!(
        copy_bounded_snapshot(&source, 1024 * 1024),
        Err(SnapshotError::UnsafeSource)
    ));
    source.execute_batch("ROLLBACK").unwrap();
    assert_eq!(
        source
            .query_row("SELECT count(*) FROM fixture", [], |row| row
                .get::<_, i64>(0))
            .unwrap(),
        1
    );
    assert!(source.is_autocommit());
}

#[test]
fn actual_snapshot_preserves_nondefault_page_size_across_multiple_steps() {
    let source = rusqlite::Connection::open_in_memory().unwrap();
    source.execute_batch("PRAGMA page_size=1024; CREATE TABLE fixture(body BLOB NOT NULL); INSERT INTO fixture VALUES(zeroblob(196608));").unwrap();
    let shape = snapshot_shape(&source, 1024 * 1024).unwrap();
    assert!(shape.0 > 128);
    assert_eq!(shape.1, 1024);
    let copied = copy_bounded_snapshot(&source, 1024 * 1024).unwrap();
    assert_eq!(snapshot_shape(&copied, 1024 * 1024).unwrap(), shape);
    assert_eq!(
        copied
            .query_row("SELECT length(body) FROM fixture", [], |row| row
                .get::<_, i64>(0))
            .unwrap(),
        196608
    );
}

#[test]
fn actual_main_snapshot_integrity_preserves_isolation_and_refuses_other_schemas() {
    fn schemas(db: &Connection) -> Vec<String> {
        let mut query = db.prepare("PRAGMA database_list").unwrap();
        let rows = query.query_map([], |row| row.get::<_, String>(1)).unwrap();
        rows.collect::<rusqlite::Result<_>>().unwrap()
    }
    let main = Connection::open_in_memory().unwrap();
    main.execute_batch("CREATE TABLE fixture(value INTEGER CHECK(value > 0)); INSERT INTO fixture VALUES(1);").unwrap();
    assert_eq!(schemas(&main), ["main"]);
    check_snapshot_integrity(&main).unwrap();
    assert_eq!(schemas(&main), ["main"]);

    main.execute_batch("PRAGMA ignore_check_constraints=ON; INSERT INTO fixture VALUES(-1); PRAGMA ignore_check_constraints=OFF;").unwrap();
    assert!(matches!(check_snapshot_integrity(&main), Err(SnapshotError::InvalidSnapshot)));

    let internal_temp = Connection::open_in_memory().unwrap();
    internal_temp.execute_batch("CREATE TABLE fixture(value INTEGER); ALTER TABLE fixture RENAME TO renamed;").unwrap();
    assert_eq!(schemas(&internal_temp), ["main", "temp"]);
    check_snapshot_integrity(&internal_temp).unwrap();
    internal_temp.execute_batch("CREATE TEMP TABLE fixture(value INTEGER)").unwrap();
    assert!(matches!(check_snapshot_integrity(&internal_temp), Err(SnapshotError::UnsafeSource)));

    let attached = Connection::open_in_memory().unwrap();
    attached.execute_batch("CREATE TABLE fixture(value INTEGER); ATTACH DATABASE ':memory:' AS unrelated;").unwrap();
    assert!(matches!(check_snapshot_integrity(&attached), Err(SnapshotError::UnsafeSource)));
}
