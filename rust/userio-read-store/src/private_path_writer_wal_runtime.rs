//! Observe necessary runtime compatibility for the audited WAL transition.
//! This is not a binary/build attestation: the current read-store links
//! system SQLite, and public compile diagnostics do not enumerate every
//! possible preprocessor choice or identify a reviewed deployment artifact.
//! No journal mutation, new connection, file method execution or grant.
use super::super::BusyPolicyError;
use super::{PendingWalTransition, AUDITED_SQLITE_SOURCE_ID, AUDITED_SQLITE_VERSION};
use rusqlite::{ffi, Connection};
use std::{
    collections::BTreeMap,
    ffi::{CStr, CString},
    ptr,
};

const REQUIRED: &[(&str, Option<&str>)] = &[
    ("THREADSAFE", Some("1")),
    ("MUTEX_PTHREADS", None),
    ("ENABLE_LOCKING_STYLE", Some("0")),
    ("DEFAULT_SYNCHRONOUS", Some("2")),
];
// Alternate pager/locking/durability implementations or unavailable WAL
// and diagnostic facilities are outside the audited narrow normal Unix
// rollback-to-WAL branch. No negative assumption from an empty option list.
const FORBIDDEN: &[&str] = &[
    "OMIT_WAL",
    "OMIT_DISKIO",
    "OMIT_PRAGMA",
    "OMIT_PAGER_PRAGMAS",
    "OMIT_COMPILEOPTION_DIAGS",
    "NO_SYNC",
    "DISABLE_DIRSYNC",
    "ENABLE_ATOMIC_WRITE",
    "ENABLE_BATCH_ATOMIC_WRITE",
    "ENABLE_SETLK_TIMEOUT",
    "ENABLE_8_3_NAMES",
    "UNLINK_AFTER_CLOSE",
    "MUTEX_NOOP",
    "MUTEX_OMIT",
    "MUTEX_W32",
    "TEST",
];

type Options = BTreeMap<String, Option<String>>;

#[derive(Debug, Eq, PartialEq)]
pub(in super::super::super::super) enum RuntimeIdentityError {
    Retained(BusyPolicyError),
    VersionUnreviewed,
    SourceUnreviewed,
    DiagnosticsUnavailable,
    DiagnosticsInconsistent,
    UnsupportedCompileOptions,
    UnsupportedVfs,
    UnsupportedConnectionSettings,
    RuntimeChanged,
}

fn parse_options(raw: &[String]) -> Result<Options, RuntimeIdentityError> {
    use RuntimeIdentityError::*;
    if raw.is_empty() || raw.len() > 512 {
        return Err(DiagnosticsUnavailable);
    }
    let mut options = Options::new();
    for option in raw {
        if option.len() > 256 || !option.is_ascii() || option.bytes().any(|b| b.is_ascii_control())
        {
            return Err(DiagnosticsInconsistent);
        }
        let (key, value) = match option.split_once('=') {
            Some((key, value)) if !value.is_empty() => (key, Some(value.to_owned())),
            Some(_) => return Err(DiagnosticsInconsistent),
            None => (option.as_str(), None),
        };
        if key.is_empty()
            || !key
                .bytes()
                .all(|b| b.is_ascii_uppercase() || b.is_ascii_digit() || b == b'_')
        {
            return Err(DiagnosticsInconsistent);
        }
        if options.insert(key.to_owned(), value).is_some() {
            return Err(DiagnosticsInconsistent);
        }
    }
    for (key, value) in REQUIRED {
        if options.get(*key).map(|v| v.as_deref()) != Some(*value) {
            return Err(UnsupportedCompileOptions);
        }
    }
    if FORBIDDEN.iter().any(|key| options.contains_key(*key)) {
        return Err(UnsupportedCompileOptions);
    }
    if let Some(value) = options.get("DEFAULT_LOCKING_MODE") {
        if value.as_deref() != Some("0") {
            return Err(UnsupportedCompileOptions);
        }
    }
    Ok(options)
}

