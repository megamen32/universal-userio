use super::stream::parse_range;
use super::*;
use serde_json::json;
use std::{fs, os::unix::fs::PermissionsExt};
#[test]
fn exact_legacy_audio_range_and_bounded_stream() {
    assert_eq!(parse_range(None, 46), Some((0, 45, 200)));
    assert_eq!(parse_range(Some("bytes=1-3"), 46), Some((1, 3, 206)));
    assert_eq!(parse_range(Some("bytes=-2"), 46), Some((44, 45, 206)));
    assert_eq!(parse_range(Some("bytes=44-100"), 46), Some((44, 45, 206)));
    for range in [
        "bytes=46-",
        "bytes=-0",
        "bytes=4-1",
        "bytes=1-2,3-4",
        "bytes=-",
        "items=1-2",
    ] {
        assert_eq!(parse_range(Some(range), 46), None);
    }
}
#[test]
fn exact_v1_archive_claim_and_descriptor_receipt_only_current_owner() {
    let call = "01234567-89ab-cdef-0123-456789abcdef";
    let root = std::env::temp_dir().join(format!("userio-native-phone-v1-{}", std::process::id()));
    fs::create_dir(&root).unwrap();
    fs::set_permissions(&root, fs::Permissions::from_mode(0o700)).unwrap();
    struct Cleanup(std::path::PathBuf);
    impl Drop for Cleanup {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }
    let _cleanup = Cleanup(root.clone());
    let folder = root.join(call);
    fs::create_dir(&folder).unwrap();
    fs::set_permissions(&folder, fs::Permissions::from_mode(0o700)).unwrap();
    let fingerprint = "a".repeat(64);
    let claim = json!({"schema":"phone-archive-v1","user_id":"owner","account_ref":"phone:fixture","peer_ref":"44","call_id":call,"fingerprint":fingerprint});
    let mut receipt = claim.clone();
    receipt["host"] = json!("server-44");
    receipt["bytes"] = json!(88);
    receipt["published"] = json!(true);
    fs::write(folder.join("reserve-source.json"), receipt.to_string()).unwrap();
    fs::write(folder.join("manifest.json"),json!({"callId":call,"peerFields":{"accountRef":"phone:fixture","peerRef":"44"},"sampleRate":8000,"complete":true}).to_string()).unwrap();
    let mut wav = vec![0u8; 46];
    wav[0..4].copy_from_slice(b"RIFF");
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
    for track in ["caller.wav", "assistant.wav"] {
        fs::write(folder.join(track), &wav).unwrap();
    }
    fs::write(
        folder.join("live-transcript.json"),
        r#"{"caller":"fixture caller","assistant":"fixture assistant"}"#,
    )
    .unwrap();
    fs::write(folder.join("transcript.json"),json!({"callId":call,"tracks":{"caller":{"segments":[{"text":"final one"},{"text":"final two"}]}}}).to_string()).unwrap();
    let mut db = rusqlite::Connection::open_in_memory().unwrap();
    db.execute_batch("CREATE TABLE settings(key TEXT PRIMARY KEY,value TEXT);CREATE TABLE conversations(user_id TEXT,id TEXT,source TEXT,account_ref TEXT,peer_id TEXT);CREATE TABLE phone_conversation_aliases(user_id TEXT,old_id TEXT,canonical_id TEXT);CREATE TABLE messages(user_id TEXT,conversation_id TEXT,source TEXT,message_id TEXT,sender TEXT,body TEXT,direction TEXT,received_at REAL,deleted_at REAL);INSERT INTO conversations VALUES('owner','chat','phone','phone:fixture','44');").unwrap();
    let id = format!("agentcall-archive-{call}");
    let msg = json!({"source":"phone","message_id":id,"sender":call,"body":"Звонок завершён","direction":"system","received_at":1.0});
    db.execute("INSERT INTO messages VALUES('owner','chat','phone',?1,?2,'Звонок завершён','system',1,NULL)",rusqlite::params![id,call]).unwrap();
    db.execute(
        "INSERT INTO settings VALUES(?1,?2)",
        rusqlite::params![
            format!("agentcall_archive_owner_v1:{call}"),
            claim.to_string()
        ],
    )
    .unwrap();
    let tx = db
        .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
        .unwrap();
    let root_file = std::fs::File::open(&root).unwrap();
    let owner = crate::AdmittedOwner::from_admission("owner").unwrap();
    let result = read_v1_from_root(&tx, &owner, "chat", &msg, &root_file, "server-44").unwrap();
    assert_eq!(result["complete"], true);
    assert_eq!(result["tracks"][0]["transcript"], "final one\nfinal two");
    assert_eq!(result["tracks"][1]["transcript"], "fixture assistant");
    let archive = observe_v1_from_root(&tx, &owner, "chat", &msg, &root_file, "server-44").unwrap();
    let mut track = NativePhoneAudioStream::from_observation(
        root_file.try_clone().unwrap(),
        archive,
        "caller",
        Some("bytes=0-3"),
        false,
    )
    .unwrap();
    let mut data = [0u8; 65536];
    assert_eq!(track.read_next(&mut data).unwrap(), 4);
    assert_eq!(&data[..4], b"RIFF");
    assert_eq!(track.read_next(&mut data).unwrap(), 0);
    let foreign = crate::AdmittedOwner::from_admission("other").unwrap();
    assert!(read_v1_from_root(&tx, &foreign, "chat", &msg, &root_file, "server-44").is_err());
    fs::remove_file(folder.join("assistant.wav")).unwrap();
    std::os::unix::fs::symlink("caller.wav", folder.join("assistant.wav")).unwrap();
    assert!(read_v1_from_root(&tx, &owner, "chat", &msg, &root_file, "server-44").is_err());
}
