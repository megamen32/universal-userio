//! Test-only pure oracle for existing login/access-token and OAuth-session
//! record projection. No generator, store write, permission construction,
//! public route, password verifier or returned credential. The future effect
//! must receive the actual origin-qualified verifier result and trusted
//! generated opaque value, insert one record transactionally, and expose the
//! original value only after exact committed receipt. No arbitrary request
//! owner, lifetime, role, or token type can supply those facts.
use crate::private_token_digest::credential_digest;

// Nest the existing disposable lookup so only its actual observed match
// can exercise this test-only plan without exporting a match or authority.
#[path = "password_lookup.rs"]
mod password_lookup;

#[derive(Clone, Debug, Eq, PartialEq)]
struct Identity {
    user_id: String,
    username: String,
    role: String,
}
enum VerifiedFixtureOrigin {
    Password,
    // Existing independently verified session-issuance decision; not valid
    // for the password-login token operation.
    InteractiveSession,
}
struct VerifiedFixture {
    origin: VerifiedFixtureOrigin,
    identity: Identity,
    // Preserve the actual unscoped password/session issuance prerequisite.
    // These are synthetic verified observations, never request flags.
    restricted: bool,
}

enum SessionLifetime {
    OAuth,
    Dashboard,
}
impl SessionLifetime {
    fn seconds(&self) -> f64 {
        match self {
            Self::OAuth => 600.0,
            Self::Dashboard => 12.0 * 60.0 * 60.0,
        }
    }
}

#[derive(Clone, Eq, PartialEq)]
enum Record {
    PersonalAccess {
        token_id: String,
        owner_id: String,
        digest: [u8; 32],
        created_at_bits: u64,
        // Existing personal/access row has no expiry, revocation or scope
        // on initial password login; values are not request parameters.
        revoked_at: Option<u64>,
        expires_at: Option<u64>,
        scope: Option<String>,
        kind: &'static str,
        token_type: &'static str,
    },
    OAuthSession {
        owner_id: String,
        digest: [u8; 32],
        expires_at_bits: u64,
    },
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum PlanStatus {
    Refused,
    CommitRequired,
    CommittedExactRecord,
}
struct Plan {
    identity: Identity,
    record: Record,
}

fn valid_identity(i: &Identity) -> bool {
    !i.user_id.is_empty() && !i.username.is_empty() && matches!(i.role.as_str(), "user" | "owner")
}
fn valid_fixture_value(value: &str) -> bool {
    // Canonical opaque generator output of the existing 32-byte generator.
    // Syntax is not proof of entropy; the actual trusted generator is absent.
    value.len() == 43
        && value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"_-".contains(&b))
}
// Publicly fictional repeated-byte nonce, constructed only inside this
// cfg(test) module. Never persist an access-token-shaped fixture literal.
fn fictional_access_value() -> String {
    format!("uio_{}", "A".repeat(43))
}

fn valid_fixture_id(value: &str) -> bool {
    value.strip_prefix("token_").is_some_and(|s| {
        s.len() == 32
            && s.bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    })
}

fn login_plan(
    checked: Option<&VerifiedFixture>,
    generated_id: &str,
    generated_opaque: &str,
    now: f64,
) -> Option<Plan> {
    let verified = checked?;
    if !matches!(verified.origin, VerifiedFixtureOrigin::Password)
        || verified.restricted
        || !valid_identity(&verified.identity)
        || !valid_fixture_id(generated_id)
        || !now.is_finite()
        || !generated_opaque
            .strip_prefix("uio_")
            .is_some_and(valid_fixture_value)
    {
        return None;
    }
    Some(Plan {
        identity: verified.identity.clone(),
        record: Record::PersonalAccess {
            token_id: generated_id.to_owned(),
            owner_id: verified.identity.user_id.clone(),
            digest: credential_digest(generated_opaque),
            created_at_bits: now.to_bits(),
            revoked_at: None,
            expires_at: None,
            scope: None,
            kind: "personal",
            token_type: "access",
        },
    })
}
fn session_plan(
    checked: Option<&VerifiedFixture>,
    generated_opaque: &str,
    now: f64,
    lifetime: SessionLifetime,
) -> Option<Plan> {
    let verified = checked?;
    let expires = now + lifetime.seconds();
    if verified.restricted
        || !valid_identity(&verified.identity)
        || !now.is_finite()
        || !expires.is_finite()
        || expires <= now
        || !valid_fixture_value(generated_opaque)
    {
        return None;
    }
    Some(Plan {
        identity: verified.identity.clone(),
        record: Record::OAuthSession {
            owner_id: verified.identity.user_id.clone(),
            digest: credential_digest(generated_opaque),
            expires_at_bits: expires.to_bits(),
        },
    })
}

