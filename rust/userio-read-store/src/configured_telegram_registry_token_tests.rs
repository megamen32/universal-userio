use super::super::super::PublicAccountRow;
use super::*;
use crate::{
    configured_auth_match::configured_service_match,
    configured_owner_principal::VerifiedConfiguredOwner, ReadStore,
};
use rusqlite::Connection;
use serde_json::{json, Value};
use std::{
    ffi::OsString,
    os::unix::fs::{symlink, PermissionsExt},
    sync::atomic::{AtomicU64, Ordering},
};

fn store() -> ReadStore {
    let connection = Connection::open_in_memory().unwrap();
    connection.execute_batch("CREATE TABLE settings(key TEXT,value TEXT);
        CREATE TABLE users(id TEXT,username TEXT,role TEXT);
        INSERT INTO settings VALUES('service_owner_user_id','fictional-owner');
        INSERT INTO users VALUES('fictional-owner','fictional-display','owner');
        CREATE TABLE provider_accounts(user_id TEXT,id TEXT,provider TEXT,display_name TEXT,
            can_read INTEGER,can_reply INTEGER,enabled INTEGER);
        INSERT INTO provider_accounts VALUES('fictional-owner','fictional-account','telegram','fictional',1,0,1);
        CREATE TABLE user_preferences(user_id TEXT NOT NULL,key TEXT NOT NULL,value TEXT NOT NULL,
            updated_at REAL NOT NULL,PRIMARY KEY(user_id,key));PRAGMA query_only=ON;").unwrap();
    ReadStore { connection }
}
fn owner(store: &ReadStore) -> VerifiedConfiguredOwner<'_> {
    let matched = configured_service_match("Bearer fictional-match", "fictional-match")
        .unwrap()
        .unwrap();
    store.observe_configured_owner(matched).unwrap()
}
fn row() -> PublicAccountRow {
    PublicAccountRow {
        id: "fictional-account".into(),
        provider: "telegram".into(),
        display_name: "fictional".into(),
        can_read: true,
        can_reply: false,
        enabled: true,
    }
}
fn config(path: &str) -> Value {
    json!([{"user_id":"fictional-owner","account_ref":"fictional-account",
        "url":"fictional-endpoint","token_file":path}])
}

