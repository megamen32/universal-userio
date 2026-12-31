//! Bounded exact selected recording stream, no arbitrary descriptor export.
use super::*;
pub(super) fn parse_range(value: Option<&str>, size: u64) -> Option<(u64, u64, u16)> {
    if size == 0 {
        return None;
    }
    let Some(value) = value.filter(|s| !s.is_empty()) else {
        return Some((0, size - 1, 200));
    };
    let (a, b) = value.strip_prefix("bytes=")?.split_once('-')?;
    let decimal = |s: &str| -> Option<u64> {
        if s.is_empty() || !s.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        Some(s.bytes().fold(0u64, |n, b| {
            n.saturating_mul(10).saturating_add(u64::from(b - b'0'))
        }))
    };
    let (start, end) = if a.is_empty() {
        let suffix = decimal(b)?;
        if suffix == 0 {
            return None;
        }
        (size.saturating_sub(suffix), size - 1)
    } else {
        let start = decimal(a)?;
        let end = if b.is_empty() {
            size - 1
        } else {
            decimal(b)?.min(size - 1)
        };
        (start, end)
    };
    if start >= size || end < start {
        return None;
    }
    Some((start, end, 206))
}
#[derive(Debug)]
pub(crate) enum AudioStreamError {
    Unavailable,
    Unsatisfiable(u64),
}
/// Only a selected, verified v1 track can construct this bounded stream;
/// no public descriptor/path or arbitrary seek.
pub struct NativePhoneAudioStream {
    root: File,
    root_before: Metadata,
    archive: ObservedArchive,
    index: usize,
    track: &'static str,
    range: (u64, u64, u16),
    remaining: u64,
    size: u64,
    fixed_root: bool,
}
impl NativePhoneAudioStream {
    pub(super) fn from_observation(
        root: File,
        archive: ObservedArchive,
        track: &str,
        range: Option<&str>,
        fixed_root: bool,
    ) -> Result<Self, AudioStreamError> {
        use std::io::{Seek, SeekFrom};
        let track = match track {
            "caller" => "caller",
            "assistant" => "assistant",
            _ => return Err(AudioStreamError::Unavailable),
        };
        let name = format!("{track}.wav");
        let index = archive
            .files
            .iter()
            .position(|(leaf, _, _)| leaf == &name)
            .ok_or(AudioStreamError::Unavailable)?;
        let size = archive.files[index].2.len();
        let range = parse_range(range, size).ok_or(AudioStreamError::Unsatisfiable(size))?;
        let root_before = root.metadata().map_err(|_| AudioStreamError::Unavailable)?;
        let mut result = Self {
            root,
            root_before,
            archive,
            index,
            track,
            remaining: range.1 - range.0 + 1,
            range,
            size,
            fixed_root,
        };
        result
            .recheck_all()
            .map_err(|_| AudioStreamError::Unavailable)?;
        result.archive.files[index]
            .1
            .seek(SeekFrom::Start(range.0))
            .map_err(|_| AudioStreamError::Unavailable)?;
        Ok(result)
    }
    fn recheck_all(&self) -> Result<(), ArchiveReadError> {
        if self.fixed_root {
            let named = legacy_root()?.metadata().map_err(|_| ArchiveReadError)?;
            if !identity(&self.root_before, &named) {
                return Err(ArchiveReadError);
            }
        }
        recheck(
            &self.root,
            &self.archive.call,
            &self.archive.folder,
            &self.archive.folder_before,
            true,
        )?;
        for (name, file, metadata) in &self.archive.files {
            recheck(&self.archive.folder, name, file, metadata, false)?;
        }
        Ok(())
    }
    pub fn verify_before_response(&self) -> bool {
        self.recheck_all().is_ok()
    }
    pub fn status(&self) -> u16 {
        self.range.2
    }
    pub fn content_length(&self) -> u64 {
        self.range.1 - self.range.0 + 1
    }
    pub fn content_range(&self) -> Option<String> {
        (self.range.2 == 206)
            .then(|| format!("bytes {}-{}/{}", self.range.0, self.range.1, self.size))
    }
    pub fn track(&self) -> &'static str {
        self.track
    }
    pub fn read_next(&mut self, buffer: &mut [u8; 65536]) -> std::io::Result<usize> {
        let invalid = || std::io::Error::other("archive observation changed");
        if self.remaining == 0 {
            return Ok(0);
        }
        let (name, file, before) = &mut self.archive.files[self.index];
        recheck(&self.archive.folder, name, file, before, false).map_err(|_| invalid())?;
        let length = self.remaining.min(buffer.len() as u64) as usize;
        file.read_exact(&mut buffer[..length])?;
        recheck(&self.archive.folder, name, file, before, false).map_err(|_| invalid())?;
        self.remaining -= length as u64;
        if self.remaining == 0 {
            self.recheck_all().map_err(|_| invalid())?;
        }
        Ok(length)
    }
}
pub(crate) fn prepare_v1_stream(
    tx: &Transaction<'_>,
    owner: &AdmittedOwner<'_>,
    conversation: &str,
    message: &Value,
    track: &str,
    range: Option<&str>,
) -> Result<NativePhoneAudioStream, AudioStreamError> {
    let (root, archive) = observe_v1_recording(tx, owner, conversation, message)
        .map_err(|_| AudioStreamError::Unavailable)?;
    NativePhoneAudioStream::from_observation(root, archive, track, range, true)
}
