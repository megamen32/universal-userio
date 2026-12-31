//! Actual SQLite mode effect for a preselected disposable migration stage.
//! Keep the connection, create its durable backup, execute one WAL change
//! and read the actual header/descriptor/sidecars. Even the checked stage is
//! not a live deployment writer: independent activation, exclusive cutover,
//! restore receipt and operation admission are still separate obligations.
use super::super::super::super::super::super::super::identity;
use super::super::super::super::super::super::{
    filesystem_type, inspect_private_main, inspect_private_path, matching_inode_descriptors,
    observe_main_database_descriptor, same_metadata, statx_metadata, statx_metadata_at,
    MountPathIdentity, PrivatePathFacts, RetainedDatabaseDescriptor, SelectedWriterStartup,
};
use super::super::super::super::super::{read_existing_header, read_retained_header};
use super::super::super::{
    classify_shape, ExpectedWalHeader, ProjectedSidecar, ProjectedTransitionState,
    ProjectedWalOutcome, AUDITED_SQLITE_SOURCE_ID, AUDITED_SQLITE_VERSION, EXACT_WAL_COMMAND,
};
use super::destination::{write_durable_candidate, DurableSnapshotCandidate, DurableSnapshotError};
use super::{check_snapshot_integrity, copy_snapshot_into, MAX_SNAPSHOT_BYTES};
use crate::auth_base_schema::{stage_auth_schema, AuthBaseSchemaError};
use crate::ordinary_base_order_observation::{
    postbase::IncompletePostBase, stage_ordinary_base, OrdinaryBaseObservationError,
};
use crate::writer_connection_policy::SelectedPolicy;
use rusqlite::Connection;
use std::{
    ffi::{CStr, OsString},
    fs,
    io::ErrorKind,
    path::{Path, PathBuf},
};

#[derive(Debug, PartialEq, Eq)]
pub(super) enum StagedWalError {
    BeforeRefused,
    BackupRefused,
    IndeterminateNeverRetry,
}
use StagedWalError::*;

pub(super) struct StagedWal {
    pub(super) connection: Connection,
    pub(super) backup: DurableSnapshotCandidate,
    selected: SelectedWriterStartup,
    before: PrivatePathFacts,
    descriptor: RetainedDatabaseDescriptor,
    header: [u8; 100],
    expected: ExpectedWalHeader,
}

fn basic_selected_source(db: &Connection, selected: &SelectedWriterStartup) -> bool {
    db.is_autocommit()
        && db.path() == selected.absolute.to_str()
        && db.is_readonly("main").ok() == Some(false)
}
fn selected_source_ok(db: &Connection, selected: &SelectedWriterStartup, busy: i64) -> bool {
    if !basic_selected_source(db, selected) {
        return false;
    }
    let alone = db
        .query_row(
            "SELECT count(*)=1 AND sum(name='main')=1 FROM pragma_database_list",
            [],
            |r| r.get::<_, bool>(0),
        )
        .ok()
        == Some(true);
    let string = |name| {
        db.pragma_query_value(None, name, |r| r.get::<_, String>(0))
            .ok()
    };
    let integer = |name| {
        db.pragma_query_value(None, name, |r| r.get::<_, i64>(0))
            .ok()
    };
    alone
        && string("journal_mode").as_deref() == Some("delete")
        && string("locking_mode").as_deref() == Some("normal")
        && integer("synchronous") == Some(2)
        && integer("query_only") == Some(0)
        && integer("busy_timeout") == Some(busy)
        && rusqlite::version_number() == AUDITED_SQLITE_VERSION as i32
        && db
            .query_row("SELECT sqlite_source_id()", [], |r| r.get::<_, String>(0))
            .ok()
            .as_deref()
            == Some(AUDITED_SQLITE_SOURCE_ID)
}

fn same_rollback_source(
    db: &Connection,
    selected: &SelectedWriterStartup,
    facts: &PrivatePathFacts,
    descriptor: &RetainedDatabaseDescriptor,
    header: &[u8; 100],
    busy: i64,
) -> bool {
    if !basic_selected_source(db, selected) {
        return false;
    }
    let observe = || {
        inspect_private_path(selected).ok().as_ref() == Some(facts)
            && observe_main_database_descriptor(facts).ok().as_ref() == Some(descriptor)
            && read_existing_header(db, facts.file_size).ok().as_ref() == Some(header)
    };
    // Raw rollback header and protected same-open observation precede SQL.
    observe() && selected_source_ok(db, selected, busy) && observe()
}

