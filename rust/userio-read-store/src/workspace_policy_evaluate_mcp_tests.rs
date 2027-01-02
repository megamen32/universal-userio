use super::*;

fn fixture() -> ReadStore {
    let db = rusqlite::Connection::open_in_memory().unwrap();
    db.execute_batch(include_str!("../tests/fixtures/workspace_chat_policy.sql"))
        .unwrap();
    db.execute_batch("
      INSERT INTO conversations VALUES('a','fixture-chat','telegram','account','peer','Toy','direct',12),('b','fixture-chat','telegram','account','other-peer','Other','direct',99),('b','foreign-only','telegram','account','other-peer','Other','direct',99);
      INSERT INTO phone_conversation_aliases VALUES('a','old','fixture-chat');
      INSERT INTO workspace_chat_rules VALUES('b','fixture-chat','ignore','foreign'); PRAGMA query_only=ON;").unwrap();
    ReadStore { connection: db }
}
#[test]
fn actual_existing_query_trim_alias_owner_and_wrapper() {
    let store = fixture();
    let owner = AdmittedOwner::from_admission("a").unwrap();
    let direct = store
        .workspace_policy_for_conversation_id(&owner, "fixture-chat", ReadCapabilityFact::Enabled)
        .unwrap();
    let wrapped = store
        .owner_workspace_policy_evaluate_mcp(
            &owner,
            ReadCapabilityFact::Enabled,
            &json!({"conversation_id":"  old\u{1c} "}),
        )
        .unwrap();
    assert_eq!(wrapped, json!({"ok":true,"chat":direct}));
    assert_eq!(wrapped["chat"]["chat_name"], "Toy");
    assert_eq!(wrapped["chat"]["allowed"], true);
}
#[test]
fn required_missing_refusal_and_unverified_before_db() {
    let store = fixture();
    let owner = AdmittedOwner::from_admission("a").unwrap();
    for args in [
        json!({}),
        json!({"conversation_id":" "}),
        json!({"conversation_id":null}),
    ] {
        assert_eq!(
            store
                .owner_workspace_policy_evaluate_mcp(&owner, ReadCapabilityFact::Enabled, &args)
                .unwrap(),
            json!({"ok":false,"error":"field conversation_id: expected a required value"})
        );
    }
    assert_eq!(
        store
            .owner_workspace_policy_evaluate_mcp(
                &owner,
                ReadCapabilityFact::Enabled,
                &json!({"conversation_id":"foreign-only"})
            )
            .unwrap(),
        json!({"ok":false,"error":"conversation not found"})
    );
    let empty = ReadStore {
        connection: rusqlite::Connection::open_in_memory().unwrap(),
    };
    assert_eq!(
        empty
            .owner_workspace_policy_evaluate_mcp(
                &owner,
                ReadCapabilityFact::Disabled,
                &json!({"conversation_id":"fixture-chat"})
            )
            .unwrap(),
        json!({"ok":false,"error":"read_capability_disabled"})
    );
    assert!(matches!(
        empty.owner_workspace_policy_evaluate_mcp(
            &owner,
            ReadCapabilityFact::Unverified,
            &json!({"conversation_id":"fixture-chat"})
        ),
        Err(WorkspacePolicyReadError::Projection(
            WorkspaceProjectionError::ReadCapabilityUnverified
        ))
    ));
    assert!(empty
        .owner_workspace_policy_evaluate_mcp(
            &owner,
            ReadCapabilityFact::Enabled,
            &json!({"conversation_id":"fixture-chat","owner":"b"})
        )
        .is_err());
}

#[test]
fn exact_chat_setting_candidate_branch_and_negative_retirement() {
    use super::proposal::{propose, ObservedChat, Step};
    let owner = AdmittedOwner::from_admission("a").unwrap();
    let mut observed = ObservedChat {
        owner_id: "a",
        send_gate: Some(true),
        requested_id: "old",
        canonical_id: "chat",
        terminal_alias_verified: true,
        source: "toy",
        default_enabled: Some(false),
        revision: Some(3),
    };
    for (action, steps) in [
        (
            "ignore",
            vec![
                Step::UpsertRule,
                Step::UpsertExclusion,
                Step::Retire,
                Step::Bump,
            ],
        ),
        (
            "allow",
            vec![Step::UpsertRule, Step::DeleteExclusion, Step::Bump],
        ),
        (
            "inherit",
            vec![
                Step::DeleteRule,
                Step::DeleteExclusion,
                Step::Retire,
                Step::Bump,
            ],
        ),
    ] {
        let p = propose(
            &owner,
            &observed,
            &json!({"conversation_id":" old ","action":action,"reason":" fictional "}),
            1.0,
            2.0,
        )
        .unwrap();
        assert_eq!(p.steps, steps);
        assert_eq!(
            (
                p.owner_id.as_str(),
                p.canonical_id.as_str(),
                p.source.as_str(),
                p.reason.as_str()
            ),
            ("a", "chat", "toy", "fictional")
        );
        assert_eq!((p.prior_revision, p.next_revision), (3, 4));
    }
    observed.default_enabled = Some(true);
    let p = propose(
        &owner,
        &observed,
        &json!({"conversation_id":"old","action":"inherit"}),
        1.0,
        2.0,
    )
    .unwrap();
    assert_eq!(
        p.steps,
        [Step::DeleteRule, Step::DeleteExclusion, Step::Bump]
    );
}

#[test]
fn chat_setting_candidate_refuses_missing_foreign_alias_gate_and_arguments() {
    use super::proposal::{propose, ObservedChat, ProposalError};
    let owner = AdmittedOwner::from_admission("a").unwrap();
    let p = json!({"conversation_id":"old","action":"inherit"});
    let mut o = ObservedChat {
        owner_id: "b",
        send_gate: Some(true),
        requested_id: "old",
        canonical_id: "chat",
        terminal_alias_verified: true,
        source: "toy",
        default_enabled: Some(false),
        revision: Some(3),
    };
    assert_eq!(
        propose(&owner, &o, &p, 1.0, 2.0).unwrap_err(),
        ProposalError::ForeignObservation
    );
    o.owner_id = "a";
    o.send_gate = Some(false);
    assert_eq!(
        propose(&owner, &o, &p, 1.0, 2.0).unwrap_err(),
        ProposalError::SendDisabled
    );
    o.send_gate = None;
    assert_eq!(
        propose(&owner, &o, &p, 1.0, 2.0).unwrap_err(),
        ProposalError::SendUnverified
    );
    o.send_gate = Some(true);
    o.terminal_alias_verified = false;
    assert_eq!(
        propose(&owner, &o, &p, 1.0, 2.0).unwrap_err(),
        ProposalError::InvalidObservation
    );
    o.terminal_alias_verified = true;
    o.default_enabled = None;
    assert_eq!(
        propose(&owner, &o, &p, 1.0, 2.0).unwrap_err(),
        ProposalError::InvalidObservation
    );
    o.default_enabled = Some(false);
    o.requested_id = "elsewhere";
    assert_eq!(
        propose(&owner, &o, &p, 1.0, 2.0).unwrap_err(),
        ProposalError::InvalidObservation
    );
    o.requested_id = "old";
    for (patch, error) in [
        (json!({"action":"ignore"}), ProposalError::Conversation),
        (
            json!({"conversation_id":"old","action":"wrong"}),
            ProposalError::Action,
        ),
        (
            json!({"conversation_id":"old","action":"ignore","reason":"x".repeat(501)}),
            ProposalError::Reason,
        ),
    ] {
        assert_eq!(propose(&owner, &o, &patch, 1.0, 2.0).unwrap_err(), error);
    }
}
