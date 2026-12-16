//! Session conversion is the owner-directed cutover path: stop the old service,
//! convert its GramJS string sessions into confirmed connector sessions, start
//! the new process. No parallel authorization and no session duplication.
use base64::Engine as _;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpStream;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::process::{Command, Stdio};

fn grammers_string(dc: u8, addr: &str, port: u16, key: &[u8]) -> String {
    let mut payload = vec![dc];
    payload.extend_from_slice(&(addr.len() as u16).to_be_bytes());
    payload.extend_from_slice(addr.as_bytes());
    payload.extend_from_slice(&port.to_be_bytes());
    payload.extend_from_slice(key);
    format!("1{}", base64::engine::general_purpose::STANDARD.encode(payload))
}

fn telethon_string(dc: u8, addr: [u8; 4], port: u16, key: &[u8]) -> String {
    let mut payload = vec![dc];
    payload.extend_from_slice(&addr);
    payload.extend_from_slice(&port.to_be_bytes());
    payload.extend_from_slice(key);
    format!("1{}", base64::engine::general_purpose::STANDARD.encode(payload))
}

fn write_session(dir: &Path, body: &str) -> std::path::PathBuf {
    let file = dir.join("account-1.session");
    std::fs::write(&file, body).unwrap();
    std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o600)).unwrap();
    file
}

fn prepare(dir: &Path) -> (std::path::PathBuf, std::path::PathBuf) {
    let sessions = dir.join("sessions");
    std::fs::create_dir(&sessions).unwrap();
    std::fs::set_permissions(&sessions, std::fs::Permissions::from_mode(0o700)).unwrap();
    let token = dir.join("token");
    std::fs::write(&token, "fixture-token").unwrap();
    (sessions, token)
}

fn convert(dir: &Path, extra: &[&str]) -> (String, bool) {
    let output = Command::new(env!("CARGO_BIN_EXE_userio-telegram-grammers"))
        .args(["convert-session", "--in", &dir.join("sessions/account-1.session").to_string_lossy(),
               "--account", "telegram:123", "--out-dir", &dir.join("sessions").to_string_lossy()])
        .args(extra).output().unwrap();
    (format!("{}{}", String::from_utf8_lossy(&output.stdout), String::from_utf8_lossy(&output.stderr)), output.status.success())
}

#[test]
fn converts_gramjs_and_telethon_strings_into_confirmed_sessions() {
    let dir = tempfile::tempdir().unwrap();
    let (sessions, _token) = prepare(dir.path());
    let key = (0u8..=255).collect::<Vec<u8>>();
    let gramjs = grammers_string(2, "149.154.167.51", 443, &key);
    assert!(gramjs.starts_with("1"));
    write_session(&sessions, &gramjs);
    let (out, ok) = convert(dir.path(), &[]);
    assert!(ok, "{out}");
    let confirmed = sessions.join(format!("confirmed-{}.sqlite", sha_of("telegram:123")));
    let metadata = std::fs::metadata(&confirmed).unwrap();
    assert!(metadata.permissions().mode() & 0o077 == 0, "confirmed session must be private");
    let stored = stored_key(&confirmed);
    assert_eq!(stored.0, 2, "home dc preserved");
    assert_eq!(stored.1, key, "auth key byte-exact");
    let second = write_session(&sessions, &telethon_string(4, [149, 154, 167, 51], 443, &key));
    std::fs::remove_file(&confirmed).unwrap();
    let (out, ok) = convert(dir.path(), &[]);
    assert!(ok, "{out}");
    assert_eq!(stored_key(&confirmed), (4, key), "telethon layout decoded");
    drop(second);
}

#[test]
fn refuses_garbage_wrong_version_and_existing_target() {
    let dir = tempfile::tempdir().unwrap();
    let (sessions, _token) = prepare(dir.path());
    let key = vec![9u8; 256];
    write_session(&sessions, &grammers_string(2, "149.154.167.51", 443, &key));
    let (out, ok) = convert(dir.path(), &[]);
    assert!(ok, "{out}");
    let (_, ok) = convert(dir.path(), &[]);
    assert!(!ok, "must refuse to overwrite a confirmed session");
    let broken = write_session(&sessions, "2not-base64!!");
    let (_, ok) = convert(dir.path(), &[]);
    assert!(!ok, "must refuse a foreign session version");
    drop(broken);
    write_session(&sessions, "1eyJkY0lkIjoxfQ");
    let (_, ok) = convert(dir.path(), &[]);
    assert!(!ok, "must refuse a too-short payload");
}

fn sha_of(account: &str) -> String {
    use sha2::{Digest, Sha256};
    Sha256::digest(account.as_bytes()).iter().map(|b| format!("{b:02x}")).collect()
}

fn stored_key(path: &std::path::Path) -> (i32, Vec<u8>) {
    let db = rusqlite::Connection::open_with_flags(path, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY).unwrap();
    let home: i32 = db.query_row("SELECT dc_id FROM dc_home LIMIT 1", [], |r| r.get(0)).expect("dc_home row");
    let key: Vec<u8> = db.query_row(
        "SELECT auth_key FROM dc_option WHERE dc_id=?1 AND auth_key IS NOT NULL", [home], |r| r.get(0))
        .expect("dc_option row for the home dc");
    let self_id: i64 = db.query_row(
        "SELECT peer_id FROM peer_info WHERE (subtype & 1)!=0", [], |r| r.get(0)).expect("self peer row");
    assert_eq!(self_id, 123, "self peer must be the configured account id");
    (home, key)
}
