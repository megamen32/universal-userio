//! Write and sync the existing recorder's exclusive manifest temp file.
//! Archive ownership, quota lock, rename and directory fsync stay with the
//! original caller. No path, credential, or publication authority.
use std::{
    fs::{File, Metadata},
    io,
    os::unix::fs::{FileExt, MetadataExt},
};

// Three 512-character peer fields can expand to six JSON bytes per
// character. Together with bounded failure and fixed manifest metadata,
// the existing recorder's worst-case payload fits within this limit.
pub(crate) const MAX_MANIFEST_BYTES: usize = 16 * 1024;

fn invalid() -> io::Error {
    io::Error::new(
        io::ErrorKind::InvalidInput,
        "archive manifest temp contract",
    )
}

fn exclusive_private(metadata: &Metadata, size: u64) -> bool {
    metadata.is_file()
        && metadata.len() == size
        && metadata.mode() & 0o7777 == 0o600
        && metadata.nlink() == 1
}

pub(crate) fn write_manifest(file: &File, payload: &[u8]) -> io::Result<u64> {
    if payload.is_empty() || payload.len() > MAX_MANIFEST_BYTES {
        return Err(invalid());
    }
    let before = file.metadata()?;
    if !exclusive_private(&before, 0) {
        return Err(invalid());
    }
    file.write_all_at(payload, 0)?;
    file.sync_all()?;
    let size = payload.len() as u64;
    let after = file.metadata()?;
    if !exclusive_private(&after, size)
        || before.dev() != after.dev()
        || before.ino() != after.ino()
    {
        return Err(invalid());
    }
    Ok(size)
}

#[cfg(test)]
#[path = "archive_manifest_writer_tests.rs"]
mod tests;
