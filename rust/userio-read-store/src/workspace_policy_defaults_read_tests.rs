use super::*;

fn fixture() -> ReadStore {
    let db = rusqlite::Connection::open_in_memory().unwrap();
    db.execute_batch("CREATE TABLE workspace_policy_defaults(user_id TEXT,conversation_kind TEXT,enabled INTEGER,PRIMARY KEY(user_id,conversation_kind));
      CREATE TABLE user_preferences(user_id TEXT,key TEXT,value TEXT,PRIMARY KEY(user_id,key));
      INSERT INTO workspace_policy_defaults VALUES('a','direct',0),('a','group',1),('b','direct',1),('b','channel',1);
      INSERT INTO user_preferences VALUES('a','workspace_policy_revision','7'),('b','workspace_policy_revision','99'); PRAGMA query_only=ON;").unwrap();
    ReadStore { connection: db }
}
#[test]
fn exact_defaults_override_owner_revision_and_known_absent() {
    let store = fixture();
    for (owner, expected) in [
        (
            "a",
            json!({"defaults":{"direct":false,"group":true,"channel":false,"unknown":false,"telegram_bot":false},"revision":7}),
        ),
        (
            "b",
            json!({"defaults":{"direct":true,"group":false,"channel":true,"unknown":false,"telegram_bot":false},"revision":99}),
        ),
        (
            "missing",
            json!({"defaults":{"direct":true,"group":false,"channel":false,"unknown":false,"telegram_bot":false},"revision":0}),
        ),
    ] {
        let owner = AdmittedOwner::from_admission(owner).unwrap();
        assert_eq!(
            store
                .owner_workspace_policy_defaults(&owner, ReadCapabilityFact::Enabled)
                .unwrap(),
            expected
        );
    }
}
#[test]
fn read_disabled_or_unverified_refuses_before_schema_and_corruption_does_not_leak() {
    let owner = AdmittedOwner::from_admission("a").unwrap();
    let empty = ReadStore {
        connection: rusqlite::Connection::open_in_memory().unwrap(),
    };
    assert!(matches!(
        empty.owner_workspace_policy_defaults(&owner, ReadCapabilityFact::Disabled),
        Err(WorkspacePolicyReadError::Projection(
            crate::workspace_chat_policy::WorkspaceProjectionError::ReadCapabilityDisabled
        ))
    ));
    assert!(matches!(
        empty.owner_workspace_policy_defaults(&owner, ReadCapabilityFact::Unverified),
        Err(WorkspacePolicyReadError::Projection(
            crate::workspace_chat_policy::WorkspaceProjectionError::ReadCapabilityUnverified
        ))
    ));
    let store = fixture();
    store.connection.execute_batch("PRAGMA query_only=OFF; INSERT INTO workspace_policy_defaults VALUES('a','unexpected',1); PRAGMA query_only=ON;").unwrap();
    assert!(matches!(
        store.owner_workspace_policy_defaults(&owner, ReadCapabilityFact::Enabled),
        Err(WorkspacePolicyReadError::InvalidStoredFacts)
    ));
    let other = AdmittedOwner::from_admission("b").unwrap();
    assert_eq!(
        store
            .owner_workspace_policy_defaults(&other, ReadCapabilityFact::Enabled)
            .unwrap()["revision"],
        99
    );
    store.connection.execute_batch("PRAGMA query_only=OFF; DELETE FROM workspace_policy_defaults WHERE user_id='a' AND conversation_kind='unexpected'; UPDATE user_preferences SET value='invalid' WHERE user_id='a'; PRAGMA query_only=ON;").unwrap();
    assert!(matches!(
        store.owner_workspace_policy_defaults(&owner, ReadCapabilityFact::Enabled),
        Err(WorkspacePolicyReadError::InvalidStoredFacts)
    ));
}

#[test]
fn default_setting_proposal_order_gate_and_revision() {
    use super::proposal::{propose, ObservedDefault, RequestedStep};
    let owner = AdmittedOwner::from_admission("a").unwrap();
    let observed = ObservedDefault {
        owner_id: "a",
        send_gate: Some(true),
        revision: Some(0),
    };
    let p = propose(
        &owner,
        &observed,
        &json!({"conversation_kind":" group ","enabled":false}),
        12.0,
        13.0,
    )
    .unwrap();
    assert_eq!(p.owner_id, "a");
    assert_eq!(p.conversation_kind, "group");
    assert!(!p.enabled);
    assert_eq!(p.next_revision, 1);
    assert_eq!(
        p.steps,
        [
            RequestedStep::Upsert,
            RequestedStep::RetireDenied,
            RequestedStep::BumpRevision
        ]
    );
    let p = propose(
        &owner,
        &observed,
        &json!({"conversation_kind":"telegram_bot","enabled":false}),
        12.0,
        13.0,
    )
    .unwrap();
    assert_eq!(
        p.steps,
        [
            RequestedStep::Upsert,
            RequestedStep::RetireDenied,
            RequestedStep::RetireBot,
            RequestedStep::BumpRevision
        ]
    );
    let p = propose(
        &owner,
        &observed,
        &json!({"conversation_kind":"telegram_bot","enabled":true}),
        12.0,
        13.0,
    )
    .unwrap();
    assert_eq!(
        p.steps,
        [
            RequestedStep::Upsert,
            RequestedStep::RetireDenied,
            RequestedStep::BumpRevision
        ]
    );
    assert_eq!((p.updated_at, p.revision_updated_at), (12.0, 13.0));
}

#[test]
fn default_setting_proposal_refusals() {
    use super::proposal::{propose, ObservedDefault, ProposalError};
    let owner = AdmittedOwner::from_admission("a").unwrap();
    let patch = json!({"conversation_kind":"direct","enabled":true});
    for (who, gate, rev, error) in [
        ("b", Some(true), Some(1), ProposalError::ForeignObservation),
        ("a", Some(false), Some(1), ProposalError::SendDisabled),
        ("a", None, Some(1), ProposalError::SendUnverified),
        ("a", Some(true), None, ProposalError::InvalidRevision),
        ("a", Some(true), Some(-1), ProposalError::InvalidRevision),
        (
            "a",
            Some(true),
            Some(i64::MAX),
            ProposalError::InvalidRevision,
        ),
    ] {
        let o = ObservedDefault {
            owner_id: who,
            send_gate: gate,
            revision: rev,
        };
        assert_eq!(propose(&owner, &o, &patch, 12.0, 13.0).unwrap_err(), error);
    }
    let o = ObservedDefault {
        owner_id: "a",
        send_gate: Some(true),
        revision: Some(2),
    };
    for (p, error) in [
        (json!({"enabled":true}), ProposalError::KindRequired),
        (
            json!({"conversation_kind":"bad","enabled":true}),
            ProposalError::KindUnsupported,
        ),
        (
            json!({"conversation_kind":"group","enabled":1}),
            ProposalError::Enabled,
        ),
    ] {
        assert_eq!(propose(&owner, &o, &p, 12.0, 13.0).unwrap_err(), error);
    }
    assert_eq!(
        propose(&owner, &o, &patch, f64::INFINITY, 13.0).unwrap_err(),
        ProposalError::InvalidTime
    );
}
