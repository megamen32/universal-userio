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
