use super::*;
use userio_core::semantic_live_candidate::{CandidateConsistencyAudit::*, CandidateContradiction};

const HASH: &str = "a53fb55d1133524d9f58398c09e03737736a84d98059537401af8e5e7520791b";

fn fixture() -> Connection {
    let db = Connection::open_in_memory().unwrap();
    db.execute_batch(include_str!(
        "../tests/fixtures/semantic_live_row_observation.sql"
    ))
    .unwrap();
    db.execute_batch("PRAGMA query_only=ON;").unwrap();
    db
}

fn scope() -> CandidateQueryScope<'static> {
    CandidateQueryScope {
        owner: "fictional-owner",
        source: Some("telegram"),
        account_ref: None,
        conversation_ids: &[],
    }
}

fn candidate(rowid: i64, conversation: &str) -> UntrustedQdrantCandidate {
    UntrustedQdrantCandidate {
        message_rowid: rowid.to_string(),
        score: 0.75,
        message_id: format!("m{rowid}"),
        conversation_id: conversation.into(),
        body_sha256: HASH.into(),
    }
}

#[test]
fn actual_fixed_sql_owner_hash_account_observation_not_hit_authority() {
    let db = fixture();
    let snapshot = db.unchecked_transaction().unwrap();
    assert_eq!(body_hash(Some("\tAlpha\u{1c} beta\u{a0}gamma")), HASH);
    let result = observe_current_row(&snapshot, &scope(), &candidate(10, "chat")).unwrap();
    assert_eq!(
        result.legacy,
        LegacyLiveRowDecision::LegacyChecksDidNotRefuse
    );
    assert_eq!(result.consistency, Some(NoContradictionObserved));
    let unbound = observe_current_row(&snapshot, &scope(), &candidate(16, "unbound")).unwrap();
    assert_eq!(
        unbound.legacy,
        LegacyLiveRowDecision::LegacyChecksDidNotRefuse
    );
    assert_eq!(unbound.consistency, Some(NoContradictionObserved));
    let disabled = observe_current_row(&snapshot, &scope(), &candidate(15, "disabled")).unwrap();
    assert_eq!(disabled.legacy, LegacyLiveRowDecision::AccountUnreadable);
    snapshot.rollback().unwrap();
}

#[test]
fn foreign_deleted_missing_duplicate_and_strict_scope_never_positive_result() {
    let db = fixture();
    let snapshot = db.unchecked_transaction().unwrap();
    for rowid in [11, 12, 19] {
        assert_eq!(
            observe_current_row(&snapshot, &scope(), &candidate(rowid, "chat")).unwrap(),
            missing()
        );
    }
    let mut scoped = scope();
    scoped.account_ref = Some("account-other");
    assert_eq!(
        observe_current_row(&snapshot, &scoped, &candidate(10, "chat")).unwrap(),
        missing()
    );
    assert!(matches!(
        observe_current_row(&snapshot, &scope(), &candidate(20, "chat")),
        Err(RowObservationError::Ambiguous)
    ));
    for (rowid, conversation, contradiction) in [
        (13, "alias", CandidateContradiction::PhoneAlias),
        (14, "chat", CandidateContradiction::WrongSource),
        (17, "chat", CandidateContradiction::WrongDocumentKind),
        (18, "chat", CandidateContradiction::ConversationIdentity),
    ] {
        let row =
            observe_current_row(&snapshot, &scope(), &candidate(rowid, conversation)).unwrap();
        assert_eq!(row.consistency, Some(Contradiction(contradiction)));
    }
    let mut allowlist = scope();
    allowlist.conversation_ids = &["other"];
    let result = observe_current_row(&snapshot, &allowlist, &candidate(10, "chat")).unwrap();
    assert_eq!(
        result.consistency,
        Some(Contradiction(
            CandidateContradiction::OutsideConversationAllowList
        ))
    );
    let mut wrong_message = candidate(10, "chat");
    wrong_message.message_id = "fictional-other-message".into();
    let result = observe_current_row(&snapshot, &scope(), &wrong_message).unwrap();
    assert_eq!(
        result.consistency,
        Some(Contradiction(CandidateContradiction::MessageIdentity))
    );
    let mut no_hash = candidate(10, "chat");
    no_hash.body_sha256.clear();
    assert_eq!(
        observe_current_row(&snapshot, &scope(), &no_hash)
            .unwrap()
            .consistency,
        Some(MissingMetadata)
    );
    snapshot.rollback().unwrap();
}

