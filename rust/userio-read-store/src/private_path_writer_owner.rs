//! Dormant existing-owner preflight on the same path-scoped SQLite connection.
//! A clean rollback-format header must precede any SQL, since even a SELECT
//! could otherwise create WAL sidecars or recover a journal. No ambient
//! caller/owner argument, second DB descriptor, row mutation or admission.
//! Requires the original cooperating same-UID/root path trust assumption.
use super::{PrivateDeploymentPathWriter, PrivatePathWriterError};
use crate::{
    auth_base_schema::validate_existing_owner_catalogue,
    configured_owner_principal::earliest_owner_bootstrap_observation::EARLIEST_CONFIGURED_QUERY,
};
use rusqlite::{ffi, Connection};
use std::{ffi::CStr, ptr};

#[derive(Debug, Eq, PartialEq)]
pub(super) enum ExistingOwnerPreflightError {
    Path(PrivatePathWriterError),
    UnsafeConnection,
    VfsUnavailable,
    VfsPathMoved,
    VfsFileSizeMismatch,
    HeaderUnavailable,
    HeaderUnsupported,
    HeaderChanged,
    UnknownCatalogue,
    StorageUnavailable,
    MissingOwner,
    InvalidOwner,
    AmbiguousOwner,
    NotEarliestOwner,
    OwnerChanged,
}

fn be32(header: &[u8; 100], offset: usize) -> u32 {
    u32::from_be_bytes(
        header[offset..offset + 4]
            .try_into()
            .expect("fixed header range"),
    )
}

/// This is a conservative rollback-journal existing-file gate, not a DB
/// integrity check. Legacy uncertain page-count/header variants are refused.
fn valid_rollback_header(header: &[u8; 100], size: u64) -> bool {
    if &header[..16] != b"SQLite format 3\0"
        || header[18..20] != [1, 1]
        || header[21..24] != [64, 32, 32]
        || header[72..92].iter().any(|b| *b != 0)
    {
        return false;
    }
    let raw = u16::from_be_bytes([header[16], header[17]]);
    let page = if raw == 1 { 65536 } else { u64::from(raw) };
    (512..=65536).contains(&page)
        && page.is_power_of_two()
        && page - u64::from(header[20]) >= 480
        && be32(header, 24) == be32(header, 92)
        && be32(header, 28) != 0
        && page.checked_mul(u64::from(be32(header, 28))) == Some(size)
        && (1..=4).contains(&be32(header, 44))
        && (1..=3).contains(&be32(header, 56))
}

/// Same live main sqlite3_file, documented Unix VFS HAS_MOVED and xFileSize.
/// This is an additional refusal guard, not an OS descriptor adoption or
/// a full device/mount identity proof: the audited Unix implementation
/// compares the retained inode with the current path's inode. The original
/// protected path/mount/proc checks and same-UID/root trust remain necessary.
///
/// SAFETY: handle and file belong to the same live exclusively held
/// connection, on the guarded thread. All method/out pointers are confined
/// to the call and used only through the documented public SQLite ABI.
unsafe fn recheck_main_file(
    handle: *mut ffi::sqlite3,
    file: *mut ffi::sqlite3_file,
    size: u64,
) -> Result<(), ExistingOwnerPreflightError> {
    use ExistingOwnerPreflightError::*;
    let mut retained: *mut ffi::sqlite3_file = ptr::null_mut();
    let mut moved = -1;
    let mut actual_size: ffi::sqlite3_int64 = -1;
    // SAFETY: the retained file table is valid for this live main connection;
    // the file controls write exactly the documented pointer/integer types.
    unsafe {
        if ffi::sqlite3_file_control(
            handle,
            b"main\0".as_ptr().cast(),
            ffi::SQLITE_FCNTL_FILE_POINTER,
            (&mut retained as *mut *mut ffi::sqlite3_file).cast(),
        ) != ffi::SQLITE_OK
            || retained.is_null()
            || retained != file
            || (*retained).pMethods.is_null()
        {
            return Err(VfsUnavailable);
        }
        if ffi::sqlite3_file_control(
            handle,
            b"main\0".as_ptr().cast(),
            ffi::SQLITE_FCNTL_HAS_MOVED,
            (&mut moved as *mut std::ffi::c_int).cast(),
        ) != ffi::SQLITE_OK
        {
            return Err(VfsUnavailable);
        }
        match moved {
            0 => {}
            1 => return Err(VfsPathMoved),
            _ => return Err(VfsUnavailable),
        }
        let filesize = (*(*retained).pMethods).xFileSize.ok_or(VfsUnavailable)?;
        if filesize(retained, &mut actual_size) != ffi::SQLITE_OK {
            return Err(VfsUnavailable);
        }
    }
    if u64::try_from(actual_size).ok() != Some(size) {
        return Err(VfsFileSizeMismatch);
    }
    Ok(())
}

