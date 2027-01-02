use super::*;
use crate::{workspace_chat_policy::ReadCapabilityFact, AdmittedOwner};

fn fixture() -> ReadStore {
    super::super::tests::fixture_with_extra(include_str!(
        "../tests/fixtures/ordinary_history_completion.sql"
    ))
}

fn observed_expiry<'f, 'a, 'r>(
    admitted: &'f AdmittedOrdinaryHistory<'a, 'r>,
    store: &'a ReadStore,
) -> CurrentOrdinaryExpiry<'f, 'a, 'r> {
    CurrentOrdinaryExpiry {
        request: admitted,
        completed: CompletedPendingDraftExpiry::for_synthetic_fixture(admitted.owner, store),
    }
}

#[test]
fn exact_complete_subset_and_explicit_partial_dependencies() {
    let store = fixture();
    let owner = AdmittedOwner::from_admission("owner-a").unwrap();
    let before: i64 = store
        .connection
        .query_row("SELECT total_changes()", [], |r| r.get(0))
        .unwrap();
    let cases: Value = serde_json::from_str(include_str!(
        "../tests/fixtures/ordinary_history_completion.json"
    ))
    .unwrap();
    let drafts_by_id: Value = serde_json::from_str(include_str!(
        "../tests/fixtures/ordinary_history_draft_details.json"
    ))
    .unwrap();
    for case in cases.as_array().unwrap() {
        let admitted = AdmittedOrdinaryHistory {
            owner: &owner,
            read: ReadCapabilityFact::Enabled,
            raw_conversation_id: case["id"].as_str().unwrap(),
        };
        let result = store
            .complete_ordinary_history(&admitted, Some(observed_expiry(&admitted, &store)))
            .unwrap();
        match result {
            OrdinaryCompletion::Complete(mut body) => {
                assert_eq!(case["outcome"], "complete");
                let drafts = body.as_object_mut().unwrap().remove("drafts").unwrap();
                assert_eq!(drafts, drafts_by_id[case["id"].as_str().unwrap()]);
                assert_eq!(body, case["body"]);
            }
            OrdinaryCompletion::Partial {
                header,
                messages,
                drafts,
                missing,
                ..
            } => {
                assert_eq!(case["outcome"], "partial");
                assert_eq!(header, case["header"]);
                assert_eq!(json!(messages), case["messages"]);
                assert_eq!(
                    json!(drafts.unwrap()),
                    drafts_by_id[case["id"].as_str().unwrap()]
                );
                let labels: Vec<_> = missing
                    .iter()
                    .map(|reason| match reason {
                        MissingEnrichment::AllDraftDetails => "drafts",
                        MissingEnrichment::TelegramEditCapability => "can_edit",
                        MissingEnrichment::CallAudio => "call_audio",
                    })
                    .collect();
                assert_eq!(json!(labels), case["missing"]);
                assert!(header.get("drafts").is_none());
            }
            OrdinaryCompletion::Missing => assert_eq!(case["outcome"], "missing"),
            OrdinaryCompletion::UnsupportedPhone => assert_eq!(case["outcome"], "phone"),
        }
    }
    let after: i64 = store
        .connection
        .query_row("SELECT total_changes()", [], |r| r.get(0))
        .unwrap();
    assert_eq!(before, after);
}

#[test]
fn missing_or_foreign_expiry_and_exact_request_mismatch_refuse_before_read() {
    let store = fixture();
    let other_store = fixture();
    let owner = AdmittedOwner::from_admission("owner-a").unwrap();
    let same_text_other_fact = AdmittedOwner::from_admission("owner-a").unwrap();
    let a = AdmittedOrdinaryHistory {
        owner: &owner,
        read: ReadCapabilityFact::Enabled,
        raw_conversation_id: "max-group",
    };
    let same_request_different_instance = AdmittedOrdinaryHistory {
        owner: &owner,
        read: ReadCapabilityFact::Enabled,
        raw_conversation_id: "max-group",
    };
    assert!(matches!(
        store.complete_ordinary_history(&a, None),
        Err(CompletionError::MissingCurrentExpiry)
    ));
    assert!(matches!(
        store.complete_ordinary_history(
            &a,
            Some(observed_expiry(&same_request_different_instance, &store))
        ),
        Err(CompletionError::ExpiryRequestOrScopeMismatch)
    ));
    assert!(matches!(
        store.complete_ordinary_history(&a, Some(observed_expiry(&a, &other_store))),
        Err(CompletionError::ExpiryRequestOrScopeMismatch)
    ));
    let wrong_owner = CurrentOrdinaryExpiry {
        request: &a,
        completed: CompletedPendingDraftExpiry::for_synthetic_fixture(
            &same_text_other_fact,
            &store,
        ),
    };
    assert!(matches!(
        store.complete_ordinary_history(&a, Some(wrong_owner)),
        Err(CompletionError::ExpiryRequestOrScopeMismatch)
    ));

    let unavailable = ReadStore {
        connection: rusqlite::Connection::open_in_memory().unwrap(),
    };
    let denied = AdmittedOrdinaryHistory {
        owner: &owner,
        read: ReadCapabilityFact::Disabled,
        raw_conversation_id: "max-group",
    };
    assert!(matches!(
        unavailable.complete_ordinary_history(&denied, None),
        Err(CompletionError::Stored(
            OrdinaryEnrichmentError::ReadCapabilityDisabled
        ))
    ));
    assert!(matches!(
        unavailable.complete_ordinary_history(&a, None),
        Err(CompletionError::MissingCurrentExpiry)
    ));
    assert!(matches!(
        unavailable.complete_ordinary_history(&a, Some(observed_expiry(&a, &unavailable))),
        Err(CompletionError::Stored(OrdinaryEnrichmentError::Storage(_)))
    ));
}

