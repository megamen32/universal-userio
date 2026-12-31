use super::*;

fn fixture() -> ReadStore {
    let db = rusqlite::Connection::open_in_memory().unwrap();
    db.execute_batch("CREATE TABLE workspace_triage_settings(user_id TEXT PRIMARY KEY,enabled INTEGER,threshold REAL,min_confidence REAL,revision INTEGER,updated_at REAL);
      INSERT INTO workspace_triage_settings VALUES('a',0,0.2,0.9,7,11.25),('b',1,1.0,0.0,99,88.5); PRAGMA query_only=ON;").unwrap();
    ReadStore { connection: db }
}
#[test]
fn exact_defaults_owner_thresholds_revision_and_timestamp() {
    let store = fixture();
    for (owner, expected) in [
        (
            "missing",
            json!({"enabled":true,"threshold":0.75,"min_confidence":0.65,"revision":1,"policy_version":"workspace-triage-v1:r1"}),
        ),
        (
            "a",
            json!({"enabled":false,"threshold":0.2,"min_confidence":0.9,"revision":7,"updated_at":11.25,"policy_version":"workspace-triage-v1:r7"}),
        ),
        (
            "b",
            json!({"enabled":true,"threshold":1.0,"min_confidence":0.0,"revision":99,"updated_at":88.5,"policy_version":"workspace-triage-v1:r99"}),
        ),
    ] {
        let owner = AdmittedOwner::from_admission(owner).unwrap();
        assert_eq!(
            store
                .owner_workspace_triage_settings(&owner, ReadCapabilityFact::Enabled)
                .unwrap(),
            expected
        );
    }
}
#[test]
fn denied_before_schema_and_malformed_owner_only_refused() {
    let owner = AdmittedOwner::from_admission("a").unwrap();
    let empty = ReadStore {
        connection: rusqlite::Connection::open_in_memory().unwrap(),
    };
    assert!(matches!(
        empty.owner_workspace_triage_settings(&owner, ReadCapabilityFact::Disabled),
        Err(WorkspacePolicyReadError::Projection(
            crate::workspace_chat_policy::WorkspaceProjectionError::ReadCapabilityDisabled
        ))
    ));
    assert!(matches!(
        empty.owner_workspace_triage_settings(&owner, ReadCapabilityFact::Unverified),
        Err(WorkspacePolicyReadError::Projection(
            crate::workspace_chat_policy::WorkspaceProjectionError::ReadCapabilityUnverified
        ))
    ));
    let store = fixture();
    for sql in [
        "UPDATE workspace_triage_settings SET threshold=1.1 WHERE user_id='a'",
        "UPDATE workspace_triage_settings SET threshold=0.2,min_confidence=-0.1 WHERE user_id='a'",
        "UPDATE workspace_triage_settings SET min_confidence=0.9,revision=0 WHERE user_id='a'",
        "UPDATE workspace_triage_settings SET revision=7,updated_at=1e999 WHERE user_id='a'",
    ] {
        store
            .connection
            .execute_batch("PRAGMA query_only=OFF;")
            .unwrap();
        store.connection.execute(sql, []).unwrap();
        store
            .connection
            .execute_batch("PRAGMA query_only=ON;")
            .unwrap();
        assert!(store
            .owner_workspace_triage_settings(&owner, ReadCapabilityFact::Enabled)
            .is_err());
        let other = AdmittedOwner::from_admission("b").unwrap();
        assert_eq!(
            store
                .owner_workspace_triage_settings(&other, ReadCapabilityFact::Enabled)
                .unwrap()["revision"],
            99
        );
    }
}

#[test]
fn legacy_setting_proposal_preserves_missing_and_existing_revision() {
    use super::proposal::{propose, ObservedTriage};
    let owner = AdmittedOwner::from_admission("a").unwrap();
    let default = ObservedTriage {
        owner_id: "a",
        send_gate: Some(true),
        current: None,
    };
    let p = propose(&owner, &default, &json!({"threshold":0.5}), 123.5).unwrap();
    assert_eq!(p.owner_id, "a");
    assert_eq!(p.prior_revision, None);
    assert_eq!(
        (
            p.enabled,
            p.threshold,
            p.min_confidence,
            p.revision,
            p.updated_at
        ),
        (true, 0.5, 0.65, 2, 123.5)
    );
    let current = json!({"enabled":false,"threshold":0.2,"min_confidence":0.9,"revision":7,"updated_at":11.25,"policy_version":"workspace-triage-v1:r7"});
    let observed = ObservedTriage {
        owner_id: "a",
        send_gate: Some(true),
        current: Some(&current),
    };
    let p = propose(&owner, &observed, &json!({"enabled":false}), 123.5).unwrap();
    assert_eq!(p.owner_id, "a");
    assert_eq!(p.prior_revision, Some(7));
    assert_eq!(
        (
            p.enabled,
            p.threshold,
            p.min_confidence,
            p.revision,
            p.updated_at
        ),
        (false, 0.2, 0.9, 8, 123.5)
    );
}

#[test]
fn legacy_setting_proposal_refuses_missing_foreign_disabled_and_invalid() {
    use super::proposal::{propose, ObservedTriage, ProposalError};
    let owner = AdmittedOwner::from_admission("a").unwrap();
    let good = json!({"enabled":false,"threshold":0.2,"min_confidence":0.9,"revision":7,"updated_at":11.25,"policy_version":"workspace-triage-v1:r7"});
    for (who, gate, err) in [
        ("b", Some(true), ProposalError::ForeignObservation),
        ("a", Some(false), ProposalError::SendDisabled),
        ("a", None, ProposalError::SendUnverified),
    ] {
        let o = ObservedTriage {
            owner_id: who,
            send_gate: gate,
            current: Some(&good),
        };
        assert_eq!(
            propose(&owner, &o, &json!({"threshold":0.5}), 123.5).unwrap_err(),
            err
        );
    }
    let o = ObservedTriage {
        owner_id: "a",
        send_gate: Some(true),
        current: Some(&good),
    };
    for (patch, err) in [
        (json!({}), ProposalError::NoSettings),
        (json!({"enabled":1}), ProposalError::Enabled),
        (json!({"threshold":true}), ProposalError::Threshold),
        (json!({"min_confidence":-0.1}), ProposalError::MinConfidence),
    ] {
        assert_eq!(propose(&owner, &o, &patch, 123.5).unwrap_err(), err);
    }
    assert_eq!(
        propose(&owner, &o, &json!({"enabled":null}), 123.5).unwrap_err(),
        ProposalError::NoSettings
    );
    assert_eq!(
        propose(&owner, &o, &json!({"enabled":true}), f64::INFINITY).unwrap_err(),
        ProposalError::InvalidTime
    );
    let bad = json!({"enabled":true,"threshold":1.1,"min_confidence":0.6,"revision":7,"updated_at":11.25,"policy_version":"workspace-triage-v1:r7"});
    let o = ObservedTriage {
        owner_id: "a",
        send_gate: Some(true),
        current: Some(&bad),
    };
    assert_eq!(
        propose(&owner, &o, &json!({"threshold":0.5}), 123.5).unwrap_err(),
        ProposalError::InvalidCurrent
    );
}

#[test]
fn feedback_candidate_exact_completed_label_and_pending_readback() {
    use super::feedback::{propose, ObservedFeedback, PendingContinuation};
    let owner = AdmittedOwner::from_admission("a").unwrap();
    let o = ObservedFeedback {
        owner_id: "a",
        send_gate: Some(true),
        event_seq: 1,
        request_id: "req",
        status: Some("completed"),
        actor: Some("mcp:fictional"),
    };
    for (label, continuation) in [
        ("important", PendingContinuation::FeedbackReadback),
        ("important", PendingContinuation::FeedbackReadback),
        ("not_important", PendingContinuation::FeedbackReadback),
        (
            "ignore_chat",
            PendingContinuation::FeedbackThenEventAndChatRule,
        ),
    ] {
        let p = propose(
            &owner,
            &o,
            &json!({"event_seq":1,"request_id":" req ","label":label}),
            123.5,
            124.5,
        )
        .unwrap();
        assert_eq!(
            (
                p.owner_id.as_str(),
                p.event_seq,
                p.request_id.as_str(),
                p.label.as_str(),
                p.actor.as_str()
            ),
            ("a", 1, "req", label, "mcp:fictional")
        );
        assert_eq!((p.feedback_at, p.updated_at), (123.5, 124.5));
        assert_eq!(p.pending, continuation);
    }
}

#[test]
fn feedback_candidate_denies_missing_foreign_gate_request_status_and_actor() {
    use super::feedback::{propose, ObservedFeedback, ProposalError};
    let owner = AdmittedOwner::from_admission("a").unwrap();
    let mut o = ObservedFeedback {
        owner_id: "b",
        send_gate: Some(true),
        event_seq: 1,
        request_id: "req",
        status: Some("completed"),
        actor: Some("mcp:fictional"),
    };
    let args = json!({"event_seq":1,"request_id":"req","label":"important"});
    assert_eq!(
        propose(&owner, &o, &args, 1.0, 2.0).unwrap_err(),
        ProposalError::ForeignObservation
    );
    o.owner_id = "a";
    o.send_gate = Some(false);
    assert_eq!(
        propose(&owner, &o, &args, 1.0, 2.0).unwrap_err(),
        ProposalError::SendDisabled
    );
    o.send_gate = None;
    assert_eq!(
        propose(&owner, &o, &args, 1.0, 2.0).unwrap_err(),
        ProposalError::SendUnverified
    );
    o.send_gate = Some(true);
    o.status = Some("review");
    assert_eq!(
        propose(&owner, &o, &args, 1.0, 2.0).unwrap_err(),
        ProposalError::CompletedNotFound
    );
    o.status = None;
    assert_eq!(
        propose(&owner, &o, &args, 1.0, 2.0).unwrap_err(),
        ProposalError::CompletedNotFound
    );
    o.status = Some("completed");
    o.request_id = "wrong";
    assert_eq!(
        propose(&owner, &o, &args, 1.0, 2.0).unwrap_err(),
        ProposalError::CompletedNotFound
    );
    o.request_id = "req";
    o.actor = None;
    assert_eq!(
        propose(&owner, &o, &args, 1.0, 2.0).unwrap_err(),
        ProposalError::ActorUnverified
    );
    o.actor = Some("unverified");
    assert_eq!(
        propose(&owner, &o, &args, 1.0, 2.0).unwrap_err(),
        ProposalError::ActorUnverified
    );
    o.actor = Some("mcp:fictional");
    for (patch, error) in [
        (
            json!({"event_seq":true,"request_id":"req","label":"important"}),
            ProposalError::Event,
        ),
        (
            json!({"event_seq":1,"request_id":"bad space","label":"important"}),
            ProposalError::Request,
        ),
        (
            json!({"event_seq":1,"request_id":"req","label":"unknown"}),
            ProposalError::Label,
        ),
    ] {
        assert_eq!(propose(&owner, &o, &patch, 1.0, 2.0).unwrap_err(), error);
    }
}

#[test]
fn same_snapshot_required_and_case_sensitive_owner_no_fallback() {
    let store = fixture();
    let foreign = fixture();
    let owner = AdmittedOwner::from_admission("a").unwrap();
    let other_snapshot = foreign.connection.unchecked_transaction().unwrap();
    assert!(matches!(
        store.owner_workspace_triage_settings_in_snapshot(
            &owner,
            ReadCapabilityFact::Enabled,
            &other_snapshot,
        ),
        Err(WorkspacePolicyReadError::InvalidStoredFacts)
    ));
    other_snapshot.rollback().unwrap();
    let case = ReadStore {
        connection: rusqlite::Connection::open_in_memory().unwrap(),
    };
    case.connection.execute_batch("CREATE TABLE workspace_triage_settings(user_id TEXT COLLATE NOCASE,enabled INTEGER,threshold REAL,min_confidence REAL,revision INTEGER,updated_at REAL);
        INSERT INTO workspace_triage_settings VALUES('A',1,0.9,0.9,9,10),('a',0,0.1,0.1,7,10);").unwrap();
    let snapshot = case.connection.unchecked_transaction().unwrap();
    assert_eq!(
        case.owner_workspace_triage_settings_in_snapshot(
            &owner,
            ReadCapabilityFact::Enabled,
            &snapshot
        )
        .unwrap()["revision"],
        7
    );
    snapshot.rollback().unwrap();
    case.connection
        .execute_batch("INSERT INTO workspace_triage_settings VALUES('a',1,0.9,0.9,99,10);")
        .unwrap();
    assert!(matches!(
        case.owner_workspace_triage_settings(&owner, ReadCapabilityFact::Enabled),
        Err(WorkspacePolicyReadError::InvalidStoredFacts)
    ));
}
