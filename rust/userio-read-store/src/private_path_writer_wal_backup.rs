//! Scoped legacy backup verification, not global database recovery authority.
//! scripts/reconcile_phone_conversations.py::apply_with_backup creates an
//! exclusive 0600 backup, runs quick_check, hashes the snapshot and writes
//! an exclusive fsynced receipt; rollback checks that digest before its
//! *scoped* history restore. Historical container_release.py::backup_sqlite
//! has no equivalent integrity receipt; completed backend rollback retains
//! data volumes and restores image/config, not a whole database snapshot.
//! No backup/receipt file is opened here. No content/receipt getter, backup
//! creation, restore, WAL mutation, activation or credential read.
use super::{RuntimeIdentityError, RuntimeIdentityObservation};
use sha2::{Digest, Sha256};

#[derive(Debug, Eq, PartialEq)]
enum BackupProjectionError {
    WrongReceiptNames,
    UnprotectedOrChangedMetadata,
    AliasedArtifact,
    InvalidDigest,
    DigestMismatch,
    LengthMismatch,
    InvalidQuickCheck,
}

/// Exact streaming SHA256 of already supplied fictional/authorized bytes.
/// Chunk boundaries do not change the digest; no I/O or body retention.
struct DigestObservation {
    bytes: u64,
    sha256: [u8; 32],
}
fn digest_chunks<'a>(
    chunks: impl IntoIterator<Item = &'a [u8]>,
) -> Result<DigestObservation, BackupProjectionError> {
    let mut sha = Sha256::new();
    let mut bytes = 0u64;
    for chunk in chunks {
        bytes = bytes
            .checked_add(
                u64::try_from(chunk.len()).map_err(|_| BackupProjectionError::LengthMismatch)?,
            )
            .ok_or(BackupProjectionError::LengthMismatch)?;
        sha.update(chunk);
    }
    Ok(DigestObservation {
        bytes,
        sha256: sha.finalize().into(),
    })
}

fn digest_receipt(raw: &str) -> Result<[u8; 32], BackupProjectionError> {
    let bytes = raw.as_bytes();
    if bytes.len() != 64 {
        return Err(BackupProjectionError::InvalidDigest);
    }
    let digit = |b: u8| match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        _ => None,
    };
    let mut digest = [0u8; 32];
    for (index, pair) in bytes.chunks_exact(2).enumerate() {
        let a = digit(pair[0]).ok_or(BackupProjectionError::InvalidDigest)?;
        let b = digit(pair[1]).ok_or(BackupProjectionError::InvalidDigest)?;
        digest[index] = 16 * a + b;
    }
    Ok(digest)
}

fn exact_names(backup: &str, receipt: &str) -> bool {
    let Some(stamp) = backup
        .strip_prefix("backup-")
        .and_then(|b| b.strip_suffix(".sqlite3"))
    else {
        return false;
    };
    if stamp.is_empty()
        || stamp.len() > 20
        || !stamp.bytes().all(|b| b.is_ascii_digit())
        || (stamp.len() > 1 && stamp.starts_with('0'))
        || stamp.parse::<u64>().is_err()
    {
        return false;
    }
    receipt
        .strip_prefix("receipt-")
        .and_then(|r| r.strip_suffix(".json"))
        == Some(stamp)
}

/// A projected before/after observation, not an actual trusted filesystem
/// or immutable-storage receipt. Reuse the repository's protected modes and
/// archive inode/size/mtime stability check, with additional strict ctime,
/// link, ownership and mount checks. A future independent observer must
/// produce these, not a request or a self-reported permission assertion.
#[derive(Eq, PartialEq)]
struct ArtifactMetadata {
    device: u64,
    inode: u64,
    mount: u64,
    uid: u32,
    gid: u32,
    mode: u32,
    links: u32,
    size: u64,
    mtime_ns: i128,
    ctime_ns: i128,
}
impl ArtifactMetadata {
    fn identity(&self) -> (u64, u64) {
        (self.device, self.inode)
    }
}

struct ProjectedBackup<'a> {
    backup_name: &'a str,
    receipt_name: &'a str,
    directory_before: &'a ArtifactMetadata,
    directory_after: &'a ArtifactMetadata,
    backup_before: &'a ArtifactMetadata,
    backup_after: &'a ArtifactMetadata,
    receipt_before: &'a ArtifactMetadata,
    receipt_after: &'a ArtifactMetadata,
    backup_sha256: &'a str,
    digest: &'a DigestObservation,
    quick_check: &'a [&'a [&'a str]],
}

