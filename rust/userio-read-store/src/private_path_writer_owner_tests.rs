use super::*;
use crate::auth_base_schema::stage_auth_schema;

fn fictional_owner_db() -> Connection {
    let mut db = Connection::open_in_memory().unwrap();
    let mut tx = db.transaction().unwrap();
    stage_auth_schema(&mut tx).unwrap();
    tx.commit().unwrap();
    db.execute_batch("INSERT INTO main.users(id,username,password_salt,password_hash,password_iterations,role,created_at,updated_at)
        VALUES('fictional-owner','fictional-name',x'',x'',0,'owner',1,1);
        INSERT INTO main.settings VALUES('service_owner_user_id','fictional-owner');").unwrap();
    db
}

#[test]
fn exact_existing_identity_and_refusals() {
    let db = fictional_owner_db();
    assert_eq!(observe_owner(&db).unwrap().id, "fictional-owner");
    db.execute_batch("INSERT INTO main.users(id,username,password_salt,password_hash,password_iterations,role,created_at,updated_at)
        VALUES('fictional-other','fictional-other',x'',x'',0,'owner',1,1);").unwrap();
    assert_eq!(
        observe_owner(&db).err(),
        Some(ExistingOwnerPreflightError::AmbiguousOwner)
    );
    db.execute_batch("UPDATE main.users SET created_at=0 WHERE id='fictional-other';")
        .unwrap();
    assert_eq!(
        observe_owner(&db).err(),
        Some(ExistingOwnerPreflightError::NotEarliestOwner)
    );
    db.execute_batch("DELETE FROM main.settings;").unwrap();
    assert_eq!(
        observe_owner(&db).err(),
        Some(ExistingOwnerPreflightError::MissingOwner)
    );
    assert_eq!(
        observe_owner(&Connection::open_in_memory().unwrap()).err(),
        Some(ExistingOwnerPreflightError::UnknownCatalogue)
    );
}

#[test]
fn rollback_header_versions_lengths_and_counters_fail_closed() {
    let mut header = [0u8; 100];
    header[..16].copy_from_slice(b"SQLite format 3\0");
    header[16..18].copy_from_slice(&4096u16.to_be_bytes());
    header[18..24].copy_from_slice(&[1, 1, 0, 64, 32, 32]);
    header[24..28].copy_from_slice(&1u32.to_be_bytes());
    header[28..32].copy_from_slice(&4u32.to_be_bytes());
    header[44..48].copy_from_slice(&4u32.to_be_bytes());
    header[56..60].copy_from_slice(&1u32.to_be_bytes());
    header[92..96].copy_from_slice(&1u32.to_be_bytes());
    assert!(valid_rollback_header(&header, 16384));
    assert!(!valid_rollback_header(&header, 16385));
    let mut wal = header;
    wal[18] = 2;
    wal[19] = 2;
    assert!(!valid_rollback_header(&wal, 16384));
    header[24] = 2;
    assert!(!valid_rollback_header(&header, 16384));
}

// The actual normal Unix SQLite handle remains open on the old inode. A
// replacement with identical bytes and length must not pass the header gate.
#[test]
fn retained_header_rejects_replaced_same_size_path() {
    use rusqlite::OpenFlags;
    use std::{
        fs,
        path::PathBuf,
        sync::atomic::{AtomicU64, Ordering},
    };
    static NEXT: AtomicU64 = AtomicU64::new(0);
    struct Cleanup(PathBuf);
    impl Drop for Cleanup {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }
    let root = loop {
        let path = std::env::temp_dir().join(format!(
            "userio-header-vfs-fixture-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        match fs::create_dir(&path) {
            Ok(()) => break Cleanup(path),
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(error) => panic!("fictional directory: {error}"),
        }
    };
    let path = root.0.join("fictional.sqlite");
    let moved = root.0.join("fictional-moved.sqlite");
    let db = Connection::open_with_flags_and_vfs(
        &path,
        OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_CREATE,
        "unix",
    )
    .unwrap();
    db.execute_batch("CREATE TABLE fictional(value INTEGER); INSERT INTO fictional VALUES(1);")
        .unwrap();
    let size = fs::metadata(&path).unwrap().len();
    let initial = read_existing_header(&db, size).expect("unchanged real main header");
    assert!(read_existing_header(&db, size + 1).is_err());
    fs::rename(&path, &moved).unwrap();
    fs::copy(&moved, &path).unwrap();
    assert_eq!(fs::metadata(&path).unwrap().len(), size);
    assert_eq!(fs::read(&path).unwrap()[..100], initial);
    assert!(
        read_existing_header(&db, size).is_err(),
        "same-sized replacement must not attest the retained main file"
    );
}