/// A distinct test-only observation of the effect boundary. Matching record
/// data inside an open/failed transaction is not an observed committed receipt.
/// Production must obtain this only from the actual store transaction, binding
/// its verified identity and exact record; this oracle is never compiled into
/// the normal runtime.
struct ObservedFixtureCommit<'a> {
    identity: &'a Identity,
    record: &'a Record,
    committed_rows: usize,
}

enum CommitObservation<'a> {
    NotObserved,
    Pending,
    RolledBack,
    Committed(ObservedFixtureCommit<'a>),
}

fn status(plan: Option<&Plan>, observation: CommitObservation<'_>) -> PlanStatus {
    match (plan, observation) {
        (None, _) => PlanStatus::Refused,
        (Some(p), CommitObservation::Committed(actual))
            if actual.committed_rows == 1
                && &p.identity == actual.identity
                && &p.record == actual.record =>
        {
            PlanStatus::CommittedExactRecord
        }
        _ => PlanStatus::CommitRequired,
    }
}

#[test]
fn login_and_session_records_match_actual_fictional_python_projection() {
    let fixture: serde_json::Value =
        serde_json::from_str(include_str!("../tests/fixtures/private_issuance_plan.json")).unwrap();
    let identity = Identity {
        user_id: fixture["identity"]["id"].as_str().unwrap().to_owned(),
        username: fixture["identity"]["username"].as_str().unwrap().to_owned(),
        role: fixture["identity"]["role"].as_str().unwrap().to_owned(),
    };
    let proof = VerifiedFixture {
        origin: VerifiedFixtureOrigin::Password,
        identity: identity.clone(),
        restricted: false,
    };
    let now = fixture["now"].as_f64().unwrap();
    let login = login_plan(
        Some(&proof),
        fixture["token_id"].as_str().unwrap(),
        &fictional_access_value(),
        now,
    )
    .unwrap();
    assert_eq!(login.identity, identity);
    let Record::PersonalAccess {
        token_id,
        owner_id,
        digest,
        created_at_bits,
        revoked_at,
        expires_at,
        scope,
        kind,
        token_type,
    } = &login.record
    else {
        panic!("wrong record")
    };
    assert_eq!(token_id, fixture["token_id"].as_str().unwrap());
    assert_eq!(owner_id, &identity.user_id);
    assert_eq!(serde_json::json!(digest), fixture["token_digest"]);
    assert_eq!(f64::from_bits(*created_at_bits), now);
    assert!(revoked_at.is_none() && expires_at.is_none() && scope.is_none());
    assert_eq!((*kind, *token_type), ("personal", "access"));
    for observation in [
        CommitObservation::NotObserved,
        CommitObservation::Pending,
        CommitObservation::RolledBack,
    ] {
        assert_eq!(
            status(Some(&login), observation),
            PlanStatus::CommitRequired
        );
    }
    // Independent committed row witness: built from the legacy Python fixture,
    // not by passing the plan's own record as a purported receipt.
    let observed_login = Record::PersonalAccess {
        token_id: fixture["token_id"].as_str().unwrap().to_owned(),
        owner_id: fixture["identity"]["id"].as_str().unwrap().to_owned(),
        digest: serde_json::from_value(fixture["token_digest"].clone()).unwrap(),
        created_at_bits: fixture["now"].as_f64().unwrap().to_bits(),
        revoked_at: None,
        expires_at: None,
        scope: None,
        kind: "personal",
        token_type: "access",
    };
    assert_eq!(
        status(
            Some(&login),
            CommitObservation::Committed(ObservedFixtureCommit {
                identity: &identity,
                record: &observed_login,
                committed_rows: 1,
            })
        ),
        PlanStatus::CommittedExactRecord
    );
    let foreign_identity = Identity {
        role: "user".to_owned(),
        ..identity.clone()
    };
    assert_ne!(foreign_identity, identity);
    for (observed_identity, rows) in [(&identity, 0), (&identity, 2), (&foreign_identity, 1)] {
        assert_eq!(
            status(
                Some(&login),
                CommitObservation::Committed(ObservedFixtureCommit {
                    identity: observed_identity,
                    record: &observed_login,
                    committed_rows: rows,
                })
            ),
            PlanStatus::CommitRequired
        );
    }

    for (mode, secs) in [
        (SessionLifetime::OAuth, 600.0),
        (SessionLifetime::Dashboard, 43200.0),
    ] {
        let session = session_plan(
            Some(&proof),
            fixture["session"].as_str().unwrap(),
            now,
            mode,
        )
        .unwrap();
        let Record::OAuthSession {
            owner_id,
            digest,
            expires_at_bits,
        } = &session.record
        else {
            panic!("wrong record")
        };
        assert_eq!(owner_id, &identity.user_id);
        assert_eq!(serde_json::json!(digest), fixture["session_digest"]);
        assert_eq!(f64::from_bits(*expires_at_bits), now + secs);
        let observed_session = Record::OAuthSession {
            owner_id: fixture["identity"]["id"].as_str().unwrap().to_owned(),
            digest: serde_json::from_value(fixture["session_digest"].clone()).unwrap(),
            expires_at_bits: (fixture["now"].as_f64().unwrap() + secs).to_bits(),
        };
        assert_eq!(
            status(
                Some(&login),
                CommitObservation::Committed(ObservedFixtureCommit {
                    identity: &identity,
                    record: &observed_session,
                    committed_rows: 1,
                })
            ),
            PlanStatus::CommitRequired
        );
        assert_eq!(
            status(
                Some(&session),
                CommitObservation::Committed(ObservedFixtureCommit {
                    identity: &identity,
                    record: &observed_session,
                    committed_rows: 1,
                })
            ),
            PlanStatus::CommittedExactRecord
        );
    }
}
#[test]
fn unverified_or_wrong_origin_cannot_plan_login_and_no_default_owner() {
    let fixture_id = format!("token_{}", "a".repeat(32));
    let token = format!("uio_{}", "f".repeat(43));
    let proof = VerifiedFixture {
        origin: VerifiedFixtureOrigin::InteractiveSession,
        identity: Identity {
            user_id: "fictional".to_owned(),
            username: "fixture".to_owned(),
            role: "user".to_owned(),
        },
        restricted: false,
    };
    assert!(login_plan(None, &fixture_id, &token, 10.0).is_none());
    assert!(login_plan(Some(&proof), &fixture_id, &token, 10.0).is_none());
    assert!(session_plan(None, &"s".repeat(43), 10.0, SessionLifetime::OAuth).is_none());
    let restricted = VerifiedFixture {
        origin: VerifiedFixtureOrigin::Password,
        identity: proof.identity.clone(),
        restricted: true,
    };
    assert!(login_plan(Some(&restricted), &fixture_id, &token, 10.0).is_none());
    assert!(session_plan(
        Some(&restricted),
        &"s".repeat(43),
        10.0,
        SessionLifetime::OAuth
    )
    .is_none());
    assert_eq!(
        status(None, CommitObservation::NotObserved),
        PlanStatus::Refused
    );
}