fn protected_file(
    file: &ArtifactMetadata,
    directory: &ArtifactMetadata,
    uid: u32,
    gid: u32,
) -> bool {
    file.uid == uid
        && file.gid == gid
        && file.mode == (libc::S_IFREG as u32 | 0o600)
        && file.links == 1
        && file.size > 0
        && file.mount == directory.mount
        && file.device == directory.device
        && file.inode != directory.inode
}
#[derive(Debug, Eq, PartialEq)]
enum ScopedBackupOutcome {
    ScopedBackupShapeUnverified,
}

fn verify_projection(
    projected: &ProjectedBackup<'_>,
    uid: u32,
    gid: u32,
    main: (u64, u64),
) -> Result<ScopedBackupOutcome, BackupProjectionError> {
    use BackupProjectionError::*;
    if !exact_names(projected.backup_name, projected.receipt_name) {
        return Err(WrongReceiptNames);
    }
    let directory = projected.directory_before;
    let backup = projected.backup_before;
    let receipt = projected.receipt_before;
    if directory != projected.directory_after
        || backup != projected.backup_after
        || receipt != projected.receipt_after
        || directory.uid != uid
        || directory.gid != gid
        || directory.mode != (libc::S_IFDIR as u32 | 0o700)
        || directory.mount == 0
        || !protected_file(backup, directory, uid, gid)
        || !protected_file(receipt, directory, uid, gid)
    {
        return Err(UnprotectedOrChangedMetadata);
    }
    if backup.identity() == receipt.identity()
        || backup.identity() == main
        || receipt.identity() == main
        || directory.identity() == main
    {
        return Err(AliasedArtifact);
    }
    if projected.digest.bytes != backup.size {
        return Err(LengthMismatch);
    }
    if digest_receipt(projected.backup_sha256)? != projected.digest.sha256 {
        return Err(DigestMismatch);
    }
    if projected.quick_check.len() != 1 || projected.quick_check[0] != &["ok"] {
        return Err(InvalidQuickCheck);
    }
    // A matching scoped shape does not establish a current whole-database
    // snapshot, immutable backup custody or independent restore success.
    Ok(ScopedBackupOutcome::ScopedBackupShapeUnverified)
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(in super::super::super::super::super) enum BackupRecoveryBlocker {
    MissingSameConnectionSnapshot,
    MissingIndependentBackupCustody,
    MissingDurableDirectorySync,
    MissingRestoreDrill,
    MissingGlobalRecoveryAuthority,
}

/// Retain same actual runtime/path/owner observation; don't derive recovery
/// authority from a digest, matching projected metadata or read-only facts.
pub(in super::super::super::super::super) struct PendingBackupRecovery<'a, 'plan, 'scope> {
    runtime: &'a RuntimeIdentityObservation<'plan, 'scope>,
}

impl<'plan, 'scope> RuntimeIdentityObservation<'plan, 'scope> {
    pub(in super::super::super::super::super) fn prepare_backup_recovery_verification(
        &self,
    ) -> Result<PendingBackupRecovery<'_, 'plan, 'scope>, RuntimeIdentityError> {
        self.recheck()?;
        Ok(PendingBackupRecovery { runtime: self })
    }
}
impl PendingBackupRecovery<'_, '_, '_> {
    pub(in super::super::super::super::super) fn blocked(&self) -> [BackupRecoveryBlocker; 5] {
        [
            BackupRecoveryBlocker::MissingSameConnectionSnapshot,
            BackupRecoveryBlocker::MissingIndependentBackupCustody,
            BackupRecoveryBlocker::MissingDurableDirectorySync,
            BackupRecoveryBlocker::MissingRestoreDrill,
            BackupRecoveryBlocker::MissingGlobalRecoveryAuthority,
        ]
    }
    fn classify_projected(
        &self,
        projected: &ProjectedBackup<'_>,
    ) -> Result<ScopedBackupOutcome, BackupProjectionError> {
        let scope = &self.runtime.plan.busy.scope;
        let main = scope
            .facts
            .chain
            .last()
            .ok_or(BackupProjectionError::UnprotectedOrChangedMetadata)?;
        verify_projection(
            projected,
            scope.selected.owner.uid,
            scope.selected.owner.gid,
            (main.path.device, main.path.inode),
        )
    }
}

