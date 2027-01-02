use super::*;

#[test]
fn raw_webhook_status_rest_is_same_owner_metadata_not_resource_grant() {
    let f = Fixture::new();
    let (transport, path) = fixture(&f);
    add_primary_fixture(&path);
    let db = rusqlite::Connection::open(&path).unwrap();
    db.execute_batch(
        "CREATE TABLE user_webhook_settings(user_id TEXT PRIMARY KEY,enabled INTEGER,
       endpoint TEXT,secret_ref TEXT,include_message_text INTEGER,last_attempt_at REAL,
       last_success_at REAL,last_error TEXT,cursor INTEGER);
     INSERT INTO user_preferences VALUES ('fictional-other-owner','capability:read','0',0);
     INSERT INTO user_webhook_settings VALUES
       ('fictional-other-owner',1,'https://fictional.invalid/current',
        'fictional-owner-secret-marker',0,10.5,9.25,'fictional owner status',77),
       ('fictional-configured-owner',0,'https://fictional.invalid/different',
        'fictional-foreign-secret-marker',1,NULL,NULL,'fictional other status',88);",
    )
    .unwrap();
    use crate::private_token_digest::credential_digest;
    db.execute(
        "INSERT INTO api_tokens(id,user_id,token_hash,kind,token_type,scope,expires_at)
        VALUES('webhook-oauth','fictional-other-owner',?1,'oauth','access','userio',4102444800)",
        [credential_digest("fixture-webhook-oauth").as_slice()],
    )
    .unwrap();
    for (id, token, scope, refs) in [
        (
            "webhook-messenger",
            "fixture-webhook-messenger",
            "messenger_actions",
            Some("[\"telegram:fixture\"]"),
        ),
        (
            "webhook-recorder",
            "fixture-webhook-recorder",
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
    let cookie = format!("fictional_{}", "w".repeat(33));
    db.execute(
        "INSERT INTO oauth_sessions(session_hash,user_id,expires_at)
        VALUES(?1,'fictional-other-owner',4102444800)",
        [credential_digest(&cookie).as_slice()],
    )
    .unwrap();
    drop(db);
    let before = fs::read(&path).unwrap();
    let TransportRuntime::Read(runtime) = &transport.runtime else {
        panic!("fixture reader");
    };
    let (runtime, policy) = runtime.retained_pair();
    let serve = |method: &str, headers: &str| {
        let target = "/v1/webhooks/incoming";
        assert!(configured_metadata_target_supported(target));
        let raw = request(&transport, method, target, headers).unwrap();
        let pairs: Vec<_> = raw.head.header_pairs().collect();
        runtime.serve_stage_raw_request(policy, raw.head.method(), raw.head.raw_target(), &pairs)
    };
    let full = "Authorization: Bearer fixture-primary-full\r\n";
    let oauth = "Authorization: Bearer fixture-webhook-oauth\r\n";
    let web = format!("Cookie: userio_web_session={cookie}\r\n");
    let configured = format!("Authorization: {AUTH}\r\n");
    let expected = json!({"configured":true,"enabled":true,
        "endpoint":"https://fictional.invalid/current","include_message_text":false,
        "secret_configured":true,"last_attempt_at":10.5,"last_success_at":9.25,
        "last_error":"fictional owner status"});
    for headers in [full, oauth, web.as_str()] {
        let got = serve("GET", headers);
        assert_eq!((got.status, got.body.clone()), (200, expected.clone()));
        let wire = got.body.to_string();
        assert!(!wire.contains("fictional-owner-secret-marker"));
        assert!(!wire.contains("fictional-foreign-secret-marker"));
        assert!(!wire.contains("cursor"));
    }
    let other = json!({"configured":true,"enabled":false,
        "endpoint":"https://fictional.invalid/different","include_message_text":true,
        "secret_configured":true,"last_attempt_at":null,"last_success_at":null,
        "last_error":"fictional other status"});
    let direct_other = serve(
        "GET",
        "Authorization: Bearer fixture-primary-read-disabled\r\n",
    );
    assert_eq!(
        (direct_other.status, direct_other.body),
        (200, other.clone())
    );
    let service = serve("GET", &configured);
    assert_eq!((service.status, service.body), (200, other));
    for (token, error) in [
        ("fixture-primary-readonly", "read_only_token"),
        ("fixture-webhook-messenger", "messenger_scope_only"),
        ("fixture-webhook-recorder", "meeting_recording_scope_only"),
    ] {
        let got = serve("GET", &format!("Authorization: Bearer {token}\r\n"));
        assert_eq!((got.status, got.body), (403, json!({"error":error})));
    }
    assert_eq!(serve("POST", full).status, 403);
    assert_eq!(
        serve(
            "GET",
            &format!("{full}Origin: https://fictional.invalid\r\n")
        )
        .status,
        403
    );
    assert_eq!(
        serve("GET", "Authorization: Bearer fictional-unknown\r\n").status,
        503
    );
    assert_eq!(fs::read(&path).unwrap(), before);
}