fn suffix_path(path: &Path, suffix: &str) -> PathBuf {
    let mut n = OsString::from(path.as_os_str());
    n.push(suffix);
    n.into()
}
fn absent(path: &Path) -> Result<bool, StagedWalError> {
    match fs::symlink_metadata(path) {
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(true),
        Ok(_) => Ok(false),
        Err(_) => Err(IndeterminateNeverRetry),
    }
}
#[derive(Eq, PartialEq)]
struct ObservedSidecar {
    metadata: MountPathIdentity,
    links: u32,
    size: u64,
    descriptors: usize,
}
impl ObservedSidecar {
    fn projected(&self) -> ProjectedSidecar<'_> {
        ProjectedSidecar {
            metadata: &self.metadata,
            links: self.links,
            size: self.size,
            matching_own_descriptors: self.descriptors,
        }
    }
}
fn observe_sidecar(path: &Path) -> Result<Option<ObservedSidecar>, StagedWalError> {
    let metadata = match fs::symlink_metadata(path) {
        Err(e) if e.kind() == ErrorKind::NotFound => return Ok(None),
        Ok(m) if m.is_file() => m,
        _ => return Err(IndeterminateNeverRetry),
    };
    let identity = identity(&metadata);
    let stat = statx_metadata(path).map_err(|_| IndeterminateNeverRetry)?;
    if !same_metadata(&identity, &stat) {
        return Err(IndeterminateNeverRetry);
    }
    let fds = matching_inode_descriptors(&identity).map_err(|_| IndeterminateNeverRetry)?;
    let [fd] = fds.as_slice() else {
        return Err(IndeterminateNeverRetry);
    };
    let actual = statx_metadata_at(
        *fd,
        CStr::from_bytes_with_nul(b"\0").expect("fixed empty path"),
        libc::AT_EMPTY_PATH | libc::AT_NO_AUTOMOUNT,
    )
    .map_err(|_| IndeterminateNeverRetry)?;
    if !same_metadata(&identity, &actual)
        || actual.stx_mnt_id != stat.stx_mnt_id
        || actual.stx_size != stat.stx_size
        || actual.stx_nlink != stat.stx_nlink
    {
        return Err(IndeterminateNeverRetry);
    }
    let metadata = MountPathIdentity {
        path: identity,
        mount_id: stat.stx_mnt_id,
        filesystem: filesystem_type(path).map_err(|_| IndeterminateNeverRetry)?,
    };
    Ok(Some(ObservedSidecar {
        metadata,
        links: stat.stx_nlink,
        size: stat.stx_size,
        descriptors: fds.len(),
    }))
}

fn verify_wal_shape(
    db: &Connection,
    selected: &SelectedWriterStartup,
    before: &PrivatePathFacts,
    descriptor: &RetainedDatabaseDescriptor,
    header: &[u8; 100],
    expected: &ExpectedWalHeader,
) -> Result<(), StagedWalError> {
    let now = inspect_private_main(selected).map_err(|_| IndeterminateNeverRetry)?;
    if &now != before || observe_main_database_descriptor(&now).ok().as_ref() != Some(descriptor) {
        return Err(IndeterminateNeverRetry);
    }
    let mode = db
        .pragma_query_value(None, "journal_mode", |r| r.get::<_, String>(0))
        .map_err(|_| IndeterminateNeverRetry)?;
    let actual = read_retained_header(db, now.file_size).map_err(|_| IndeterminateNeverRetry)?;
    let wal_path = suffix_path(&selected.absolute, "-wal");
    let shm_path = suffix_path(&selected.absolute, "-shm");
    let journal_path = suffix_path(&selected.absolute, "-journal");
    let wal = observe_sidecar(&wal_path)?;
    let shm = observe_sidecar(&shm_path)?;
    if wal.is_none() || shm.is_none() {
        return Err(IndeterminateNeverRetry);
    }
    let state = ProjectedTransitionState {
        main: &now,
        header: &actual,
        journal_present: !absent(&journal_path)?,
        wal: wal.as_ref().map(ObservedSidecar::projected),
        shm: shm.as_ref().map(ObservedSidecar::projected),
        reported_mode: Some(&mode),
    };
    if classify_shape(header, expected, before, &state)
        != ProjectedWalOutcome::ProjectedWalShapeUnverified
        || inspect_private_main(selected).ok().as_ref() != Some(before)
        || observe_main_database_descriptor(before).ok().as_ref() != Some(descriptor)
        || read_retained_header(db, before.file_size).ok().as_ref() != Some(&actual)
        || observe_sidecar(&wal_path)? != wal
        || observe_sidecar(&shm_path)? != shm
        || !absent(&journal_path)?
    {
        return Err(IndeterminateNeverRetry);
    }
    Ok(())
}

