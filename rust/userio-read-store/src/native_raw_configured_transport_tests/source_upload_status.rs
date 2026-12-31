use super::*;
use serde_json::Value;

#[test]
fn raw_source_upload_status_get_existing_personal_scope_metadata_only() {
    let f = Fixture::new();
    let (transport, path) = fixture(&f);
    add_primary_fixture(&path);
    let db = rusqlite::Connection::open(&path).unwrap();
    db.execute_batch("INSERT INTO provider_accounts(user_id,id,provider,display_name,can_read,can_reply,credential_ref,enabled)
      VALUES('fictional-other-owner','telegram:fixture','telegram','Synthetic',1,1,'fixture-reference',1);
      INSERT INTO conversations(user_id,id,conversation_key,route_id,source,sender,updated_at,account_ref,peer_id)
      VALUES('fictional-other-owner','fixture-chat','fixture-own','route','telegram','fixture-sender',1,'telegram:fixture','fixture-peer'),
      ('fictional-configured-owner','fixture-foreign','fixture-foreign','route','telegram','foreign',1,'telegram:fixture','foreign-peer');
      CREATE TABLE messenger_uploads (
        user_id TEXT NOT NULL,id TEXT NOT NULL,request_id TEXT NOT NULL,binding TEXT NOT NULL,
        metadata TEXT NOT NULL,hash TEXT NOT NULL,data BLOB,expires_at REAL NOT NULL,
        action_id TEXT NOT NULL DEFAULT '',PRIMARY KEY(user_id,id),UNIQUE(user_id,request_id));").unwrap();
    // A real legacy fixture uses the owner in upload_id and canonical metadata.
    // Rebind only the synthetic upload id to this transport's admitted owner.
    let cases: Value = serde_json::from_str(include_str!(
        "../../tests/fixtures/source_upload_status.json"
    ))
    .unwrap();
    let row = &cases[0]["row"];
    use sha2::{Digest, Sha256};
    let owner = "fictional-other-owner";
    let request_id = row["request_id"].as_str().unwrap();
    let upload_id = format!(
        "upload_{:x}",
        Sha256::digest(format!("{owner}\0{request_id}"))
    );
    let mut metadata: Value = serde_json::from_str(row["metadata"].as_str().unwrap()).unwrap();
    metadata["upload_id"] = json!(upload_id);
    let raw_meta = serde_json::to_string(&metadata).unwrap();
    let raw_binding = row["binding"].as_str().unwrap();
    let hash = format!(
        "{:x}",
        Sha256::digest(format!(
            "{{\"binding\":{raw_binding},\"metadata\":{raw_meta}}}"
        ))
    );
    db.execute(
        "INSERT INTO messenger_uploads VALUES(?1,?2,?3,?4,?5,?6,?7,4102444800,'')",
        rusqlite::params![
            owner,
            upload_id,
            request_id,
            raw_binding,
            raw_meta,
            hash,
            row["data"].as_str().unwrap().as_bytes()
        ],
    )
    .unwrap();
    drop(db);
    let before = fs::read(&path).unwrap();
    let TransportRuntime::Read(runtime) = &transport.runtime else {
        panic!("fixture reader")
    };
    let (runtime, policy) = runtime.retained_pair();
    let get = |target: &str, headers: &str| {
        assert!(configured_metadata_target_supported(target));
        let raw = request(&transport, "GET", target, headers).unwrap();
        let pairs: Vec<_> = raw.head.header_pairs().collect();
        runtime.serve_stage_raw_request(policy, raw.head.method(), raw.head.raw_target(), &pairs)
    };
    let own = "Authorization: Bearer fixture-primary-full\r\n";
    let configured = format!("Authorization: {AUTH}\r\n");
    let query = format!("request_id={request_id}&source_message_id=fixture-source-message");
    let target = format!("/v1/conversations/fixture%2Dchat/uploads?{query}");
    let reply = get(&target, own);
    assert_eq!(reply.status, 200);
    assert_eq!(reply.body["upload_id"], metadata["upload_id"]);
    assert_eq!(reply.body["state"], "staged");
    assert!(!reply.body.to_string().contains("fixture file contents"));
    assert_eq!(get(&target, &configured).status, 403);
    assert_eq!(
        get(
            &target,
            "Authorization: Bearer fixture-primary-readonly\r\n"
        )
        .status,
        403
    );
    assert_eq!(
        get(
            &format!("/v1/conversations/fixture-foreign/uploads?{query}"),
            own
        )
        .status,
        404
    );
    assert_eq!(
        get(&format!("{target}&user_id=fictional-configured-owner"), own).status,
        400
    );
    assert_eq!(
        get(
            &format!("/v1/conversations/fixture-chat/uploads?request_id={request_id}"),
            own
        )
        .status,
        503
    );
    assert_eq!(get(&format!("/v1/conversations/fixture-chat/uploads?request_id={request_id}&source_message_id=different"),own).status,409);
    assert_eq!(fs::read(&path).unwrap(), before);
    let db = rusqlite::Connection::open(&path).unwrap();
    db.execute_batch(
        "UPDATE provider_accounts SET can_reply=0 WHERE user_id='fictional-other-owner'",
    )
    .unwrap();
    drop(db);
    let disabled = fs::read(&path).unwrap();
    assert_eq!(get(&target, own).status, 403);
    assert_eq!(fs::read(&path).unwrap(), disabled);
}
