use super::*;
use std::os::unix::fs::{symlink, PermissionsExt};
use std::sync::atomic::{AtomicU64, Ordering};

struct Fixture(PathBuf);
impl Fixture {
    fn new() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let root = std::env::temp_dir().canonicalize().unwrap();
        loop {
            let path = root.join(format!(
                "userio-writer-descriptor-fixture-{}-{}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            ));
            match fs::create_dir(&path) {
                Ok(()) => {
                    fs::set_permissions(&path, fs::Permissions::from_mode(0o700)).unwrap();
                    return Self(path);
                }
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
                Err(e) => panic!("fictional directory: {e}"),
            }
        }
    }
    fn file(&self, name: &str) -> PathBuf {
        let path = self.0.join(name);
        fs::write(&path, b"fictional regular file, not database").unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).unwrap();
        path
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}
fn selected(path: &std::path::Path) -> Result<SelectedWriterStartup, WriterDescriptorError> {
    select_writer(Some(path.as_os_str().to_owned()), None, effective_process())
}

#[test]
fn exact_syntax_and_refusal_of_privileged_selection() {
    let owner = EffectiveProcess {
        uid: 1234,
        gid: 1234,
    };
    assert!(matches!(
        select_writer(None, None, owner),
        Err(WriterDescriptorError::Selection(
            ReadStartupPathError::DatabasePathRequired
        ))
    ));
    assert!(matches!(
        select_writer(Some(OsString::from(" file:fixture ")), None, owner),
        Err(WriterDescriptorError::UnsafePath)
    ));
    assert!(matches!(
        select_writer(Some(OsString::from(":memory:")), None, owner),
        Err(WriterDescriptorError::UnsafePath)
    ));
    assert!(matches!(
        select_writer(
            Some(OsString::from("../fixture")),
            Some(PathBuf::from("/fictional")),
            owner
        ),
        Err(WriterDescriptorError::UnsafePath)
    ));
    let proof = select_writer(
        Some(OsString::from(" fixture ")),
        Some(PathBuf::from("/fictional")),
        owner,
    )
    .unwrap();
    assert_eq!(proof.absolute, PathBuf::from("/fictional/fixture"));
    assert!(matches!(
        select_writer(
            Some(OsString::from("/fictional")),
            None,
            EffectiveProcess { uid: 0, gid: 0 }
        ),
        Err(WriterDescriptorError::PrivilegedProcessUnproved)
    ));
}

#[test]
fn exact_owner_and_directory_metadata_policy() {
    let owner = EffectiveProcess {
        uid: 1234,
        gid: 1234,
    };
    let mut fact = PathIdentity {
        device: 1,
        inode: 2,
        mode: 0o100600,
        uid: 1234,
        gid: 1234,
    };
    assert!(file_policy(&fact, owner));
    fact.mode = 0o100666;
    assert!(!file_policy(&fact, owner));
    fact.mode = 0o100600;
    fact.uid = 5678;
    assert!(!file_policy(&fact, owner));
    fact.uid = 1234;
    fact.gid = 5678;
    assert!(!file_policy(&fact, owner));
    fact.uid = 0;
    fact.gid = 0;
    fact.mode = 0o41777;
    assert!(directory_policy(&fact, owner));
    fact.mode = 0o40777;
    assert!(!directory_policy(&fact, owner));
    fact.uid = 5678;
    fact.mode = 0o40700;
    assert!(!directory_policy(&fact, owner));
}

#[test]
fn existing_owned_descriptor_same_identity_and_replacement_refusal() {
    let f = Fixture::new();
    let path = f.file("fictional");
    let before = fs::read(&path).unwrap();
    if effective_process().uid == 0 {
        assert!(matches!(
            selected(&path),
            Err(WriterDescriptorError::PrivilegedProcessUnproved)
        ));
        return;
    }
    let custody = selected(&path).unwrap().open_writer_descriptor().unwrap();
    custody.recheck().unwrap();
    assert_eq!(fs::read(&path).unwrap(), before);
    fs::rename(&path, f.0.join("original")).unwrap();
    f.file("fictional");
    assert!(custody.recheck().is_err());
    drop(custody);
    assert_eq!(fs::read(f.0.join("original")).unwrap(), before);
}

#[test]
fn symlink_missing_and_untrusted_permissions_refused_without_creation() {
    let f = Fixture::new();
    let path = f.file("fictional");
    if effective_process().uid == 0 {
        assert!(matches!(
            selected(&path),
            Err(WriterDescriptorError::PrivilegedProcessUnproved)
        ));
        return;
    }
    let alias = f.0.join("alias");
    symlink(&path, &alias).unwrap();
    assert!(selected(&alias).unwrap().open_writer_descriptor().is_err());
    let ancestor = f.0.join("ancestor-alias");
    symlink(&f.0, &ancestor).unwrap();
    assert!(selected(&ancestor.join("fictional"))
        .unwrap()
        .open_writer_descriptor()
        .is_err());
    let missing = f.0.join("missing");
    assert!(selected(&missing)
        .unwrap()
        .open_writer_descriptor()
        .is_err());
    assert!(!missing.exists());
    fs::set_permissions(&path, fs::Permissions::from_mode(0o666)).unwrap();
    assert!(selected(&path).unwrap().open_writer_descriptor().is_err());
    fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).unwrap();
    fs::hard_link(&path, f.0.join("hard")).unwrap();
    assert!(selected(&path).unwrap().open_writer_descriptor().is_err());
}
