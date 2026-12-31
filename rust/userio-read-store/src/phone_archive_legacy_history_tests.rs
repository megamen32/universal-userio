use super::*;
use rusqlite::{Connection, TransactionBehavior};
use std::{
    fs,
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
    time::Duration,
};

const CALL: &str = "01234567-89ab-cdef-0123-456789abcdef";
struct Fixture(PathBuf);
impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}
fn wav() -> Vec<u8> {
    let mut wav = vec![0u8; 46];
    wav[..4].copy_from_slice(b"RIFF");
    wav[4..8].copy_from_slice(&38u32.to_le_bytes());
    wav[8..16].copy_from_slice(b"WAVEfmt ");
    wav[16..20].copy_from_slice(&16u32.to_le_bytes());
    wav[20..22].copy_from_slice(&1u16.to_le_bytes());
    wav[22..24].copy_from_slice(&1u16.to_le_bytes());
    wav[24..28].copy_from_slice(&8000u32.to_le_bytes());
    wav[28..32].copy_from_slice(&16000u32.to_le_bytes());
    wav[32..34].copy_from_slice(&2u16.to_le_bytes());
    wav[34..36].copy_from_slice(&16u16.to_le_bytes());
    wav[36..40].copy_from_slice(b"data");
    wav[40..44].copy_from_slice(&2u32.to_le_bytes());
    wav
}
fn legacy_receipt(host: &str) -> Value {
    json!({"host":host,"fingerprint":"a".repeat(64)})
}
fn manifest(account: &str, peer: &str) -> Value {
    json!({"callId":CALL,"peerFields":{"accountRef":account,"peerRef":peer},"sampleRate":8000,"complete":true})
}
fn write_json(folder: &Path, leaf: &str, value: &Value) {
    let path = folder.join(leaf);
    fs::write(&path, value.to_string()).unwrap();
    fs::set_permissions(path, fs::Permissions::from_mode(0o600)).unwrap();
}