fn check_projection(
    version: i32,
    source: &str,
    threadsafe: i32,
    raw: &[String],
) -> Result<Options, RuntimeIdentityError> {
    use RuntimeIdentityError::*;
    if version != AUDITED_SQLITE_VERSION as i32 {
        return Err(VersionUnreviewed);
    }
    if source != AUDITED_SQLITE_SOURCE_ID {
        return Err(SourceUnreviewed);
    }
    if threadsafe != 1 {
        return Err(UnsupportedCompileOptions);
    }
    parse_options(raw)
}

fn used(name: &str) -> Result<bool, RuntimeIdentityError> {
    let name = CString::new(name).map_err(|_| RuntimeIdentityError::DiagnosticsInconsistent)?;
    // SAFETY: documented library metadata API, valid NUL-terminated option.
    match unsafe { ffi::sqlite3_compileoption_used(name.as_ptr()) } {
        0 => Ok(false),
        1 => Ok(true),
        _ => Err(RuntimeIdentityError::DiagnosticsInconsistent),
    }
}

/// Actual runtime reports, neither a caller-supplied version nor a linked
/// artifact hash. Enumeration must terminate and agree with the documented
/// compileoption_used predicate even for every forbidden key.
fn read_runtime_identity() -> Result<Options, RuntimeIdentityError> {
    use RuntimeIdentityError::*;
    // SAFETY: these documented no-argument metadata calls have no database
    // effect. The sourceid pointer is SQLite-owned static NUL-terminated text.
    let (version, threadsafe, source) = unsafe {
        (
            ffi::sqlite3_libversion_number(),
            ffi::sqlite3_threadsafe(),
            ffi::sqlite3_sourceid(),
        )
    };
    if version != AUDITED_SQLITE_VERSION as i32 {
        return Err(VersionUnreviewed);
    }
    if source.is_null() {
        return Err(SourceUnreviewed);
    }
    // SAFETY: checked non-null SQLite-owned static sourceid pointer.
    let source = unsafe { CStr::from_ptr(source) }
        .to_str()
        .map_err(|_| SourceUnreviewed)?;
    if source != AUDITED_SQLITE_SOURCE_ID {
        return Err(SourceUnreviewed);
    }
    let mut raw = Vec::new();
    for index in 0..=512 {
        // SAFETY: documented bounded index query; SQLite returns NULL
        // at the end or static NUL-terminated text belonging to the library.
        let option = unsafe { ffi::sqlite3_compileoption_get(index) };
        if option.is_null() {
            break;
        }
        if index == 512 {
            return Err(DiagnosticsUnavailable);
        }
        // SAFETY: non-null static compile option pointer from SQLite.
        raw.push(
            unsafe { CStr::from_ptr(option) }
                .to_str()
                .map_err(|_| DiagnosticsInconsistent)?
                .to_owned(),
        );
    }
    let options = check_projection(version, source, threadsafe, &raw)?;
    for reported in &raw {
        if !used(reported)? {
            return Err(DiagnosticsInconsistent);
        }
    }
    for key in FORBIDDEN {
        if used(key)? {
            return Err(DiagnosticsInconsistent);
        }
    }
    Ok(options)
}

// Only binary-build diagnostics. No DB, connection, descriptor, principal
// or transition capability can cross this re-export.
#[cfg(feature = "audited-writer-sqlite")]
pub(crate) fn audited_writer_sqlite_compiled_check() -> bool {
    read_runtime_identity().is_ok()
}

