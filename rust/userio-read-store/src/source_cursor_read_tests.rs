use super::*;
use rusqlite::Connection;

fn fixture() -> ReadStore {
    let db = Connection::open_in_memory().unwrap();
    db.execute_batch(
        "CREATE TABLE conversations(user_id TEXT,id TEXT,conversation_key TEXT,route_id TEXT,source TEXT,sender TEXT,updated_at REAL,PRIMARY KEY(user_id,id));
         CREATE TABLE phone_conversation_aliases(user_id TEXT,old_id TEXT,canonical_id TEXT,PRIMARY KEY(user_id,old_id));
         CREATE TABLE messages(user_id TEXT,source TEXT,message_id TEXT,conversation_id TEXT,sender TEXT,body TEXT,direction TEXT,received_at REAL,seen_at REAL,deleted_at REAL,PRIMARY KEY(user_id,source,message_id));
         CREATE TABLE user_preferences(user_id TEXT,key TEXT,value TEXT NOT NULL,updated_at REAL,PRIMARY KEY(user_id,key));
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