struct Fixture(PathBuf);
impl Fixture {
    fn new() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        // Synthetic fixture only; production never canonicalizes its path.
        let temp = fs::canonicalize(std::env::temp_dir()).unwrap();
        loop {
            let path = temp.join(format!(
                "userio-registry-token-fixture-{}-{}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            ));
            match fs::create_dir(&path) {
                Ok(()) => {
                    fs::set_permissions(&path, fs::Permissions::from_mode(0o700)).unwrap();
                    return Self(path);
                }
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
                Err(_) => panic!("fictional directory unavailable"),
            }
        }
    }
    fn write(&self, name: &str, bytes: &[u8], mode: u32) -> PathBuf {
        let path = self.0.join(name);
        fs::write(&path, bytes).unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(mode)).unwrap();
        path
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[test]
fn legacy_token_normalization_fictional_reference() {
    let cases: Vec<Value> = serde_json::from_str(include_str!(
        "../tests/fixtures/configured_telegram_registry_token.json"
    ))
    .unwrap();
    for case in cases {
        let raw = case["raw"].as_str().unwrap();
        let value = normalize_token(raw.as_bytes().to_vec());
        assert_eq!(value.is_ok(), case["valid"].as_bool().unwrap(), "{case}");
        if let Ok(value) = value {
            assert_eq!(value, case["trimmed"].as_str().unwrap());
        }
    }
    assert!(matches!(
        normalize_token(vec![0xff]),
        Err(TokenCustodyError::InvalidToken)
    ));
    assert!(matches!(
        normalize_token(b"fictional\x00token".to_vec()),
        Err(TokenCustodyError::InvalidToken)
    ));
}

#[test]
fn fixed_snapshot_source_and_exact_entry_required_before_protected_read() {
    let store = store();
    let owner = owner(&store);
    let account = store
        .observe_configured_telegram_read_account(&owner, &row())
        .unwrap();
    let raw = config("/fictional/path-not-opened").to_string();
    let selected =
        super::super::snapshot::select_process(|_| Ok(Some(OsString::from(raw.as_str()))), &[])
            .unwrap_or_else(|_| panic!("fictional snapshot"));
    let entry = account
        .retain_unique_registry_entry(&selected)
        .ok()
        .unwrap();
    assert!(matches!(
        entry.acquire_protected_token(),
        Err(TokenCustodyError::MissingBinding)
    ));
    let duplicated=json!([
        {"user_id":"fictional-owner","account_ref":"fictional-account","url":"fictional-endpoint","token_file":"/fictional/path-not-opened"},
        {"user_id":"foreign","account_ref":"other","url":"other-endpoint","token_file":"/fictional/path-not-opened"}
    ]).to_string();
    let selected = super::super::snapshot::select_fictional_process_fixture(
        |_| Ok(Some(OsString::from(duplicated.as_str()))),
        &[],
    )
    .ok()
    .unwrap();
    let entry = account
        .retain_unique_registry_entry(&selected)
        .ok()
        .unwrap();
    assert!(matches!(
        entry.acquire_protected_token(),
        Err(TokenCustodyError::AmbiguousReference)
    ));
}

#[test]
fn actual_bounded_same_open_reader_on_fictional_temp_file_only() {
    use TokenCustodyError::*;
    let process = current_process();
    if process.uid == 0 {
        assert!(matches!(
            protected_read(Path::new("/fictional/not-opened"), process),
            Err(PrivilegedProcessUnproved)
        ));
        return;
    }
    let fixture = Fixture::new();
    let token_path = fixture.write("fictional-token", b" fictional-token \n", 0o600);
    let store = store();
    let owner = owner(&store);
    let account = store
        .observe_configured_telegram_read_account(&owner, &row())
        .unwrap();
    let raw = config(token_path.to_str().unwrap()).to_string();
    let selected = super::super::snapshot::select_fictional_process_fixture(
        |_| Ok(Some(OsString::from(raw.as_str()))),
        &[],
    )
    .ok()
    .unwrap();
    let entry = account
        .retain_unique_registry_entry(&selected)
        .ok()
        .unwrap();
    let token = entry
        .acquire_protected_token()
        .ok()
        .expect("fictional protected token");
    assert_eq!(token._value, "fictional-token");
    assert!(std::ptr::eq(token._entry, &entry));
    fs::set_permissions(&token_path, fs::Permissions::from_mode(0o644)).unwrap();
    assert!(matches!(
        entry.acquire_protected_token(),
        Err(OwnershipUnproved)
    ));
    fs::set_permissions(&token_path, fs::Permissions::from_mode(0o600)).unwrap();
    let alias = fixture.0.join("fictional-hardlink");
    fs::hard_link(&token_path, &alias).unwrap();
    assert!(matches!(
        entry.acquire_protected_token(),
        Err(OwnershipUnproved)
    ));
    fs::remove_file(alias).unwrap();
    let link = fixture.0.join("fictional-symlink");
    symlink(&token_path, &link).unwrap();
    assert!(matches!(
        protected_read(&link, process),
        Err(OwnershipUnproved)
    ));
    fs::write(&token_path, vec![b'x'; 4097]).unwrap();
    assert!(matches!(
        entry.acquire_protected_token(),
        Err(OwnershipUnproved)
    ));
    fs::write(&token_path, b"new-fictional-token").unwrap();
    let token = entry.acquire_protected_token().ok().unwrap();
    assert_eq!(token._value, "new-fictional-token");
    store
        .connection
        .execute_batch(
            "PRAGMA query_only=OFF;
        UPDATE provider_accounts SET display_name='changed';PRAGMA query_only=ON;",
        )
        .unwrap();
    assert!(matches!(entry.acquire_protected_token(), Err(Entry(_))));
}
#[test]
fn strict_absolute_path_and_process_identity() {
    for path in [
        "relative",
        "/",
        "/a/../b",
        "/a/./b",
        "/a//b",
        "/a/b/",
        "/a/\u{0000}b",
    ] {
        assert!(matches!(
            protected_path(path),
            Err(TokenCustodyError::UnsafePath)
        ));
    }
    assert_eq!(
        protected_path("/fictional/path").ok(),
        Some(Path::new("/fictional/path"))
    );
    let process = current_process();
    if process.uid != 0 {
        let different = ProcessIdentity {
            uid: process.uid,
            gid: process.gid.wrapping_add(1),
        };
        assert!(matches!(
            protected_read(Path::new("/fictional/not-opened"), different),
            Err(TokenCustodyError::ProcessIdentityChanged)
        ));
    }
}

#[cfg(feature = "telegram-native-registry-http")]
#[test]
fn retained_http_constructor_accepts_only_the_fixed_same_entry() {
    use super::http_constructor::HttpConstructorError;
    let store = store();
    let owner = owner(&store);
    let account = store
        .observe_configured_telegram_read_account(&owner, &row())
        .unwrap();
    let valid = json!([{"user_id":"fictional-owner","account_ref":"fictional-account",
        "url":"https://fixture.invalid/connector/","token_file":"/fictional/not-opened"}])
    .to_string();
    let selected =
        super::super::snapshot::select_process(|_| Ok(Some(OsString::from(valid.as_str()))), &[])
            .ok()
            .unwrap();
    let entry = account
        .retain_unique_registry_entry(&selected)
        .ok()
        .unwrap();
    assert!(matches!(
        entry.prepare_fixed_http_config(),
        Err(HttpConstructorError::Custody(
            TokenCustodyError::MissingBinding
        ))
    ));
    // No protected file is opened for an invalid endpoint.
    for endpoint in [
        "https://fixture.invalid?query",
        "https://u@fixture.invalid",
        "https:///fixture.invalid",
        "file:///fictional",
        "http://fixture.invalid#fragment",
    ] {
        let raw = json!([{"user_id":"fictional-owner","account_ref":"fictional-account",
            "url":endpoint,"token_file":"/fictional/not-opened"}])
        .to_string();
        let selected = super::super::snapshot::select_fictional_process_fixture(
            |_| Ok(Some(OsString::from(raw.as_str()))),
            &[],
        )
        .ok()
        .unwrap();
        let entry = account
            .retain_unique_registry_entry(&selected)
            .ok()
            .unwrap();
        assert!(matches!(
            entry.prepare_fixed_http_config(),
            Err(HttpConstructorError::InvalidEndpoint)
        ));
    }
    if current_process().uid != 0 {
        let fixture = Fixture::new();
        let path = fixture.write("fictional-token", b"fixture-token", 0o600);
        let raw = json!([{"user_id":"fictional-owner","account_ref":"fictional-account",
            "url":"https://fixture.invalid/connector/","token_file":path.to_str().unwrap()}])
        .to_string();
        let selected = super::super::snapshot::select_fictional_process_fixture(
            |_| Ok(Some(OsString::from(raw.as_str()))),
            &[],
        )
        .ok()
        .unwrap();
        let entry = account
            .retain_unique_registry_entry(&selected)
            .ok()
            .unwrap();
        assert!(entry.prepare_fixed_http_config().is_ok());
        store
            .connection
            .execute_batch(
                "PRAGMA query_only=OFF;
            UPDATE provider_accounts SET enabled=0; PRAGMA query_only=ON;",
            )
            .unwrap();
        assert!(matches!(
            entry.prepare_fixed_http_config(),
            Err(HttpConstructorError::Custody(TokenCustodyError::Entry(_)))
        ));
    }
}
