use super::*;
fn fixture() -> Connection {
    let db = Connection::open_in_memory().unwrap();
    db.execute_batch(include_str!("../fixtures/workspace_default_effect.sql"))
        .unwrap();
    db
}
fn auth_fixture() -> Connection {
    let db = fixture();
    db.execute_batch("DROP TABLE user_preferences;
          CREATE TABLE user_preferences(user_id TEXT NOT NULL,key TEXT NOT NULL,value TEXT NOT NULL,updated_at REAL,PRIMARY KEY(user_id,key));
          INSERT INTO user_preferences VALUES('a','capability:send','1',1),('b','capability:send','1',1);
          CREATE TABLE settings(key TEXT PRIMARY KEY,value TEXT NOT NULL);
          INSERT INTO settings VALUES('service_owner_user_id','a');
          CREATE TABLE users(id TEXT PRIMARY KEY,username TEXT NOT NULL,role TEXT NOT NULL);
          INSERT INTO users VALUES('a','fixture-a','owner'),('b','fixture-b','owner');
          CREATE TABLE api_tokens(id TEXT PRIMARY KEY,user_id TEXT NOT NULL,token_hash BLOB UNIQUE NOT NULL,revoked_at REAL,kind TEXT NOT NULL,token_type TEXT NOT NULL,expires_at REAL,scope TEXT,account_refs TEXT);").unwrap();
    for (id, bearer, owner, scope) in [
        ("id-a", "synthetic-a", "a", "full_access"),
        ("id-ro", "synthetic-ro", "a", "read_only"),
        ("id-b", "synthetic-b", "b", "full_access"),
    ] {
        db.execute("INSERT INTO api_tokens(id,user_id,token_hash,kind,token_type,scope,expires_at) VALUES(?1,?2,?3,'personal','access',?4,50)",
                params![id,owner,crate::private_token_digest::credential_digest(bearer).as_slice(),scope]).unwrap();
    }
    db
}
#[test]
fn exact_primary_telegram_bot_setting_mutates_only_bot_default_and_owned_events() {
    let read = auth_fixture();
    let outer = crate::private_stored_token::match_stored_bearer(&read, "synthetic-a", 10.)
        .unwrap()
        .unwrap();
    let inner = crate::private_stored_token::match_stored_bearer(&read, "synthetic-a", 10.)
        .unwrap()
        .unwrap();
    let readonly = crate::private_stored_token::match_stored_bearer(&read, "synthetic-ro", 10.)
        .unwrap()
        .unwrap();
    let mut writer = auth_fixture();
    let args = json!({"enabled":false});
    assert!(apply_primary_stored_telegram_bots_request(
        &mut writer,
        "synthetic-ro",
        &readonly,
        &readonly,
        &args,
        || 10.
    )
    .is_err());
    assert!(apply_primary_stored_telegram_bots_request(
        &mut writer,
        "synthetic-b",
        &outer,
        &inner,
        &args,
        || 10.
    )
    .is_err());
    assert!(apply_primary_stored_telegram_bots_request(
        &mut writer,
        "synthetic-a",
        &outer,
        &inner,
        &json!({"enabled":false,"conversation_kind":"direct"}),
        || 10.
    )
    .is_err());
    assert!(apply_primary_stored_telegram_bots_request(
        &mut writer,
        "synthetic-a",
        &outer,
        &inner,
        &json!({"enabled":null}),
        || 10.
    )
    .is_err());
    writer
        .execute_batch(
            "UPDATE user_preferences SET value='0' WHERE user_id='a' AND key='capability:send'",
        )
        .unwrap();
    assert!(apply_primary_stored_telegram_bots_request(
        &mut writer,
        "synthetic-a",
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
    let result = apply_primary_stored_telegram_bots_request(
        &mut writer,
        "synthetic-a",
        &outer,
        &inner,
        &args,
        || 10.,
    )
    .unwrap();
    assert_eq!(result["defaults"]["telegram_bot"], false);
    assert_eq!(result["defaults"]["direct"], true);
    assert_eq!(result["revision"], 1);
    assert_eq!(eligible(&writer, "a", "5"), 0);
    assert_eq!(eligible(&writer, "a", "2"), 1);
    assert_eq!(eligible(&writer, "b", "5"), 1);
    let result = apply_primary_stored_telegram_bots_request(
        &mut writer,
        "synthetic-a",
        &outer,
        &inner,
        &json!({"enabled":"TRUE"}),
        || 11.,
    )
    .unwrap();
    assert_eq!(result["defaults"]["telegram_bot"], true);
    assert_eq!(result["revision"], 2);
    assert_eq!(eligible(&writer, "a", "5"), 0);
    writer.execute_batch("CREATE TRIGGER sabotage AFTER UPDATE ON workspace_policy_defaults WHEN NEW.user_id='a' AND NEW.conversation_kind='telegram_bot' BEGIN UPDATE workspace_policy_defaults SET enabled=1 WHERE user_id=NEW.user_id AND conversation_kind=NEW.conversation_kind; END;").unwrap();
    assert!(apply_primary_stored_telegram_bots_request(
        &mut writer,
        "synthetic-a",
        &outer,
        &inner,
        &args,
        || 12.
    )
    .is_err());
    assert_eq!(writer.query_row("SELECT enabled FROM workspace_policy_defaults WHERE user_id='a' AND conversation_kind='telegram_bot'",[],|r|r.get::<_,i64>(0)).unwrap(),1);
    assert_eq!(writer.query_row("SELECT value FROM user_preferences WHERE user_id='a' AND key='workspace_policy_revision'",[],|r|r.get::<_,String>(0)).unwrap(),"2");
}
#[test]
fn actual_primary_policy_default_commits_real_retirement_only_for_admitted_owner() {
    let read = auth_fixture();
    let outer = crate::private_stored_token::match_stored_bearer(&read, "synthetic-a", 10.)
        .unwrap()
        .unwrap();
    let inner = crate::private_stored_token::match_stored_bearer(&read, "synthetic-a", 10.)
        .unwrap()
        .unwrap();
    let readonly = crate::private_stored_token::match_stored_bearer(&read, "synthetic-ro", 10.)
        .unwrap()
        .unwrap();
    let args = json!({"conversation_kind":"direct","enabled":false});
    let mut writer = auth_fixture();
    assert!(apply_primary_stored_default_request(
        &mut writer,
        "synthetic-ro",
        &readonly,
        &readonly,
        &args,
        || 10.
    )
    .is_err());
    assert!(apply_primary_stored_default_request(
        &mut writer,
        "synthetic-b",
        &outer,
        &inner,
        &args,
        || 10.
    )
    .is_err());
    assert!(apply_primary_stored_default_request(
        &mut writer,
        "synthetic-a",
        &outer,
        &inner,
        &json!({"conversation_kind":"direct","enabled":false,"owner_id":"b"}),
        || 10.
    )
    .is_err());
    assert_eq!(eligible(&writer, "a", "1"), 1);
    writer
        .execute_batch("UPDATE user_preferences SET value='0' WHERE user_id='a'")
        .unwrap();
    assert!(apply_primary_stored_default_request(
        &mut writer,
        "synthetic-a",
        &outer,
        &inner,
        &args,
        || 10.
    )
    .is_err());
    writer
        .execute_batch("UPDATE user_preferences SET value='1' WHERE user_id='a'")
        .unwrap();
    let mut times = [10., 50.].into_iter();
    assert!(apply_primary_stored_default_request(
        &mut writer,
        "synthetic-a",
        &outer,
        &inner,
        &args,
        || times.next().unwrap()
    )
    .is_err());
    assert_eq!(eligible(&writer, "a", "1"), 1);
    let result = apply_primary_stored_default_request(
        &mut writer,
        "synthetic-a",
        &outer,
        &inner,
        &args,
        || 10.,
    )
    .unwrap();
    assert_eq!(
        result,
        json!({"ok":true,"defaults":{"direct":false,"group":false,"channel":false,"unknown":false,"telegram_bot":false},"revision":1})
    );
    for (msg, want) in [("1", 0), ("2", 1), ("3", 0), ("4", 0), ("5", 1)] {
        assert_eq!(eligible(&writer, "a", msg), want);
    }
    assert_eq!(eligible(&writer, "b", "5"), 1);
}
#[test]
fn actual_configured_policy_default_refuses_trigger_remap_and_then_commits() {
    let read_db = auth_fixture();
    read_db.execute_batch("PRAGMA query_only=ON").unwrap();
    let read = crate::ReadStore {
        connection: read_db,
    };
    let policy =
        crate::auth_startup_config::fictional_auth_startup("synthetic-service", "").unwrap();
    let raw = "Bearer synthetic-service";
    let outer = read
        .observe_configured_owner(policy.match_service(raw).unwrap().unwrap())
        .unwrap();
    let inner = read
        .observe_configured_owner(policy.match_service(raw).unwrap().unwrap())
        .unwrap();
    let args = json!({"conversation_kind":"direct","enabled":false});
    let mut writer = auth_fixture();
    writer.execute_batch("CREATE TRIGGER remap_on_default AFTER UPDATE ON workspace_policy_defaults WHEN NEW.user_id='a' BEGIN UPDATE settings SET value='b'; END").unwrap();
    assert!(apply_primary_configured_default_request(
        &mut writer,
        &policy,
        raw,
        &read,
        &outer,
        &inner,
        &args,
        || 10.
    )
    .is_err());
    assert_eq!(eligible(&writer, "a", "1"), 1);
    assert_eq!(eligible(&writer, "b", "5"), 1);
    writer
        .execute_batch("DROP TRIGGER remap_on_default")
        .unwrap();
    let result = apply_primary_configured_default_request(
        &mut writer,
        &policy,
        raw,
        &read,
        &outer,
        &inner,
        &args,
        || 10.,
    )
    .unwrap();
    assert_eq!(result["revision"], 1);
    assert_eq!(eligible(&writer, "a", "1"), 0);
    assert_eq!(eligible(&writer, "b", "5"), 1);
}
fn obs(revision: i64) -> ObservedDefault<'static> {
    ObservedDefault {
        owner_id: "a",
        send_gate: Some(true),
        revision: Some(revision),
    }
}
fn eligible(db: &Connection, owner: &str, msg: &str) -> i64 {
    db.query_row(
        "SELECT eligible FROM workspace_events WHERE user_id=?1 AND message_id=?2",
        params![owner, msg],
        |r| r.get(0),
    )
    .unwrap()
}
#[test]
fn exact_denial_and_explicit_allow_are_preserved() {
    let mut db = fixture();
    let owner = AdmittedOwner::from_admission("a").unwrap();
    let result = apply_default(
        &mut db,
        &owner,
        &obs(0),
        &json!({"conversation_kind":"direct","enabled":false}),
        10.,
        10.,
    )
    .unwrap();
    assert_eq!(
        result,
        json!({"ok":true,"defaults":{"direct":false,"group":false,"channel":false,"unknown":false,"telegram_bot":false},"revision":1})
    );
    for (msg, want) in [("1", 0), ("2", 1), ("3", 0), ("4", 0), ("5", 1)] {
        assert_eq!(eligible(&db, "a", msg), want);
    }
    assert_eq!(eligible(&db, "b", "5"), 1);
    apply_default(
        &mut db,
        &owner,
        &obs(1),
        &json!({"conversation_kind":"direct","enabled":true}),
        11.,
        11.,
    )
    .unwrap();
    assert_eq!(eligible(&db, "a", "1"), 0);
}
#[test]
fn sender_bot_veto_is_account_owner_scoped() {
    let mut db = fixture();
    let owner = AdmittedOwner::from_admission("a").unwrap();
    apply_default(
        &mut db,
        &owner,
        &obs(0),
        &json!({"conversation_kind":"telegram_bot","enabled":false}),
        10.,
        10.,
    )
    .unwrap();
    assert_eq!(eligible(&db, "a", "5"), 0);
    assert_eq!(eligible(&db, "b", "5"), 1);
    assert_eq!(eligible(&db, "a", "2"), 1);
}
#[test]
fn stale_send_and_ignored_update_refuse_without_commit() {
    let mut db = fixture();
    let owner = AdmittedOwner::from_admission("a").unwrap();
    let args = json!({"conversation_kind":"direct","enabled":false});
    assert!(matches!(
        apply_default(&mut db, &owner, &obs(9), &args, 10., 10.),
        Err(DefaultEffectError::RevisionChanged)
    ));
    db.execute_batch(
        "UPDATE user_preferences SET value='0' WHERE user_id='a' AND key='capability:send'",
    )
    .unwrap();
    assert!(matches!(
        apply_default(&mut db, &owner, &obs(0), &args, 10., 10.),
        Err(DefaultEffectError::SendDisabled)
    ));
    db.execute_batch("UPDATE user_preferences SET value='1' WHERE user_id='a' AND key='capability:send'; CREATE TRIGGER sabotage BEFORE UPDATE ON workspace_events BEGIN SELECT RAISE(IGNORE); END").unwrap();
    assert!(matches!(
        apply_default(&mut db, &owner, &obs(0), &args, 10., 10.),
        Err(DefaultEffectError::UnexpectedReadback)
    ));
    assert_eq!(eligible(&db, "a", "1"), 1);
    assert_eq!(db.query_row("SELECT enabled FROM workspace_policy_defaults WHERE user_id='a' AND conversation_kind='direct'",[],|r|r.get::<_,i64>(0)).unwrap(),1);
}
