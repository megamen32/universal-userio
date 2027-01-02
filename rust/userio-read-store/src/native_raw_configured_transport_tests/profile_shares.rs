use super::*;

#[test]
fn raw_profile_shares_rest_verifies_full_direct_profile_and_filters_active_incoming() {
    let f = Fixture::new();
    let (transport, path) = fixture(&f);
    add_primary_fixture(&path);
    let db = rusqlite::Connection::open(&path).unwrap();
    db.execute_batch("CREATE TABLE profile_shares
        (id TEXT PRIMARY KEY,owner_id TEXT NOT NULL,grantee_id TEXT NOT NULL,
         account_ref TEXT NOT NULL,folder_id INTEGER NOT NULL,peers TEXT NOT NULL,
         created_at REAL NOT NULL,revoked_at REAL);
        INSERT INTO user_preferences VALUES ('fictional-other-owner','capability:read','0',0);
        INSERT INTO profile_shares VALUES
          ('fixture-new','fictional-configured-owner','fictional-other-owner','telegram:fixture-new',3,'fixture-hidden-peer',2,NULL),
          ('fixture-old','fictional-configured-owner','fictional-other-owner','telegram:fixture-old',2,'fixture-hidden-peer',1,NULL),
          ('fixture-revoked','fictional-configured-owner','fictional-other-owner','telegram:fixture-revoked',4,'fixture-hidden-peer',3,4),
          ('fixture-outgoing','fictional-other-owner','fictional-configured-owner','telegram:fixture-outgoing',5,'fixture-hidden-peer',5,NULL),
          ('fixture-foreign','fictional-configured-owner','fictional-unrelated','telegram:fixture-foreign',6,'fixture-hidden-peer',6,NULL);").unwrap();
    use crate::private_token_digest::credential_digest;
    db.execute(
        "INSERT INTO api_tokens(id,user_id,token_hash,kind,token_type,scope,expires_at)
        VALUES('fixture-oauth','fictional-other-owner',?1,'oauth','access','userio',4102444800)",
        [credential_digest("fixture-profile-oauth").as_slice()],
    )
    .unwrap();
    for (id, token, scope, refs) in [
        (
            "fixture-messenger",
            "fixture-profile-messenger",
            "messenger_actions",
            Some("[\"telegram:fixture-new\"]"),
        ),
        (
            "fixture-recorder",
            "fixture-profile-recorder",
            "meeting_recording",
            None,
        ),
    ] {
        db.execute(
            "INSERT INTO api_tokens(id,user_id,token_hash,kind,token_type,scope,account_refs)
             VALUES(?1,'fictional-other-owner',?2,'personal','access',?3,?4)",
            rusqlite::params![id, credential_digest(token).as_slice(), scope, refs],
        )
        .unwrap();
    }
    let cookie = format!("fictional_{}", "x".repeat(33));
    db.execute(
        "INSERT INTO oauth_sessions(session_hash,user_id,expires_at)
        VALUES(?1,'fictional-other-owner',4102444800)",
        [credential_digest(&cookie).as_slice()],
    )
    .unwrap();
    drop(db);
    let before = fs::read(&path).unwrap();
    let personal = "Authorization: Bearer fixture-primary-full\r\n";
    let oauth = "Authorization: Bearer fixture-profile-oauth\r\n";
    let web = format!("Cookie: userio_web_session={cookie}\r\n");
    let configured = format!("Authorization: {AUTH}\r\n");
    let TransportRuntime::Read(runtime) = &transport.runtime else {
        panic!("fixture reader");
    };
    let (runtime, policy) = runtime.retained_pair();
    // Exercise the selected staged direct request entry with the real parsed
    // raw head. The read-only transport's serve_received deliberately uses
    // only configured service credentials, unlike the staged branch.
    let serve = |method: &str, target: &str, headers: &str| {
        assert!(configured_metadata_target_supported(target));
        let raw = request(&transport, method, target, headers).unwrap();
        let pairs: Vec<_> = raw.head.header_pairs().collect();
        runtime.serve_stage_raw_request(policy, raw.head.method(), raw.head.raw_target(), &pairs)
    };
    let get = |target: &str, headers: &str| serve("GET", target, headers);
    let expected = json!({"ok":true,"shares":[
        {"id":"fixture-old","owner_id":"fictional-configured-owner","grantee_id":"fictional-other-owner",
         "account_ref":"telegram:fixture-old","folder_id":2,"revoked_at":null},
        {"id":"fixture-new","owner_id":"fictional-configured-owner","grantee_id":"fictional-other-owner",
         "account_ref":"telegram:fixture-new","folder_id":3,"revoked_at":null}
    ]});
    for headers in [personal, oauth, web.as_str()] {
        for target in [
            "/v1/profile-shares",
            "/v1/profile-shares?user_id=fictional-configured-owner",
        ] {
            let got = get(target, headers);
            assert_eq!(got.status, 200);
            assert_eq!(got.body, expected);
            assert!(!got.body.to_string().contains("fixture-hidden-peer"));
        }
    }
    let got = get(
        "/v1/profile-shares",
        "Authorization: Bearer fixture-primary-read-disabled\r\n",
    );
    assert_eq!(
        (got.status, got.body),
        (
            200,
            json!({"ok":true,"shares":[
                {"id":"fixture-outgoing","owner_id":"fictional-other-owner","grantee_id":"fictional-configured-owner",
                 "account_ref":"telegram:fixture-outgoing","folder_id":5,"revoked_at":null}
            ]})
        )
    );
    let denied = get("/v1/profile-shares", &configured);
    assert_eq!(
        (denied.status, denied.body),
        (403, json!({"ok":false,"error":"full_profile_required"}))
    );
    let denied = get(
        "/v1/profile-shares",
        "Authorization: Bearer fixture-primary-readonly\r\n",
    );
    assert_eq!(
        (denied.status, denied.body),
        (403, json!({"error":"read_only_token"}))
    );
    assert_eq!(
        get(
            "/v1/profile-shares",
            "Authorization: Bearer fictional-other\r\n"
        )
        .status,
        503
    );
    for (token, error) in [
        ("fixture-profile-messenger", "messenger_scope_only"),
        ("fixture-profile-recorder", "meeting_recording_scope_only"),
    ] {
        let header = format!("Authorization: Bearer {token}\r\n");
        let denied = get("/v1/profile-shares", &header);
        assert_eq!((denied.status, denied.body), (403, json!({"error":error})));
    }
    assert_eq!(serve("POST", "/v1/profile-shares", personal).status, 403);
    assert_eq!(fs::read(&path).unwrap(), before);
    // A malformed schema is not silently accepted or initialized on GET.
    let db = rusqlite::Connection::open(&path).unwrap();
    db.execute_batch(
        "ALTER TABLE profile_shares RENAME TO fixture_old_shares;
      CREATE TABLE profile_shares(id TEXT,owner_id TEXT,grantee_id TEXT,account_ref TEXT,
       folder_id INTEGER,created_at REAL,revoked_at REAL);",
    )
    .unwrap();
    drop(db);
    let malformed = fs::read(&path).unwrap();
    assert_eq!(get("/v1/profile-shares", personal).status, 503);
    assert_eq!(fs::read(&path).unwrap(), malformed);
}

#[test]
fn raw_primary_profile_share_audit_checks_owned_grant_without_reading_peers() {
    let f = Fixture::new();
    let (transport, path) = fixture(&f);
    let linked = add_primary_fixture(&path);
    let good = "Authorization: Bearer fixture-primary-full\r\nSec-Fetch-Site: same-origin\r\n";
    let call = |share_id: &str| json!({"jsonrpc":"2.0","id":9,"method":"tools/call",
        "params":{"name":"userio.profile_share.audit","arguments":{"share_id":share_id}}});
    let before = fs::read(&path).unwrap();
    // An absent schema must not be initialized by the readonly transport.
    assert_eq!(primary_request(&transport, good, &call("outgoing-revoked"), true).status, 503);
    assert_eq!(fs::read(&path).unwrap(), before);
    let db = rusqlite::Connection::open(&path).unwrap();
    db.execute_batch(include_str!("../../tests/fixtures/profile_share_audit.sql")).unwrap();
    drop(db);
    let before = fs::read(&path).unwrap();
    let reply = primary_request(&transport, good, &call("outgoing-revoked"), true);
    assert_eq!(reply.status, 200);
    let events = (6..=205).rev().map(|i| json!({
        "actor_id":"third","operation":"fixture-op","outcome":"ok",
        "action_id":if i==205 {None} else {Some(format!("action-{i}"))},
        "at": i as f64
    })).collect::<Vec<_>>();
    assert_eq!(reply.body["result"]["structuredContent"],json!({"ok":true,"events":events}));
    let empty = primary_request(&transport, good, &call("own-empty"), true);
    assert_eq!(empty.body["result"]["structuredContent"],json!({"ok":true,"events":[]}));
    for share in ["incoming","foreign","case-mismatch","missing"] {
        let reply = primary_request(&transport,good,&call(share),true);
        assert_eq!(reply.status,200);
        assert_eq!(reply.body["result"]["structuredContent"],json!({"ok":false,"error":"share_not_found"}));
    }
    let read_disabled = primary_request(&transport,
        "Authorization: Bearer fixture-primary-read-disabled\r\nSec-Fetch-Site: same-origin\r\n",
        &call("foreign"), true);
    assert_eq!(read_disabled.body["result"]["structuredContent"],json!({"ok":true,"events":[
        {"actor_id":"third","operation":"never-return-foreign","outcome":"ok","action_id":null,"at":999.0}
    ]}));
    for headers in [
        format!("Authorization: Bearer {linked}\r\n"),
        format!("{good}Origin: https://unverified.invalid\r\n"),
        "Authorization: Bearer fixture-primary-readonly\r\n".to_owned(),
    ] {
        let reply = primary_request(&transport,&headers,&call("outgoing-revoked"),false);
        assert!(matches!(reply.status,403|503));
        assert!(reply.body.get("result").is_none());
    }
    let configured = primary_request(&transport,
        &format!("Authorization: {AUTH}\r\nSec-Fetch-Site: same-origin\r\n"),
        &call("foreign"), true);
    assert!(matches!(configured.status,403|503));
    assert!(configured.body.get("result").is_none());
    assert_eq!(fs::read(&path).unwrap(),before);
}