// The scoped legacy repair copies the currently held SQLite connection
// using the backup API in 128-page steps and requires exact quick_check.
// This private preflight copy deliberately uses bounded anonymous memory:
// no arbitrary path, durable backup, provider payload or global rollback.
use rusqlite::{
    backup::{Backup, StepResult},
    Connection,
};

const MAX_SNAPSHOT_BYTES: u64 = 64 * 1024 * 1024;
const BACKUP_STEP_PAGES: i32 = 128;

#[derive(Debug)]
pub(in super::super::super::super::super) enum SnapshotError {
    Runtime(RuntimeIdentityError),
    UnsafeSource,
    TooLarge,
    ChangedSource,
    Busy,
    Storage,
    InvalidSnapshot,
}

fn snapshot_shape(db: &Connection, max_bytes: u64) -> Result<(u64, u64), SnapshotError> {
    if !db.is_autocommit() {
        return Err(SnapshotError::UnsafeSource);
    }
    let pages: u64 = db
        .pragma_query_value(None, "page_count", |row| row.get(0))
        .map_err(|_| SnapshotError::Storage)?;
    let page_size: u64 = db
        .pragma_query_value(None, "page_size", |row| row.get(0))
        .map_err(|_| SnapshotError::Storage)?;
    if pages == 0 || !(512..=65536).contains(&page_size) || !page_size.is_power_of_two() {
        return Err(SnapshotError::UnsafeSource);
    }
    if pages
        .checked_mul(page_size)
        .ok_or(SnapshotError::TooLarge)?
        > max_bytes
    {
        return Err(SnapshotError::TooLarge);
    }
    Ok((pages, page_size))
}

fn copy_snapshot_into(
    source: &Connection,
    copy: &mut Connection,
    max_bytes: u64,
) -> Result<(u64, u64), SnapshotError> {
    let shape = snapshot_shape(source, max_bytes)?;
    if !copy.is_autocommit()
        || copy
            .is_readonly("main")
            .map_err(|_| SnapshotError::Storage)?
        || copy
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM main.sqlite_schema)",
                [],
                |row| row.get::<_, bool>(0),
            )
            .map_err(|_| SnapshotError::Storage)?
    {
        return Err(SnapshotError::InvalidSnapshot);
    }
    copy.pragma_update(None, "page_size", shape.1 as i64)
        .map_err(|_| SnapshotError::Storage)?;
    {
        let backup = Backup::new(source, copy).map_err(|_| SnapshotError::Storage)?;
        let mut completed = false;
        // Bounded number of steps. A restart, BUSY or LOCKED is refused,
        // rather than waiting on or repeatedly copying a changing source.
        for _ in 0..shape.0.div_ceil(BACKUP_STEP_PAGES as u64) {
            match backup
                .step(BACKUP_STEP_PAGES)
                .map_err(|_| SnapshotError::Storage)?
            {
                StepResult::Done => {
                    completed = true;
                    break;
                }
                StepResult::More => {
                    let progress = backup.progress();
                    if u64::try_from(progress.pagecount).ok() != Some(shape.0) {
                        return Err(SnapshotError::ChangedSource);
                    }
                }
                StepResult::Busy | StepResult::Locked => return Err(SnapshotError::Busy),
                _ => return Err(SnapshotError::Storage),
            }
        }
        if !completed {
            return Err(SnapshotError::ChangedSource);
        }
    }
    if snapshot_shape(source, max_bytes)? != shape {
        return Err(SnapshotError::ChangedSource);
    }
    if snapshot_shape(copy, max_bytes)? != shape {
        return Err(SnapshotError::InvalidSnapshot);
    }
    check_snapshot_integrity(copy)?;
    Ok(shape)
}

