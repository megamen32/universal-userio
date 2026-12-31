//! Fixed size reservation effect on a pre-owned recording descriptor. The
//! existing caller holds its archive-wide quota lock throughout this call;
//! this function establishes neither that lock nor archive ownership.
use std::{fs::File, io};

const HEADER_BYTES: u64 = 44;
const RESERVATION: u64 = 256 * 1024;
const MAX_CALL_SECONDS: u64 = 7200;
const RATES: &[u32] = &[8000, 12000, 16000, 24000, 32000, 44100, 48000];

fn invalid() -> io::Error {
    io::Error::new(io::ErrorKind::InvalidInput, "archive reservation contract")
}

pub(crate) fn reservation_target(required: u64, rate: u32) -> Option<u64> {
    if !RATES.contains(&rate)
        || required < HEADER_BYTES
        || required % 2 != 0
        || required > HEADER_BYTES + u64::from(rate) * 2 * MAX_CALL_SECONDS
    {
        return None;
    }
    Some(required.div_ceil(RESERVATION) * RESERVATION)
}

/// Confirm the exact admitted growth at the effect boundary and verify the
/// same descriptor afterwards. The caller's already acquired quota lock and
/// original owned writable non-append descriptor are prerequisites.
pub(crate) fn reserve(
    file: &File,
    required: u64,
    expected_current: u64,
    target: u64,
    rate: u32,
) -> io::Result<u64> {
    if reservation_target(required, rate) != Some(target)
        || expected_current > target
        || expected_current % RESERVATION != 0
    {
        return Err(invalid());
    }
    let before = file.metadata()?;
    if !before.is_file() || before.len() != expected_current {
        return Err(invalid());
    }
    if expected_current != target {
        file.set_len(target)?;
    }
    let after = file.metadata()?;
    if !after.is_file() || after.len() != target {
        return Err(invalid());
    }
    Ok(target)
}

#[cfg(test)]
#[path = "archive_track_reservation_tests.rs"]
mod tests;
