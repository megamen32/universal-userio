use super::*;
use rusqlite::Connection;

fn fixture() -> ReadStore {
    let db = Connection::open_in_memory().unwrap();
    db.execute_batch(
        "CREATE TABLE conversations(user_id TEXT,id TEXT,conversation_key TEXT,route_id TEXT,source TEXT,sender TEXT,updated_at REAL,PRIMARY KEY(user_id,id));
         CREATE TABLE phone_conversation_aliases(user_id TEXT,old_id TEXT,canonical_id TEXT,PRIMARY KEY(user_id,old_id));
         CREATE TABLE messages(user_id TEXT,source TEXT,message_id TEXT,conversation_id TEXT,sender TEXT,body TEXT,direction TEXT,received_at REAL,seen_at REAL,deleted_at REAL,PRIMARY KEY(user_id,source,message_id));
         CREATE TABLE user_preferences(user_id TEXT NOT NULL,key TEXT NOT NULL,value TEXT NOT NULL,updated_at REAL NOT NULL,PRIMARY KEY(user_id,key));
         CREATE INDEX messages_conversation_idx ON messages(user_id,conversation_id,received_at);
         CREATE INDEX messages_source_freshness_idx ON messages(user_id,source,received_at DESC,conversation_id);",
    ).unwrap();
    db.execute_batch(include_str!("../tests/fixtures/source_cursor_metadata.sql"))
        .unwrap();
    db.execute_batch("PRAGMA query_only=ON;").unwrap();
    ReadStore { connection: db }
}

fn admitted<'s, 'a, 'r>(
    store: &'s ReadStore,
    owner: &'a AdmittedOwner<'a>,
    target: &'r str,
    source: &'r str,
) -> AdmittedSourceCursor<'s, 'a, 'r> {
    AdmittedSourceCursor {
        store,
        owner,
        method: "GET",
        raw_target: target,
        decoded_source: source,
    }
}

#[test]
fn actual_legacy_source_cursor_and_fixed_recent_cutoff() {
    let store = fixture();
    let before: i64 = store
        .connection
        .query_row("SELECT total_changes()", [], |r| r.get(0))
        .unwrap();
    let cases: Value = serde_json::from_str(include_str!(
        "../tests/fixtures/source_cursor_metadata.json"
    ))
    .unwrap();
    for case in cases.as_array().unwrap() {
        let owner = AdmittedOwner::from_admission(case["owner"].as_str().unwrap()).unwrap();
        let target = case["target"].as_str().unwrap();
        let source = case["source"].as_str().unwrap();
        let result = store.source_cursor_metadata(
            "GET",
            target,
            Some(admitted(&store, &owner, target, source)),
        );
        if case["status"] == 200 {
            assert_eq!(result.unwrap(), case["body"], "{target}");
        } else {
            assert!(matches!(result, Err(SourceCursorError::SourceRequired)));
            assert_eq!(case["body"], json!({"error":"source is required"}));
        }
    }
    let owner = AdmittedOwner::from_admission("owner-a").unwrap();
    let target = "/v1/source-cursors/bulk";
    let actual = store
        .source_cursor_metadata(
            "GET",
            target,
            Some(admitted(&store, &owner, target, "bulk")),
        )
        .unwrap();
    let expected: Vec<_> = (6..=505).rev().map(|n| format!("bulk-{n}")).collect();
    assert_eq!(
        actual,
        json!({"source":"bulk","cursor":null,"recent_message_ids":expected})
    );
    let after: i64 = store
        .connection
        .query_row("SELECT total_changes()", [], |r| r.get(0))
        .unwrap();
    assert_eq!(before, after);
}

