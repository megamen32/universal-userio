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
