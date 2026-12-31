use super::*;
use rusqlite::{params, Connection};
use serde_json::json;

fn fixture() -> Connection {
    let db = Connection::open_in_memory().unwrap();
    db.execute_batch(include_str!(
        "../tests/fixtures/workspace_triage_feedback_complete.sql"
    ))
    .unwrap();
    db
}
fn owner() -> AdmittedOwner<'static> {
    AdmittedOwner::from_admission("owner-a").unwrap()
}
fn admission() -> ObservedFeedback<'static> {
    ObservedFeedback {
        owner_id: "owner-a",
        send_gate: Some(true),
        event_seq: 1,
        request_id: "req",
        status: Some("completed"),
        actor: Some("mcp:fixture"),
    }
}
fn clocks() -> FeedbackTimes {
    FeedbackTimes {
        feedback_at: 12.0,
        updated_at: 13.0,
        expiry_now: 3000000.0,
        rule_now: 14.0,
        revision_now: 15.0,
    }
}
fn scalar(db: &Connection, sql: &str) -> String {
    db.query_row(sql, [], |r| r.get(0)).unwrap()
}
fn count(db: &Connection, sql: &str) -> i64 {
    db.query_row(sql, [], |r| r.get(0)).unwrap()
}
fn assert_original(db: &Connection) {
    assert_eq!(
        count(
            db,
            "SELECT COUNT(*) FROM workspace_triage WHERE feedback_label IS NOT NULL"
        ),
        0
    );
    assert_eq!(count(db, "SELECT COUNT(*) FROM drafts"), 3);
    assert_eq!(count(db, "SELECT COUNT(*) FROM draft_context_snapshots"), 2);
    assert_eq!(
        scalar(
            db,
            "SELECT action FROM workspace_chat_rules WHERE user_id='owner-a'"
        ),
        "allow"
    );
    assert_eq!(
        scalar(
            db,
            "SELECT reason FROM workspace_exclusions WHERE user_id='owner-a'"
        ),
        "old-exclusion"
    );
    assert_eq!(
        count(db, "SELECT COUNT(*) FROM workspace_events WHERE eligible=1"),
        4
    );
    assert_eq!(scalar(db,"SELECT value FROM user_preferences WHERE user_id='owner-a' AND key='workspace_policy_revision'"),"4");
}

