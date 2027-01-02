use super::*;
use crate::{
    configured_auth_match::configured_service_match,
    configured_owner_principal::VerifiedConfiguredOwner, ReadStore,
};
use rusqlite::Connection;

fn fixture() -> ReadStore {
    let connection = Connection::open_in_memory().unwrap();
    connection
        .execute_batch(
            "CREATE TABLE users(id TEXT,username TEXT,role TEXT,created_at REAL);
        CREATE TABLE settings(key TEXT,value TEXT);
        INSERT INTO users VALUES('fixture-owner','fixture-display','owner',1);
        INSERT INTO settings VALUES('service_owner_user_id','fixture-owner');
        PRAGMA query_only=ON;",
        )
        .unwrap();
    ReadStore { connection }
}
fn verified(store: &ReadStore) -> VerifiedConfiguredOwner<'_> {
    let token = "fictional-peer-fixture";
    let receipt = configured_service_match(&format!("Bearer {token}"), token)
        .unwrap()
        .unwrap();
    store.observe_configured_owner(receipt).unwrap()
}
fn conversation<'a>(
    owner_id: &'a str,
    source: &'a str,
    peer_id: &'a str,
) -> TelegramConversationFacts<'a> {
    TelegramConversationFacts {
        owner_id,
        conversation_id: "fixture-chat",
        source,
        peer_id,
    }
}
fn message<'a>(id: &'a str, time: f64) -> TelegramMessageFacts<'a> {
    TelegramMessageFacts {
        owner_id: "fixture-owner",
        conversation_id: "fixture-chat",
        source: "telegram",
        message_id: id,
        received_at: time,
    }
}
fn proposed(decision: PeerRecoveryDecision<'_>, peer: &str) {
    let PeerRecoveryDecision::Proposed(candidate) = decision else {
        panic!("expected blocked peer proposal")
    };
    assert_eq!(candidate.owner_id, "fixture-owner");
    assert_eq!(candidate.conversation_id, "fixture-chat");
    assert_eq!(candidate.expected_peer_id, "");
    assert_eq!(candidate.proposed_peer_id, peer);
    assert!(matches!(
        candidate.blocked,
        [
            PeerRecoveryBlocker::MissingVerifiedWriterOwner,
            PeerRecoveryBlocker::MissingCompleteWriterSnapshot
        ]
    ));
}

#[test]
fn legacy_exists_and_earliest_subquery_remain_distinct() {
    let store = fixture();
    let retained = verified(&store);
    let observed = retained.observe_earliest_bootstrap(&store).unwrap();
    let conv = conversation("fixture-owner", "telegram", "");
    proposed(
        propose_legacy_telegram_peer(
            &observed,
            &conv,
            &[
                message("later:event", 2.0),
                message("условный-пир:event", 1.0),
            ],
        ),
        "условный-пир",
    );
    assert!(matches!(
        propose_legacy_telegram_peer(
            &observed,
            &conv,
            &[message("no-colon", 1.0), message("later:event", 2.0)]
        ),
        PeerRecoveryDecision::NoChange
    ));
    assert!(matches!(
        propose_legacy_telegram_peer(&observed, &conv, &[message(":event", 1.0)]),
        PeerRecoveryDecision::NoChange
    ));
    assert!(matches!(
        propose_legacy_telegram_peer(&observed, &conv, &[message("no-colon", 1.0)]),
        PeerRecoveryDecision::NoChange
    ));
}

#[test]
fn foreign_owner_chat_and_source_cannot_supply_earliest_or_colon() {
    let store = fixture();
    let retained = verified(&store);
    let observed = retained.observe_earliest_bootstrap(&store).unwrap();
    let conv = conversation("fixture-owner", "telegram", "");
    let mut foreign = message("foreign:event", 0.0);
    foreign.owner_id = "foreign-owner";
    let mut other_chat = message("other-chat:event", 0.0);
    other_chat.conversation_id = "different-chat";
    let mut other_source = message("other-source:event", 0.0);
    other_source.source = "other";
    let owned = message("own:event", 1.0);
    proposed(
        propose_legacy_telegram_peer(
            &observed,
            &conv,
            &[foreign, other_chat, other_source, owned],
        ),
        "own",
    );
    assert!(matches!(
        propose_legacy_telegram_peer(
            &observed,
            &conversation("foreign-owner", "telegram", ""),
            &[]
        ),
        PeerRecoveryDecision::OwnerMismatch
    ));
    assert!(matches!(
        propose_legacy_telegram_peer(
            &observed,
            &conversation("fixture-owner", "telegram", "existing"),
            &[]
        ),
        PeerRecoveryDecision::NoChange
    ));
    assert!(matches!(
        propose_legacy_telegram_peer(&observed, &conversation("fixture-owner", "other", ""), &[]),
        PeerRecoveryDecision::NoChange
    ));
}

#[test]
fn tied_earliest_and_malformed_metadata_never_guess() {
    let store = fixture();
    let retained = verified(&store);
    let observed = retained.observe_earliest_bootstrap(&store).unwrap();
    let conv = conversation("fixture-owner", "telegram", "");
    assert!(matches!(
        propose_legacy_telegram_peer(
            &observed,
            &conv,
            &[message("one:event", 1.0), message("two:event", 1.0)]
        ),
        PeerRecoveryDecision::AmbiguousEarliest
    ));
    proposed(
        propose_legacy_telegram_peer(
            &observed,
            &conv,
            &[
                message("late-a:event", 2.0),
                message("late-b:event", 2.0),
                message("early:event", 1.0),
            ],
        ),
        "early",
    );
    assert!(matches!(
        propose_legacy_telegram_peer(&observed, &conv, &[message("one:event", f64::NAN)]),
        PeerRecoveryDecision::MalformedMetadata
    ));
    assert!(matches!(
        propose_legacy_telegram_peer(&observed, &conv, &[message("bad\0:event", 1.0)]),
        PeerRecoveryDecision::MalformedMetadata
    ));
}
