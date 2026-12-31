use super::*;
use crate::{
    configured_auth_match::configured_service_match,
    configured_owner_principal::VerifiedConfiguredOwner,
    workspace_eligibility_candidate::{DefaultFacts, RuleFacts},
    ReadStore,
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
    let token = "fictional-backfill-candidate";
    let receipt = configured_service_match(&format!("Bearer {token}"), token)
        .unwrap()
        .unwrap();
    store.observe_configured_owner(receipt).unwrap()
}
fn conversation<'a>(kind: &'a str) -> ConversationEligibilityFacts<'a> {
    ConversationEligibilityFacts {
        owner_id: "fixture-owner",
        conversation_id: "fixture-chat",
        kind,
        exclusion: None,
        rule: None,
        default: None,
    }
}
fn message<'a>(id: &'a str, time: f64, rowid: i64) -> BackfillMessageFacts<'a> {
    BackfillMessageFacts {
        owner_id: "fixture-owner",
        source: "fixture-source",
        message_id: id,
        conversation_id: "fixture-chat",
        direction: "incoming",
        received_at: time,
        rowid,
    }
}
fn scope() -> ChatPolicyScope<'static> {
    ChatPolicyScope {
        owner_id: "fixture-owner",
        conversation_id: "fixture-chat",
    }
}
fn snapshot<'a>(
    messages: &'a [BackfillMessageFacts<'a>],
    conversations: &'a [ConversationEligibilityFacts<'a>],
    existing_events: &'a [ExistingWorkspaceEventKey<'a>],
) -> WorkspaceBackfillSnapshot<'a> {
    WorkspaceBackfillSnapshot {
        marker_present: false,
        messages,
        conversations,
        existing_events,
    }
}

#[test]
fn same_owner_order_incoming_inner_join_and_existing_key_ignore() {
    let store = fixture();
    let retained = verified(&store);
    let seen = retained.observe_earliest_bootstrap(&store).unwrap();
    let mut outgoing = message("outgoing", -2.0, 40);
    outgoing.direction = "outgoing";
    let mut orphan = message("orphan", -3.0, 50);
    orphan.conversation_id = "missing-chat";
    let messages = [
        message("second-tie", 0.0, 30),
        message("early", -1.0, 20),
        message("first-tie", -0.0, 10),
        outgoing,
        orphan,
        message("already", -4.0, 60),
    ];
    let conversations = [conversation("direct")];
    let events = [ExistingWorkspaceEventKey {
        owner_id: "fixture-owner",
        source: "fixture-source",
        message_id: "already",
    }];
    let plan =
        propose_workspace_event_backfill(&seen, &snapshot(&messages, &conversations, &events))
            .unwrap();
    assert_eq!(
        plan.candidates
            .iter()
            .map(|row| row.message_id)
            .collect::<Vec<_>>(),
        ["early", "first-tie", "second-tie"]
    );
    assert!(plan
        .candidates
        .iter()
        .all(|row| row.hypothetical_eligible == 1));
    assert_eq!(plan.missing, MISSING);
}

#[test]
fn distinct_legacy_case_exclusion_then_ignore_allow_and_default() {
    let store = fixture();
    let retained = verified(&store);
    let seen = retained.observe_earliest_bootstrap(&store).unwrap();
    let messages = [message("fixture-message", 1.0, 1)];
    let mut chat = conversation("direct");
    chat.rule = Some(RuleFacts {
        scope: scope(),
        action: "unsupported",
    });
    let chats = [chat];
    let proposal =
        propose_workspace_event_backfill(&seen, &snapshot(&messages, &chats, &[])).unwrap();
    assert_eq!(proposal.candidates[0].hypothetical_eligible, 1);
    let mut chat = conversation("group");
    chat.rule = Some(RuleFacts {
        scope: scope(),
        action: "allow",
    });
    chat.default = Some(DefaultFacts {
        owner_id: "fixture-owner",
        kind: "group",
        enabled: 0,
    });
    let chats = [chat];
    assert_eq!(
        propose_workspace_event_backfill(&seen, &snapshot(&messages, &chats, &[]))
            .unwrap()
            .candidates[0]
            .hypothetical_eligible,
        1
    );
    let mut chat = conversation("direct");
    chat.rule = Some(RuleFacts {
        scope: scope(),
        action: "allow",
    });
    chat.exclusion = Some(scope());
    let chats = [chat];
    assert_eq!(
        propose_workspace_event_backfill(&seen, &snapshot(&messages, &chats, &[]))
            .unwrap()
            .candidates[0]
            .hypothetical_eligible,
        0
    );
}

#[test]
fn marker_skip_and_foreign_scope_invalid_order_facts_refuse() {
    let store = fixture();
    let retained = verified(&store);
    let seen = retained.observe_earliest_bootstrap(&store).unwrap();
    let mut foreign = message("foreign", 1.0, 1);
    foreign.owner_id = "foreign-owner";
    let messages = [foreign];
    assert!(matches!(
        propose_workspace_event_backfill(&seen, &snapshot(&messages, &[], &[])),
        Err(BackfillCandidateError::ForeignOwner)
    ));
    let mut marker = snapshot(&messages, &[], &[]);
    marker.marker_present = true;
    let skipped = propose_workspace_event_backfill(&seen, &marker).unwrap();
    assert!(skipped.marker_skip_fact && skipped.candidates.is_empty());
    assert_eq!(skipped.missing, MISSING);
    let mut chat = conversation("direct");
    chat.default = Some(DefaultFacts {
        owner_id: "foreign-owner",
        kind: "direct",
        enabled: 1,
    });
    let chats = [chat];
    assert!(matches!(
        propose_workspace_event_backfill(&seen, &snapshot(&[], &chats, &[])),
        Err(BackfillCandidateError::ScopeMismatch)
    ));
    let duplicate = [message("a", 1.0, 1), message("b", 2.0, 1)];
    assert!(matches!(
        propose_workspace_event_backfill(&seen, &snapshot(&duplicate, &[], &[])),
        Err(BackfillCandidateError::DuplicateIdentity)
    ));
    let bad = [message("a", f64::NAN, 1)];
    assert!(matches!(
        propose_workspace_event_backfill(&seen, &snapshot(&bad, &[], &[])),
        Err(BackfillCandidateError::MalformedMetadata)
    ));
}
