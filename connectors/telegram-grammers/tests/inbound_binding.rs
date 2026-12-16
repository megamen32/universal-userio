use std::process::Command;

#[test]
fn omitted_binding_keeps_unverified_listener_available() {
    let dir = tempfile::tempdir().unwrap();
    let token = dir.path().join("connector");
    std::fs::write(&token, "synthetic-connector").unwrap();
    let mut child = Command::new(env!("CARGO_BIN_EXE_userio-telegram-grammers"))
        .env("USERIO_CONNECTOR_USER", "fixture").env("USERIO_CONNECTOR_ACCOUNT", "telegram:123")
        .env("USERIO_CONNECTOR_DB", dir.path().join("missing.sqlite"))
        .env("USERIO_CONNECTOR_TOKEN_FILE", token).env("USERIO_CONNECTOR_ADDR", "127.0.0.1:0")
        .env_remove("USERIO_CONNECTOR_INBOUND_BINDING").env_remove("USERIO_CONNECTOR_VERIFIED_OWNER")
        .stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null()).spawn().unwrap();
    std::thread::sleep(std::time::Duration::from_millis(500));
    let status = child.try_wait().unwrap();
    if status.is_none() { child.kill().unwrap(); }
    child.wait().unwrap();
    assert!(status.is_none(), "omitted binding unexpectedly stopped listener");
}

#[test]
fn partial_inbound_binding_is_rejected_before_listener_startup() {
    let dir=tempfile::tempdir().unwrap();
    let token=dir.path().join("token");
    std::fs::write(&token,"synthetic-connector").unwrap();
    let mut child=Command::new(env!("CARGO_BIN_EXE_userio-telegram-grammers"))
        .env("USERIO_CONNECTOR_USER","fixture")
        .env("USERIO_CONNECTOR_ACCOUNT","telegram:123")
        .env("USERIO_CONNECTOR_DB",dir.path().join("missing.sqlite"))
        .env("USERIO_CONNECTOR_TOKEN_FILE",token)
        .env("USERIO_CONNECTOR_ADDR","127.0.0.1:0")
        .env("USERIO_CONNECTOR_INBOUND_BINDING",r#"{"account_ref":"telegram:123"}"#)
        .stdout(std::process::Stdio::piped()).stderr(std::process::Stdio::piped()).spawn().unwrap();
    std::thread::sleep(std::time::Duration::from_millis(500));
    let status=child.try_wait().unwrap();
    if status.is_none() { child.kill().unwrap(); }
    let result=child.wait_with_output().unwrap();
    assert!(status.is_some(),"malformed binding started listener");
    assert!(!result.status.success());
    assert!(result.stdout.is_empty(),"listener must not announce readiness");
}

#[test]
fn account_scope_binding_needs_no_room_and_rejects_foreign_accounts() {
    let dir=tempfile::tempdir().unwrap();
    let connector=dir.path().join("connector");
    let inbound=dir.path().join("inbound");
    std::fs::write(&connector,"synthetic-connector").unwrap();
    std::fs::write(&inbound,"synthetic-inbound").unwrap();
    for (binding,expected) in [
        (serde_json::json!({"account_ref":"telegram:123","port":"18093","token_file":inbound}),"inbound requires verified owner"),
        (serde_json::json!({"account_ref":"telegram:999","port":"18093","token_file":inbound}),"invalid inbound binding"),
        (serde_json::json!({"account_ref":"telegram:123","peer_id":"1","port":"18093","token_file":inbound}),"invalid inbound binding"),
    ] {
        let output=Command::new(env!("CARGO_BIN_EXE_userio-telegram-grammers"))
            .env("USERIO_CONNECTOR_USER","fixture").env("USERIO_CONNECTOR_ACCOUNT","telegram:123")
            .env("USERIO_CONNECTOR_DB",dir.path().join("missing.sqlite"))
            .env("USERIO_CONNECTOR_TOKEN_FILE",&connector).env("USERIO_CONNECTOR_ADDR","127.0.0.1:0")
            .env("USERIO_CONNECTOR_INBOUND_BINDING",binding.to_string()).output().unwrap();
        assert!(!output.status.success());
        assert!(output.stdout.is_empty());
        let stderr=String::from_utf8_lossy(&output.stderr);
        assert!(stderr.contains(expected), "expected {expected:?}, got {stderr}");
    }
}

#[test]
fn reused_token_and_wrong_account_fail_before_readiness() {
    let dir=tempfile::tempdir().unwrap();
    let connector=dir.path().join("connector");
    let inbound=dir.path().join("inbound");
    std::fs::write(&connector,"synthetic-shared").unwrap();
    std::fs::write(&inbound,"synthetic-shared").unwrap();
    for (account,expected) in [("telegram:123","invalid inbound credential"),("telegram:999","invalid inbound binding")] {
        let binding=serde_json::json!({"account_ref":account,"peer_id":"1","conversation_id":"fixture","port":"12345","token_file":inbound});
        let output=Command::new(env!("CARGO_BIN_EXE_userio-telegram-grammers"))
            .env("USERIO_CONNECTOR_USER","fixture").env("USERIO_CONNECTOR_ACCOUNT","telegram:123")
            .env("USERIO_CONNECTOR_DB",dir.path().join("missing.sqlite"))
            .env("USERIO_CONNECTOR_TOKEN_FILE",&connector).env("USERIO_CONNECTOR_ADDR","127.0.0.1:0")
            .env("USERIO_CONNECTOR_INBOUND_BINDING",binding.to_string()).output().unwrap();
        assert!(!output.status.success());
        assert!(output.stdout.is_empty());
        assert!(String::from_utf8_lossy(&output.stderr).contains(expected));
    }
}

#[test]
fn wrong_conversation_and_peer_fail_before_readiness() {
    let dir = tempfile::tempdir().unwrap();
    let connector = dir.path().join("connector");
    let inbound = dir.path().join("inbound");
    let db = dir.path().join("store.sqlite");
    std::fs::write(&connector, "synthetic-connector").unwrap();
    std::fs::write(&inbound, "synthetic-inbound").unwrap();
    let conn = rusqlite::Connection::open(&db).unwrap();
    conn.execute_batch("CREATE TABLE provider_accounts(user_id TEXT,id TEXT,provider TEXT,can_read INTEGER,enabled INTEGER); CREATE TABLE conversations(user_id TEXT,id TEXT,account_ref TEXT,source TEXT,peer_id TEXT); INSERT INTO provider_accounts VALUES('fixture','telegram:123','telegram',1,1); INSERT INTO conversations VALUES('fixture','room','telegram:123','telegram','1');").unwrap();
    for (conversation, peer, expected) in [("other", "1", "inbound scope unavailable"), ("room", "2", "invalid inbound scope")] {
        let binding = serde_json::json!({"account_ref":"telegram:123","peer_id":peer,"conversation_id":conversation,"port":"12345","token_file":inbound});
        let output = Command::new(env!("CARGO_BIN_EXE_userio-telegram-grammers"))
            .env("USERIO_CONNECTOR_USER", "fixture").env("USERIO_CONNECTOR_ACCOUNT", "telegram:123")
            .env("USERIO_CONNECTOR_DB", &db).env("USERIO_CONNECTOR_TOKEN_FILE", &connector)
            .env("USERIO_CONNECTOR_ADDR", "127.0.0.1:0")
            .env("USERIO_CONNECTOR_INBOUND_BINDING", binding.to_string()).output().unwrap();
        assert!(!output.status.success());
        assert!(output.stdout.is_empty());
        assert!(String::from_utf8_lossy(&output.stderr).contains(expected));
    }
}
