//! Test-only pure oracle of the existing logout and named personal-token
//! revocation lifecycle. No raw bearer, session value, credential verification,
//! database writer, actual cookie response, grant or route activation.
//! Logout is deliberately client cookie clearing, NOT server session deletion:
//! legacy oauth_sessions remains unchanged. Named personal revocation requires
//! the existing verified owner/route decision and exactly bound selected ID.

#[derive(Debug, PartialEq, Eq)]
struct LogoutPlan {
    status: u16,
    redirect: &'static str,
    cookie: &'static str,
    // Always false in the existing legacy logout lifecycle.
    server_session_revoked: bool,
}
/// Supplied only from the actual outer route/config decision. Test-only type,
/// never a request flag or a new way to authorize a principal.
struct VerifiedLogoutFixture {
    outer_route_permitted: bool,
    auto_account_enabled: bool,
    secure_base_url: bool,
}
fn logout_plan(checked: Option<&VerifiedLogoutFixture>) -> Option<LogoutPlan> {
    let verified = checked?;
    if !verified.outer_route_permitted {
        return None;
    }
    Some(LogoutPlan {
        status: 302,
        redirect: if verified.auto_account_enabled {
            "/"
        } else {
            "/login"
        },
        cookie: if verified.secure_base_url {
            "userio_web_session=; Max-Age=0; Path=/; HttpOnly; SameSite=Lax; Secure"
        } else {
            "userio_web_session=; Max-Age=0; Path=/; HttpOnly; SameSite=Lax"
        },
        server_session_revoked: false,
    })
}

/// The selected token ID is a route target, never a credential. The actual
/// outer verifier must bind owner, method and exact selected target before
/// the effect is considered; the test oracle cannot construct a principal.
struct VerifiedRevocationFixture<'a> {
    owner_id: &'a str,
    selected_id: &'a str,
    personal_login: bool,
    restrictions_permit_route: bool,
}
struct RevocationRequired<'a> {
    request: &'a VerifiedRevocationFixture<'a>,
    now: f64,
}
fn revocation_plan<'a>(
    checked: Option<&'a VerifiedRevocationFixture<'a>>,
    now: f64,
) -> Option<RevocationRequired<'a>> {
    let request = checked?;
    if !request.personal_login
        || !request.restrictions_permit_route
        || request.owner_id.is_empty()
        || !now.is_finite()
    {
        return None;
    }
    Some(RevocationRequired { request, now })
}

/// Fictional row metadata only; the eventual effect must apply these exact
/// predicates atomically. Legacy does not filter name beyond nonempty,
/// token type, or expiry. No raw credential or account access is represented.
struct FixtureTokenRow<'a> {
    owner_id: &'a str,
    token_id: &'a str,
    kind: &'a str,
    name: &'a str,
    revoked: bool,
}
impl RevocationRequired<'_> {
    fn eligible(&self, row: &FixtureTokenRow<'_>) -> bool {
        row.owner_id == self.request.owner_id
            && row.token_id == self.request.selected_id
            && row.kind == "personal"
            && !row.name.is_empty()
            && !row.revoked
    }
}
enum CommitObservation<'a> {
    NotAttempted,
    Unavailable,
    // Actual effect must prove completion and affected rows under the exact
    // immutable plan. An in-progress UPDATE is not a committed observation.
    Committed {
        plan: &'a RevocationRequired<'a>,
        rows: u64,
    },
}
#[derive(Debug, PartialEq, Eq)]
enum Status {
    Refused,
    CommitRequired,
    Unavailable,
    Revoked(bool),
}
fn status<'a>(
    plan: Option<&'a RevocationRequired<'a>>,
    observation: CommitObservation<'a>,
) -> Status {
    let Some(plan) = plan else {
        return Status::Refused;
    };
    match observation {
        CommitObservation::NotAttempted => Status::CommitRequired,
        CommitObservation::Unavailable => Status::Unavailable,
        CommitObservation::Committed { plan: exact, rows } if std::ptr::eq(plan, exact) => {
            match rows {
                0 => Status::Revoked(false),
                1 => Status::Revoked(true),
                // Impossible for the canonical unique ID schema. Do not claim a
                // successful/idempotent one-row outcome from malformed storage.
                _ => Status::Unavailable,
            }
        }
        _ => Status::Unavailable,
    }
}

#[test]
fn logout_cookie_plan_preserves_exact_redirect_and_never_server_revocation() {
    for auto in [false, true] {
        for secure in [false, true] {
            let result = logout_plan(Some(&VerifiedLogoutFixture {
                outer_route_permitted: true,
                auto_account_enabled: auto,
                secure_base_url: secure,
            }))
            .unwrap();
            assert_eq!(result.status, 302);
            assert_eq!(result.redirect, if auto { "/" } else { "/login" });
            assert_eq!(result.cookie.ends_with("; Secure"), secure);
            assert!(!result.server_session_revoked);
        }
    }
    assert!(logout_plan(None).is_none());
    assert!(logout_plan(Some(&VerifiedLogoutFixture {
        outer_route_permitted: false,
        auto_account_enabled: false,
        secure_base_url: false
    }))
    .is_none());
}

#[test]
fn exact_named_owner_target_and_committed_outcome_only() {
    let request = VerifiedRevocationFixture {
        owner_id: "fictional-owner",
        selected_id: "fictional-token-id",
        personal_login: true,
        restrictions_permit_route: true,
    };
    let plan = revocation_plan(Some(&request), 10.0).unwrap();
    assert_eq!(plan.now, 10.0);
    let mut row = FixtureTokenRow {
        owner_id: "fictional-owner",
        token_id: "fictional-token-id",
        kind: "personal",
        name: "fixture",
        revoked: false,
    };
    assert!(plan.eligible(&row));
    row.revoked = true;
    assert!(!plan.eligible(&row));
    row.revoked = false;
    row.owner_id = "fictional-other";
    assert!(!plan.eligible(&row));
    row.owner_id = "fictional-owner";
    row.name = "";
    assert!(!plan.eligible(&row));
    row.name = "fixture";
    row.kind = "oauth";
    assert!(!plan.eligible(&row));
    assert_eq!(
        status(Some(&plan), CommitObservation::NotAttempted),
        Status::CommitRequired
    );
    assert_eq!(
        status(
            Some(&plan),
            CommitObservation::Committed {
                plan: &plan,
                rows: 1
            }
        ),
        Status::Revoked(true)
    );
    assert_eq!(
        status(
            Some(&plan),
            CommitObservation::Committed {
                plan: &plan,
                rows: 0
            }
        ),
        Status::Revoked(false)
    );
    assert_eq!(
        status(
            Some(&plan),
            CommitObservation::Committed {
                plan: &plan,
                rows: 2
            }
        ),
        Status::Unavailable
    );
    assert_eq!(
        status(Some(&plan), CommitObservation::Unavailable),
        Status::Unavailable
    );
    let other = revocation_plan(Some(&request), 10.0).unwrap();
    assert_eq!(
        status(
            Some(&plan),
            CommitObservation::Committed {
                plan: &other,
                rows: 1
            }
        ),
        Status::Unavailable
    );
    assert_eq!(
        status(None, CommitObservation::NotAttempted),
        Status::Refused
    );
    assert!(revocation_plan(
        Some(&VerifiedRevocationFixture {
            personal_login: false,
            ..request
        }),
        10.0
    )
    .is_none());
}