fn check_snapshot_integrity(copy: &Connection) -> Result<(), SnapshotError> {
    // Every retained snapshot is of main only. Reject foreign databases and
    // user-defined TEMP objects instead of silently omitting their checks.
    let foreign: bool = copy
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM pragma_database_list WHERE name NOT IN ('main','temp') OR (name='temp' AND file<>''))",
            [], |row| row.get(0),
        )
        .map_err(|_| SnapshotError::Storage)?;
    let has_temp: bool = copy
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM pragma_database_list WHERE name='temp')",
            [], |row| row.get(0),
        )
        .map_err(|_| SnapshotError::Storage)?;
    if foreign || (has_temp && copy.query_row(
        "SELECT EXISTS(SELECT 1 FROM temp.sqlite_schema)",
        [], |row| row.get::<_, bool>(0),
    ).map_err(|_| SnapshotError::Storage)?) {
        return Err(SnapshotError::UnsafeSource);
    }
    {
        // Unqualified quick_check initializes SQLite's TEMP database even
        // on an isolated anonymous copy; main.quick_check checks the copied
        // database without changing the constructor's isolation evidence.
        let mut statement = copy
            .prepare("PRAGMA main.quick_check")
            .map_err(|_| SnapshotError::Storage)?;
        let mut rows = statement.query([]).map_err(|_| SnapshotError::Storage)?;
        let first = rows
            .next()
            .map_err(|_| SnapshotError::Storage)?
            .ok_or(SnapshotError::InvalidSnapshot)?;
        if first
            .get::<_, String>(0)
            .map_err(|_| SnapshotError::Storage)?
            != "ok"
            || rows.next().map_err(|_| SnapshotError::Storage)?.is_some()
        {
            return Err(SnapshotError::InvalidSnapshot);
        }
    }
    Ok(())
}

fn copy_bounded_snapshot(source: &Connection, max_bytes: u64) -> Result<Connection, SnapshotError> {
    let mut copy = Connection::open_in_memory().map_err(|_| SnapshotError::Storage)?;
    copy_snapshot_into(source, &mut copy, max_bytes.min(MAX_SNAPSHOT_BYTES))?;
    copy.pragma_update(None, "query_only", true)
        .map_err(|_| SnapshotError::Storage)?;
    if !copy
        .pragma_query_value(None, "query_only", |row| row.get::<_, bool>(0))
        .map_err(|_| SnapshotError::Storage)?
    {
        return Err(SnapshotError::InvalidSnapshot);
    }
    Ok(copy)
}

// Own the actual coherent copy while retaining the exact verified live
// predecessor. No path, owner, raw data or authority is returned.
pub(in super::super::super::super::super) struct SameConnectionSnapshot<
    'a,
    'plan,
    'scope,
    'recovery,
> {
    _recovery: &'recovery PendingBackupRecovery<'a, 'plan, 'scope>,
    _copy: Connection,
}

impl<'a, 'plan, 'scope> PendingBackupRecovery<'a, 'plan, 'scope> {
    pub(in super::super::super::super::super) fn observe_bounded_same_connection_snapshot(
        &self,
    ) -> Result<SameConnectionSnapshot<'a, 'plan, 'scope, '_>, SnapshotError> {
        self.runtime.recheck().map_err(SnapshotError::Runtime)?;
        let scope = &self.runtime.plan.busy.scope;
        let copy = copy_bounded_snapshot(&scope.connection, MAX_SNAPSHOT_BYTES)?;
        // Exact path/descriptor/header/owner checks after all backup steps.
        self.runtime.recheck().map_err(SnapshotError::Runtime)?;
        Ok(SameConnectionSnapshot {
            _recovery: self,
            _copy: copy,
        })
    }
}

#[cfg(test)]
#[path = "private_path_writer_wal_backup_tests.rs"]
mod tests;

#[path = "private_path_writer_wal_backup_destination.rs"]
mod destination;

#[cfg(test)]
#[path = "private_path_writer_wal_backup_destination_tests.rs"]
mod destination_tests;

#[path = "private_path_writer_wal_staged_effect.rs"]
mod staged_wal;

#[cfg(all(test, feature = "audited-writer-sqlite"))]
#[path = "private_path_writer_wal_staged_effect_tests.rs"]
mod staged_wal_tests;

#[cfg(feature = "audited-writer-sqlite")]
pub(crate) use staged_wal::rehearse_restored_writer_stage;

#[cfg(all(feature = "audited-writer-sqlite", feature = "raw-http-transport"))]
pub(crate) use staged_wal::{activate_restored_writer_stage, ActivatedPrimaryStage};
