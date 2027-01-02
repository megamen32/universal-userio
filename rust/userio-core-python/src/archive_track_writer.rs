//! Fixed mono PCM16 output driver for the already-owned, reserved recorder
//! descriptor. No path, owner lookup, quota allocation or publish. The
//! finalizer only releases unused space from its own exact reservation.
use crate::archive_track_reservation::reservation_target;
use std::{fs::File, io, os::unix::fs::FileExt};

const HEADER_BYTES: u64 = 44;
const MAX_CALL_SECONDS: u64 = 7200;
const RATES: &[u32] = &[8000, 12000, 16000, 24000, 32000, 44100, 48000];

fn invalid() -> io::Error {
    io::Error::new(io::ErrorKind::InvalidInput, "archive track contract")
}

fn reserved(file: &File, end: u64) -> io::Result<()> {
    let metadata = file.metadata()?;
    if !metadata.is_file() || end > metadata.len() {
        return Err(invalid());
    }
    Ok(())
}

fn header(rate: u32, frames: u64) -> io::Result<[u8; HEADER_BYTES as usize]> {
    let data = frames
        .checked_mul(2)
        .and_then(|n| u32::try_from(n).ok())
        .ok_or_else(invalid)?;
    let riff = data.checked_add(36).ok_or_else(invalid)?;
    let mut out = [0; HEADER_BYTES as usize];
    out[..4].copy_from_slice(b"RIFF");
    out[4..8].copy_from_slice(&riff.to_le_bytes());
    out[8..16].copy_from_slice(b"WAVEfmt ");
    out[16..20].copy_from_slice(&16u32.to_le_bytes());
    out[20..22].copy_from_slice(&1u16.to_le_bytes());
    out[22..24].copy_from_slice(&1u16.to_le_bytes());
    out[24..28].copy_from_slice(&rate.to_le_bytes());
    out[28..32].copy_from_slice(&(rate * 2).to_le_bytes());
    out[32..34].copy_from_slice(&2u16.to_le_bytes());
    out[34..36].copy_from_slice(&16u16.to_le_bytes());
    out[36..40].copy_from_slice(b"data");
    out[40..44].copy_from_slice(&data.to_le_bytes());
    Ok(out)
}

pub(crate) struct TrackWriter {
    file: Option<File>,
    rate: u32,
    frames: u64,
}

impl TrackWriter {
    // The effect boundary verifies writable non-append descriptor flags.
    pub(crate) fn new(file: File, rate: u32) -> io::Result<Self> {
        if !RATES.contains(&rate) {
            return Err(invalid());
        }
        reserved(&file, HEADER_BYTES)?;
        file.write_all_at(&header(rate, 0)?, 0)?;
        Ok(Self {
            file: Some(file),
            rate,
            frames: 0,
        })
    }

    pub(crate) fn append(&mut self, pcm: &[u8]) -> io::Result<()> {
        let file = self.file.as_ref().ok_or_else(invalid)?;
        if pcm.len() % 2 != 0 {
            return Err(invalid());
        }
        let count = u64::try_from(pcm.len() / 2).map_err(|_| invalid())?;
        let end = self
            .frames
            .checked_add(count)
            .filter(|n| *n <= u64::from(self.rate) * MAX_CALL_SECONDS)
            .ok_or_else(invalid)?;
        // The original archive_guard/reserve owner must extend first. Native
        // never grows the extent beyond that reservation, even on a bad input.
        reserved(file, HEADER_BYTES + end * 2)?;
        file.write_all_at(pcm, HEADER_BYTES + self.frames * 2)?;
        self.frames = end;
        Ok(())
    }

    /// Finish only the existing recorder's observed frame count and exact
    /// preceding reservation. On success the same fd has the canonical
    /// header, final extent and a completed sync; no pathname or reopen.
    pub(crate) fn finish_reserved(
        &mut self,
        expected_frames: u64,
        expected_reservation: u64,
    ) -> io::Result<u64> {
        let file = self.file.as_ref().ok_or_else(invalid)?;
        let size = HEADER_BYTES + self.frames * 2;
        if expected_frames != self.frames
            || reservation_target(size, self.rate) != Some(expected_reservation)
        {
            return Err(invalid());
        }
        let before = file.metadata()?;
        if !before.is_file() || before.len() != expected_reservation {
            return Err(invalid());
        }
        file.write_all_at(&header(self.rate, self.frames)?, 0)?;
        file.set_len(size)?;
        file.sync_all()?;
        let after = file.metadata()?;
        if !after.is_file() || after.len() != size {
            return Err(invalid());
        }
        drop(self.file.take());
        Ok(size)
    }

    pub(crate) fn close(&mut self) -> io::Result<()> {
        let Some(file) = self.file.as_ref() else {
            return Ok(());
        };
        reserved(file, HEADER_BYTES + self.frames * 2)?;
        file.write_all_at(&header(self.rate, self.frames)?, 0)?;
        drop(self.file.take());
        // Abort/cleanup closes the header without releasing the reservation.
        // Only finish_reserved can complete the owned shrink and sync.
        Ok(())
    }
}

#[cfg(test)]
#[path = "archive_track_writer_tests.rs"]
mod tests;
