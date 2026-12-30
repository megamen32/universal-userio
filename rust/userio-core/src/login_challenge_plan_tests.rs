use super::*;

fn limits() -> Limits {
    Limits {
        destination_window: 10.0,
        ip_window: 20.0,
        per_destination: 2,
        per_ip: 3,
        max_attempts: 2,
    }
}
fn scope() -> EmailScope<'static> {
    EmailScope {
        destination: "fictional@example.invalid",
        request_ip: "fictional-address",
    }
}

#[test]
fn rate_limits_are_bound_to_exact_scope_and_window() {
    let scope = scope();
    let other = super::tests::scope();
    let limits = limits();
    let count = |kind, scope, since, total| Count {
        kind,
        scope,
        since,
        total,
    };
    assert_eq!(
        plan_request(
            true,
            &scope,
            &limits,
            50.0,
            Some(count(CountKind::Destination, &scope, 40.0, 2)),
            None
        ),
        RequestPlan::DestinationLimited
    );
    assert_eq!(
        plan_request(
            true,
            &scope,
            &limits,
            50.0,
            Some(count(CountKind::Destination, &scope, 40.0, 1)),
            Some(count(CountKind::Ip, &scope, 30.0, 3))
        ),
        RequestPlan::IpLimited
    );
    assert_eq!(
        plan_request(
            true,
            &scope,
            &limits,
            50.0,
            Some(count(CountKind::Destination, &other, 40.0, 1)),
            Some(count(CountKind::Ip, &scope, 30.0, 0))
        ),
        RequestPlan::Unverified
    );
    assert_eq!(
        plan_request(
            true,
            &scope,
            &limits,
            50.0,
            Some(count(CountKind::Destination, &scope, 40.0, 1)),
            Some(count(CountKind::Ip, &scope, 30.0, 0))
        ),
        RequestPlan::ChallengeCreationRequired
    );
}

#[test]
fn exact_candidate_scope_expiry_commit_and_attempts() {
    let scope = scope();
    let limits = limits();
    let rows = [
        Candidate {
            scope: &scope,
            id: "new",
            created_at: 4.0,
            expires_at: 8.0,
            consumed: false,
            attempts: 0,
        },
        Candidate {
            scope: &scope,
            id: "old",
            created_at: 3.0,
            expires_at: 8.0,
            consumed: false,
            attempts: 2,
        },
    ];
    let mut observations = [
        Observation {
            candidate: &rows[0],
            comparison: Comparison::Match,
            consumption: Consumption::NotAttempted,
        },
        Observation {
            candidate: &rows[1],
            comparison: Comparison::Unavailable,
            consumption: Consumption::NotAttempted,
        },
    ];
    assert!(
        matches!(plan_verification(true, &scope, &limits, 8.0, &rows, &observations),
        VerifyPlan::ConsumeRequired(row) if std::ptr::eq(row, &rows[0]))
    );
    assert!(matches!(
        plan_verification(true, &scope, &limits, 8.01, &rows, &observations),
        VerifyPlan::Unverified
    ));
    observations[0].consumption = Consumption::Unavailable;
    assert!(matches!(
        plan_verification(true, &scope, &limits, 8.0, &rows, &observations),
        VerifyPlan::Unverified
    ));
    observations[0].consumption = Consumption::LostRace;
    assert!(
        matches!(plan_verification(true, &scope, &limits, 8.0, &rows, &observations),
        VerifyPlan::BumpAttemptsRequired(ref rows) if rows.len() == 2)
    );
    observations[0].consumption = Consumption::Committed;
    assert!(
        matches!(plan_verification(true, &scope, &limits, 8.0, &rows, &observations),
        VerifyPlan::IdentityLookupRequired(exact) if std::ptr::eq(exact, &scope))
    );
    observations[0].candidate = &rows[1];
    assert!(matches!(
        plan_verification(true, &scope, &limits, 8.0, &rows, &observations),
        VerifyPlan::Unverified
    ));
}
