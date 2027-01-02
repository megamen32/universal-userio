use super::*;
use crate::{
    configured_auth_match::configured_service_match,
    configured_owner_principal::VerifiedConfiguredOwner, ReadStore,
};
use rusqlite::Connection;

fn fixture() -> ReadStore {
    let connection = Connection::open_in_memory().unwrap();
    connection.execute_batch("CREATE TABLE users(id TEXT,username TEXT,role TEXT,created_at REAL);
        CREATE TABLE settings(key TEXT,value TEXT);
        INSERT INTO users VALUES('fixture-owner','fixture-display','owner',1);
        INSERT INTO settings VALUES('service_owner_user_id','fixture-owner'); PRAGMA query_only=ON;").unwrap();
    ReadStore { connection }
}
fn verified(store: &ReadStore) -> VerifiedConfiguredOwner<'_> {
    let token = "fictional-key-fixture";
    let receipt = configured_service_match(&format!("Bearer {token}"), token)
        .unwrap()
        .unwrap();
    store.observe_configured_owner(receipt).unwrap()
}
fn row<'a>(id: &'a str, key: &'a str, peer: &'a str) -> HistoricalKeyFacts<'a> {
    HistoricalKeyFacts {
        owner: "fixture-owner",
        id,
        current_key: key,
        source: "telegram",
        account_ref: "fixture-account",
        peer_id: peer,
        sender: "fixture-sender",
        current_kind: "unknown",
    }
}

#[test]
fn same_retained_owner_existing_ordered_planner_is_noncommittable() {
    let store = fixture();
    let retained = verified(&store);
    let observed = retained.observe_earliest_bootstrap(&store).unwrap();
    let rows = [
        row("move", "telegram:fixture-account:42", "100"),
        row("singleton", "legacy-singleton", "42"),
    ];
    let moved_first =
        propose_retained_historical_keys(&observed, &rows, &["move", "singleton"]).unwrap();
    assert_eq!(
        moved_first.proposals()[0].proposed_key,
        "telegram:fixture-account:100"
    );
    assert_eq!(
        moved_first.proposals()[1].proposed_key,
        "telegram:fixture-account:42"
    );
    let conflict_first =
        propose_retained_historical_keys(&observed, &rows, &["singleton", "move"]).unwrap();
    assert_eq!(
        conflict_first.proposals()[1].proposed_key,
        "legacy-singleton"
    );
    assert!(conflict_first.proposals()[1].legacy_ambiguity_observed);
    assert_eq!(
        moved_first.missing(),
        [
            HistoricalProjectionBlocker::MissingVerifiedWriterOwner,
            HistoricalProjectionBlocker::MissingCompleteWriterSnapshot,
            HistoricalProjectionBlocker::MissingObservedOrderProof
        ]
    );
}

#[test]
fn existing_duplicate_and_noncanonical_refusals_are_not_reinterpreted() {
    let store = fixture();
    let retained = verified(&store);
    let observed = retained.observe_earliest_bootstrap(&store).unwrap();
    let rows = [
        row("one", "legacy-one", "42"),
        row("two", "legacy-two", "42"),
    ];
    let duplicate = propose_retained_historical_keys(&observed, &rows, &["one", "two"]).unwrap();
    assert_eq!(duplicate.proposals()[0].proposed_key, "legacy-one");
    assert_eq!(duplicate.proposals()[1].proposed_key, "legacy-two");
    assert!(duplicate
        .proposals()
        .iter()
        .all(|p| p.legacy_ambiguity_observed));
    assert!(matches!(
        propose_retained_historical_keys(&observed, &rows, &["one"]),
        Err(HistoricalKeyProjectionError::CandidateOrderMismatch)
    ));
    for peer in ["--42", "١٢", " 42"] {
        let unsupported = [row("one", "legacy-one", peer)];
        assert!(propose_retained_historical_keys(&observed, &unsupported, &["one"]).is_err());
    }
}

#[test]
fn observed_owner_rejects_foreign_or_unrecognized_kind() {
    let store = fixture();
    let retained = verified(&store);
    let observed = retained.observe_earliest_bootstrap(&store).unwrap();
    let mut foreign = row("one", "legacy-one", "42");
    foreign.owner = "foreign-owner";
    assert!(matches!(
        propose_retained_historical_keys(&observed, &[foreign], &["one"]),
        Err(HistoricalKeyProjectionError::ForeignOwner)
    ));
    let mut invalid = row("one", "legacy-one", "42");
    invalid.current_kind = "unsupported";
    assert!(matches!(
        propose_retained_historical_keys(&observed, &[invalid], &["one"]),
        Err(HistoricalKeyProjectionError::UnsupportedKind)
    ));
}
