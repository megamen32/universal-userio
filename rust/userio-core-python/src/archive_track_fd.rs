//! Fixed same-open archive WAV header effect for the existing authorized
//! caller. The caller retains directory/name identity checks and all archive
//! ownership/claim decisions. No path, PCM, open, or new owner authority here.
use std::{
    fs::{File, Metadata},
    io,
    os::unix::fs::{FileExt, MetadataExt},
};

const HEADER_BYTES: u64 = 44;
const MAX_SECONDS: u64 = 7200;
const RATES: &[u32] = &[8000, 12000, 16000, 24000, 32000, 44100, 48000];

pub(crate) struct HeaderObservation {
    pub(crate) header: [u8; HEADER_BYTES as usize],
    pub(crate) initial_file_bytes: u64,
}

fn same_file(before: &Metadata, after: &Metadata) -> bool {
    after.is_file()
        && before.dev() == after.dev()
        && before.ino() == after.ino()
        && before.len() == after.len()
        && before.mtime() == after.mtime()
        && before.mtime_nsec() == after.mtime_nsec()
}

pub(crate) fn read_header(
    file: &File,
    manifest_rate: Option<u32>,
) -> io::Result<Option<HeaderObservation>> {
    if manifest_rate.is_some_and(|rate| !RATES.contains(&rate)) {
        return Ok(None);
    }
    let before = file.metadata()?;
    let cap = HEADER_BYTES + u64::from(manifest_rate.unwrap_or(48000)) * 2 * MAX_SECONDS;
    if !before.is_file() || !(HEADER_BYTES..=cap).contains(&before.len()) {
        return Ok(None);
    }
    let mut header = [0; HEADER_BYTES as usize];
    // Positional IO reads exactly the bounded header, never PCM, and does not
    // change the original descriptor offset inherited from the Python caller.
    if let Err(error) = file.read_exact_at(&mut header, 0) {
        if error.kind() == io::ErrorKind::UnexpectedEof {
            return Ok(None);
        }
        return Err(error);
    }
    if !same_file(&before, &file.metadata()?) {
        return Ok(None);
    }
    Ok(Some(HeaderObservation {
        header,
        initial_file_bytes: before.len(),
    }))
}

#[cfg(test)]
#[path = "archive_track_fd_tests.rs"]
mod tests;