/// Inspect only public VFS/file-method tables for the already retained
/// main connection. All function pointers necessary for POSIX locking and
/// WAL shared-memory support must exist; none of those methods is invoked.
/// A matching registration and interface alone is not binary attestation.
fn check_retained_vfs(db: &Connection) -> Result<(), RuntimeIdentityError> {
    use RuntimeIdentityError::*;
    let mut vfs: *mut ffi::sqlite3_vfs = ptr::null_mut();
    let mut file: *mut ffi::sqlite3_file = ptr::null_mut();
    // SAFETY: existing guarded single-thread db handle, documented public
    // file-control out pointers. Tables belong to the live SQLite handles.
    // No method pointer escapes or is called, no new file handle acquired.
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
        {
            return Err(UnsupportedVfs);
        }
        let vfs = &*vfs;
        if vfs.iVersion != 3
            || vfs.zName.is_null()
            || CStr::from_ptr(vfs.zName).to_bytes() != b"unix"
            || vfs.szOsFile < std::mem::size_of::<ffi::sqlite3_file>() as i32
            || vfs.mxPathname <= 0
            || vfs.xOpen.is_none()
            || vfs.xDelete.is_none()
            || vfs.xAccess.is_none()
            || vfs.xFullPathname.is_none()
        {
            return Err(UnsupportedVfs);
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
            return Err(UnsupportedVfs);
        }
        let methods = &*(*file).pMethods;
        // The audited Unix posixIoMethods uses version 3 and the complete
        // locking and SHM table; unix-none has no xShmMap.
        if methods.iVersion != 3
            || methods.xClose.is_none()
            || methods.xRead.is_none()
            || methods.xWrite.is_none()
            || methods.xTruncate.is_none()
            || methods.xSync.is_none()
            || methods.xFileSize.is_none()
            || methods.xLock.is_none()
            || methods.xUnlock.is_none()
            || methods.xCheckReservedLock.is_none()
            || methods.xFileControl.is_none()
            || methods.xSectorSize.is_none()
            || methods.xDeviceCharacteristics.is_none()
            || methods.xShmMap.is_none()
            || methods.xShmLock.is_none()
            || methods.xShmBarrier.is_none()
            || methods.xShmUnmap.is_none()
            || methods.xFetch.is_none()
            || methods.xUnfetch.is_none()
        {
            return Err(UnsupportedVfs);
        }
    }
    Ok(())
}

fn check_connection_settings(db: &Connection) -> Result<(), RuntimeIdentityError> {
    use RuntimeIdentityError::*;
    let locking: String = db
        .pragma_query_value(None, "locking_mode", |r| r.get(0))
        .map_err(|_| UnsupportedConnectionSettings)?;
    let sync: i64 = db
        .pragma_query_value(None, "synchronous", |r| r.get(0))
        .map_err(|_| UnsupportedConnectionSettings)?;
    if locking != "normal" || sync != 2 || !db.is_autocommit() {
        return Err(UnsupportedConnectionSettings);
    }
    Ok(())
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(in super::super::super::super) enum RuntimeIdentityBlocker {
    MissingReviewedBuildManifest,
}

/// Still a private borrowed necessary-condition observation. Exact sourceid
/// plus reported options cannot prove the identity of the deployed artifact.
/// The original MissingExactRuntimeBuild and all activation blockers remain.
pub(in super::super::super::super) struct RuntimeIdentityObservation<'a, 'scope> {
    plan: &'a PendingWalTransition<'scope>,
    options: Options,
}

impl<'scope> PendingWalTransition<'scope> {
    pub(in super::super::super::super) fn observe_runtime_identity(
        &self,
    ) -> Result<RuntimeIdentityObservation<'_, 'scope>, RuntimeIdentityError> {
        self.busy
            .recheck()
            .map_err(RuntimeIdentityError::Retained)?;
        let options = read_runtime_identity()?;
        check_retained_vfs(&self.busy.scope.connection)?;
        check_connection_settings(&self.busy.scope.connection)?;
        self.busy
            .recheck()
            .map_err(RuntimeIdentityError::Retained)?;
        Ok(RuntimeIdentityObservation {
            plan: self,
            options,
        })
    }
}
impl RuntimeIdentityObservation<'_, '_> {
    pub(in super::super::super::super) fn blocked(&self) -> RuntimeIdentityBlocker {
        RuntimeIdentityBlocker::MissingReviewedBuildManifest
    }
    pub(in super::super::super::super) fn recheck(&self) -> Result<(), RuntimeIdentityError> {
        let now = self.plan.observe_runtime_identity()?;
        if now.options != self.options {
            return Err(RuntimeIdentityError::RuntimeChanged);
        }
        Ok(())
    }
}

#[path = "private_path_writer_wal_backup.rs"]
#[allow(dead_code)]
mod backup_recovery;

#[cfg(test)]
#[path = "private_path_writer_wal_runtime_tests.rs"]
mod tests;

#[cfg(feature = "audited-writer-sqlite")]
pub(crate) use backup_recovery::rehearse_restored_writer_stage;

#[cfg(all(feature = "audited-writer-sqlite", feature = "raw-http-transport"))]
pub(crate) use backup_recovery::{activate_restored_writer_stage, ActivatedPrimaryStage};
