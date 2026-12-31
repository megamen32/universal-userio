use super::*;
use rusqlite::Connection;
fn fixture() -> ReadStore {
    let db = Connection::open_in_memory().unwrap();
    db.execute_batch(include_str!(
        "../tests/fixtures/workspace_exclusions_read.sql"
    ))
    .unwrap();
    db.execute_batch("PRAGMA query_only=ON").unwrap();
    ReadStore { connection: db }
}
#[test]
fn same_owner_order_orphan_and_foreign_chat_refusal() {
    let store = fixture();
    let owner = AdmittedOwner::from_admission("fixture-owner").unwrap();
    let result = store
        .workspace_exclusions_list(&owner, ReadCapabilityFact::Enabled)
        .unwrap();
    assert_eq!(
        result,
        json!({"ok":true,"exclusions":[
          {"conversation_id":"orphan","source":"sms","chat_name":null,"reason":"toy orphan","created_at":2.5,"updated_at":9.0},
          {"conversation_id":"c1","source":"sms","chat_name":"Toy chat one","reason":"","created_at":1.5,"updated_at":8.0},
          {"conversation_id":"c2","source":"telegram","chat_name":"Toy chat two","reason":"toy reason","created_at":1.25,"updated_at":8.0}
        ]})
    );
    let absent = AdmittedOwner::from_admission("absent").unwrap();
    assert_eq!(
        store
            .workspace_exclusions_list(&absent, ReadCapabilityFact::Enabled)
            .unwrap(),
        json!({"ok":true,"exclusions":[]})
    );
}
#[test]
fn unavailable_or_disabled_read_refuses_before_catalogue() {
    let db = Connection::open_in_memory().unwrap();
    let store = ReadStore { connection: db };
    let owner = AdmittedOwner::from_admission("fixture-owner").unwrap();
    for read in [ReadCapabilityFact::Disabled, ReadCapabilityFact::Unverified] {
        assert!(matches!(
            store.workspace_exclusions_list(&owner, read),
            Err(WorkspacePolicyReadError::Projection(_))
        ));
    }
    assert!(matches!(
        store.workspace_exclusions_list(&owner, ReadCapabilityFact::Enabled),
        Err(WorkspacePolicyReadError::Storage(_))
    ));
}

#[test]
fn exclusion_add_remove_plans_preserve_conditional_revision_and_readback() {
    use super::proposal::{propose, ObservedExclusion, Operation, Step};
    let owner = AdmittedOwner::from_admission("a").unwrap();
    let mut o = ObservedExclusion {
        owner_id: "a",
        send_gate: Some(true),
        requested_id: "old",
        resolved_id: "chat",
        terminal_alias_verified: true,
        source: Some("toy"),
        exclusion_present: Some(true),
        revision: Some(3),
    };
    let p = propose(
        &owner,
        &o,
        Operation::Add,
        &json!({"conversation_id":" old ","reason":" fictional "}),
        1.0,
        2.0,
    )
    .unwrap();
    assert_eq!(
        p.steps,
        [
            Step::RefreshExclusion,
            Step::IgnoreRule,
            Step::Retire,
            Step::Bump,
            Step::ConfirmPresent
        ]
    );
    assert_eq!(
        (
            p.owner_id.as_str(),
            p.resolved_id.as_str(),
            p.source.as_deref(),
            p.reason.as_str()
        ),
        ("a", "chat", Some("toy"), "fictional")
    );
    assert_eq!(p.next_revision, Some(4));
    let p = propose(
        &owner,
        &o,
        Operation::Remove,
        &json!({"conversation_id":"old"}),
        1.0,
        2.0,
    )
    .unwrap();
    assert_eq!(
        p.steps,
        [
            Step::DeleteExclusion,
            Step::DeleteIgnoreRule,
            Step::Bump,
            Step::ConfirmAbsent
        ]
    );
    assert_eq!(p.expected_removal, Some(true));
    o.exclusion_present = Some(false);
    o.source = None;
    o.terminal_alias_verified = false;
    let p = propose(
        &owner,
        &o,
        Operation::Remove,
        &json!({"conversation_id":"old"}),
        1.0,
        2.0,
    )
    .unwrap();
    assert_eq!(
        p.steps,
        [
            Step::DeleteExclusion,
            Step::DeleteIgnoreRule,
            Step::ConfirmAbsent
        ]
    );
    assert_eq!(p.next_revision, Some(3));
    assert_eq!(p.expected_removal, Some(false));
}

#[test]
fn exclusion_candidates_refuse_foreign_unknown_gate_and_unobserved_rows() {
    use super::proposal::{propose, ObservedExclusion, Operation, ProposalError};
    let owner = AdmittedOwner::from_admission("a").unwrap();
    let mut o = ObservedExclusion {
        owner_id: "b",
        send_gate: Some(true),
        requested_id: "old",
        resolved_id: "chat",
        terminal_alias_verified: true,
        source: Some("toy"),
        exclusion_present: Some(true),
        revision: Some(3),
    };
    let args = json!({"conversation_id":"old"});
    for (who, gate, error) in [
        ("b", Some(true), ProposalError::ForeignObservation),
        ("a", Some(false), ProposalError::SendDisabled),
        ("a", None, ProposalError::SendUnverified),
    ] {
        o.owner_id = who;
        o.send_gate = gate;
        assert_eq!(
            propose(&owner, &o, Operation::Add, &args, 1.0, 2.0).unwrap_err(),
            error
        );
    }
    o.send_gate = Some(true);
    o.source = None;
    assert_eq!(
        propose(&owner, &o, Operation::Add, &args, 1.0, 2.0).unwrap_err(),
        ProposalError::MissingConversation
    );
    o.source = Some("toy");
    o.terminal_alias_verified = false;
    assert_eq!(
        propose(&owner, &o, Operation::Add, &args, 1.0, 2.0).unwrap_err(),
        ProposalError::InvalidObservation
    );
    o.terminal_alias_verified = true;
    o.exclusion_present = None;
    assert_eq!(
        propose(&owner, &o, Operation::Remove, &args, 1.0, 2.0).unwrap_err(),
        ProposalError::InvalidObservation
    );
    assert_eq!(
        propose(
            &owner,
            &o,
            Operation::Add,
            &json!({"conversation_id":"old","reason":1}),
            1.0,
            2.0
        )
        .unwrap_err(),
        ProposalError::Reason
    );
}
