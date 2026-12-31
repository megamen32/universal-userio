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
    let token = "fictional-eligibility-fixture";
    let receipt = configured_service_match(&format!("Bearer {token}"), token)
        .unwrap()
        .unwrap();
    store.observe_configured_owner(receipt).unwrap()
}
fn event(eligible: i64) -> WorkspaceEventFacts<'static> {
    WorkspaceEventFacts {
        owner_id: "fixture-owner",
        conversation_id: "fixture-chat",
        source: "fixture-source",
        message_id: "fictional-message",
        eligible,
    }
}
fn scope() -> ChatPolicyScope<'static> {
    ChatPolicyScope {
        owner_id: "fixture-owner",
        conversation_id: "fixture-chat",
    }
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
fn phase(eligible_added: bool, marker_present: bool) -> EligibilityPhaseFacts {
    EligibilityPhaseFacts {
        eligible_added,
        marker_present,
    }
}
fn proposed(decision: EligibilityCandidateDecision<'_>, old: i64, new: i64) {
    let EligibilityCandidateDecision::Proposed(candidate) = decision else {
        panic!("expected blocked candidate")
    };
    assert_eq!(candidate.owner_id, "fixture-owner");
    assert_eq!(candidate.conversation_id, "fixture-chat");
    assert_eq!(candidate.expected_eligible, old);
    assert_eq!(candidate.proposed_eligible, new);
    assert!(matches!(
        candidate.blocked,
        [
            EligibilityBlocker::MissingVerifiedWriterOwner,
            EligibilityBlocker::MissingCompleteWriterSnapshot,
            EligibilityBlocker::MissingPolicyEligibilityProof
        ]
    ));
}

#[test]
fn negative_then_positive_exact_order_and_marker_skip() {
    let store = fixture();
    let retained = verified(&store);
    let observed = retained.observe_earliest_bootstrap(&store).unwrap();
    let mut group = conversation("group");
    group.rule = Some(RuleFacts {
        scope: scope(),
        action: "allow",
    });
    proposed(
        propose_legacy_workspace_eligibility(
            &observed,
            phase(false, false),
            &event(1),
            Some(&group),
        ),
        1,
        0,
    );
    proposed(
        propose_legacy_workspace_eligibility(
            &observed,
            phase(true, false),
            &event(0),
            Some(&group),
        ),
        0,
        1,
    );
    assert!(matches!(
        propose_legacy_workspace_eligibility(
            &observed,
            phase(false, true),
            &event(1),
            Some(&group)
        ),
        EligibilityCandidateDecision::NoChange
    ));
    assert!(matches!(
        propose_legacy_workspace_eligibility(
            &observed,
            phase(true, false),
            &event(1),
            Some(&group)
        ),
        EligibilityCandidateDecision::MalformedMetadata
    ));
    assert!(matches!(
        propose_legacy_workspace_eligibility(&observed, phase(false, false), &event(1), None),
        EligibilityCandidateDecision::NoChange
    ));
}

#[test]
fn exclusion_rule_default_and_exact_integer_predicates() {
    let store = fixture();
    let retained = verified(&store);
    let observed = retained.observe_earliest_bootstrap(&store).unwrap();
    let mut direct = conversation("direct");
    proposed(
        propose_legacy_workspace_eligibility(
            &observed,
            phase(true, false),
            &event(0),
            Some(&direct),
        ),
        0,
        1,
    );
    direct.default = Some(DefaultFacts {
        owner_id: "fixture-owner",
        kind: "direct",
        enabled: 2,
    });
    assert!(matches!(
        propose_legacy_workspace_eligibility(
            &observed,
            phase(true, false),
            &event(0),
            Some(&direct)
        ),
        EligibilityCandidateDecision::NoChange
    ));
    direct.rule = Some(RuleFacts {
        scope: scope(),
        action: "allow",
    });
    proposed(
        propose_legacy_workspace_eligibility(
            &observed,
            phase(true, false),
            &event(0),
            Some(&direct),
        ),
        0,
        1,
    );
    direct.exclusion = Some(scope());
    assert!(matches!(
        propose_legacy_workspace_eligibility(
            &observed,
            phase(true, false),
            &event(0),
            Some(&direct)
        ),
        EligibilityCandidateDecision::NoChange
    ));
    direct.exclusion = None;
    direct.rule = Some(RuleFacts {
        scope: scope(),
        action: "ignore",
    });
    assert!(matches!(
        propose_legacy_workspace_eligibility(
            &observed,
            phase(true, false),
            &event(0),
            Some(&direct)
        ),
        EligibilityCandidateDecision::NoChange
    ));
    assert!(matches!(
        propose_legacy_workspace_eligibility(
            &observed,
            phase(false, false),
            &event(1),
            Some(&direct)
        ),
        EligibilityCandidateDecision::NoChange
    ));
}

#[test]
fn foreign_event_conversation_rule_default_or_exclusion_refuses() {
    let store = fixture();
    let retained = verified(&store);
    let observed = retained.observe_earliest_bootstrap(&store).unwrap();
    let mut foreign = event(0);
    foreign.owner_id = "foreign-owner";
    assert!(matches!(
        propose_legacy_workspace_eligibility(
            &observed,
            phase(true, false),
            &foreign,
            Some(&conversation("direct"))
        ),
        EligibilityCandidateDecision::OwnerMismatch
    ));
    let mut direct = conversation("direct");
    direct.owner_id = "foreign-owner";
    assert!(matches!(
        propose_legacy_workspace_eligibility(
            &observed,
            phase(true, false),
            &event(0),
            Some(&direct)
        ),
        EligibilityCandidateDecision::OwnerMismatch
    ));
    direct.owner_id = "fixture-owner";
    direct.rule = Some(RuleFacts {
        scope: ChatPolicyScope {
            owner_id: "foreign-owner",
            conversation_id: "fixture-chat",
        },
        action: "allow",
    });
    assert!(matches!(
        propose_legacy_workspace_eligibility(
            &observed,
            phase(true, false),
            &event(0),
            Some(&direct)
        ),
        EligibilityCandidateDecision::ScopeMismatch
    ));
    direct.rule = None;
    direct.default = Some(DefaultFacts {
        owner_id: "fixture-owner",
        kind: "group",
        enabled: 1,
    });
    assert!(matches!(
        propose_legacy_workspace_eligibility(
            &observed,
            phase(true, false),
            &event(0),
            Some(&direct)
        ),
        EligibilityCandidateDecision::ScopeMismatch
    ));
    direct.default = None;
    direct.exclusion = Some(ChatPolicyScope {
        owner_id: "fixture-owner",
        conversation_id: "other-chat",
    });
    assert!(matches!(
        propose_legacy_workspace_eligibility(
            &observed,
            phase(true, false),
            &event(0),
            Some(&direct)
        ),
        EligibilityCandidateDecision::ScopeMismatch
    ));
}