/// The public file-control API supplies the existing main sqlite3_file.
/// Its path/size are rechecked before and after the documented xRead.
/// Called on an exclusive single-thread connection before any SQL and after
/// all statements finish. No raw pointer escapes or becomes an owner proof.
fn read_retained_header(
    db: &Connection,
    size: u64,
) -> Result<[u8; 100], ExistingOwnerPreflightError> {
    use ExistingOwnerPreflightError::*;
    if !db.is_autocommit() {
        return Err(UnsafeConnection);
    }
    let mut vfs: *mut ffi::sqlite3_vfs = ptr::null_mut();
    let mut file: *mut ffi::sqlite3_file = ptr::null_mut();
    let mut header = [0u8; 100];
    // SAFETY: pinned public SQLite FFI; db is live and exclusively retained
    // on the guarded single startup thread. The two out pointers have exactly
    // the documented types. xRead uses the same live main file and a writable
    // buffer of exactly 100 bytes at offset zero. No SQLite operation runs
    // concurrently, no method changes, no close, and no pointer is retained.
    unsafe {
        let handle = db.handle();
        if ffi::sqlite3_file_control(
            handle,
            b"main\0".as_ptr().cast(),
            ffi::SQLITE_FCNTL_VFS_POINTER,
            (&mut vfs as *mut *mut ffi::sqlite3_vfs).cast(),
        ) != ffi::SQLITE_OK
            || vfs.is_null()
            || vfs != ffi::sqlite3_vfs_find(b"unix\0".as_ptr().cast())
            || (*vfs).zName.is_null()
            || CStr::from_ptr((*vfs).zName).to_bytes() != b"unix"
        {
            return Err(VfsUnavailable);
        }
        if ffi::sqlite3_file_control(
            handle,
            b"main\0".as_ptr().cast(),
            ffi::SQLITE_FCNTL_FILE_POINTER,
            (&mut file as *mut *mut ffi::sqlite3_file).cast(),
        ) != ffi::SQLITE_OK
            || file.is_null()
            || (*file).pMethods.is_null()
        {
            return Err(VfsUnavailable);
        }
        let methods = &*(*file).pMethods;
        if !(1..=3).contains(&methods.iVersion) {
            return Err(VfsUnavailable);
        }
        recheck_main_file(handle, file, size)?;
        let read = methods.xRead.ok_or(VfsUnavailable)?;
        if read(file, header.as_mut_ptr().cast(), 100, 0) != ffi::SQLITE_OK {
            return Err(HeaderUnavailable);
        }
        recheck_main_file(handle, file, size)?;
    }
    Ok(header)
}

fn read_existing_header(db: &Connection, size: u64) -> Result<[u8;100], ExistingOwnerPreflightError> {
    let header=read_retained_header(db,size)?;
    if !valid_rollback_header(&header,size) { return Err(ExistingOwnerPreflightError::HeaderUnsupported); }
    Ok(header)
}

#[derive(Eq, PartialEq)]
struct OwnerFacts {
    id: String,
    username: String,
    created_at_bits: u64,
}

