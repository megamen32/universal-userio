use super::*;
use super::tests::{fixture, insert};

#[test]
fn existing_rechecked_receipt_observes_only_legacy_refusals_in_stage_order() {
    use RestrictionRefusalObservation::{NoRefusalObserved, Refused};
    use StoredGateObservation::Observed;
    let db = fixture();
    for (name, kind, scope, refs, get_outer, get_auth, mcp_send, mcp_accounts) in [
        (
            "full",
            "personal",
            Some("full_access"),
            None,
            None,
            None,
            None,
            None,
        ),
        (
            "read",
            "personal",
            Some("read_only"),
            None,
            None,
            Some("read_only_token"),
            Some("read_only_token"),
            None,
        ),
        (
            "admin-empty",
            "personal",
            Some("telegram_admin"),
            Some("[]"),
            Some("messenger_scope_only"),
            Some("read_only_token"),
            Some("read_only_token"),
            Some("messenger_scope_only"),
        ),
        (
            "actions-empty",
            "personal",
            Some("messenger_actions"),
            None,
            Some("messenger_scope_only"),
            None,
            None,
            Some("messenger_scope_only"),
        ),
        (
            "scoped-empty",
            "personal",
            Some("scoped_messenger"),
            Some("[]"),
            Some("messenger_scope_only"),
            None,
            None,
            Some("messenger_scope_only"),
        ),
        (
            "meeting",
            "personal",
            Some("meeting_recording"),
            None,
            Some("meeting_recording_scope_only"),
            None,
            Some("meeting_recording_scope_only"),
            Some("meeting_recording_scope_only"),
        ),
        (
            "oauth",
            "oauth",
            Some("userio"),
            None,
            None,
            None,
            None,
            None,
        ),
    ] {
        insert(&db, name, name, kind, "access", scope, refs, None);
        let receipt = match_stored_bearer(&db, name, 10.0).unwrap().unwrap();
        let http = |error: Option<&'static str>| {
            Observed(error.map_or(NoRefusalObserved, |error| {
                Refused(HttpRestrictionRefusal { status: 403, error })
            }))
        };
        let mcp = |error: Option<&'static str>| Observed(error.map_or(NoRefusalObserved, Refused));
        assert_eq!(
            receipt
                .observe_http_refusal(&db, 10.0, StoredHttpStage::GetOuter, "/v1/accounts")
                .unwrap(),
            http(get_outer),
            "{name}"
        );
        assert_eq!(
            receipt
                .observe_http_refusal(&db, 10.0, StoredHttpStage::GetAuthenticated, "/v1/unknown")
                .unwrap(),
            http(get_auth),
            "{name}"
        );
        assert_eq!(
            receipt
                .observe_http_refusal(&db, 10.0, StoredHttpStage::PostOuter, "/mcp")
                .unwrap(),
            http(None),
            "{name}"
        );
        assert_eq!(
            receipt
                .observe_mcp_tail_refusal(&db, 10.0, "userio.messenger.send")
                .unwrap(),
            mcp(mcp_send),
            "{name}"
        );
        assert_eq!(
            receipt
                .observe_mcp_tail_refusal(&db, 10.0, "userio.accounts.list")
                .unwrap(),
            mcp(mcp_accounts),
            "{name}"
        );
        // NoRefusalObserved for a scoped empty set still carries no grant,
        // capability or admission. The exact restrictions remain attached.
        if scope == Some("scoped_messenger") {
            let facts = receipt.restriction_facts(10.0).unwrap().unwrap();
            assert!(facts
                .messenger_grants()
                .is_some_and(|grants| grants.is_empty()));
            assert_eq!(facts.messenger_accounts(), Some(vec![]));
        }
    }
}

#[test]
fn token_gate_requires_exact_connection_and_fresh_current_receipt_each_time() {
    let db = fixture();
    let other_db = fixture();
    for connection in [&db, &other_db] {
        insert(
            connection,
            "fixture-policy-id",
            "fictional-input",
            "personal",
            "access",
            Some("read_only"),
            None,
            Some(20.0),
        );
    }
    let receipt = match_stored_bearer(&db, "fictional-input", 10.0)
        .unwrap()
        .unwrap();
    assert!(matches!(
        receipt.observe_http_refusal(&other_db, 10.0, StoredHttpStage::PostOuter, "/mcp"),
        Err(StoredTokenGateError::StoreMismatch)
    ));
    assert!(matches!(
        receipt.observe_mcp_tail_refusal(&other_db, 10.0, "search"),
        Err(StoredTokenGateError::StoreMismatch)
    ));
    let no_refusal =
        StoredGateObservation::Observed(RestrictionRefusalObservation::NoRefusalObserved);
    assert_eq!(
        receipt
            .observe_mcp_tail_refusal(&db, 10.0, "search")
            .unwrap(),
        no_refusal
    );
    assert_eq!(
        receipt
            .observe_mcp_tail_refusal(&db, 20.0, "search")
            .unwrap(),
        StoredGateObservation::Unavailable
    );
    assert!(matches!(
        receipt.observe_mcp_tail_refusal(&db, f64::NAN, "search"),
        Err(StoredTokenGateError::Verification(
            StoredTokenError::InvalidClock
        ))
    ));
    db.execute(
        "UPDATE api_tokens SET scope='full_access' WHERE id='fixture-policy-id'",
        [],
    )
    .unwrap();
    assert_eq!(
        receipt
            .observe_http_refusal(&db, 10.0, StoredHttpStage::PostOuter, "/mcp")
            .unwrap(),
        StoredGateObservation::Unavailable
    );
    db.execute(
        "UPDATE api_tokens SET scope='unknown' WHERE id='fixture-policy-id'",
        [],
    )
    .unwrap();
    assert!(matches!(
        receipt.observe_mcp_tail_refusal(&db, 10.0, "search"),
        Err(StoredTokenGateError::Verification(
            StoredTokenError::UnsupportedMetadata
        ))
    ));
    db.execute(
        "UPDATE api_tokens SET scope='read_only', revoked_at=11 WHERE id='fixture-policy-id'",
        [],
    )
    .unwrap();
    assert_eq!(
        receipt
            .observe_mcp_tail_refusal(&db, 12.0, "search")
            .unwrap(),
        StoredGateObservation::Unavailable
    );
}
