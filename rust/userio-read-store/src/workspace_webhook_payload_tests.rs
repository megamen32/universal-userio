use super::*;

fn fixture() -> ReadStore {
    let connection = rusqlite::Connection::open_in_memory().unwrap();
    connection
        .execute_batch(include_str!("../tests/fixtures/workspace_events_read.sql"))
        .unwrap();
    // There is deliberately no endpoint or secret column in this fixture.
    connection.execute_batch("CREATE TABLE user_webhook_settings(user_id TEXT,enabled INTEGER,include_message_text INTEGER);
        INSERT INTO user_webhook_settings VALUES('owner-a',1,0),('owner-b',1,1);
        PRAGMA query_only=ON;").unwrap();
    ReadStore { connection }
}

#[test]
fn webhook_payload_exact_private_event_and_stable_owner_id() {
    let store = fixture();
    let owner = AdmittedOwner::from_admission("owner-a").unwrap();
    let fact = AdmittedWorkspaceEvents {
        owner: &owner,
        store: &store,
        read: ReadCapabilityFact::Enabled,
        after: 0,
        limit: 1,
    };
    let payload = store
        .prepare_webhook_event_projection(&fact)
        .unwrap()
        .unwrap();
    let wire = String::from_utf8(payload).unwrap();
    assert_eq!(
        wire,
        concat!(
            r#"{"schema":"userio.inbound-message.v1","event_id":"383fe4a2a15a7a9deda90818b38094a0d977d1ca2a83cf044d9c8e2964796594","event":{"seq":1,"source":"fixture","account_ref":"account","message_id":"m1","conversation_id":"direct","sender":"fictional sender","received_at":1.25,"sender_is_bot":1}}"#
        )
    );
    assert_eq!(
        store
            .prepare_webhook_event_projection(&fact)
            .unwrap()
            .unwrap(),
        wire.as_bytes()
    );
    let owner = AdmittedOwner::from_admission("owner-b").unwrap();
    let fact = AdmittedWorkspaceEvents {
        owner: &owner,
        ..fact
    };
    let body: serde_json::Value = serde_json::from_slice(
        &store
            .prepare_webhook_event_projection(&fact)
            .unwrap()
            .unwrap(),
    )
    .unwrap();
    assert_eq!(
        body["event_id"],
        "32e3cd39f4d44458d909b2287d9012955fe87c0b5040ae14057f141c7a4afa21"
    );
    assert_eq!(body["event"]["account_ref"], "other-account");
    assert_eq!(body["event"]["seq"], 2);
    assert_eq!(body["event"]["text"], "fictional body");
    assert_eq!(body["event"]["text_truncated"], false);
    for excluded in [
        "body",
        "route_id",
        "peer_id",
        "conversation_kind",
        "direction",
    ] {
        assert!(body["event"].get(excluded).is_none());
    }
}

#[test]
fn webhook_payload_unicode_limit_and_no_eligible_delivery() {
    let store = fixture();
    store
        .connection
        .execute_batch("PRAGMA query_only=OFF")
        .unwrap();
    let long = "🌱".repeat(8001);
    store
        .connection
        .execute(
            "UPDATE messages SET body=?1 WHERE user_id='owner-b' AND message_id='m1'",
            [&long],
        )
        .unwrap();
    store
        .connection
        .execute_batch("PRAGMA query_only=ON")
        .unwrap();
    let owner = AdmittedOwner::from_admission("owner-b").unwrap();
    let mut fact = AdmittedWorkspaceEvents {
        owner: &owner,
        store: &store,
        read: ReadCapabilityFact::Enabled,
        after: 0,
        limit: 1,
    };
    let body: serde_json::Value = serde_json::from_slice(
        &store
            .prepare_webhook_event_projection(&fact)
            .unwrap()
            .unwrap(),
    )
    .unwrap();
    assert_eq!(body["event"]["text"].as_str().unwrap(), "🌱".repeat(8000));
    assert_eq!(body["event"]["text_truncated"], true);
    fact.after = 2;
    assert!(store
        .prepare_webhook_event_projection(&fact)
        .unwrap()
        .is_none());

    store.connection.execute_batch("PRAGMA query_only=OFF; UPDATE user_webhook_settings SET enabled=0 WHERE user_id='owner-b'; PRAGMA query_only=ON;").unwrap();
    fact.after = 0;
    assert!(store
        .prepare_webhook_event_projection(&fact)
        .unwrap()
        .is_none());

    let owner = AdmittedOwner::from_admission("missing").unwrap();
    fact.owner = &owner;
    assert!(store
        .prepare_webhook_event_projection(&fact)
        .unwrap()
        .is_none());
}

#[test]
fn webhook_payload_scope_and_policy_fail_before_reading_any_tables() {
    let store = ReadStore {
        connection: rusqlite::Connection::open_in_memory().unwrap(),
    };
    let other = fixture();
    let owner = AdmittedOwner::from_admission("owner-a").unwrap();
    let mut fact = AdmittedWorkspaceEvents {
        owner: &owner,
        store: &other,
        read: ReadCapabilityFact::Enabled,
        after: 0,
        limit: 1,
    };
    assert!(matches!(
        store.prepare_webhook_event_projection(&fact),
        Err(WorkspaceEventsError::AdmissionUnavailable)
    ));
    fact.store = &store;
    fact.read = ReadCapabilityFact::Disabled;
    assert!(matches!(
        store.prepare_webhook_event_projection(&fact),
        Err(WorkspaceEventsError::ReadCapabilityDisabled)
    ));
    fact.read = ReadCapabilityFact::Unverified;
    assert!(matches!(
        store.prepare_webhook_event_projection(&fact),
        Err(WorkspaceEventsError::AdmissionUnavailable)
    ));
    fact.read = ReadCapabilityFact::Enabled;
    fact.after = -1;
    assert!(matches!(
        store.prepare_webhook_event_projection(&fact),
        Err(WorkspaceEventsError::InvalidCursorOrLimit)
    ));
    fact.after = 0;
    fact.limit = 2;
    assert!(matches!(
        store.prepare_webhook_event_projection(&fact),
        Err(WorkspaceEventsError::InvalidCursorOrLimit)
    ));

    other.connection.execute_batch("PRAGMA query_only=OFF; INSERT INTO user_webhook_settings VALUES('owner-a',1,1); PRAGMA query_only=ON;").unwrap();
    fact.store = &other;
    fact.limit = 1;
    assert!(matches!(
        other.prepare_webhook_event_projection(&fact),
        Err(WorkspaceEventsError::InvalidStoredFacts)
    ));
}
