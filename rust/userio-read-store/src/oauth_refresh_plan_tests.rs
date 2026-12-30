use super::*;

fn request() -> VerifiedRefreshRequest<'static> {
    VerifiedRefreshRequest {
        client_id: "fictional-client",
        now: 100.0,
    }
}
fn row<'a>(request: &'a VerifiedRefreshRequest<'a>) -> MatchedRefreshRow<'a> {
    MatchedRefreshRow {
        request,
        id: "fictional-refresh-record",
        owner_id: "fictional-owner",
        client_id: "fictional-client",
        scope: "userio",
        kind: "oauth",
        token_type: "refresh",
        revoked: false,
        expires_at: 101.0,
    }
}
#[test]
fn exact_client_bound_active_refresh_and_expiry_only() {
    let req = request();
    let result = plan_rotation(Some(&req), Lookup::Matched(row(&req))).unwrap();
    assert_eq!(result.row.id, "fictional-refresh-record");
    assert_eq!(result.row.owner_id, "fictional-owner");
    assert_eq!(result.row.client_id, "fictional-client");
    assert_eq!(result.row.scope, "userio");
    assert_eq!(result.revoked_at, 100.0);
    assert_eq!(result.access_expires_at, 3700.0);
    assert_eq!(result.refresh_expires_at, 2592100.0);
    let other = request();
    for (candidate, reason) in [
        (
            MatchedRefreshRow {
                request: &other,
                ..row(&req)
            },
            Refusal::Unavailable,
        ),
        (
            MatchedRefreshRow {
                client_id: "other-client",
                ..row(&req)
            },
            Refusal::InvalidGrant,
        ),
        (
            MatchedRefreshRow {
                kind: "personal",
                ..row(&req)
            },
            Refusal::InvalidGrant,
        ),
        (
            MatchedRefreshRow {
                token_type: "access",
                ..row(&req)
            },
            Refusal::InvalidGrant,
        ),
        (
            MatchedRefreshRow {
                revoked: true,
                ..row(&req)
            },
            Refusal::InvalidGrant,
        ),
        (
            MatchedRefreshRow {
                expires_at: 100.0,
                ..row(&req)
            },
            Refusal::InvalidGrant,
        ),
        (
            MatchedRefreshRow {
                scope: "unsupported",
                ..row(&req)
            },
            Refusal::Unavailable,
        ),
    ] {
        assert!(matches!(plan_rotation(Some(&req),Lookup::Matched(candidate)),Err(r) if r==reason));
    }
    assert!(matches!(
        plan_rotation(None, Lookup::Matched(row(&req))),
        Err(Refusal::InvalidGrant)
    ));
    assert!(matches!(
        plan_rotation(Some(&req), Lookup::NoMatch),
        Err(Refusal::InvalidGrant)
    ));
    assert!(matches!(
        plan_rotation(Some(&req), Lookup::Unavailable),
        Err(Refusal::Unavailable)
    ));
}
#[test]
fn exact_atomic_rotation_commit_required_and_no_grace() {
    let req = request();
    let plan = plan_rotation(Some(&req), Lookup::Matched(row(&req))).unwrap();
    let other = plan_rotation(Some(&req), Lookup::Matched(row(&req))).unwrap();
    assert_eq!(
        status(&plan, CommitObservation::NotAttempted),
        RotationStatus::TransactionRequired
    );
    assert_eq!(
        status(&plan, CommitObservation::LostRace),
        RotationStatus::InvalidGrant
    );
    assert_eq!(
        status(&plan, CommitObservation::Unavailable),
        RotationStatus::Unavailable
    );
    let receipt = |token_type, expires_at, rows, owner_id| ReplacementReceipt {
        rows,
        owner_id,
        client_id: "fictional-client",
        scope: "userio",
        kind: "oauth",
        token_type,
        expires_at,
        revoked: false,
    };
    for (exact, revoked, access, refresh, expected) in [
        (
            &plan,
            1,
            receipt("access", 3700.0, 1, "fictional-owner"),
            receipt("refresh", 2592100.0, 1, "fictional-owner"),
            RotationStatus::ExactRecordsCommitted,
        ),
        (
            &plan,
            0,
            receipt("access", 3700.0, 1, "fictional-owner"),
            receipt("refresh", 2592100.0, 1, "fictional-owner"),
            RotationStatus::Unavailable,
        ),
        (
            &plan,
            1,
            receipt("access", 3700.0, 0, "fictional-owner"),
            receipt("refresh", 2592100.0, 1, "fictional-owner"),
            RotationStatus::Unavailable,
        ),
        (
            &plan,
            1,
            receipt("access", 3700.0, 1, "fictional-owner"),
            receipt("refresh", 2592100.0, 0, "fictional-owner"),
            RotationStatus::Unavailable,
        ),
        (
            &plan,
            1,
            receipt("access", 3700.0, 1, "fictional-other"),
            receipt("refresh", 2592100.0, 1, "fictional-owner"),
            RotationStatus::Unavailable,
        ),
        (
            &plan,
            1,
            receipt("access", 3701.0, 1, "fictional-owner"),
            receipt("refresh", 2592100.0, 1, "fictional-owner"),
            RotationStatus::Unavailable,
        ),
        (
            &other,
            1,
            receipt("access", 3700.0, 1, "fictional-owner"),
            receipt("refresh", 2592100.0, 1, "fictional-owner"),
            RotationStatus::Unavailable,
        ),
    ] {
        assert_eq!(
            status(
                &plan,
                CommitObservation::Committed {
                    plan: exact,
                    revoked_rows: revoked,
                    access,
                    refresh
                }
            ),
            expected
        );
    }
}