#[test]
fn fractional_legacy_fingerprint_is_current_and_only_provider_facts_missing() {
    let store = super::super::tests::fixture_with_extra(concat!(
        include_str!("../tests/fixtures/ordinary_history_completion.sql"),
        include_str!("../tests/fixtures/ordinary_history_fractional_context.sql")
    ));
    let owner = AdmittedOwner::from_admission("owner-a").unwrap();
    let admitted = AdmittedOrdinaryHistory {
        owner: &owner,
        read: ReadCapabilityFact::Enabled,
        raw_conversation_id: "history-alias",
    };
    let result = store
        .complete_ordinary_history(&admitted, Some(observed_expiry(&admitted, &store)))
        .unwrap();
    match result {
        OrdinaryCompletion::Partial {
            drafts: Some(drafts),
            missing,
            ..
        } => {
            assert_eq!(drafts[0]["context_status"], "current");
            assert_eq!(drafts[1]["context_status"], "stale");
            assert_eq!(
                missing,
                vec![
                    MissingEnrichment::TelegramEditCapability,
                    MissingEnrichment::CallAudio,
                ]
            );
        }
        other => panic!("unexpected completion {other:?}"),
    }
}

#[test]
fn verified_python_fingerprint_vectors_match_same_scope_and_snapshot() {
    let cases: Value = serde_json::from_str(include_str!(
        "../tests/fixtures/ordinary_history_float_vectors.json"
    ))
    .unwrap();
    for case in cases.as_array().unwrap() {
        // Only fictional constants produced by the actual Python oracle.
        let token = case["python_repr"].as_str().unwrap();
        let fingerprint = case["fingerprint"].as_str().unwrap();
        let saved = json!({
            "source": "telegram", "message_id": "a", "body": "First",
            "received_at": 10.0, "fingerprint": fingerprint,
        })
        .to_string();
        let bits = u64::from_str_radix(case["bits"].as_str().unwrap(), 16).unwrap();
        let value = f64::from_bits(bits);
        let store = fixture();
        // Seed the isolated in-memory test store using the same SQLite bound
        // REAL values as Python, then restore read-only before admission.
        store
            .connection
            .execute_batch("PRAGMA query_only=OFF;")
            .unwrap();
        store.connection.execute(
            "UPDATE messages SET received_at=?1,edited_at=?1 WHERE user_id='owner-a' AND source='telegram' AND message_id='a'",
            rusqlite::params![value],
        ).unwrap();
        store.connection.execute(
            "UPDATE draft_context_snapshots SET context_json=?1 WHERE user_id='owner-a' AND draft_id='fixture-tg-draft'",
            rusqlite::params![saved],
        ).unwrap();
        store
            .connection
            .execute_batch("PRAGMA query_only=ON;")
            .unwrap();
        let owner = AdmittedOwner::from_admission("owner-a").unwrap();
        let admitted = AdmittedOrdinaryHistory {
            owner: &owner,
            read: ReadCapabilityFact::Enabled,
            raw_conversation_id: "history-alias",
        };
        let observed = store
            .complete_ordinary_history(&admitted, Some(observed_expiry(&admitted, &store)))
            .unwrap();
        match observed {
            OrdinaryCompletion::Partial {
                drafts: Some(drafts),
                missing,
                ..
            } => {
                assert_eq!(drafts[0]["context_status"], "current", "{token}");
                assert_eq!(
                    missing,
                    vec![
                        MissingEnrichment::TelegramEditCapability,
                        MissingEnrichment::CallAudio,
                    ]
                );
            }
            other => panic!("unexpected {token}: {other:?}"),
        }
    }
}

