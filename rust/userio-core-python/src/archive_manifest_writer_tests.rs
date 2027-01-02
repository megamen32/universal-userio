use super::*;
use std::fs::{File, OpenOptions};
use std::io::{Read, Seek, SeekFrom};
use std::os::unix::fs::OpenOptionsExt;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

struct SyntheticDir(PathBuf);
impl SyntheticDir {
    fn new() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let path = std::env::temp_dir().join(format!(
            "userio-manifest-write-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed),
        ));
        std::fs::create_dir(&path).unwrap();
        Self(path)
    }
    fn create(&self, name: &str, mode: u32) -> File {
        OpenOptions::new()
            .create_new(true)
            .read(true)
            .write(true)
            .mode(mode)
            .open(self.0.join(name))
            .unwrap()
    }
}
impl Drop for SyntheticDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

#[test]
fn same_open_exclusive_temp_writes_exact_bytes_once() {
    let dir = SyntheticDir::new();
    let mut file = dir.create("manifest.tmp", 0o600);
    let bytes = b"{\"schemaVersion\":1}\n";
    file.seek(SeekFrom::Start(3)).unwrap();
    assert_eq!(write_manifest(&file, bytes).unwrap(), bytes.len() as u64);
    assert_eq!(file.stream_position().unwrap(), 3);
    assert_eq!(file.metadata().unwrap().len(), bytes.len() as u64);
    assert!(write_manifest(&file, b"wrong").is_err());
    file.seek(SeekFrom::Start(0)).unwrap();
    let mut out = vec![];
    file.read_to_end(&mut out).unwrap();
    assert_eq!(out, bytes);
}

#[test]
fn wrong_empty_capacity_mode_and_links_refuse_without_write() {
    let dir = SyntheticDir::new();
    let file = dir.create("empty.tmp", 0o600);
    assert!(write_manifest(&file, b"").is_err());
    assert!(write_manifest(&file, &vec![0; MAX_MANIFEST_BYTES + 1]).is_err());
    assert_eq!(file.metadata().unwrap().len(), 0);
    let public = dir.create("public.tmp", 0o644);
    std::fs::set_permissions(
        dir.0.join("public.tmp"),
        std::os::unix::fs::PermissionsExt::from_mode(0o644),
    )
    .unwrap();
    assert!(write_manifest(&public, b"data").is_err());
    assert_eq!(public.metadata().unwrap().len(), 0);
    std::fs::hard_link(dir.0.join("empty.tmp"), dir.0.join("alias")).unwrap();
    assert!(write_manifest(&file, b"data").is_err());
    assert_eq!(file.metadata().unwrap().len(), 0);
    assert!(write_manifest(&File::open(&dir.0).unwrap(), b"data").is_err());
}

#[test]
fn actual_artifact_can_exceed_manifest_cap_and_is_exact() {
    let dir = SyntheticDir::new();
    let mut file = dir.create("artifact.tmp", 0o600);
    let bytes = vec![b'x'; MAX_MANIFEST_BYTES + 70000];
    assert!(write_manifest(&file, &bytes).is_err());
    assert_eq!(write_artifact(&file, &bytes).unwrap(), bytes.len() as u64);
    assert!(write_artifact(&file, b"wrong").is_err());
    let mut observed = Vec::new();
    file.read_to_end(&mut observed).unwrap();
    assert_eq!(observed, bytes);
}

#[test]
fn sdk_history_uses_existing_private_bound_and_exact_bytes() {
    let dir = SyntheticDir::new();
    let mut file = dir.create("sdk.tmp", 0o600);
    let bytes = vec![b'x'; MAX_MANIFEST_BYTES + 10];
    assert_eq!(
        write_sdk_history(&file, &bytes).unwrap(),
        bytes.len() as u64
    );
    assert!(write_sdk_history(&file, b"wrong").is_err());
    let mut observed = Vec::new();
    file.read_to_end(&mut observed).unwrap();
    assert_eq!(observed, bytes);
}

#[test]
fn parent_sdk_history_read_observes_exact_private_bytes_and_shape() {
    let dir = SyntheticDir::new();
    let mut file = dir.create("history", 0o600);
    let history = br#"{"messages":[{"role":"assistant","content":"fixture"}]}"#;
    write_sdk_history(&file, history).unwrap();
    file.seek(SeekFrom::Start(3)).unwrap();
    assert_eq!(read_sdk_history(&file).unwrap(), history);
    assert_eq!(file.stream_position().unwrap(), 3);
    let bad = dir.create("bad-history", 0o600);
    write_sdk_history(&bad, br#"{"messages":[1]}"#).unwrap();
    assert!(read_sdk_history(&bad).is_err());
}
