use super::*;

#[test]
fn raw_personal_token_list_has_full_direct_owner_metadata_only() {
    let f = Fixture::new();
    let (transport, path) = fixture(&f);
    add_primary_fixture(&path);
    let db = rusqlite::Connection::open(&path).unwrap();
    db.execute_batch("ALTER TABLE api_tokens ADD COLUMN name TEXT DEFAULT '';
        ALTER TABLE api_tokens ADD COLUMN created_at REAL DEFAULT 0;
        INSERT INTO user_preferences VALUES ('fictional-other-owner','capability:read','0',0);")
        .unwrap();
    let data: serde_json::Value =
        serde_json::from_str(include_str!("personal_tokens_fixture.json")).unwrap();
    use crate::private_token_digest::credential_digest;
    for row in data["rows"].as_array().unwrap() {
        let id = row[0].as_str().unwrap();
        db.execute(
            "INSERT INTO api_tokens(id,user_id,name,created_at,revoked_at,expires_at,kind,
             token_type,scope,account_refs,token_hash) VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11)",
            rusqlite::params![id,row[1].as_str().unwrap(),row[2].as_str().unwrap(),
                row[3].as_f64().unwrap(),row[4].as_f64(),row[5].as_f64(),
                row[6].as_str().unwrap(),row[7].as_str().unwrap(),row[8].as_str(),
                row[9].as_str(),credential_digest(id).as_slice()],
        ).unwrap();
    }
    db.execute(
        "INSERT INTO api_tokens(id,user_id,token_hash,kind,token_type,scope,expires_at)
        VALUES('fixture-personal-oauth','fictional-other-owner',?1,'oauth','access','userio',4102444800)",
        [credential_digest("fictional-personal-oauth").as_slice()],
    ).unwrap();
    let cookie = format!("fictional_{}", "z".repeat(33));
    db.execute("INSERT INTO oauth_sessions(session_hash,user_id,expires_at)
        VALUES(?1,'fictional-other-owner',4102444800)",
        [credential_digest(&cookie).as_slice()]).unwrap();
    drop(db);
    let before = fs::read(&path).unwrap();
    let TransportRuntime::Read(runtime) = &transport.runtime else { panic!("fixture reader"); };
    let (runtime, policy) = runtime.retained_pair();
    let serve = |method: &str, target: &str, headers: &str| {
        assert!(configured_metadata_target_supported(target));
        let raw = request(&transport, method, target, headers).unwrap();
        let pairs: Vec<_> = raw.head.header_pairs().collect();
        runtime.serve_stage_raw_request(policy, raw.head.method(), raw.head.raw_target(), &pairs)
    };
    let personal = "Authorization: Bearer fixture-primary-full\r\n";
    let oauth = "Authorization: Bearer fictional-personal-oauth\r\n";
    let web = format!("Cookie: userio_web_session={cookie}\r\n");
    for header in [personal, oauth, web.as_str()] {
        for target in ["/v1/personal-tokens","/v1/personal-tokens?user_id=fictional-configured-owner"] {
            let got = serve("GET",target,header);
            assert_eq!(got.status,200);
            assert_eq!(got.body,data["expected"]);
            assert!(!got.body.to_string().contains("token_hash"));
            assert!(!got.body.to_string().contains("fictional-personal-oauth"));
        }
    }
    let other = serve("GET", "/v1/personal-tokens",
        "Authorization: Bearer fixture-primary-read-disabled\r\n");
    assert_eq!(other.status,200);
    assert_eq!(other.body["tokens"][0]["id"],"fixture-foreign-named");
    assert_eq!(other.body["tokens"].as_array().unwrap().len(),1);
    let configured = format!("Authorization: {AUTH}\r\n");
    let denied = serve("GET","/v1/personal-tokens",&configured);
    assert_eq!((denied.status,denied.body),(403,json!({"error":"personal login required"})));
    let denied = serve("GET","/v1/personal-tokens","Authorization: Bearer fixture-primary-readonly\r\n");
    assert_eq!((denied.status,denied.body),(403,json!({"error":"read_only_token"})));
    let denied = serve("GET","/v1/personal-tokens","Authorization: Bearer fixture-messenger-named\r\n");
    assert_eq!((denied.status,denied.body),(403,json!({"error":"messenger_scope_only"})));
    assert_eq!(serve("POST","/v1/personal-tokens",personal).status,403);
    assert_eq!(fs::read(&path).unwrap(),before);
    // Invalid relevant stored JSON must fail closed, not repair the row.
    let db = rusqlite::Connection::open(&path).unwrap();
    db.execute("UPDATE api_tokens SET account_refs = 'not-json' WHERE id='fixture-messenger-named'",[]).unwrap();
    drop(db);
    let malformed = fs::read(&path).unwrap();
    assert_eq!(serve("GET","/v1/personal-tokens",personal).status,503);
    assert_eq!(fs::read(&path).unwrap(),malformed);
}