#[test]
fn unavailable_wrong_raw_scope_wrong_store_or_decoded_selection_refuse_before_read() {
    let store = ReadStore {
        connection: Connection::open_in_memory().unwrap(),
    };
    let other = ReadStore {
        connection: Connection::open_in_memory().unwrap(),
    };
    let owner = AdmittedOwner::from_admission("owner-a").unwrap();
    let target = "/v1/source-cursors/mail";
    assert!(matches!(
        store.source_cursor_metadata("GET", target, None),
        Err(SourceCursorError::AdmissionUnavailable)
    ));
    assert!(matches!(
        store.source_cursor_metadata(
            "GET",
            target,
            Some(admitted(&other, &owner, target, "mail"))
        ),
        Err(SourceCursorError::ScopeMismatch)
    ));
    assert!(matches!(
        store.source_cursor_metadata(
            "GET",
            target,
            Some(admitted(
                &store,
                &owner,
                "/v1/source-cursors/mail?x=1",
                "mail"
            ))
        ),
        Err(SourceCursorError::ScopeMismatch)
    ));
    assert!(matches!(
        store.source_cursor_metadata(
            "GET",
            target,
            Some(admitted(&store, &owner, target, "gmail"))
        ),
        Err(SourceCursorError::ScopeMismatch)
    ));
    assert!(matches!(
        store.source_cursor_metadata(
            "POST",
            target,
            Some(admitted(&store, &owner, target, "mail"))
        ),
        Err(SourceCursorError::ScopeMismatch)
    ));
    let invalid = "/v1/source-cursors/mail;param";
    assert!(matches!(
        store.source_cursor_metadata(
            "GET",
            invalid,
            Some(admitted(&store, &owner, invalid, "mail"))
        ),
        Err(SourceCursorError::InvalidTarget)
    ));
    assert!(matches!(
        store.source_cursor_metadata(
            "GET",
            target,
            Some(admitted(&store, &owner, target, "mail"))
        ),
        Err(SourceCursorError::Storage(_))
    ));
}

#[cfg(all(target_os = "linux", feature = "gmail-mailbox-config"))]
#[test]
fn configured_gmail_alias_cursor_existing_owner_scope_and_recent_membership() {
    use crate::configured_auth_match::configured_service_match;
    use userio_core::gmail_role_aliases::parse_alias_file;
    let store = fixture();
    store.connection.execute_batch("PRAGMA query_only=OFF;
        CREATE TABLE users(id TEXT,username TEXT,role TEXT);
        CREATE TABLE settings(key TEXT,value TEXT);
        CREATE TABLE provider_accounts(user_id TEXT,id TEXT,provider TEXT,display_name TEXT,can_read INTEGER,enabled INTEGER,credential_ref TEXT);
        INSERT INTO users VALUES('owner-a','fixture-display','owner');
        INSERT INTO settings VALUES('service_owner_user_id','owner-a');
        INSERT INTO provider_accounts VALUES('owner-a','gmail-account','gmail','Fixture <fixture@example.invalid>',1,1,'himalaya:gmail'),('owner-a','alias-account','gmail','Fixture <fixture@example.invalid>',1,1,'himalaya:fixture'),('owner-b','foreign','gmail','Fixture <fixture@example.invalid>',1,1,'himalaya:gmail');
        PRAGMA query_only=ON;").unwrap();
    let owner = store
        .observe_configured_owner(
            configured_service_match("Bearer fictional-gmail", "fictional-gmail")
                .unwrap()
                .unwrap(),
        )
        .unwrap();
    let aliases = parse_alias_file(b"gmail\nfixture\nmissing").ok().unwrap();
    let family = store
        .observe_configured_gmail_poll_cursor(&owner, &aliases.ordered()[0])
        .ok()
        .unwrap();
    assert_eq!(family.cursor.as_deref(), Some(""));
    assert_eq!(
        family.recent,
        vec!["case-like", "conversation-source", "deleted", "same-id"]
    );
    let alias = store
        .observe_configured_gmail_poll_cursor(&owner, &aliases.ordered()[1])
        .ok()
        .unwrap();
    let raw = store
        .read_source_cursor_snapshot("owner-a", "gmail:fixture")
        .ok()
        .unwrap();
    assert_eq!(alias.cursor, raw.cursor);
    assert!(store
        .observe_configured_gmail_poll_cursor(&owner, &aliases.ordered()[2])
        .is_err());
    store.connection.execute_batch("PRAGMA query_only=OFF; INSERT INTO user_preferences VALUES('owner-a','capability:read','false',0); PRAGMA query_only=ON;").unwrap();
    assert!(store
        .observe_configured_gmail_poll_cursor(&owner, &aliases.ordered()[0])
        .is_err());
}
