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
    let token = "fictional-policy-compose";
    let receipt = configured_service_match(&format!("Bearer {token}"), token)
        .unwrap()
        .unwrap();
    store.observe_configured_owner(receipt).unwrap()
}
fn chat<'a>(id: &'a str, key: &'a str, peer: &'a str) -> WorkspacePolicyChatFacts<'a> {
    WorkspacePolicyChatFacts {
        owner_id: "fixture-owner",
        conversation_id: id,
        current_key: key,
        source: "telegram",
        account_ref: "fixture-account",
        peer_id: peer,
        sender: "fixture-sender",
        kind: "unknown",
    }
}
fn event<'a>(id: &'a str, message_id: &'a str) -> WorkspaceEventFacts<'a> {
    WorkspaceEventFacts {
        owner_id: "fixture-owner",
        conversation_id: id,
        source: "telegram",
        message_id,
        eligible: 0,
    }
}
fn snapshot<'a>(
    rows: &'a [WorkspacePolicyChatFacts<'a>],
    messages: &'a [TelegramMessageFacts<'a>],
    events: &'a [WorkspaceEventFacts<'a>],
    order: &'a [&'a str],
) -> WorkspacePolicyProposalSnapshot<'a> {
    WorkspacePolicyProposalSnapshot {
        phase: EligibilityPhaseFacts {
            marker_present: false,
            eligible_added: true,
        },
        conversations: rows,
        messages,
        events,
        exclusions: &[],
        rules: &[],
        defaults: &[],
        observed_telegram_order: order,
    }
}

#[test]
fn legacy_peer_kind_key_ambiguity_then_eligibility_is_one_blocked_proposal() {
    let store = fixture();
    let retained = verified(&store);
    let observed = retained.observe_earliest_bootstrap(&store).unwrap();
    let rows = [
        chat("one", "legacy-one", ""),
        chat("two", "legacy-two", "42"),
        chat("three", "legacy-three", "42"),
    ];
    let messages = [TelegramMessageFacts {
        owner_id: "fixture-owner",
        conversation_id: "one",
        source: "telegram",
        message_id: "41:fixture",
        received_at: 1.0,
    }];
    let events = [
        event("one", "fixture-one"),
        event("two", "fixture-two"),
        event("three", "fixture-three"),
    ];
    let plan = compose_workspace_policy_proposals(
        &observed,
        &snapshot(&rows, &messages, &events, &["one", "two", "three"]),
    )
    .unwrap();
    assert!(!plan.marker_skip_fact);
    assert_eq!(plan.chats[0].proposed_peer, "41");
    assert_eq!(plan.chats[0].proposed_kind, "direct");
    assert_eq!(plan.chats[0].proposed_key, "telegram:fixture-account:41");
    for chat in &plan.chats[1..] {
        assert!(chat.legacy_ambiguity_observed);
        assert_eq!(chat.proposed_kind, "unknown");
        assert_eq!(chat.proposed_key, chat.original_key);
    }
    assert_eq!(plan.events.len(), 1);
    assert_eq!(plan.events[0].conversation_id, "one");
    assert_eq!(plan.events[0].proposed_eligible, 1);
    assert_eq!(plan.missing, MISSING);
}

#[test]
fn marker_fact_skips_every_row_proposal_and_does_not_confirm_marker_state() {
    let store = fixture();
    let retained = verified(&store);
    let observed = retained.observe_earliest_bootstrap(&store).unwrap();
    let rows = [chat("one", "legacy-one", "")];
    let mut input = snapshot(&rows, &[], &[], &[]);
    input.phase.marker_present = true;
    let plan = compose_workspace_policy_proposals(&observed, &input).unwrap();
    assert!(plan.marker_skip_fact);
    assert!(plan.chats.is_empty() && plan.events.is_empty());
    assert_eq!(plan.missing, MISSING);
}

#[test]
fn foreign_scope_duplicate_order_or_unsupported_shape_refuses_whole_proposal() {
    let store = fixture();
    let retained = verified(&store);
    let observed = retained.observe_earliest_bootstrap(&store).unwrap();
    let mut foreign = chat("one", "legacy-one", "42");
    foreign.owner_id = "foreign-owner";
    assert!(matches!(
        compose_workspace_policy_proposals(&observed, &snapshot(&[foreign], &[], &[], &["one"])),
        Err(PolicyCompositionError::ForeignOwner)
    ));
    let rows = [
        chat("one", "legacy-one", "42"),
        chat("one", "legacy-two", "42"),
    ];
    assert!(matches!(
        compose_workspace_policy_proposals(&observed, &snapshot(&rows, &[], &[], &["one"])),
        Err(PolicyCompositionError::DuplicateIdentity)
    ));
    let unsupported = [chat("one", "legacy-one", "--42")];
    assert!(matches!(
        compose_workspace_policy_proposals(&observed, &snapshot(&unsupported, &[], &[], &["one"])),
        Err(PolicyCompositionError::KeyProposalRefused(_))
    ));
    let rows = [chat("one", "legacy-one", "42")];
    assert!(matches!(
        compose_workspace_policy_proposals(&observed, &snapshot(&rows, &[], &[], &[])),
        Err(PolicyCompositionError::KeyProposalRefused(_))
    ));
}
