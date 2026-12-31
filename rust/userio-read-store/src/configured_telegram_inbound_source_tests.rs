use super::*;
#[test]
fn fictional_inbound_collision_and_exact_passive_scope() {
    let rows=parse_inbound(r#"[{"user_id":"owner","account_ref":"telegram:one","token_file":"/fixture/one"},{"user_id":"other","account_ref":"telegram:other","token_file":"/fixture/other"}]"#).unwrap();
    let mut tokens = std::collections::BTreeMap::from([
        ("/fixture/one", "fictional-one"),
        ("/fixture/other", "fictional-other"),
        ("/fixture/out", "fictional-outbound"),
    ]);
    let read = |path: &str| {
        tokens
            .get(path)
            .map(|s| s.to_string())
            .ok_or(Error::Custody)
    };
    let observed = observe_token_digests(
        &rows,
        &["/fixture/out"],
        read,
        |token| Ok(token == "fictional-service"),
        |token| Ok(token == "fictional-user"),
    )
    .unwrap();
    assert_eq!(
        unique_match(&observed, "Bearer fictional-one").unwrap(),
        Some(0)
    );
    assert_eq!(
        unique_match(&observed, "Bearer fictional-other").unwrap(),
        Some(1)
    );
    assert_eq!(
        unique_match(&observed, "Bearer fictional-outbound").unwrap(),
        None
    );
    for bad in [
        "fictional-other",
        "fictional-outbound",
        "fictional-service",
        "fictional-user",
        "two words",
    ] {
        tokens.insert("/fixture/one", bad);
        assert!(observe_token_digests(
            &rows,
            &["/fixture/out"],
            |path| tokens
                .get(path)
                .map(|s| s.to_string())
                .ok_or(Error::Custody),
            |token| Ok(token == "fictional-service"),
            |token| Ok(token == "fictional-user")
        )
        .is_err());
    }
    assert!(parse_inbound(r#"[{"user_id":"owner","account_ref":"telegram:one","token_file":"/fixture/one","extra":"unproved"}]"#).is_err());
}

#[test]
fn actual_passive_scope_same_registered_user_account_and_route() {
    let db = Connection::open_in_memory().unwrap();
    db.execute_batch("CREATE TABLE users(id TEXT,username TEXT,role TEXT);CREATE TABLE settings(key TEXT,value TEXT);
        CREATE TABLE provider_accounts(user_id TEXT,id TEXT,provider TEXT,enabled INTEGER,can_read INTEGER,display_name TEXT,credential_ref TEXT);
        CREATE TABLE channel_routes(user_id TEXT,source TEXT,route_id TEXT);
        CREATE TABLE api_tokens(user_id TEXT,token_hash BLOB,revoked_at REAL,token_type TEXT,kind TEXT,expires_at REAL);
        INSERT INTO users VALUES('owner','fixture-owner','owner'),('other','fixture-other','user');
        INSERT INTO settings VALUES('service_owner_user_id','owner');
        INSERT INTO provider_accounts VALUES('owner','telegram:one','telegram',1,1,'fixture-one','fixture-ref'),
            ('other','telegram:other','telegram',1,1,'fixture-other','other-ref');
        INSERT INTO channel_routes VALUES('other','telegram','telegram');").unwrap();
    let rows=parse_inbound(r#"[{"user_id":"owner","account_ref":"telegram:one","token_file":"/fixture/one"},{"user_id":"other","account_ref":"telegram:other","token_file":"/fixture/other"}]"#).unwrap();
    assert!(observe_account(&db, &rows[0]).is_ok());
    assert!(observe_account(&db, &rows[1]).is_ok());
    db.execute("DELETE FROM channel_routes", []).unwrap();
    assert!(observe_account(&db, &rows[1]).is_err());
    db.execute(
        "UPDATE provider_accounts SET can_read=0 WHERE user_id='owner'",
        [],
    )
    .unwrap();
    assert!(observe_account(&db, &rows[0]).is_err());
    let digest = credential_digest("fictional-user");
    db.execute(
        "INSERT INTO api_tokens VALUES('owner',?1,NULL,'access','personal',NULL)",
        params![digest.as_slice()],
    )
    .unwrap();
    assert!(stored_collision(&db, "fictional-user", 10.0).unwrap());
    assert!(!stored_collision(&db, "fictional-other", 10.0).unwrap());
    db.execute("UPDATE api_tokens SET revoked_at=1", [])
        .unwrap();
    assert!(!stored_collision(&db, "fictional-user", 10.0).unwrap());
}
#[test]
fn archive_registration_is_never_an_ordinary_passive_entry() {
    let raw = format!(
        r#"[{{"user_id":"owner","account_ref":"archive:fixture","token_file":"/fixture/archive","scope":"phone-archive-v1","source_node":"server-44","peer_refs":["phone:v1:{}"]}}]"#,
        "a".repeat(64)
    );
    let entries = parse_inbound(&raw).unwrap();
    assert!(entries[0].archive);
    assert!(parse_inbound(&raw.replace("server-44", "server-100")).is_err());
    assert!(parse_inbound(
        r#"[{"user_id":"owner","account_ref":"a","token_file":"/fixture/one","scope":null}]"#
    )
    .is_err());
    assert!(parse_inbound(
        r#"[{"user_id":"owner","user_id":"other","account_ref":"a","token_file":"/fixture/one"}]"#
    )
    .is_err());
}