#[test]
fn changed_hash_proposes_refresh_before_account_lookup_without_any_write() {
    let db = Connection::open_in_memory().unwrap();
    db.execute_batch(include_str!(
        "../tests/fixtures/semantic_live_row_observation.sql"
    ))
    .unwrap();
    db.execute_batch("DROP TABLE provider_accounts; PRAGMA query_only=ON;")
        .unwrap();
    let snapshot = db.unchecked_transaction().unwrap();
    let mut changed = candidate(10, "chat");
    changed.body_sha256 = "fictional-stale-hash".into();
    let result = observe_current_row(&snapshot, &scope(), &changed).unwrap();
    assert_eq!(result.legacy, LegacyLiveRowDecision::RefreshWouldBeNeeded);
    assert_eq!(
        result.consistency,
        Some(Contradiction(
            CandidateContradiction::IndexedVersionMismatch
        ))
    );
    // Exact current hash would need the account observation, so missing
    // account schema is unavailable rather than a silent read grant.
    assert!(matches!(
        observe_current_row(&snapshot, &scope(), &candidate(10, "chat")),
        Err(RowObservationError::Storage(_))
    ));
    snapshot.rollback().unwrap();
}

#[test]
fn same_snapshot_verified_owner_locator_projects_only_ordinary_fields_and_policy() {
    use crate::{
        configured_auth_match::configured_service_match,
        search_exact_composition::{project_selected_search_hit, SelectedSearchKind},
        search_final_rows::SearchFinalScope,
        search_private_entry::attach_search_analysis_policy,
        search_routing::SearchRoutingLocator,
        workspace_chat_policy::ReadCapabilityFact,
        AdmittedOwner, ReadStore,
    };
    let store = ReadStore {
        connection: fixture(),
    };
    let matched =
        configured_service_match("Bearer fictional-semantic-row", "fictional-semantic-row")
            .unwrap()
            .unwrap();
    let verified = store.observe_configured_owner(matched).unwrap();
    let snapshot = store.connection.unchecked_transaction().unwrap();
    let values = store
        .configured_capabilities_in_snapshot(&verified, &snapshot)
        .unwrap();
    assert!(values.read() && !values.download());
    let identity = verified.current_identity(&store).unwrap();
    let owner = AdmittedOwner::from_admission(identity.user_id()).unwrap();
    let scoped = CandidateQueryScope {
        owner: identity.user_id(),
        ..scope()
    };
    // These are synthetic positions after the legacy page slice. The next
    // valid row 16 is beyond it and must not refill refused foreign row 11.
    let page = [
        candidate(11, "chat"),
        candidate(10, "chat"),
        candidate(16, "unbound"),
    ];
    let actual: Vec<_> = page[..2]
        .iter()
        .filter_map(|row| select_current_display_locator(&snapshot, &scoped, row).unwrap())
        .collect();
    assert_eq!(actual.len(), 1);
    let locators: Vec<_> = actual
        .iter()
        .map(|locator| locator.final_locator())
        .collect();
    let rows = store
        .search_final_rows(
            &owner,
            SearchFinalScope {
                source: Some("telegram"),
                account_ref: None,
                conversation_ids: None,
            },
            &locators,
        )
        .unwrap();
    assert_eq!(rows.len(), 1);
    assert!(actual[0].matches_display_row(&snapshot, &rows[0]));
    let routing = store
        .search_routing_batch(
            &owner,
            &[SearchRoutingLocator {
                source: &rows[0].source,
                message_id: &rows[0].message_id,
            }],
        )
        .unwrap();
    let mut hit = project_selected_search_hit(
        &rows[0],
        &routing[0],
        SelectedSearchKind::Semantic,
        actual[0].score(),
        "https://fixture.invalid",
    )
    .unwrap();
    let policy = store
        .workspace_policy_for_search_row_in_snapshot(
            &owner,
            &rows[0],
            &snapshot,
            ReadCapabilityFact::Enabled,
        )
        .unwrap();
    attach_search_analysis_policy(&mut hit, policy).unwrap();
    assert_eq!(hit["message_id"], "m10");
    assert_eq!(hit["conversation_id"], "chat");
    assert_eq!(hit["match_type"], "semantic");
    assert_eq!(hit["score"], 0.75);
    assert_eq!(hit["analysis_policy"]["allowed"], false);
    assert!(hit.get("body_sha256").is_none());
    assert!(hit.get("message_rowid").is_none());
    assert!(hit.get("body").is_none());
    drop(locators);
    drop(actual);
    snapshot.rollback().unwrap();
}