#[test]
fn legacy_ssh_metadata_requires_current_owner_exact_receipt_and_immediate_claim_fence() {
    let base = std::env::temp_dir().join(format!(
        "userio-native-phone-old-fixture-{}",
        std::process::id()
    ));
    fs::create_dir(&base).unwrap();
    let _cleanup = Fixture(base.clone());
    let root = base.join("recordings");
    let folder = root.join(CALL);
    fs::create_dir(&root).unwrap();
    fs::create_dir(&folder).unwrap();
    for dir in [&root, &folder] {
        fs::set_permissions(dir, fs::Permissions::from_mode(0o700)).unwrap();
    }
    write_json(
        &folder,
        "reserve-source.json",
        &legacy_receipt("fixture-host"),
    );
    write_json(
        &folder,
        "manifest.json",
        &manifest("phone:fixture", "fixture-peer"),
    );
    write_json(
        &folder,
        "live-transcript.json",
        &json!({"caller":"fictional caller","assistant":"fictional assistant"}),
    );
    write_json(
        &folder,
        "transcript.json",
        &json!({"callId":CALL,"tracks":{"caller":{"segments":[{"text":"fictional final"}]}}}),
    );
    for track in ["caller.wav", "assistant.wav"] {
        let path = folder.join(track);
        fs::write(&path, wav()).unwrap();
        fs::set_permissions(path, fs::Permissions::from_mode(0o600)).unwrap();
    }
    let file = base.join("fixture.sqlite");
    let mut db = Connection::open(&file).unwrap();
    db.execute_batch("CREATE TABLE settings(key TEXT PRIMARY KEY,value TEXT);
        CREATE TABLE conversations(user_id TEXT,id TEXT,source TEXT,account_ref TEXT,peer_id TEXT);
        CREATE TABLE phone_conversation_aliases(user_id TEXT,old_id TEXT,canonical_id TEXT);
        CREATE TABLE messages(user_id TEXT,conversation_id TEXT,source TEXT,message_id TEXT,sender TEXT,body TEXT,direction TEXT,received_at REAL,deleted_at REAL);
        INSERT INTO conversations VALUES('owner','chat','phone','phone:fixture','fixture-peer');").unwrap();
    let id = format!("agentcall-archive-{CALL}");
    let msg = json!({"source":"phone","message_id":id,"sender":CALL,"body":"Звонок завершён","direction":"system","received_at":1.0});
    db.execute("INSERT INTO messages VALUES('owner','chat','phone',?1,?2,'Звонок завершён','system',1,NULL)", params![id,CALL]).unwrap();
    let root_file = File::open(&root).unwrap();
    let owner = AdmittedOwner::from_admission("owner").unwrap();
    let read = |tx: &Transaction<'_>| {
        read_old_history_from_root(tx, &owner, "chat", &msg, &root_file, "fixture-host")
    };

    // A read transaction cannot establish the same publication exclusion.
    let deferred = db.transaction().unwrap();
    let _ = deferred
        .query_row("SELECT COUNT(*) FROM settings", [], |r| r.get::<_, i64>(0))
        .unwrap();
    assert!(read(&deferred).is_err());
    deferred.rollback().unwrap();

    let mut competing = Connection::open(&file).unwrap();
    competing.busy_timeout(Duration::ZERO).unwrap();
    let tx = db
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .unwrap();
    let error = competing
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .unwrap_err();
    assert_eq!(
        error.sqlite_error_code(),
        Some(rusqlite::ErrorCode::DatabaseBusy)
    );
    let value = read(&tx).unwrap();
    assert_eq!(value["complete"], true);
    assert_eq!(value["duration"], 1.0 / 8000.0);
    assert_eq!(value["tracks"][0]["transcript"], "fictional final");
    assert_eq!(value["tracks"][1]["transcript"], "fictional assistant");
    assert_eq!(
        value["tracks"][0]["url"],
        format!("/v1/conversations/chat/call-audio/{id}/caller")
    );
    // The existing download/strict v1 observation is NOT extended.
    assert!(observe_v1_from_root(&tx, &owner, "chat", &msg, &root_file, "fixture-host").is_err());

    let foreign = AdmittedOwner::from_admission("foreign").unwrap();
    assert!(
        read_old_history_from_root(&tx, &foreign, "chat", &msg, &root_file, "fixture-host")
            .is_err()
    );
    let mut changed = msg.clone();
    changed["received_at"] = json!(2.0);
    assert!(
        read_old_history_from_root(&tx, &owner, "chat", &changed, &root_file, "fixture-host")
            .is_err()
    );
    write_json(
        &folder,
        "manifest.json",
        &manifest("phone:fixture", "other-peer"),
    );
    assert!(read(&tx).is_err());
    write_json(
        &folder,
        "manifest.json",
        &manifest("phone:fixture", "fixture-peer"),
    );

    write_json(
        &folder,
        "reserve-source.json",
        &legacy_receipt("wrong-host"),
    );
    assert!(read(&tx).is_err());
    write_json(
        &folder,
        "reserve-source.json",
        &json!({"host":"fixture-host","fingerprint":"a".repeat(64),"schema":"phone-archive-v1"}),
    );
    assert!(read(&tx).is_err());
    fs::write(
        folder.join("reserve-source.json"),
        format!(
            r#"{{"host":"fixture-host","host":"fixture-host","fingerprint":"{}"}}"#,
            "a".repeat(64)
        ),
    )
    .unwrap();
    assert!(read(&tx).is_err());
    fs::remove_file(folder.join("reserve-source.json")).unwrap();
    assert!(read(&tx).is_err());
    write_json(
        &folder,
        "other-receipt.json",
        &legacy_receipt("fixture-host"),
    );
    std::os::unix::fs::symlink("other-receipt.json", folder.join("reserve-source.json")).unwrap();
    assert!(read(&tx).is_err());
    fs::remove_file(folder.join("reserve-source.json")).unwrap();
    write_json(&folder, "reserve-source.json", &legacy_receipt("server-44"));
    assert!(read(&tx).is_ok());
    tx.rollback().unwrap();

    // Once the separate writer has committed a v1 claim, even an exact old
    // receipt is no longer admissible and must never be treated as fallback.
    let claim_tx = competing
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .unwrap();
    let claim = json!({"schema":"phone-archive-v1","user_id":"owner","account_ref":"phone:fixture","peer_ref":"fixture-peer","call_id":CALL,"fingerprint":"a".repeat(64)});
    claim_tx
        .execute(
            "INSERT INTO settings VALUES(?1,?2)",
            params![
                format!("agentcall_archive_owner_v1:{CALL}"),
                claim.to_string()
            ],
        )
        .unwrap();
    claim_tx.commit().unwrap();
    let tx = db
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .unwrap();
    assert!(read(&tx).is_err());
    assert!(observe_v1_from_root(&tx, &owner, "chat", &msg, &root_file, "fixture-host").is_err());
}