#[test]
fn actual_primary_feedback_actor_owner_expiry_and_ignore_are_admitted_together() {
    use crate::primary_write_transaction::apply_primary_stored_feedback;
    let setup = || {
        let db = fixture();
        db.execute_batch("CREATE TABLE users(id TEXT PRIMARY KEY,username TEXT NOT NULL,role TEXT NOT NULL);
            INSERT INTO users VALUES('owner-a','fixture','owner'),('owner-b','foreign','user');
            CREATE TABLE api_tokens(id TEXT PRIMARY KEY,user_id TEXT NOT NULL,token_hash BLOB UNIQUE NOT NULL,revoked_at REAL,kind TEXT NOT NULL,token_type TEXT NOT NULL,expires_at REAL,scope TEXT,account_refs TEXT);").unwrap();
        for (id, bearer, owner, scope) in [
            ("full", "synthetic-full", "owner-a", "full_access"),
            ("ro", "synthetic-ro", "owner-a", "read_only"),
            ("foreign", "synthetic-foreign", "owner-b", "full_access"),
        ] {
            db.execute("INSERT INTO api_tokens(id,user_id,token_hash,kind,token_type,scope,expires_at) VALUES(?1,?2,?3,'personal','access',?4,4000000)",
            params![id,owner,crate::private_token_digest::credential_digest(bearer).as_slice(),scope]).unwrap();
        }
        db
    };
    let read = setup();
    let outer = crate::private_stored_token::match_stored_bearer(&read, "synthetic-full", 3000000.)
        .unwrap()
        .unwrap();
    let inner = crate::private_stored_token::match_stored_bearer(&read, "synthetic-full", 3000000.)
        .unwrap()
        .unwrap();
    let ro = crate::private_stored_token::match_stored_bearer(&read, "synthetic-ro", 3000000.)
        .unwrap()
        .unwrap();
    let mut writer = setup();
    let args = json!({"event_seq":1,"request_id":"req","label":"ignore_chat"});
    assert!(
        apply_primary_stored_feedback(&mut writer, "synthetic-ro", &ro, &ro, &args, || 3000000.)
            .is_err()
    );
    assert!(apply_primary_stored_feedback(
        &mut writer,
        "synthetic-foreign",
        &outer,
        &inner,
        &args,
        || 3000000.
    )
    .is_err());
    assert!(apply_primary_stored_feedback(
        &mut writer,
        "synthetic-full",
        &outer,
        &inner,
        &json!({"event_seq":4,"request_id":"req","label":"important"}),
        || 3000000.
    )
    .is_err());
    assert!(apply_primary_stored_feedback(
        &mut writer,
        "synthetic-full",
        &outer,
        &inner,
        &json!({"event_seq":1,"request_id":"req","label":"important","actor":"mcp:forged"}),
        || 3000000.
    )
    .is_err());
    writer.execute_batch("UPDATE user_preferences SET value='0' WHERE user_id='owner-a' AND key='capability:send'").unwrap();
    assert!(apply_primary_stored_feedback(
        &mut writer,
        "synthetic-full",
        &outer,
        &inner,
        &args,
        || 3000000.
    )
    .is_err());
    writer.execute_batch("UPDATE user_preferences SET value='1' WHERE user_id='owner-a' AND key='capability:send'").unwrap();
    assert_original(&writer);
    writer.execute_batch("CREATE TRIGGER sabotage AFTER UPDATE ON workspace_chat_rules WHEN NEW.user_id='owner-a' BEGIN UPDATE workspace_chat_rules SET action='allow' WHERE user_id=NEW.user_id AND conversation_id=NEW.conversation_id; END;").unwrap();
    assert!(apply_primary_stored_feedback(
        &mut writer,
        "synthetic-full",
        &outer,
        &inner,
        &args,
        || 3000000.
    )
    .is_err());
    assert_original(&writer);
    writer.execute_batch("DROP TRIGGER sabotage").unwrap();
    assert_eq!(
        apply_primary_stored_feedback(
            &mut writer,
            "synthetic-full",
            &outer,
            &inner,
            &json!({"event_seq":1,"request_id":"req","label":"important"}),
            || 3000000.
        )
        .unwrap(),
        json!({"ok":true,"event_seq":1,"request_id":"req","feedback":{"label":"important","actor":"mcp:fixture","at":3000000.}})
    );
    assert_eq!(
        count(
            &writer,
            "SELECT COUNT(*) FROM drafts WHERE user_id='owner-a' AND id='old'"
        ),
        0
    );
    assert_eq!(
        scalar(
            &writer,
            "SELECT action FROM workspace_chat_rules WHERE user_id='owner-a'"
        ),
        "allow"
    );
    assert_eq!(
        apply_primary_stored_feedback(&mut writer, "synthetic-full", &outer, &inner, &args, || {
            3000001.
        })
        .unwrap()["feedback"]["actor"],
        "mcp:fixture"
    );
    assert_eq!(
        scalar(
            &writer,
            "SELECT action FROM workspace_chat_rules WHERE user_id='owner-a'"
        ),
        "ignore"
    );
    assert_eq!(scalar(&writer,"SELECT value FROM user_preferences WHERE user_id='owner-a' AND key='workspace_policy_revision'"),"5");
    assert_eq!(
        count(
            &writer,
            "SELECT COUNT(*) FROM workspace_events WHERE user_id='owner-b' AND eligible=1"
        ),
        1
    );
    assert_eq!(
        count(
            &writer,
            "SELECT COUNT(*) FROM drafts WHERE user_id='owner-b' AND id='old'"
        ),
        1
    );
}

#[test]
fn complete_ignore_feedback_expiry_and_deny_rule_commit_exact_result() {
    let mut db = fixture();
    let owner = owner();
    let expiry = AdmittedDraftExpiry::for_synthetic_fixture(&owner);
    let response = complete_feedback(
        &mut db,
        &owner,
        &admission(),
        Some(&expiry),
        &json!({"event_seq":1,"request_id":" req ","label":"ignore_chat"}),
        clocks(),
    )
    .unwrap();
    assert_eq!(
        response,
        json!({"ok":true,"event_seq":1,"request_id":"req",
        "feedback":{"label":"ignore_chat","actor":"mcp:fixture","at":12.0}})
    );
    assert_eq!(
        count(
            &db,
            "SELECT COUNT(*) FROM drafts WHERE user_id='owner-a' AND id='old'"
        ),
        0
    );
    assert_eq!(
        count(
            &db,
            "SELECT COUNT(*) FROM drafts WHERE user_id='owner-b' AND id='old'"
        ),
        1
    );
    assert_eq!(
        scalar(
            &db,
            "SELECT draft_ids_json FROM workspace_triage WHERE user_id='owner-a'"
        ),
        r#"["fresh"]"#
    );
    assert_eq!(
        count(
            &db,
            "SELECT COUNT(*) FROM draft_context_snapshots WHERE user_id='owner-a'"
        ),
        0
    );
    assert_eq!(
        scalar(
            &db,
            "SELECT action FROM workspace_chat_rules WHERE user_id='owner-a'"
        ),
        "ignore"
    );
    assert_eq!(
        scalar(
            &db,
            "SELECT action FROM workspace_chat_rules WHERE user_id='owner-b'"
        ),
        "allow"
    );
    assert_eq!(
        count(
            &db,
            "SELECT COUNT(*) FROM workspace_events WHERE eligible=0"
        ),
        2
    );
    assert_eq!(scalar(&db,"SELECT value FROM user_preferences WHERE user_id='owner-a' AND key='workspace_policy_revision'"),"5");
    assert_eq!(scalar(&db,"SELECT value FROM user_preferences WHERE user_id='owner-b' AND key='workspace_policy_revision'"),"8");
}

#[test]
fn complete_feedback_without_actual_expiry_scope_or_failed_policy_readback_rolls_back() {
    let mut db = fixture();
    let owner = owner();
    let expiry = AdmittedDraftExpiry::for_synthetic_fixture(&owner);
    let args = json!({"event_seq":1,"request_id":"req","label":"ignore_chat"});
    assert!(complete_feedback(&mut db, &owner, &admission(), None, &args, clocks()).is_err());
    assert_original(&db);
    let detached_owner = AdmittedOwner::from_admission("owner-a").unwrap();
    let detached_expiry = AdmittedDraftExpiry::for_synthetic_fixture(&detached_owner);
    assert!(complete_feedback(
        &mut db,
        &owner,
        &admission(),
        Some(&detached_expiry),
        &args,
        clocks()
    )
    .is_err());
    assert_original(&db);
    db.execute_batch(
        "CREATE TRIGGER sabotage_rule AFTER UPDATE ON workspace_chat_rules WHEN NEW.user_id='owner-a'
         BEGIN UPDATE workspace_chat_rules SET action='allow' WHERE user_id=NEW.user_id AND conversation_id=NEW.conversation_id; END;"
    ).unwrap();
    assert!(complete_feedback(
        &mut db,
        &owner,
        &admission(),
        Some(&expiry),
        &args,
        clocks()
    )
    .is_err());
    assert_original(&db);
    db.execute_batch("DROP TRIGGER sabotage_rule; DELETE FROM workspace_events WHERE seq=1;")
        .unwrap();
    assert!(complete_feedback(
        &mut db,
        &owner,
        &admission(),
        Some(&expiry),
        &args,
        clocks()
    )
    .is_err());
    assert_eq!(
        count(
            &db,
            "SELECT COUNT(*) FROM workspace_triage WHERE feedback_label IS NOT NULL"
        ),
        0
    );
    assert_eq!(count(&db, "SELECT COUNT(*) FROM drafts"), 3);
}

#[test]
fn ordinary_feedback_preserves_policy_but_validates_existing_projection() {
    let mut db = fixture();
    let owner = owner();
    let expiry = AdmittedDraftExpiry::for_synthetic_fixture(&owner);
    db.execute(
        "UPDATE workspace_triage SET result_json='malformed' WHERE user_id='owner-a'",
        params![],
    )
    .unwrap();
    let args = json!({"event_seq":1,"request_id":"req","label":"important"});
    assert!(complete_feedback(
        &mut db,
        &owner,
        &admission(),
        Some(&expiry),
        &args,
        clocks()
    )
    .is_err());
    assert_original(&db);
    db.execute_batch("UPDATE workspace_triage SET result_json='{}' WHERE user_id='owner-a'")
        .unwrap();
    let result = complete_feedback(
        &mut db,
        &owner,
        &admission(),
        Some(&expiry),
        &args,
        clocks(),
    )
    .unwrap();
    assert_eq!(result["feedback"]["label"], "important");
    assert_eq!(
        scalar(
            &db,
            "SELECT action FROM workspace_chat_rules WHERE user_id='owner-a'"
        ),
        "allow"
    );
    assert_eq!(
        count(
            &db,
            "SELECT COUNT(*) FROM workspace_events WHERE eligible=1"
        ),
        4
    );
    assert_eq!(scalar(&db,"SELECT value FROM user_preferences WHERE user_id='owner-a' AND key='workspace_policy_revision'"),"4");
}
