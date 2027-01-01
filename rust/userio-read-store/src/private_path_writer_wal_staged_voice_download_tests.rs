#[cfg(all(
    feature = "raw-http-transport",
    feature = "telegram-native-registry-http"
))]
#[test]
fn selected_private_voice_download_rechecks_scope_and_holds_legacy_claim() {
    if !isolated_child("selected_private_voice_download_rechecks_scope_and_holds_legacy_claim") {
        return;
    }
    use crate::owner_read_router::owner_accounts_projection::configured_telegram_account_read::voice_retry_download::download_due_voice_retry;
    use serde_json::{json,Value};
    use std::{io::{BufRead,BufReader,Read,Write},net::TcpListener,os::fd::AsRawFd,sync::{Arc,atomic::{AtomicUsize,Ordering as AtomicOrdering}},time::Instant};
    let source = Fixture::new();
    let backup = Fixture::new();
    let path = source.0.join("candidate.sqlite3");
    let db = source.connection();
    db.execute_batch("CREATE TABLE users (id TEXT PRIMARY KEY, username TEXT UNIQUE NOT NULL COLLATE NOCASE,
        password_salt BLOB NOT NULL,password_hash BLOB NOT NULL,password_iterations INTEGER NOT NULL,
        role TEXT NOT NULL,created_at REAL NOT NULL,updated_at REAL NOT NULL,auth_kind TEXT NOT NULL DEFAULT 'password');
        CREATE TABLE settings(key TEXT PRIMARY KEY,value TEXT NOT NULL);
        INSERT INTO users VALUES('fictional-owner','fixture',X'01',X'02',1,'owner',1,1,'password');
        INSERT INTO settings VALUES('service_owner_user_id','fictional-owner');").unwrap();
    let mut primary =
        stage_fixture_wal(db, &path, &backup.0, 123, select(Some("9_991"), None, None))
            .unwrap()
            .activate_selected()
            .unwrap()
            .attach_read_store()
            .unwrap();
    let payload = json!({"route_id":"telegram","account_id":"telegram:voice","event":{"event_type":"new_message","cursor":"1",
        "message":{"id":32,"peer_id":88,"message":"","date":"2024-01-02T03:04:05+00:00","outgoing":false,"sender_id":88,
        "reply_to_msg_id":null,"media":{"kind":"voice","media_handle":"fictional-private-handle","mime_type":"audio/ogg"}}}});
    let at =
        userio_core::telegram_passive_projection::project_passive_incoming(&payload, 1730000000.0)
            .unwrap()
            .received_at;
    primary.with_primary(|_,writer| {
        writer.execute_batch("INSERT INTO user_preferences(user_id,key,value,updated_at) VALUES('fictional-owner','capability:read','1',0);
            INSERT INTO provider_accounts(user_id,id,provider,display_name,can_read,can_reply,credential_ref,enabled)
            VALUES('fictional-owner','telegram:voice','telegram','Synthetic',1,0,'connector:fixture',1);
            INSERT INTO conversations(user_id,id,conversation_key,route_id,source,sender,identity_id,response_mode,updated_at,conversation_kind,peer_id,account_ref)
            VALUES('fictional-owner','voice-room','telegram:telegram:voice:88','telegram','telegram','88',NULL,'approve',1,'direct','88','telegram:voice');
            CREATE TABLE voice_transcription_retries(retry_key TEXT PRIMARY KEY,entry_json TEXT NOT NULL,payload_json TEXT NOT NULL,next_attempt REAL NOT NULL,attempts INTEGER NOT NULL DEFAULT 0);").unwrap();
        writer.execute("INSERT INTO messages(user_id,source,message_id,conversation_id,sender,body,direction,received_at) VALUES('fictional-owner','telegram','telegram:voice|88:32','voice-room','88','[Voice message]','incoming',?1)",[at]).unwrap();
        writer.execute_batch("INSERT INTO message_attachments(user_id,source,message_id,idx,kind,content_type,filename,transcription_status)
            VALUES('fictional-owner','telegram','telegram:voice|88:32',0,'voice','audio/ogg','attachment-0','retryable')").unwrap();
        writer.execute("INSERT INTO voice_transcription_retries VALUES('fictional-owner|telegram:voice|88:32',?1,?2,1,0)",rusqlite::params![json!({"user_id":"fictional-foreign","account_ref":"telegram:voice"}).to_string(),payload.to_string()]).unwrap();
    }).unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let endpoint = format!("http://{}", listener.local_addr().unwrap());
    let token_path = source.0.join("synthetic-token");
    fs::write(&token_path, b"fictional-token").unwrap();
    fs::set_permissions(&token_path, fs::Permissions::from_mode(0o600)).unwrap();
    std::env::set_var("USERIO_CONNECTORS_V1",json!([{"user_id":"fictional-owner","account_ref":"telegram:voice","url":endpoint,"token_file":token_path.to_str().unwrap()}]).to_string());
    let count = Arc::new(AtomicUsize::new(0));
    let observed = count.clone();
    let fixture_path = path.clone();
    let fake = std::thread::spawn(move || {
        let deadline = Instant::now() + Duration::from_secs(12);
        // Durable fixture changes are committed and the temporary connection
        // closed before the simulated provider returns any response bytes.
        let change = |mode: &str| {
            // Keep the stage's exact in-process descriptor census valid.
            // Simulate an independent process's committed fixture mutation,
            // not an extra SQLite connection in the retained stage process.
            let (_, module) = module_path!().split_once("::").unwrap();
            let name = format!("{module}::selected_voice_fixture_mutation_child");
            let output = std::process::Command::new(std::env::current_exe().unwrap())
                .args(["--exact", &name, "--test-threads=1", "--nocapture"])
                .env("USERIO_VOICE_FIXTURE_MUTATION", mode)
                .env("USERIO_VOICE_FIXTURE_PATH", &fixture_path)
                .output()
                .unwrap();
            assert!(output.status.success() && String::from_utf8_lossy(&output.stdout).contains("1 passed"));
        };
        while observed.load(AtomicOrdering::SeqCst) < 6 && Instant::now() < deadline {
            let Ok((mut stream, _)) = listener.accept() else {
                std::thread::sleep(Duration::from_millis(10));
                continue;
            };
            stream
                .set_read_timeout(Some(Duration::from_secs(2)))
                .unwrap();
            let mut reader = BufReader::new(&mut stream);
            let mut first = String::new();
            reader.read_line(&mut first).unwrap();
            let mut authorization = String::new();
            let mut size = 0usize;
            loop {
                let mut line = String::new();
                reader.read_line(&mut line).unwrap();
                if line == "\r\n" {
                    break;
                }
                if let Some((name, value)) = line.split_once(':') {
                    if name.eq_ignore_ascii_case("authorization") {
                        authorization = value.trim().into();
                    }
                    if name.eq_ignore_ascii_case("content-length") {
                        size = value.trim().parse().unwrap();
                    }
                }
            }
            assert_eq!(authorization, "Bearer fictional-token");
            let index = observed.fetch_add(1, AtomicOrdering::SeqCst);
            let response = if matches!(index, 0 | 1 | 2 | 4) {
                assert!(first.starts_with("GET /v1/capabilities "));
                if index == 0 {
                    change("queue");
                } else if index == 1 {
                    change("account");
                }
                json!({"version":1,"capabilities":["download"]})
            } else {
                assert!(first.starts_with("POST /v1/execute "));
                let mut raw = vec![0; size];
                reader.read_exact(&mut raw).unwrap();
                let request: Value = serde_json::from_slice(&raw).unwrap();
                assert_eq!(request["account_ref"], "telegram:voice");
                assert_eq!(request["operation"], "download");
                assert_eq!(
                    request["input"],
                    json!({"media_handle":"fictional-private-handle"})
                );
                if index == 3 {
                    change("queue");
                }
                json!({"version":1,"request_id":request["request_id"],"ok":true,"effect":"accepted","result":{"content":{"dataBase64":"YXVkaW8=","mimeType":"audio/ogg"}}})
            };
            drop(reader);
            let body = response.to_string();
            write!(stream,"HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",body.len(),body).unwrap();
        }
        assert_eq!(observed.load(AtomicOrdering::SeqCst), 6);
    });
    assert!(download_due_voice_retry(&mut primary, 1730000000.0).is_err());
    assert_eq!(count.load(AtomicOrdering::SeqCst), 0);
    primary
        .with_primary(|_, db| {
            db.execute(
                "UPDATE voice_transcription_retries SET entry_json=?1",
                [json!({"user_id":"fictional-owner","account_ref":"telegram:voice"}).to_string()],
            )
            .unwrap();
        })
        .unwrap();
    primary.with_primary(|_, db| {
        db.execute("UPDATE conversations SET peer_id='99' WHERE id='voice-room'", []).unwrap();
    }).unwrap();
    assert!(download_due_voice_retry(&mut primary, 1730000000.0).is_err());
    assert_eq!(count.load(AtomicOrdering::SeqCst), 0);
    primary.with_primary(|_, db| {
        db.execute("UPDATE conversations SET peer_id='88' WHERE id='voice-room'", []).unwrap();
        db.execute("UPDATE voice_transcription_retries SET retry_key='fictional-owner|telegram:voice|99:32'", []).unwrap();
    }).unwrap();
    assert!(download_due_voice_retry(&mut primary, 1730000000.0).is_err());
    assert_eq!(count.load(AtomicOrdering::SeqCst), 0);
    primary.with_primary(|_, db| {
        db.execute("UPDATE voice_transcription_retries SET retry_key='fictional-owner|telegram:voice|88:32'", []).unwrap();
    }).unwrap();

    // Changed queue after capability GET: no POST, no usable download.
    assert!(download_due_voice_retry(&mut primary, 1730000000.0).is_err());
    assert_eq!(count.load(AtomicOrdering::SeqCst), 1);
    primary.with_primary(|_, db| {
        db.execute("UPDATE voice_transcription_retries SET attempts=0", []).unwrap();
    }).unwrap();
    // Revoked account after capability GET: no POST.
    assert!(download_due_voice_retry(&mut primary, 1730000000.0).is_err());
    assert_eq!(count.load(AtomicOrdering::SeqCst), 2);
    primary.with_primary(|_, db| {
        db.execute("UPDATE provider_accounts SET enabled=1 WHERE id='telegram:voice'", []).unwrap();
    }).unwrap();
    // Exact correlated response nevertheless cannot be used after the
    // selected queue row changes while the POST is in flight.
    assert!(download_due_voice_retry(&mut primary, 1730000000.0).is_err());
    assert_eq!(count.load(AtomicOrdering::SeqCst), 4);
    primary.with_primary(|_, db| {
        let attempts: i64 = db.query_row("SELECT attempts FROM voice_transcription_retries", [], |r|r.get(0)).unwrap();
        assert_eq!(attempts, 1);
        db.execute("UPDATE voice_transcription_retries SET attempts=0", []).unwrap();
    }).unwrap();

    let receipt = download_due_voice_retry(&mut primary, 1730000000.0)
        .unwrap()
        .unwrap();
    assert_eq!(receipt.fictional_observation(), (5, "audio/ogg"));
    fake.join().unwrap();
    let lock = fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open(path.with_file_name("candidate.sqlite3.voice-retry.lock"))
        .unwrap();
    assert_ne!(
        unsafe { libc::flock(lock.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) },
        0
    );
    drop(receipt);
    assert_eq!(
        unsafe { libc::flock(lock.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) },
        0
    );
    assert_eq!(
        primary
            .with_primary(|_, db| db
                .query_row(
                    "SELECT count(*) FROM voice_transcription_retries WHERE attempts=0",
                    [],
                    |r| r.get::<_, i64>(0)
                )
                .unwrap())
            .unwrap(),
        1
    );
}


// Invoked only by the synthetic loopback fixture above. No generic SQL or
// production path; the separate process avoids disturbing retained FD roles.
#[cfg(all(feature = "raw-http-transport", feature = "telegram-native-registry-http"))]
#[test]
fn selected_voice_fixture_mutation_child() {
    let Ok(mode) = std::env::var("USERIO_VOICE_FIXTURE_MUTATION") else { return; };
    let path = PathBuf::from(std::env::var_os("USERIO_VOICE_FIXTURE_PATH").unwrap());
    let parent = path.parent().unwrap();
    assert_eq!(path.file_name().unwrap(), "candidate.sqlite3");
    assert_eq!(parent.parent().unwrap(), std::env::temp_dir().canonicalize().unwrap());
    assert!(parent.file_name().unwrap().to_string_lossy().starts_with("userio-staged-wal-"));
    let db = rusqlite::Connection::open(path).unwrap();
    let sql = match mode.as_str() {
        "queue" => "UPDATE voice_transcription_retries SET attempts=1 WHERE retry_key='fictional-owner|telegram:voice|88:32'",
        "account" => "UPDATE provider_accounts SET enabled=0 WHERE user_id='fictional-owner' AND id='telegram:voice'",
        _ => panic!("unknown synthetic fixture mutation"),
    };
    assert_eq!(db.execute(sql, []).unwrap(), 1);
    db.close().unwrap();
}