#[test]
fn actual_primary_conversation_get_ordinary_complete_and_owner_expiry() {
    use rusqlite::{params, Connection, OpenFlags};
    use serde_json::json;
    let path = std::env::temp_dir().join(format!(
        "userio-primary-ordinary-get-{}.sqlite",
        std::process::id()
    ));
    std::fs::OpenOptions::new()
        .create_new(true)
        .write(true)
        .open(&path)
        .unwrap();
    struct Cleanup(std::path::PathBuf);
    impl Drop for Cleanup {
        fn drop(&mut self) {
            let _ = std::fs::remove_file(&self.0);
        }
    }
    let _cleanup = Cleanup(path.clone());
    let fixture = super::super::tests::fixture_on(
        Connection::open(&path).unwrap(),
        include_str!("../tests/fixtures/ordinary_history_completion.sql"),
    );
    let mut writer = fixture.connection;
    writer.execute_batch("PRAGMA query_only=OFF;
       ALTER TABLE messages ADD COLUMN provider_reply_to TEXT;
       CREATE TABLE users(id TEXT PRIMARY KEY,username TEXT NOT NULL,role TEXT NOT NULL);
       INSERT INTO users VALUES('owner-a','fixture','owner'),('owner-b','foreign','user');
       CREATE TABLE user_preferences(user_id TEXT NOT NULL,key TEXT NOT NULL,value TEXT NOT NULL,updated_at REAL,PRIMARY KEY(user_id,key));
       INSERT INTO user_preferences VALUES('owner-a','capability:send','0',1),('owner-a','capability:read','1',1);
       CREATE TABLE api_tokens(id TEXT PRIMARY KEY,user_id TEXT NOT NULL,token_hash BLOB UNIQUE NOT NULL,revoked_at REAL,kind TEXT NOT NULL,token_type TEXT NOT NULL,expires_at REAL,scope TEXT,account_refs TEXT);
       CREATE TABLE workspace_triage(user_id TEXT,event_seq INTEGER,draft_ids_json TEXT,selected_draft_id TEXT,send_state TEXT,PRIMARY KEY(user_id,event_seq));
       CREATE TABLE draft_reply_origins(user_id TEXT,draft_id TEXT,PRIMARY KEY(user_id,draft_id));
       INSERT INTO drafts(user_id,id,conversation_id,body,status,created_at,outbox_receipt) VALUES('owner-a','stale-primary','sms-detail','expired','proposed',1,NULL),('owner-b','foreign-stale-primary','sms-detail','foreign','proposed',1,NULL);").unwrap();
    for (id, bearer, owner, scope) in [
        ("full", "synthetic-full", "owner-a", "full_access"),
        ("ro", "synthetic-ro", "owner-a", "read_only"),
        ("foreign", "synthetic-foreign", "owner-b", "full_access"),
    ] {
        writer.execute("INSERT INTO api_tokens(id,user_id,token_hash,kind,token_type,scope,expires_at) VALUES(?1,?2,?3,'personal','access',?4,4000000)",params![id,owner,crate::private_token_digest::credential_digest(bearer).as_slice(),scope]).unwrap();
    }
    writer.execute_batch("INSERT INTO conversations(user_id,id,conversation_key,route_id,source,sender,updated_at,account_ref,peer_id,conversation_kind,identity_id,response_mode) VALUES
     ('owner-a','phone-detail','phone-detail','phone-route','phone','fixture phone',10,'phone:fixture','peer-phone','direct',NULL,'approve'),
     ('owner-a','empty-phone','empty-phone','phone-route','phone','empty phone',10,'phone:fixture','peer-empty','direct',NULL,'approve'),
     ('owner-b','phone-detail','phone-detail','phone-route','phone','foreign phone',10,'phone:foreign','peer-phone','direct',NULL,'approve');
     INSERT INTO phone_conversation_aliases VALUES('owner-a','phone-alias','phone-detail');
     INSERT INTO contact_names(user_id,source,sender,name,is_explicit,updated_at) VALUES('owner-a','phone','chat:phone:fixture:peer-phone','Fixture phone display',1,10);
     ").unwrap();
    // Insert in reverse order so a rowid tie-break would select the wrong
    // earliest records. The legacy phone history uses message_id instead.
    for i in (0..202).rev() {
        writer.execute("INSERT INTO messages(user_id,source,message_id,conversation_id,sender,body,direction,received_at,seen_at,edited_at,provider_read,outbox_receipt,deleted_at) VALUES('owner-a','phone',?1,'phone-detail','fixture phone','fictional call','system',10,NULL,NULL,NULL,'',NULL)",[format!("m{i:03}")]).unwrap();
    }
    writer.execute_batch("INSERT INTO messages(user_id,source,message_id,conversation_id,sender,body,direction,received_at,seen_at,edited_at,provider_read,outbox_receipt,deleted_at) VALUES
        ('owner-b','phone','m999','phone-detail','foreign phone','foreign','system',10,NULL,NULL,NULL,'',NULL),
        ('owner-a','phone','deleted-new','phone-detail','fixture phone','deleted','system',20,NULL,NULL,NULL,'',19);").unwrap();
    let db = Connection::open_with_flags(&path, OpenFlags::SQLITE_OPEN_READ_ONLY).unwrap();
    db.execute_batch("PRAGMA query_only=ON").unwrap();
    let read = ReadStore { connection: db };
    let outer = crate::private_stored_token::match_stored_bearer(
        &read.connection,
        "synthetic-full",
        3000000.,
    )
    .unwrap()
    .unwrap();
    let inner = crate::private_stored_token::match_stored_bearer(
        &read.connection,
        "synthetic-full",
        3000000.,
    )
    .unwrap()
    .unwrap();
    let ro = crate::private_stored_token::match_stored_bearer(
        &read.connection,
        "synthetic-ro",
        3000000.,
    )
    .unwrap()
    .unwrap();
    let args = json!({"conversation_id":"sms-detail"});
    assert!(apply_primary_stored_conversation_get(
        &mut writer,
        &read,
        "synthetic-ro",
        &ro,
        &ro,
        &args,
        || 3000000.
    )
    .is_err());
    assert!(apply_primary_stored_conversation_get(
        &mut writer,
        &read,
        "synthetic-foreign",
        &outer,
        &inner,
        &args,
        || 3000000.
    )
    .is_err());
    writer.execute_batch("UPDATE user_preferences SET value='0' WHERE user_id='owner-a' AND key='capability:read'").unwrap();
    assert!(apply_primary_stored_conversation_get(
        &mut writer,
        &read,
        "synthetic-full",
        &outer,
        &inner,
        &args,
        || 3000000.
    )
    .is_err());
    writer.execute_batch("UPDATE user_preferences SET value='1' WHERE user_id='owner-a' AND key='capability:read'").unwrap();
    assert_eq!(
        writer
            .query_row(
                "SELECT count(*) FROM drafts WHERE id='stale-primary'",
                [],
                |r| r.get::<_, i64>(0)
            )
            .unwrap(),
        1
    );
    assert_eq!(
        apply_primary_stored_conversation_get(
            &mut writer,
            &read,
            "synthetic-full",
            &outer,
            &inner,
            &json!({"conversation_id":"sms-detail","ignored_chats":[" sms-detail "]}),
            || 3000000.
        )
        .unwrap(),
        json!({"ok":true,"conversation":null})
    );
    assert_eq!(
        writer
            .query_row(
                "SELECT count(*) FROM drafts WHERE id='stale-primary'",
                [],
                |r| r.get::<_, i64>(0)
            )
            .unwrap(),
        1
    );
    let response = apply_primary_stored_conversation_get(
        &mut writer,
        &read,
        "synthetic-full",
        &outer,
        &inner,
        &args,
        || 3000000.,
    )
    .unwrap();
    let chat = &response["conversation"];
    assert_eq!(chat["id"], "sms-detail");
    assert_eq!(chat["source"], "sms");
    let cases: Value = serde_json::from_str(include_str!(
        "../tests/fixtures/ordinary_history_completion.json"
    ))
    .unwrap();
    let expected = cases
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["id"] == "sms-detail")
        .unwrap();
    let mut exact = chat.clone();
    exact.as_object_mut().unwrap().remove("drafts");
    assert_eq!(exact, expected["body"]);

    assert!(chat["messages"].as_array().is_some_and(|v| !v.is_empty()));
    assert!(chat["drafts"]
        .as_array()
        .is_some_and(|v| v.iter().all(|d| d["id"] != "stale-primary")));
    assert_eq!(
        writer
            .query_row(
                "SELECT count(*) FROM drafts WHERE id='stale-primary'",
                [],
                |r| r.get::<_, i64>(0)
            )
            .unwrap(),
        0
    );
    assert_eq!(
        writer
            .query_row(
                "SELECT count(*) FROM drafts WHERE id='foreign-stale-primary'",
                [],
                |r| r.get::<_, i64>(0)
            )
            .unwrap(),
        1
    );
    let phone = apply_primary_stored_conversation_get(
        &mut writer,
        &read,
        "synthetic-full",
        &outer,
        &inner,
        &json!({"conversation_id":"phone-alias"}),
        || 3000001.,
    )
    .unwrap();
    let chat = &phone["conversation"];
    assert_eq!(chat["id"], "phone-detail");
    assert_eq!(chat["display_name"], "Fixture phone display");
    let messages = chat["messages"].as_array().unwrap();
    assert_eq!(messages.len(), 200);
    assert_eq!(messages.first().unwrap()["message_id"], "m002");
    assert_eq!(messages.last().unwrap()["message_id"], "m201");
    assert!(messages.iter().all(|m| m["body"] == "fictional call"));
    assert_eq!(
        chat["phone_history"],
        json!({"oldest_id":"m002","has_more":true})
    );
    let empty = apply_primary_stored_conversation_get(
        &mut writer,
        &read,
        "synthetic-full",
        &outer,
        &inner,
        &json!({"conversation_id":"empty-phone"}),
        || 3000001.,
    )
    .unwrap();
    assert_eq!(empty["conversation"]["messages"], json!([]));
    assert_eq!(
        empty["conversation"]["phone_history"],
        json!({"oldest_id":"","has_more":false})
    );
    assert_eq!(
        apply_primary_stored_conversation_get(
            &mut writer,
            &read,
            "synthetic-full",
            &outer,
            &inner,
            &json!({"conversation_id":"not-there"}),
            || 3000001.
        )
        .unwrap(),
        json!({"ok":true,"conversation":null})
    );
}

#[test]
fn actual_ordinary_http_shape_uses_only_completed_stored_effects() {
    use rusqlite::{Connection,OpenFlags};
    let path=std::env::temp_dir().join(format!("userio-direct-http-ordinary-{}.sqlite",std::process::id()));
    std::fs::OpenOptions::new().create_new(true).write(true).open(&path).unwrap();
    struct Cleanup(std::path::PathBuf);
    impl Drop for Cleanup {fn drop(&mut self){let _=std::fs::remove_file(&self.0);}}
    let _cleanup=Cleanup(path.clone());
    let fixture=super::super::tests::fixture_on(Connection::open(&path).unwrap(),include_str!("../tests/fixtures/ordinary_history_completion.sql"));
    fixture.connection.execute_batch("PRAGMA query_only=OFF; CREATE TABLE user_preferences(user_id TEXT NOT NULL,key TEXT NOT NULL,value TEXT NOT NULL,updated_at REAL,PRIMARY KEY(user_id,key)); INSERT INTO user_preferences VALUES('owner-a','capability:read','1',1),('owner-b','capability:read','1',1);").unwrap();
    drop(fixture);
    let db=Connection::open_with_flags(&path,OpenFlags::SQLITE_OPEN_READ_ONLY).unwrap();
    db.execute_batch("PRAGMA query_only=ON").unwrap();
    let store=ReadStore{connection:db};
    let owner=AdmittedOwner::from_admission("owner-a").unwrap();
    let cases:Value=serde_json::from_str(include_str!("../tests/fixtures/ordinary_history_completion.json")).unwrap();
    let expected=cases.as_array().unwrap().iter().find(|case|case["id"]=="max-group").unwrap()["body"].clone();
    let mut actual=direct_http_ordinary_projection(&store,&owner,"max-group").unwrap().unwrap();
    assert!(actual.as_object_mut().unwrap().remove("drafts").is_some());
    assert_eq!(actual,expected);
    assert!(direct_http_ordinary_projection(&store,&owner,"foreign-only").unwrap().is_none());
    assert!(direct_http_ordinary_projection(&store,&owner,"tg%2Fdetail").is_err());
    assert!(direct_http_ordinary_projection(&store,&owner,"matrix-audio").is_err());
    let phone_reference: Value = serde_json::from_str(include_str!("../tests/fixtures/phone_direct_history.json")).unwrap();
    let phone = direct_http_ordinary_projection(&store, &owner, "phone").unwrap().unwrap();
    assert_eq!(phone, phone_reference["empty"]);
    let foreign = AdmittedOwner::from_admission("owner-b").unwrap();
    assert!(direct_http_ordinary_projection(&store, &foreign, "phone").unwrap().is_none());
}