/// Reuse the exact existing same-statement earliest/setting query but do not
/// create a service-match receipt or a read-only configured-owner witness.
fn observe_owner(db: &Connection) -> Result<OwnerFacts, ExistingOwnerPreflightError> {
    use ExistingOwnerPreflightError::*;
    validate_existing_owner_catalogue(db).map_err(|_| UnknownCatalogue)?;
    let mut statement = db
        .prepare(EARLIEST_CONFIGURED_QUERY)
        .map_err(|_| StorageUnavailable)?;
    let mut rows = statement.query([]).map_err(|_| StorageUnavailable)?;
    let row = rows
        .next()
        .map_err(|_| StorageUnavailable)?
        .ok_or(MissingOwner)?;
    let requested: Option<String> = row.get(0).map_err(|_| InvalidOwner)?;
    let id: Option<String> = row.get(1).map_err(|_| InvalidOwner)?;
    let username: Option<String> = row.get(2).map_err(|_| InvalidOwner)?;
    let role: Option<String> = row.get(3).map_err(|_| InvalidOwner)?;
    let earliest: Option<String> = row.get(4).map_err(|_| InvalidOwner)?;
    let created: Option<f64> = row.get(5).map_err(|_| InvalidOwner)?;
    let ties: i64 = row.get(6).map_err(|_| InvalidOwner)?;
    if rows.next().map_err(|_| StorageUnavailable)?.is_some() {
        return Err(AmbiguousOwner);
    }
    let (Some(requested), Some(id), Some(username), Some(role), Some(earliest), Some(created)) =
        (requested, id, username, role, earliest, created)
    else {
        return Err(MissingOwner);
    };
    if requested != id
        || role != "owner"
        || !created.is_finite()
        || [&id, &username, &earliest]
            .iter()
            .any(|value| value.trim().is_empty() || value.chars().any(char::is_control))
    {
        return Err(InvalidOwner);
    }
    if ties != 1 {
        return Err(AmbiguousOwner);
    }
    if earliest != id {
        return Err(NotEarliestOwner);
    }
    Ok(OwnerFacts {
        id,
        username,
        created_at_bits: created.to_bits(),
    })
}

/// A borrowed observation only. No connection/owner getter, principal,
/// bootstrap repair, journal policy, migration/commit, or activation.
pub(super) struct ExistingOwnerPreflight<'a> {
    scope: &'a PrivateDeploymentPathWriter,
    facts: OwnerFacts,
    header: [u8; 100],
}

impl PrivateDeploymentPathWriter {
    pub(super) fn observe_existing_owner(
        &self,
    ) -> Result<ExistingOwnerPreflight<'_>, ExistingOwnerPreflightError> {
        use ExistingOwnerPreflightError::*;
        self.recheck_path_scope().map_err(Path)?;
        let header = read_existing_header(&self.connection, self.facts.file_size)?;
        self.recheck_path_scope().map_err(Path)?;
        let facts = observe_owner(&self.connection)?;
        self.recheck_path_scope().map_err(Path)?;
        if read_existing_header(&self.connection, self.facts.file_size)? != header {
            return Err(HeaderChanged);
        }
        self.recheck_path_scope().map_err(Path)?;
        Ok(ExistingOwnerPreflight {
            scope: self,
            facts,
            header,
        })
    }
}

impl ExistingOwnerPreflight<'_> {
    /// Require the same borrowed connection and exact unchanged header and
    /// identity before a future reviewed consumer; no new authority follows.
    pub(super) fn recheck(&self) -> Result<(), ExistingOwnerPreflightError> {
        let now = self.scope.observe_existing_owner()?;
        if now.header != self.header {
            return Err(ExistingOwnerPreflightError::HeaderChanged);
        }
        if now.facts != self.facts {
            return Err(ExistingOwnerPreflightError::OwnerChanged);
        }
        Ok(())
    }
}

#[path = "private_path_writer_busy_policy.rs"]
#[allow(dead_code)]
mod busy_policy;
#[cfg(feature = "audited-writer-sqlite")]
pub(crate) use busy_policy::audited_writer_sqlite_compiled_check;

#[cfg(test)]
#[path = "private_path_writer_owner_tests.rs"]
mod tests;

#[cfg(feature = "audited-writer-sqlite")]
pub(crate) use busy_policy::rehearse_restored_writer_stage;

#[cfg(all(feature = "audited-writer-sqlite", feature = "raw-http-transport"))]
pub(crate) use busy_policy::{activate_restored_writer_stage, ActivatedPrimaryStage};