#[test]
fn missing_recording_omits_audio_only_for_exact_admitted_row_and_authoritative_absence() {
    let base = std::env::temp_dir().join(format!(
        "userio-native-phone-absent-fixture-{}",
        std::process::id()
    ));
    fs::create_dir(&base).unwrap();
    let _cleanup = Fixture(base.clone());
    let root = base.join("recordings");
    fs::create_dir(&root).unwrap();
    fs::set_permissions(&root, fs::Permissions::from_mode(0o700)).unwrap();
    let mut db = Connection::open_in_memory().unwrap();
    db.execute_batch("CREATE TABLE settings(key TEXT PRIMARY KEY,value TEXT);
        CREATE TABLE conversations(user_id TEXT,id TEXT,source TEXT,account_ref TEXT,peer_id TEXT);
        CREATE TABLE phone_conversation_aliases(user_id TEXT,old_id TEXT,canonical_id TEXT);
        CREATE TABLE messages(user_id TEXT,conversation_id TEXT,source TEXT,message_id TEXT,sender TEXT,body TEXT,direction TEXT,received_at REAL,deleted_at REAL);
        INSERT INTO conversations VALUES('owner','chat','phone','phone:fixture','fixture-peer');").unwrap();
    let id = format!("agentcall-archive-{CALL}");
    let msg = json!({"source":"phone","message_id":id,"sender":CALL,"body":"Звонок завершён","direction":"system","received_at":1.0});
    db.execute("INSERT INTO messages VALUES('owner','chat','phone',?1,?2,'Звонок завершён','system',1,NULL)", params![id,CALL]).unwrap();
    let root_file = File::open(&root).unwrap();
    let owner = AdmittedOwner::from_admission("owner").unwrap();
    let foreign = AdmittedOwner::from_admission("foreign").unwrap();
    let read = |tx: &Transaction<'_>| {
        read_unclaimed_history_from_root(tx, &owner, "chat", &msg, &root_file, "fixture-host")
    };

    let deferred = db.transaction().unwrap();
    let _ = deferred
        .query_row("SELECT COUNT(*) FROM settings", [], |r| r.get::<_, i64>(0))
        .unwrap();
    assert!(read(&deferred).is_err());
    deferred.rollback().unwrap();

    let tx = db
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .unwrap();
    assert!(
        read(&tx).unwrap().is_none(),
        "the fixed archive has no such directory; history still exists"
    );
    assert!(read_unclaimed_history_from_root(
        &tx,
        &foreign,
        "chat",
        &msg,
        &root_file,
        "fixture-host"
    )
    .is_err());
    let mut changed = msg.clone();
    changed["received_at"] = json!(2.0);
    assert!(read_unclaimed_history_from_root(
        &tx,
        &owner,
        "chat",
        &changed,
        &root_file,
        "fixture-host"
    )
    .is_err());

    let folder = root.join(CALL);
    fs::create_dir(&folder).unwrap();
    fs::set_permissions(&folder, fs::Permissions::from_mode(0o700)).unwrap();
    // Existing but incomplete/missing receipt is not a proven absence.
    assert!(read(&tx).is_err());
    fs::remove_dir(&folder).unwrap();
    std::os::unix::fs::symlink("missing-folder", &folder).unwrap();
    assert!(
        read(&tx).is_err(),
        "a dangling symlink is an observed invalid directory"
    );
    fs::remove_file(&folder).unwrap();

    tx.execute(
        "INSERT INTO settings VALUES(?1,'malformed')",
        params![format!("agentcall_archive_owner_v1:{CALL}")],
    )
    .unwrap();
    assert!(
        read(&tx).is_err(),
        "a committed or observed claim never takes the absence path"
    );
    tx.execute("DELETE FROM settings", []).unwrap();
    tx.execute("UPDATE messages SET deleted_at=2", []).unwrap();
    assert!(
        read(&tx).is_err(),
        "deleted messages cannot select archive absence"
    );
}
