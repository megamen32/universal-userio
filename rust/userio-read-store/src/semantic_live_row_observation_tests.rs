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
