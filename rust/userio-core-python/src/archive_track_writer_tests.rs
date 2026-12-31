use super::*;
use std::fs::OpenOptions;
use std::io::{Read, Seek, SeekFrom};
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

struct SyntheticDir(PathBuf);

impl SyntheticDir {
    fn new() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let path = std::env::temp_dir().join(format!(
            "userio-track-write-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::create_dir(&path).unwrap();
        Self(path)
    }
    fn file(&self, len: u64) -> File {
        let file = OpenOptions::new()
            .create_new(true)
            .read(true)
            .write(true)
            .open(self.0.join("fixture.wav"))
            .unwrap();
        file.set_len(len).unwrap();
        file
    }
}
impl Drop for SyntheticDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

#[test]
fn actual_owned_writer_emits_canonical_header_and_exact_pcm_for_all_rates() {
    for rate in RATES {
        let dir = SyntheticDir::new();
        let mut file = dir.file(128);
        file.seek(SeekFrom::Start(7)).unwrap();
        let mut writer = TrackWriter::new(file.try_clone().unwrap(), *rate).unwrap();
        writer.append(&[1, 2, 3, 4]).unwrap();
        writer.append(&[0, 0]).unwrap();
        writer.close().unwrap();
        writer.close().unwrap();
        assert_eq!(file.stream_position().unwrap(), 7);
        assert_eq!(file.metadata().unwrap().len(), 128); // reserve untouched
        file.set_len(50).unwrap(); // original owner finalizes
        file.seek(SeekFrom::Start(0)).unwrap();
        let mut bytes = vec![];
        file.read_to_end(&mut bytes).unwrap();
        assert_eq!(&bytes[..4], b"RIFF");
        assert_eq!(u32::from_le_bytes(bytes[4..8].try_into().unwrap()), 42);
        assert_eq!(&bytes[8..16], b"WAVEfmt ");
        assert_eq!(u16::from_le_bytes(bytes[22..24].try_into().unwrap()), 1);
        assert_eq!(u32::from_le_bytes(bytes[24..28].try_into().unwrap()), *rate);
        assert_eq!(
            u32::from_le_bytes(bytes[28..32].try_into().unwrap()),
            *rate * 2
        );
        assert_eq!(&bytes[36..40], b"data");
        assert_eq!(u32::from_le_bytes(bytes[40..44].try_into().unwrap()), 6);
        assert_eq!(&bytes[44..], &[1, 2, 3, 4, 0, 0]);
    }
}

#[test]
fn odd_unreserved_and_closed_writes_refuse_without_growing_or_advancing() {
    let dir = SyntheticDir::new();
    let file = dir.file(46);
    let mut writer = TrackWriter::new(file.try_clone().unwrap(), 8000).unwrap();
    assert!(writer.append(&[1]).is_err());
    assert!(writer.append(&[1, 2, 3, 4]).is_err());
    assert_eq!(file.metadata().unwrap().len(), 46);
    writer.append(&[7, 8]).unwrap();
    writer.close().unwrap();
    assert!(writer.append(&[]).is_err());
    let mut bytes = [0; 46];
    file.read_exact_at(&mut bytes, 0).unwrap();
    assert_eq!(u32::from_le_bytes(bytes[40..44].try_into().unwrap()), 2);
    assert_eq!(&bytes[44..], &[7, 8]);
}

#[test]
fn nonregular_unreserved_and_invalid_rate_never_initialize() {
    let dir = SyntheticDir::new();
    let file = dir.file(43);
    assert!(TrackWriter::new(file.try_clone().unwrap(), 8000).is_err());
    assert!(TrackWriter::new(file.try_clone().unwrap(), 1).is_err());
    assert_eq!(file.metadata().unwrap().len(), 43);
    assert!(TrackWriter::new(File::open(&dir.0).unwrap(), 8000).is_err());
}

#[test]
fn finalize_only_own_exact_reservation_and_frame_count() {
    let dir = SyntheticDir::new();
    let reserved = 256 * 1024;
    let mut file = dir.file(reserved);
    file.seek(SeekFrom::Start(7)).unwrap();
    let mut writer = TrackWriter::new(file.try_clone().unwrap(), 8000).unwrap();
    writer.append(&[7, 8, 9, 10]).unwrap();
    assert!(writer.finish_reserved(1, reserved).is_err());
    assert!(writer.finish_reserved(2, reserved * 2).is_err());
    assert_eq!(file.metadata().unwrap().len(), reserved);
    file.set_len(reserved * 2).unwrap();
    assert!(writer.finish_reserved(2, reserved).is_err());
    let mut header_before = [0; 44];
    file.read_exact_at(&mut header_before, 0).unwrap();
    assert_eq!(&header_before[40..44], &0u32.to_le_bytes());
    file.set_len(reserved).unwrap();
    assert_eq!(writer.finish_reserved(2, reserved).unwrap(), 48);
    assert_eq!(file.metadata().unwrap().len(), 48);
    assert_eq!(file.stream_position().unwrap(), 7);
    let mut bytes = [0; 48];
    file.read_exact_at(&mut bytes, 0).unwrap();
    assert_eq!(&bytes[4..8], &40u32.to_le_bytes());
    assert_eq!(&bytes[40..44], &4u32.to_le_bytes());
    assert_eq!(&bytes[44..], &[7, 8, 9, 10]);
    assert!(writer.finish_reserved(2, reserved).is_err());
    writer.close().unwrap();
    assert_eq!(file.metadata().unwrap().len(), 48);
}
