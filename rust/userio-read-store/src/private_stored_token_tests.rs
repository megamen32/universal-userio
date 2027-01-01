use super::*;

pub(super) fn fixture() -> Connection {
    let db = Connection::open_in_memory().unwrap();
    db.execute_batch("CREATE TABLE users(id TEXT PRIMARY KEY,username TEXT NOT NULL,role TEXT NOT NULL);
       CREATE TABLE api_tokens(id TEXT PRIMARY KEY,user_id TEXT NOT NULL,token_hash BLOB UNIQUE NOT NULL,
       revoked_at REAL,kind TEXT NOT NULL,token_type TEXT NOT NULL,expires_at REAL,scope TEXT,account_refs TEXT,oauth_client_id TEXT,oauth_connection_id TEXT,hidden_chats TEXT);
       CREATE TABLE oauth_connections(id TEXT PRIMARY KEY,user_id TEXT,client_id TEXT,legacy INTEGER,hidden_chats TEXT);
       INSERT INTO oauth_connections VALUES('fixture-family','fictional-owner','fixture-client',0,'[]');
       INSERT INTO users VALUES('fictional-owner','fixture','user');").unwrap();
    db
}

pub(super) fn insert(
    db: &Connection,
    id: &str,
    bearer: &str,
    kind: &str,
    token_type: &str,
    scope: Option<&str>,
    refs: Option<&str>,
    expiry: Option<f64>,
) {
    db.execute("INSERT INTO api_tokens(id,user_id,token_hash,kind,token_type,scope,account_refs,expires_at)
       VALUES(?1,'fictional-owner',?2,?3,?4,?5,?6,?7)",
       params![id,credential_digest(bearer).as_slice(),kind,token_type,scope,refs,expiry]).unwrap();
}

#[test]
fn fictional_bearer_matches_exact_metadata_never_raw_token_id() {
    let db = fixture();
    insert(
        &db,
        "fictional-id",
        "fictional-only-input",
        "personal",
        "access",
        Some("read_only"),
        None,
        None,
    );
    let matched = match_stored_bearer(&db, "fictional-only-input", 10.0)
        .unwrap()
        .unwrap();
    assert_eq!(matched.metadata().owner_id(), "fictional-owner");
    assert_eq!(matched.metadata().username(), "fixture");
    assert_eq!(matched.metadata().role(), "user");
    assert_eq!(matched.metadata().token_id(), "fictional-id");
    assert!(matches!(
        matched.metadata().scope(),
        Scope::PersonalReadOnly
    ));
    assert!(matched.still_matches(10.0).unwrap());
    assert!(match_stored_bearer(&db, "fictional-id", 10.0)
        .unwrap()
        .is_none());
    db.execute(
        "UPDATE api_tokens SET revoked_at=11 WHERE id='fictional-id'",
        [],
    )
    .unwrap();
    assert!(!matched.still_matches(12.0).unwrap());
    assert!(match_stored_bearer(&db, "fictional-only-input", 12.0)
        .unwrap()
        .is_none());
}

#[test]
fn restricted_and_expiry_shapes_never_fall_back_to_owner() {
    let db = fixture();
    insert(
        &db,
        "meeting",
        "fixture-meeting",
        "personal",
        "access",
        Some("meeting_recording"),
        None,
        None,
    );
    insert(
        &db,
        "oauth",
        "fixture-oauth",
        "oauth",
        "access",
        Some("userio"),
        None,
        Some(20.0),
    );
    insert(
        &db,
        "refresh",
        "fixture-refresh",
        "oauth",
        "refresh",
        Some("userio"),
        None,
        None,
    );
    insert(
        &db,
        "mandate",
        "fixture-mandate",
        "task_mandate",
        "access",
        None,
        None,
        None,
    );
    assert!(matches!(
        match_stored_bearer(&db, "fixture-meeting", 10.0)
            .unwrap()
            .unwrap()
            .metadata()
            .scope(),
        Scope::MeetingRecorder
    ));
    db.execute("UPDATE api_tokens SET oauth_client_id='fixture-client',oauth_connection_id='fixture-family' WHERE id='oauth'", []).unwrap();
    let oauth = match_stored_bearer(&db, "fixture-oauth", 10.0)
        .unwrap()
        .unwrap();
    assert!(matches!(oauth.metadata().scope(), Scope::OAuthUserio));
    assert!(!oauth.still_matches(20.0).unwrap());
    for candidate in ["fixture-oauth", "fixture-refresh", "fixture-mandate"] {
        assert!(match_stored_bearer(&db, candidate, 20.0).unwrap().is_none());
    }
}

#[test]
fn exact_grant_metadata_and_malformed_restrictions_fail_closed() {
    let db = fixture();
    let scoped = r#"[{"account_ref":"fictional-account","access":"read_only","chats":[{"conversation_id":"fictional-chat","access":"read_only"}],"telegram_admin":false}]"#;
    insert(
        &db,
        "scoped",
        "fixture-scoped",
        "personal",
        "access",
        Some("scoped_messenger"),
        Some(scoped),
        None,
    );
    let matched = match_stored_bearer(&db, "fixture-scoped", 10.0)
        .unwrap()
        .unwrap();
    let Scope::ScopedMessenger(grants) = matched.metadata().scope() else {
        panic!("expected explicit scoped metadata")
    };
    assert_eq!(grants[0].account_ref, "fictional-account");
    assert_eq!(
        grants[0].chats.as_ref().unwrap()[0].conversation_id,
        "fictional-chat"
    );

    // A changed scope requires a new verified receipt, not mutation of the old one.
    db.execute(
        "UPDATE api_tokens SET account_refs=?1 WHERE id='scoped'",
        [r#"[{"account_ref":"fictional-account","access":"read_only","chats":null}]"#],
    )
    .unwrap();
    assert!(!matched.still_matches(10.0).unwrap());
    let missing_chats = r#"[{"account_ref":"fictional-account","access":"read_only"}]"#;
    for (id, scope, data) in [
        ("bad", "scoped_messenger", missing_chats),
        ("unknown", "unknown", "[]"),
    ] {
        insert(
            &db,
            id,
            id,
            "personal",
            "access",
            Some(scope),
            Some(data),
            None,
        );
        assert!(matches!(
            match_stored_bearer(&db, id, 10.0),
            Err(StoredTokenError::UnsupportedMetadata)
        ));
    }
}

#[test]
fn receipt_rechecks_same_digest_and_current_user_facts() {
    let db = fixture();
    insert(
        &db,
        "receipt-id",
        "fixture-receipt",
        "personal",
        "access",
        Some("read_only"),
        None,
        None,
    );
    let matched = match_stored_bearer(&db, "fixture-receipt", 10.0)
        .unwrap()
        .unwrap();
    db.execute(
        "UPDATE users SET role='owner' WHERE id='fictional-owner'",
        [],
    )
    .unwrap();
    assert!(!matched.still_matches(10.0).unwrap());
    db.execute(
        "UPDATE users SET role='user' WHERE id='fictional-owner'",
        [],
    )
    .unwrap();
    assert!(matched.still_matches(10.0).unwrap());
    db.execute(
        "UPDATE api_tokens SET token_hash=?1 WHERE id='receipt-id'",
        [credential_digest("different-fixture-input").as_slice()],
    )
    .unwrap();
    assert!(!matched.still_matches(10.0).unwrap());
    assert!(match_stored_bearer(&db, "fixture-receipt", 10.0)
        .unwrap()
        .is_none());
    db.execute("DELETE FROM users WHERE id='fictional-owner'", [])
        .unwrap();
    assert!(!matched.still_matches(10.0).unwrap());
}


#[test]
fn rechecked_receipt_projects_exact_legacy_restriction_presence_and_token_identity() {
    let db = fixture();
    for (name, kind, scope, refs, read_only, meeting, account_refs, grants_present) in [
        (
            "implicit-full",
            "personal",
            None,
            None,
            false,
            false,
            None,
            false,
        ),
        (
            "full",
            "personal",
            Some("full_access"),
            None,
            false,
            false,
            None,
            false,
        ),
        (
            "read-only",
            "personal",
            Some("read_only"),
            None,
            true,
            false,
            None,
            false,
        ),
        (
            "meeting",
            "personal",
            Some("meeting_recording"),
            None,
            false,
            true,
            None,
            false,
        ),
        (
            "legacy-admin",
            "personal",
            Some("telegram_admin"),
            Some(r#"["fictional-b","fictional-a"]"#),
            true,
            false,
            Some(vec!["fictional-b", "fictional-a"]),
            false,
        ),
        (
            "legacy-empty",
            "personal",
            Some("telegram_admin"),
            None,
            true,
            false,
            Some(vec![]),
            false,
        ),
        (
            "actions",
            "personal",
            Some("messenger_actions"),
            Some(r#"["fictional-b","fictional-a"]"#),
            false,
            false,
            Some(vec!["fictional-b", "fictional-a"]),
            false,
        ),
        (
            "actions-empty",
            "personal",
            Some("messenger_actions"),
            Some("[]"),
            false,
            false,
            Some(vec![]),
            false,
        ),
        (
            "scoped-empty",
            "personal",
            Some("scoped_messenger"),
            Some("[]"),
            false,
            false,
            Some(vec![]),
            true,
        ),
        (
            "oauth",
            "oauth",
            Some("userio"),
            None,
            false,
            false,
            None,
            false,
        ),
    ] {
        let id = format!("fictional-id-{name}");
        let bearer = format!("fictional-input-{name}");
        insert(&db, &id, &bearer, kind, "access", scope, refs, None);
        if kind == "oauth" {
            db.execute(
                "UPDATE api_tokens SET oauth_client_id='fixture-client',oauth_connection_id='fixture-family' WHERE id=?1",
                [&id],
            )
            .unwrap();
        }
        let receipt = match_stored_bearer(&db, &bearer, 10.0).unwrap().unwrap();
        let facts = receipt.restriction_facts(10.0).unwrap().unwrap();
        assert_eq!(facts.token_id(), id);
        assert!(std::ptr::eq(facts.metadata(), receipt.metadata()));
        assert_eq!(facts.read_only(), read_only, "{name}");
        assert_eq!(facts.meeting_recorder(), meeting, "{name}");
        assert_eq!(facts.messenger_accounts(), account_refs, "{name}");
        assert_eq!(facts.messenger_grants().is_some(), grants_present, "{name}");
        if grants_present {
            assert_eq!(facts.messenger_grants().unwrap().len(), 0, "{name}");
        }
        assert!(facts.still_matches(10.0).unwrap());
    }
}

#[test]
fn scoped_projection_retains_order_and_exact_account_chat_grants_without_flattening() {
    let db = fixture();
    let raw = r#"[{"account_ref":"fictional-z","access":"read_only","chats":[{"conversation_id":"fictional-chat","access":"read_only"}],"telegram_admin":false,"dion_admin":false},{"account_ref":"fictional-a","access":"read_write","chats":null,"telegram_admin":true,"dion_admin":true}]"#;
    insert(
        &db,
        "fixture-scoped-id",
        "fictional-input",
        "personal",
        "access",
        Some("scoped_messenger"),
        Some(raw),
        None,
    );
    let receipt = match_stored_bearer(&db, "fictional-input", 10.0)
        .unwrap()
        .unwrap();
    let facts = receipt.restriction_facts(10.0).unwrap().unwrap();
    assert_eq!(facts.token_id(), "fixture-scoped-id");
    assert!(!facts.read_only()); // restrictions remain in the exact scoped grants
    assert!(!facts.meeting_recorder());
    assert_eq!(
        facts.messenger_accounts(),
        Some(vec!["fictional-z", "fictional-a"])
    );
    let expected = vec![
        AccountGrant {
            account_ref: "fictional-z".into(),
            access: Access::ReadOnly,
            chats: Some(vec![ChatGrant {
                conversation_id: "fictional-chat".into(),
                access: Access::ReadOnly,
            }]),
            telegram_admin: false,
            dion_admin: false,
        },
        AccountGrant {
            account_ref: "fictional-a".into(),
            access: Access::ReadWrite,
            chats: None,
            telegram_admin: true,
            dion_admin: true,
        },
    ];
    let exact = facts.messenger_grants().unwrap();
    assert_eq!(exact, expected.as_slice());
    let Scope::ScopedMessenger(original) = receipt.metadata().scope() else {
        panic!("expected scoped receipt")
    };
    assert!(std::ptr::eq(exact, original.as_slice()));
}

#[test]
fn stale_changed_or_invalid_receipt_never_produces_fresh_restriction_facts() {
    let db = fixture();
    insert(
        &db,
        "fixture-restriction-id",
        "fictional-input",
        "personal",
        "access",
        Some("messenger_actions"),
        Some(r#"["fictional-account"]"#),
        Some(20.0),
    );
    let receipt = match_stored_bearer(&db, "fictional-input", 10.0)
        .unwrap()
        .unwrap();
    let facts = receipt.restriction_facts(10.0).unwrap().unwrap();
    assert!(receipt.restriction_facts(20.0).unwrap().is_none());
    assert!(matches!(
        receipt.restriction_facts(f64::NAN),
        Err(StoredTokenError::InvalidClock)
    ));
    db.execute(
        "UPDATE api_tokens SET account_refs='[]' WHERE id='fixture-restriction-id'",
        [],
    )
    .unwrap();
    assert!(!facts.still_matches(10.0).unwrap());
    assert!(receipt.restriction_facts(10.0).unwrap().is_none());

    db.execute(
        "UPDATE api_tokens SET account_refs='malformed' WHERE id='fixture-restriction-id'",
        [],
    )
    .unwrap();
    assert!(matches!(
        receipt.restriction_facts(10.0),
        Err(StoredTokenError::UnsupportedMetadata)
    ));
    assert!(matches!(
        facts.still_matches(10.0),
        Err(StoredTokenError::UnsupportedMetadata)
    ));
    db.execute(
        "UPDATE api_tokens SET account_refs=?1 WHERE id='fixture-restriction-id'",
        [r#"["fictional-account"]"#],
    )
    .unwrap();
    db.execute(
        "UPDATE users SET role='owner' WHERE id='fictional-owner'",
        [],
    )
    .unwrap();
    assert!(receipt.restriction_facts(10.0).unwrap().is_none());
    db.execute(
        "UPDATE users SET role='user' WHERE id='fictional-owner'",
        [],
    )
    .unwrap();
    assert!(facts.still_matches(10.0).unwrap());
    db.execute(
        "UPDATE api_tokens SET token_hash=?1 WHERE id='fixture-restriction-id'",
        [credential_digest("different-fixture-input").as_slice()],
    )
    .unwrap();
    assert!(receipt.restriction_facts(10.0).unwrap().is_none());
    db.execute(
        "UPDATE api_tokens SET token_hash=?1, revoked_at=11 WHERE id='fixture-restriction-id'",
        [credential_digest("fictional-input").as_slice()],
    )
    .unwrap();
    assert!(receipt.restriction_facts(12.0).unwrap().is_none());
}

#[test]
fn oauth_identity_and_hidden_policy_cannot_be_lost_by_match_or_recheck() {
    let db = fixture();
    insert(
        &db,
        "oauth",
        "fixture-oauth",
        "oauth",
        "access",
        Some("userio"),
        None,
        Some(20.0),
    );
    // No family, wrong owner, wrong client: none may become a principal.
    assert!(match_stored_bearer(&db, "fixture-oauth", 10.0)
        .unwrap()
        .is_none());
    db.execute("UPDATE api_tokens SET oauth_client_id='wrong-client',oauth_connection_id='fixture-family' WHERE id='oauth'", []).unwrap();
    assert!(match_stored_bearer(&db, "fixture-oauth", 10.0)
        .unwrap()
        .is_none());
    db.execute(
        "UPDATE api_tokens SET oauth_client_id='fixture-client' WHERE id='oauth'",
        [],
    )
    .unwrap();
    db.execute("UPDATE oauth_connections SET user_id='other-owner'", [])
        .unwrap();
    assert!(match_stored_bearer(&db, "fixture-oauth", 10.0)
        .unwrap()
        .is_none());
    db.execute("UPDATE oauth_connections SET user_id='fictional-owner'", [])
        .unwrap();
    let matched = match_stored_bearer(&db, "fixture-oauth", 10.0)
        .unwrap()
        .unwrap();
    assert!(matches!(matched.metadata().scope(), Scope::OAuthUserio));
    assert!(matched.still_matches(10.0).unwrap());
    db.execute("INSERT INTO oauth_connections VALUES ('other-family','fictional-owner','fixture-client',0,'[]')", []).unwrap();
    db.execute(
        "UPDATE api_tokens SET oauth_connection_id='other-family' WHERE id='oauth'",
        [],
    )
    .unwrap();
    assert!(!matched.still_matches(10.0).unwrap());
    db.execute(
        "UPDATE api_tokens SET oauth_connection_id='fixture-family' WHERE id='oauth'",
        [],
    )
    .unwrap();
    for value in [r#"["fictional-hidden"]"#, "invalid-json"] {
        db.execute(
            "UPDATE oauth_connections SET hidden_chats=?1 WHERE id='fixture-family'",
            [value],
        )
        .unwrap();
        assert!(matches!(
            match_stored_bearer(&db, "fixture-oauth", 10.0),
            Err(StoredTokenError::UnsupportedMetadata)
        ));
        assert!(matches!(
            matched.still_matches(10.0),
            Err(StoredTokenError::UnsupportedMetadata)
        ));
    }
    db.execute(
        "UPDATE oauth_connections SET hidden_chats='[]',legacy=1 WHERE id='fixture-family'",
        [],
    )
    .unwrap();
    db.execute(
        "UPDATE api_tokens SET hidden_chats=?1 WHERE id='oauth'",
        [r#"["fictional-legacy-hidden"]"#],
    )
    .unwrap();
    assert!(matches!(
        match_stored_bearer(&db, "fixture-oauth", 10.0),
        Err(StoredTokenError::UnsupportedMetadata)
    ));
    insert(
        &db,
        "personal",
        "fixture-personal",
        "personal",
        "access",
        Some("full_access"),
        None,
        None,
    );
    db.execute(
        "UPDATE api_tokens SET hidden_chats=?1 WHERE id='personal'",
        [r#"["fictional-hidden"]"#],
    )
    .unwrap();
    assert!(matches!(
        match_stored_bearer(&db, "fixture-personal", 10.0),
        Err(StoredTokenError::UnsupportedMetadata)
    ));
    db.execute("UPDATE api_tokens SET revoked_at=11 WHERE id='oauth'", [])
        .unwrap();
    assert!(match_stored_bearer(&db, "fixture-oauth", 12.0)
        .unwrap()
        .is_none());
}
