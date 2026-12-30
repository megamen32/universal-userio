//! Test new pure plan without adding a public module/command to current runtime.
use delivery_state::{DraftStatus, Lease};
use serde_json::{json, Value};
use userio_core::delivery_state;

#[path = "../src/guarded_delivery_resolution.rs"]
mod guarded_delivery_resolution;
use guarded_delivery_resolution::*;

fn scope() -> AttemptScope<'static> {
    AttemptScope {
        owner: "owner-a",
        account: "fixture-account",
        draft: "draft",
        conversation: "chat",
    }
}

#[test]
fn guarded_plans_match_actual_python_store_sql_synthetic_fixture() {
    let fixtures: Value =
        serde_json::from_str(include_str!("fixtures/guarded_delivery_resolution_v1.json")).unwrap();
    let cases = fixtures.as_array().unwrap();
    assert_eq!(cases.len(), 21);
    for case in cases {
        let status = DraftStatus::from_stored(case["status"].as_str().unwrap());
        let generation = case["generation"].as_i64().unwrap();
        let lease = case["lease_worker"].as_str().map(|worker_id| Lease {
            worker_id,
            lease_until: case["lease_until"].as_f64().unwrap(),
        });
        let row = LockedAttempt {
            scope: scope(),
            status: &status,
            generation,
            body: "fixture body",
            scheduled: case["scheduled"].as_bool().unwrap(),
            lease,
        };
        let outcome = if case["outcome"] == "delivered" {
            ReviewedOutcome::Delivered {
                receipt: "fixture-receipt",
                expected_text: case["expected_text"].as_str(),
                expected_conversation: case["expected_conversation"].as_str(),
                competing_different_pending: case["competing"].as_bool().unwrap(),
            }
        } else {
            ReviewedOutcome::NotSubmitted {
                reason: "proof-none",
            }
        };
        let guard = Guard {
            admitted: scope(),
            expected_generation: case["expected_generation"].as_i64().unwrap(),
            expected_lease_owner: case["expected_lease_owner"].as_str(),
            now: 100.,
            outcome,
        };
        let plan = plan_resolution(&row, &guard).unwrap();
        // Pure expected row projection, not an actual or durable CAS receipt.
        let actual = match plan {
            Plan::NoWrite(_) => {
                json!({"applied":false,"status":status.as_str(),"outbox_receipt":"prior",
                "delivery_attempt_generation":generation,"approved_at":null,"sending_at":90.,
                "delivery_state":"claimed","delivery_next_check_at":105.,"delivery_reason":"prior"})
            }
            Plan::Approve {
                expected_generation,
                approved_at,
                receipt,
                delivery_state,
            } => json!({"applied":true,"status":"approved","outbox_receipt":receipt,
                "delivery_attempt_generation":expected_generation,"approved_at":approved_at,"sending_at":null,
                "delivery_state":delivery_state,"delivery_next_check_at":null,"delivery_reason":"prior"}),
            Plan::Release {
                expected_generation,
                reason,
            } => json!({"applied":true,"status":"proposed","outbox_receipt":"prior",
                "delivery_attempt_generation":expected_generation,"approved_at":null,"sending_at":null,
                "delivery_state":"not_submitted","delivery_next_check_at":null,"delivery_reason":reason}),
        };
        assert_eq!(actual, case["expected"], "{}", case["id"]);
    }
}

static SENDING: DraftStatus = DraftStatus::Sending;

fn pending() -> LockedAttempt<'static> {
    LockedAttempt {
        scope: scope(),
        status: &SENDING,
        generation: 3,
        body: "fixture",
        scheduled: false,
        lease: None,
    }
}
fn guard(outcome: ReviewedOutcome<'static>) -> Guard<'static> {
    Guard {
        admitted: scope(),
        expected_generation: 3,
        expected_lease_owner: None,
        now: 100.,
        outcome,
    }
}

#[test]
fn unknown_or_missing_proof_cannot_release_or_approve() {
    assert_eq!(
        plan_resolution(&pending(), &guard(ReviewedOutcome::Unknown)),
        Ok(Plan::NoWrite(Refusal::Unknown))
    );
    assert_eq!(
        plan_resolution(
            &pending(),
            &guard(ReviewedOutcome::NotSubmitted { reason: " " })
        ),
        Err(InvalidFacts::MissingProof)
    );
    for receipt in ["", "  ", "\u{1c}\u{1f}"] {
        assert_eq!(
            plan_resolution(
                &pending(),
                &guard(ReviewedOutcome::Delivered {
                    receipt,
                    expected_text: None,
                    expected_conversation: None,
                    competing_different_pending: false,
                })
            ),
            Err(InvalidFacts::MissingProof)
        );
    }
}

#[test]
fn invalid_scoped_facts_never_produce_a_plan() {
    for mismatch in [
        AttemptScope {
            owner: "owner-b",
            ..scope()
        },
        AttemptScope {
            account: "other",
            ..scope()
        },
        AttemptScope {
            draft: "other",
            ..scope()
        },
        AttemptScope {
            conversation: "other",
            ..scope()
        },
    ] {
        let mut guard = guard(ReviewedOutcome::NotSubmitted {
            reason: "proof-none",
        });
        guard.admitted = mismatch;
        assert_eq!(
            plan_resolution(&pending(), &guard),
            Err(InvalidFacts::Scope)
        );
    }
    let mut bad = pending();
    bad.scope.account = "";
    let mut check = guard(ReviewedOutcome::NotSubmitted {
        reason: "proof-none",
    });
    check.admitted = bad.scope;
    assert_eq!(plan_resolution(&bad, &check), Err(InvalidFacts::Scope));
    let mut check = guard(ReviewedOutcome::NotSubmitted {
        reason: "proof-none",
    });
    check.now = f64::NAN;
    assert_eq!(
        plan_resolution(&pending(), &check),
        Err(InvalidFacts::ClockOrGeneration)
    );
}
