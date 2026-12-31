use super::*;
use std::fs::OpenOptions;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

struct SyntheticDir(PathBuf);

impl SyntheticDir {
    fn new() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let path = std::env::temp_dir().join(format!(
            "userio-track-reserve-{}-{}",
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
fn same_open_reservations_grow_exactly_once_and_confirm_extent() {
    let dir = SyntheticDir::new();
    let file = dir.file(0);
    assert_eq!(
        reserve(&file, 44, 0, RESERVATION, 8000).unwrap(),
        RESERVATION
    );
    assert_eq!(file.metadata().unwrap().len(), RESERVATION);
    assert_eq!(
        reserve(&file, 44, RESERVATION, RESERVATION, 8000).unwrap(),
        RESERVATION
    );
    assert_eq!(
        reserve(&file, RESERVATION + 44, RESERVATION, 2 * RESERVATION, 8000).unwrap(),
        2 * RESERVATION
    );
    assert_eq!(file.metadata().unwrap().len(), 2 * RESERVATION);
}

#[test]
fn refuses_stale_wrong_rounding_shrink_odd_and_nonregular_without_mutation() {
    let dir = SyntheticDir::new();
    let file = dir.file(RESERVATION);
    for (size, expected, target, rate) in [
        (44, 0, RESERVATION, 8000),
        (44, RESERVATION, 2 * RESERVATION, 8000),
        (44, 2 * RESERVATION, RESERVATION, 8000),
        (45, RESERVATION, RESERVATION, 8000),
        (44, RESERVATION, RESERVATION, 1),
    ] {
        assert!(reserve(&file, size, expected, target, rate).is_err());
        assert_eq!(file.metadata().unwrap().len(), RESERVATION);
    }
    assert!(reserve(&File::open(&dir.0).unwrap(), 44, 0, RESERVATION, 8000).is_err());
}

#[test]
fn exact_duration_bound_at_all_supported_rates_and_wrong_readonly_refuse() {
    for rate in RATES {
        let max = HEADER_BYTES + u64::from(*rate) * 2 * MAX_CALL_SECONDS;
        assert_eq!(
            reservation_target(max, *rate),
            Some(max.div_ceil(RESERVATION) * RESERVATION)
        );
        assert_eq!(reservation_target(max + 2, *rate), None);
    }
    let dir = SyntheticDir::new();
    let writable = dir.file(0);
    let read_only = File::open(dir.0.join("fixture.wav")).unwrap();
    assert!(reserve(&read_only, 44, 0, RESERVATION, 8000).is_err());
    assert_eq!(writable.metadata().unwrap().len(), 0);
}