// Consume only a separately selected *staged* SQLite connection; no owner
// principal, real deployment admission or capability is issued here. The
// production cutover must bind a protected staged destination and actual
// exclusive writer/restore authority before using this private operation.
fn stage_wal_after_backup(
    connection: Connection,
    selected: SelectedWriterStartup,
    backup_dir: &Path,
    stamp: u64,
    policy: SelectedPolicy,
) -> Result<StagedWal, StagedWalError> {
    let (busy, checkpoint, limit) = policy.selected_values();
    if !basic_selected_source(&connection, &selected) {
        return Err(BeforeRefused);
    }
    let before = inspect_private_path(&selected).map_err(|_| BeforeRefused)?;
    let descriptor = observe_main_database_descriptor(&before).map_err(|_| BeforeRefused)?;
    let header = read_existing_header(&connection, before.file_size).map_err(|_| BeforeRefused)?;
    let verify =
        || same_rollback_source(&connection, &selected, &before, &descriptor, &header, busy);
    if !verify() {
        return Err(BeforeRefused);
    }
    // Real same-source backup/receipt first, verified twice around the copy.
    let backup = write_durable_candidate(&connection, backup_dir, stamp, before.file_size, || {
        if verify() {
            Ok(())
        } else {
            Err(DurableSnapshotError::SourceChanged)
        }
    })
    .map_err(|_| BackupRefused)?;
    if !verify() {
        return Err(BeforeRefused);
    }
    let expected = ExpectedWalHeader::from_rollback(&header);
    // This is the single mode mutation. Every failure after starting must
    // drop the stage and use the external recovery workflow, never retry.
    let mode = connection
        .query_row(EXACT_WAL_COMMAND, [], |r| r.get::<_, String>(0))
        .map_err(|_| IndeterminateNeverRetry)?;
    if mode != "wal" {
        return Err(IndeterminateNeverRetry);
    }
    connection
        .execute_batch("PRAGMA synchronous=NORMAL")
        .map_err(|_| IndeterminateNeverRetry)?;
    connection
        .pragma_update(None, "wal_autocheckpoint", checkpoint)
        .map_err(|_| IndeterminateNeverRetry)?;
    connection
        .pragma_update(None, "journal_size_limit", limit)
        .map_err(|_| IndeterminateNeverRetry)?;
    let integer = |name| {
        connection
            .pragma_query_value(None, name, |r| r.get::<_, i64>(0))
            .map_err(|_| IndeterminateNeverRetry)
    };
    if integer("busy_timeout")? != busy
        || integer("synchronous")? != 1
        || integer("wal_autocheckpoint")? != checkpoint
        || integer("journal_size_limit")? != limit
    {
        return Err(IndeterminateNeverRetry);
    }
    // A schema-only read initializes SQLite's WAL/SHM pair without writing
    // a WAL frame; observe both retained sidecars before any stage migration.
    let _: i64 = connection
        .query_row("SELECT count(*) FROM main.sqlite_schema", [], |row| {
            row.get(0)
        })
        .map_err(|_| IndeterminateNeverRetry)?;
    verify_wal_shape(
        &connection,
        &selected,
        &before,
        &descriptor,
        &header,
        &expected,
    )?;
    Ok(StagedWal {
        connection,
        backup,
        selected,
        before,
        descriptor,
        header,
        expected,
    })
}

