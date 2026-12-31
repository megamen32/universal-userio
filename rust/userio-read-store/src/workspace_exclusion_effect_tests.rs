use super::*;
fn fixture() -> Connection {
    let db = Connection::open_in_memory().unwrap();
    db.execute_batch(include_str!("../fixtures/workspace_exclusion_effect.sql"))
        .unwrap();
    db
}
fn obs<'a>(
    requested: &'a str,
    resolved: &'a str,
    source: Option<&'a str>,
    present: bool,
    revision: i64,
) -> ObservedExclusion<'a> {
    ObservedExclusion {
        owner_id: "a",
        send_gate: Some(true),
        requested_id: requested,
        resolved_id: resolved,
        terminal_alias_verified: true,
        source,
        exclusion_present: Some(present),
        revision: Some(revision),
    }
}
#[test]
fn actual_primary_exclusions_add_remove_has_owner_scope_and_exact_revision() {
    let setup = || {
        let db = fixture();
        db.execute_batch("CREATE TABLE users(id TEXT PRIMARY KEY,username TEXT NOT NULL,role TEXT NOT NULL);
                INSERT INTO users VALUES('a','fixture','owner'),('b','foreign','user');
                CREATE TABLE api_tokens(id TEXT PRIMARY KEY,user_id TEXT NOT NULL,token_hash BLOB UNIQUE NOT NULL,revoked_at REAL,kind TEXT NOT NULL,token_type TEXT NOT NULL,expires_at REAL,scope TEXT,account_refs TEXT);
                INSERT INTO conversations VALUES('b','foreign-only','phone','Foreign');").unwrap();
        for (id, bearer, owner, scope) in [
            ("full", "synthetic-full", "a", "full_access"),
            ("ro", "synthetic-ro", "a", "read_only"),
            ("foreign", "synthetic-foreign", "b", "full_access"),
        ] {
            db.execute("INSERT INTO api_tokens(id,user_id,token_hash,kind,token_type,scope,expires_at) VALUES(?1,?2,?3,'personal','access',?4,50)",
                params![id,owner,crate::private_token_digest::credential_digest(bearer).as_slice(),scope]).unwrap();
        }
        db
    };
    let read = setup();
    let outer = crate::private_stored_token::match_stored_bearer(&read, "synthetic-full", 10.)
        .unwrap()
        .unwrap();
    let inner = crate::private_stored_token::match_stored_bearer(&read, "synthetic-full", 10.)
        .unwrap()
        .unwrap();
    let ro = crate::private_stored_token::match_stored_bearer(&read, "synthetic-ro", 10.)
        .unwrap()
        .unwrap();
    let mut writer = setup();
    let args = json!({"conversation_id":"alias","reason":"new"});
    assert!(apply_primary_stored_exclusion_add(
        &mut writer,
        "synthetic-ro",
        &ro,
        &ro,
        &args,
        || 10.
    )
    .is_err());
    assert!(apply_primary_stored_exclusion_add(
        &mut writer,
        "synthetic-foreign",
        &outer,
        &inner,
        &args,
        || 10.
    )
    .is_err());
    assert!(apply_primary_stored_exclusion_add(
        &mut writer,
        "synthetic-full",
        &outer,
        &inner,
        &json!({"conversation_id":"foreign-only"}),
        || 10.
    )
    .is_err());
    writer
        .execute_batch(
            "UPDATE user_preferences SET value='0' WHERE user_id='a' AND key='capability:send'",
        )
        .unwrap();
    assert!(apply_primary_stored_exclusion_add(
        &mut writer,
        "synthetic-full",
        &outer,
        &inner,
        &args,
        || 10.
    )
    .is_err());
    writer
        .execute_batch(
            "UPDATE user_preferences SET value='1' WHERE user_id='a' AND key='capability:send'",
        )
        .unwrap();
    let answer = apply_primary_stored_exclusion_add(
        &mut writer,
        "synthetic-full",
        &outer,
        &inner,
        &args,
        || 10.,
    )
    .unwrap();
    assert_eq!(
        answer,
        json!({"ok":true,"exclusion":{"conversation_id":"chat","source":"phone","chat_name":"A","reason":"new","created_at":10.,"updated_at":10.}})
    );
    assert_eq!(writer.query_row("SELECT sum(eligible) FROM workspace_events WHERE user_id='a' AND conversation_id='chat'",[],|r|r.get::<_,i64>(0)).unwrap(),0);
    assert_eq!(
        writer
            .query_row(
                "SELECT sum(eligible) FROM workspace_events WHERE user_id='b'",
                [],
                |r| r.get::<_, i64>(0)
            )
            .unwrap(),
        1
    );
    let remove = json!({"conversation_id":"alias"});
    assert_eq!(
        apply_primary_stored_exclusion_remove(
            &mut writer,
            "synthetic-full",
            &outer,
            &inner,
            &remove,
            || 11.
        )
        .unwrap(),
        json!({"ok":true,"removed":true})
    );
    assert_eq!(
        apply_primary_stored_exclusion_remove(
            &mut writer,
            "synthetic-full",
            &outer,
            &inner,
            &remove,
            || 12.
        )
        .unwrap(),
        json!({"ok":true,"removed":false})
    );
    assert_eq!(
        apply_primary_stored_exclusion_remove(
            &mut writer,
            "synthetic-full",
            &outer,
            &inner,
            &json!({"conversation_id":"foreign-only"}),
            || 12.
        )
        .unwrap(),
        json!({"ok":true,"removed":false})
    );
    assert_eq!(
        writer
            .query_row(
                include_str!("workspace_exclusion_effect_revision.sql"),
                ["a"],
                |r| r.get::<_, String>(0)
            )
            .unwrap(),
        "2"
    );
    assert_eq!(writer.query_row("SELECT sum(eligible) FROM workspace_events WHERE user_id='a' AND conversation_id='chat'",[],|r|r.get::<_,i64>(0)).unwrap(),0);
    writer.execute_batch("CREATE TRIGGER sabotage AFTER INSERT ON workspace_exclusions WHEN NEW.user_id='a' BEGIN UPDATE workspace_exclusions SET reason='wrong' WHERE user_id=NEW.user_id AND conversation_id=NEW.conversation_id; END;").unwrap();
    assert!(apply_primary_stored_exclusion_add(
        &mut writer,
        "synthetic-full",
        &outer,
        &inner,
        &args,
        || 13.
    )
    .is_err());
    assert_eq!(writer.query_row("SELECT count(*) FROM workspace_exclusions WHERE user_id='a' AND conversation_id='chat'",[],|r|r.get::<_,i64>(0)).unwrap(),0);
    assert_eq!(
        writer
            .query_row(
                include_str!("workspace_exclusion_effect_revision.sql"),
                ["a"],
                |r| r.get::<_, String>(0)
            )
            .unwrap(),
        "2"
    );
}
#[test]
fn add_alias_and_remove_only_local_ignore() {
    let mut db = fixture();
    let owner = AdmittedOwner::from_admission("a").unwrap();
    let answer = apply_exclusion(
        &mut db,
        &owner,
        &obs("alias", "chat", Some("phone"), false, 0),
        Operation::Add,
        &json!({"conversation_id":"alias","reason":"new"}),
        10.,
        10.,
    )
    .unwrap();
    assert_eq!(
        answer,
        json!({"ok":true,"exclusion":{"conversation_id":"chat","source":"phone","chat_name":"A","reason":"new","created_at":10.,"updated_at":10.}})
    );
    assert_eq!(
        apply_exclusion(
            &mut db,
            &owner,
            &obs("chat", "chat", Some("phone"), true, 1),
            Operation::Remove,
            &json!({"conversation_id":"chat"}),
            11.,
            11.
        )
        .unwrap(),
        json!({"ok":true,"removed":true})
    );
    assert_eq!(
        db.query_row(
            "SELECT eligible FROM workspace_events WHERE user_id='b'",
            [],
            |r| r.get::<_, i64>(0)
        )
        .unwrap(),
        1
    );
    assert_eq!(
        db.query_row(
            "SELECT count(*) FROM workspace_chat_rules WHERE user_id='b'",
            [],
            |r| r.get::<_, i64>(0)
        )
        .unwrap(),
        1
    );
}
#[test]
fn removal_orphan_and_absent_ignore_do_not_reenable_old_events() {
    let mut db = fixture();
    let owner = AdmittedOwner::from_admission("a").unwrap();
    for (chat, present, rev) in [("orphan", true, 0), ("absent", false, 1)] {
        assert_eq!(
            apply_exclusion(
                &mut db,
                &owner,
                &obs(chat, chat, None, present, rev),
                Operation::Remove,
                &json!({"conversation_id":chat}),
                10.,
                10.
            )
            .unwrap(),
            json!({"ok":true,"removed":present})
        );
    }
    assert_eq!(db.query_row("SELECT value FROM user_preferences WHERE user_id='a' AND key='workspace_policy_revision'",[],|r|r.get::<_,String>(0)).unwrap(),"1");
}
#[test]
fn stale_and_trigger_failure_roll_back() {
    let mut db = fixture();
    let owner = AdmittedOwner::from_admission("a").unwrap();
    let args = json!({"conversation_id":"chat"});
    assert!(matches!(
        apply_exclusion(
            &mut db,
            &owner,
            &obs("chat", "chat", Some("phone"), false, 9),
            Operation::Add,
            &args,
            10.,
            10.
        ),
        Err(ExclusionEffectError::StaleObservation)
    ));
    db.execute_batch(
        "CREATE TRIGGER sabotage BEFORE UPDATE ON workspace_events BEGIN SELECT RAISE(IGNORE); END",
    )
    .unwrap();
    assert!(matches!(
        apply_exclusion(
            &mut db,
            &owner,
            &obs("chat", "chat", Some("phone"), false, 0),
            Operation::Add,
            &args,
            10.,
            10.
        ),
        Err(ExclusionEffectError::UnexpectedReadback)
    ));
    assert_eq!(
        db.query_row(
            "SELECT action FROM workspace_chat_rules WHERE user_id='a' AND conversation_id='chat'",
            [],
            |r| r.get::<_, String>(0)
        )
        .unwrap(),
        "allow"
    );
    assert_eq!(
        db.query_row(
            "SELECT count(*) FROM workspace_exclusions WHERE user_id='a'",
            [],
            |r| r.get::<_, i64>(0)
        )
        .unwrap(),
        1
    );
}
