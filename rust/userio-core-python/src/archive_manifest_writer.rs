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
    write_exclusive(file, payload, MAX_MANIFEST_BYTES as u64, false, false)
}

/// Existing transcription archive has a 5GiB quota, not the tiny manifest
/// shape. The caller must retain the actual archive lock and quota reservation.
pub(crate) fn write_artifact(file: &File, payload: &[u8]) -> io::Result<u64> {
    write_exclusive(file, payload, 5 * 1024u64.pow(3), true, true)
}

/// Existing SDK private turn history is limited to 8MiB by its own IPC
/// contract. This accepts only the caller-reserved temp descriptor.
pub(crate) fn write_sdk_history(file: &File, payload: &[u8]) -> io::Result<u64> {
    write_exclusive(file, payload, 8 * 1024u64.pow(2), false, true)
}

fn write_exclusive(
    file: &File,
    payload: &[u8],
    limit: u64,
    allow_empty: bool,
    verify_bytes: bool,
) -> io::Result<u64> {
    if (!allow_empty && payload.is_empty()) || payload.len() as u64 > limit {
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
    if verify_bytes {
        let mut buffer = [0u8; 65536];
        for (index, chunk) in payload.chunks(buffer.len()).enumerate() {
            let observed = &mut buffer[..chunk.len()];
            file.read_exact_at(observed, (index as u64) * 65536)?;
            if &*observed != chunk {
                return Err(invalid());
            }
        }
    }
    Ok(size)
}

#[cfg(test)]
#[path = "archive_manifest_writer_tests.rs"]
mod tests;