/// An actual rollback-only constructor rehearsal from the retained stage.
/// All current migration helpers still independently refuse file-backed
/// transactions. No constructor marker, activation or write capability.
#[derive(Debug)]
pub(super) enum StagedRehearsalError {
    StageChanged,
    Snapshot,
    Auth(AuthBaseSchemaError),
    Ordinary(OrdinaryBaseObservationError),
}
impl StagedWal {
    fn recheck_pristine(&self) -> Result<(), StagedRehearsalError> {
        if !basic_selected_source(&self.connection, &self.selected) {
            return Err(StagedRehearsalError::StageChanged);
        }
        let alone = self
            .connection
            .query_row(
                "SELECT count(*)=1 AND sum(name='main')=1 FROM pragma_database_list",
                [],
                |r| r.get::<_, bool>(0),
            )
            .ok()
            == Some(true);
        if !alone {
            return Err(StagedRehearsalError::StageChanged);
        }
        verify_wal_shape(
            &self.connection,
            &self.selected,
            &self.before,
            &self.descriptor,
            &self.header,
            &self.expected,
        )
        .map_err(|_| StagedRehearsalError::StageChanged)
    }

    pub(super) fn rehearse_constructor(&self) -> Result<IncompletePostBase, StagedRehearsalError> {
        use StagedRehearsalError::*;
        self.recheck_pristine()?;
        let mut copy = Connection::open_in_memory().map_err(|_| Snapshot)?;
        copy_snapshot_into(&self.connection, &mut copy, MAX_SNAPSHOT_BYTES)
            .map_err(|_| Snapshot)?;
        self.recheck_pristine()?;
        let marker = |db: &Connection| {
            db.pragma_query_value(None, "user_version", |r| r.get::<_, i64>(0))
                .map_err(|_| Snapshot)
        };
        let source_marker = marker(&self.connection)?;
        if marker(&copy)? != source_marker {
            return Err(Snapshot);
        }
        let catalogue = |db: &Connection| -> Result<
            Vec<(String, String, String, Option<String>)>,
            StagedRehearsalError,
        > {
            let mut query = db
                .prepare("SELECT type,name,tbl_name,sql FROM main.sqlite_schema ORDER BY type,name")
                .map_err(|_| Snapshot)?;
            let rows = query
                .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))
                .map_err(|_| Snapshot)?;
            rows.collect::<rusqlite::Result<Vec<_>>>()
                .map_err(|_| Snapshot)
        };
        let before = catalogue(&copy)?;
        if catalogue(&self.connection)? != before {
            return Err(Snapshot);
        }
        let mut tx = copy
            .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
            .map_err(|_| Snapshot)?;
        tx.set_drop_behavior(rusqlite::DropBehavior::Rollback);
        stage_auth_schema(&mut tx).map_err(Auth)?;
        let result = stage_ordinary_base(tx)
            .map_err(Ordinary)?
            .stage_additives()
            .map_err(Ordinary)?
            .stage_postbase_fixed()
            .map_err(Ordinary)?
            .rollback()
            .map_err(Ordinary)?;
        check_snapshot_integrity(&copy).map_err(|_| Snapshot)?;
        if catalogue(&copy)? != before || marker(&copy)? != source_marker {
            return Err(Snapshot);
        }
        self.recheck_pristine()?;
        if catalogue(&self.connection)? != before || marker(&self.connection)? != source_marker {
            return Err(StageChanged);
        }
        Ok(result)
    }
}

#[cfg(all(test, feature = "audited-writer-sqlite"))]
pub(super) fn stage_fixture_wal(
    connection: Connection,
    path: &Path,
    backup_dir: &Path,
    stamp: u64,
    policy: SelectedPolicy,
) -> Result<StagedWal, StagedWalError> {
    // Only the synthetic fixture constructs a selection directly. It carries
    // no deployment admission and is never compiled into a normal runtime.
    use super::super::super::super::super::super::effective_process;
    stage_wal_after_backup(
        connection,
        SelectedWriterStartup {
            absolute: path.to_owned(),
            owner: effective_process(),
        },
        backup_dir,
        stamp,
        policy,
    )
}
