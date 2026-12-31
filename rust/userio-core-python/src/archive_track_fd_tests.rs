use super::*;
use std::fs::OpenOptions;
use std::io::{Seek, SeekFrom, Write};
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

struct SyntheticDir(PathBuf);

impl SyntheticDir {
    fn new() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let path = std::env::temp_dir().join(format!(
            "userio-track-fd-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::create_dir(&path).unwrap();
        Self(path)
    }

    fn file(&self, len: usize) -> File {
        let path = self.0.join("fixture.wav");
        let mut file = OpenOptions::new()
            .create_new(true)
            .read(true)
            .write(true)
            .open(path)
            .unwrap();
        file.write_all(&vec![0x42; len]).unwrap();
        file
    }
}

impl Drop for SyntheticDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

#[test]
fn same_open_reads_only_header_and_does_not_change_position() {
    let dir = SyntheticDir::new();
    let mut file = dir.file(124);
    file.seek(SeekFrom::Start(17)).unwrap();
    let observed = read_header(&file, Some(8000)).unwrap().unwrap();
    assert_eq!(observed.header, [0x42; 44]);
    assert_eq!(observed.initial_file_bytes, 124);
    assert_eq!(file.stream_position().unwrap(), 17);
}

#[test]
fn refuses_nonregular_short_oversized_and_invalid_rate_before_read() {
    let dir = SyntheticDir::new();
    let file = dir.file(43);
    assert!(read_header(&file, None).unwrap().is_none());
    file.set_len(44).unwrap();
    assert!(read_header(&file, Some(1)).unwrap().is_none());
    file.set_len(44 + 8000 * 2 * 7200 + 1).unwrap();
    assert!(read_header(&file, Some(8000)).unwrap().is_none());
    assert!(read_header(&File::open(&dir.0).unwrap(), None)
        .unwrap()
        .is_none());
}

#[test]
fn open_descriptor_is_independent_of_path_replacement() {
    let dir = SyntheticDir::new();
    let old = dir.file(124);
    std::fs::rename(dir.0.join("fixture.wav"), dir.0.join("old.wav")).unwrap();
    let mut replacement = dir.file(124);
    replacement.seek(SeekFrom::Start(0)).unwrap();
    replacement.write_all(&[0x55; 44]).unwrap();
    assert_eq!(read_header(&old, None).unwrap().unwrap().header, [0x42; 44]);
    assert_eq!(
        read_header(&replacement, None).unwrap().unwrap().header,
        [0x55; 44]
    );
    // The existing caller separately refuses the name/identity change.
}
